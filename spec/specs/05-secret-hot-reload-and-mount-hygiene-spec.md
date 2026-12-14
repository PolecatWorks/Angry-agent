# Specification 05: Angry-Agent Secret Hot-Reload & Mount Hygiene

- **Status**: `complete`
- **Repository**: `PolecatWorks/Angry-agent`
- **Derived From**: Canonical `PolecatWorks/Graphrag` `spec/architecture/secret-hot-reload-contract.md` & `PolecatWorks/hams` (`hams::watcher`)
- **Depends On**: [Spec 03 (Keycloak JWKS Auth & M2M)](./03-keycloak-jwks-auth-and-claims-spec.md), `PolecatWorks/hams` `0.4.0`

---

## 1. Overview & Operational Outcomes

Enable live, zero-restart credential rotation in `agent-be-container` (`agentrs-be`) using `hams::watcher::SecretWatcher` (`hams >= 0.4.0`), remove frozen `secretKeyRef` environment variables from `garden.yml`, and align `ServiceConfig` + HaMS graceful shutdown with the ecosystem backend chassis.

### Operational Outcomes
1. **Remove Frozen `secretKeyRef` Env Vars**: Remove `APP_PERSISTENCE__DB__CONNECTION__USERNAME` and `APP_PERSISTENCE__DB__CONNECTION__PASSWORD` env vars from `garden.yml` so credentials flow exclusively through the directory-mounted `projected` volume at `/opt/app/secrets`.
2. **Fix Schema Job Volume Mounts**: Update `charts/agent-be/templates/job-schema.yaml` to mount `agent-be.volumeMounts` instead of `volumeMounts: []`, and mark `/opt/app/secrets` as `readOnly: true` in `charts/agent-be/values.yaml`.
3. **Live `PgPool` Rotation (`sqlx 0.9`)**: Register `hams::watcher::SecretWatcher` on `Hams`, spawn the reload loop on the application Tokio runtime, probe a test `PgConnection` before cutover, and apply `pool.set_connect_options(new_opts)` while preserving active SSE streams and `SessionStore`.
4. **Live `M2mTokenClient` Rotation**: Store `client_secret` behind `Arc<ArcSwap<String>>` in `src/auth.rs` and clear the cached OAuth2 token when `auth/m2m/client_secret` rotates.
5. **HaMS Graceful Shutdown Parity**: Wire `tokio_util::sync::CancellationToken` between `hams.register_shutdown_closure(...)`, `axum::serve(...).with_graceful_shutdown(...)`, and the secret reload loop.

---

## 2. Architecture & Reload Flow

```mermaid
flowchart TD
    Mount["Projected Volume\n/opt/app/secrets\n(db0-angry-agent-user)"] --> Watcher["hams::watcher::SecretWatcher\n(registered on Hams)"]
    Watcher -->|"watch::Receiver<SecretSnapshot>"| Loop["Reload Task\n(rt multi-thread pool)"]
    Loop --> Load["ServiceConfig::from_yaml_and_secrets\n(trimmed file secrets)"]
    Load --> Probe["PgConnection::connect_with(&new_opts)\n+ SELECT 1"]
    Probe -->|OK| Pool["pool.set_connect_options(new_opts)\nrecord_reload_result(Ok(()))"]
    Probe -->|Err| Backoff["Retain live pool opts\nrecord_reload_result(Err)\nExponential backoff (2s..30s)"]
    Load --> M2M["M2mTokenClient::update_client_secret\n(clears cached token)"]
```

---

## 3. Code, Chart & Manifest Changes

### 3.1 Charts & Garden Manifests
- **`garden.yml`**:
  - Remove `env` entries referencing `secretKeyRef` (`APP_PERSISTENCE__DB__CONNECTION__USERNAME` and `APP_PERSISTENCE__DB__CONNECTION__PASSWORD`).
- **`charts/agent-be/values.yaml`**:
  - Add `readOnly: true` to the `configs` and `secrets` `volumeMounts`.
- **`charts/agent-be/templates/job-schema.yaml`**:
  - Replace `volumeMounts: []` with `volumeMounts: {{- include "agent-be.volumeMounts" . | nindent 12 }}`.

### 3.2 Rust Backend (`agent-be-container/`)
- **`Cargo.toml`**:
  - Update `hams` dependency to `branch = "main"` (`>= 0.4.0`) and remove unused `ffi-log2`.
  - Add `arc-swap = "1.7"` and `tokio-util = "0.7"`.
- **`src/config.rs`**:
  - Extend `ServiceConfig::load_secrets(secrets_dir)` to trim and load DB credentials (`persistence/db/connection/{username,password}`) and optional M2M client secret (`auth/m2m/client_secret`), keeping fail-fast directory validation.
  - Add optional `role: Option<String>` (e.g., `db0_angry_agent` for dual-role CNPG `SET ROLE` ownership) and explicit pool lifecycle fields (`min_connections`, `idle_timeout_seconds`, `max_lifetime_seconds`) to `DbConfig` — zero hardcoded operational defaults.
  - Add explicit `secrets_watcher: SecretsWatcherSettings` to `ServiceConfig` (`name`, `debounce_ms`, `poll_interval_seconds`, `max_walk_depth`, `transient_retry_delay_ms`, `probe_timeout_seconds`, `retry_initial_backoff_seconds`, `retry_max_backoff_seconds`) with fail-fast validation.
  - Add `DbConnectionConfig::connect_options(&self, role: Option<&str>) -> Result<PgConnectOptions, ConfigError>` using `url::Url` parsing (avoiding raw string interpolation bugs if a rotated password contains special characters like `@`, `:`, or `/`) and applying `PgConnectOptions::options([("role", role)])` when configured.
- **`src/reload.rs`**:
  - Implement `SecretsWatcherSettings`, typed `ReloadError`, `reload_once`, and `run_reload_loop` with exponential backoff and `SecretWatcherHandle::record_reload_result(...)`.
- **`src/hams.rs`**:
  - Migrate to HaMS `0.4` probe API (`Arc<ProbeManual>`) and extend `init_hams` / `HamsHandle` to accept an optional `SecretWatcher` and `CancellationToken`, registering both the watcher (`hams.register_secret_watcher(watcher)?`) and shutdown closure (`ct.cancel()`).
- **`src/auth.rs`**:
  - Update `M2mTokenClient.client_secret` to `Arc<ArcSwap<String>>` and add `pub async fn update_client_secret(&self, new_secret: String)` clearing `self.cached`.
- **`src/main.rs`**:
  - Configure `PgPoolOptions` using the validated `DbConfig` fields (`max_connections`, `min_connections`, `acquire_timeout`, `idle_timeout`, `max_lifetime`).
  - When `--secrets` is provided, instantiate `SecretWatcher::new(...)` during fail-fast boot, register it with `HamsHandle`, and spawn `reload::run_reload_loop` onto `rt` before `axum::serve(...).with_graceful_shutdown(...)`.

---

## 4. Test Strategy (Strict TDD)

### Unit Tests (`make agent-be-test`)
1. **Special-Character Password Encoding & `role` (`src/config.rs`)**: Verify `DbConnectionConfig::connect_options()` handles passwords with `@`, `:`, `#`, `%`, and trailing newlines cleanly without corrupting the DSN, and applies `role` when set.
2. **Reloadable `M2mTokenClient` (`src/auth.rs`)**: Verify `update_client_secret()` flushes cached tokens and uses the rotated secret on the next `client_credentials` call against a mock token server.
3. **Fail-Fast Watcher & Backoff (`src/reload.rs` / `src/config.rs`)**: Missing `--secrets` dir fails at boot; invalid `secrets_watcher` / `db` lifecycle values fail validation; failed probe during rotation keeps live pool options intact and increments HaMS failure counter with exponential backoff.

### Integration & Chart Validation
1. **Live DB Rotation Test**: Rotate Postgres role password, atomically swap `..data` symlink in a temp secrets dir, and assert `agentrs-be` picks up the new password via `pool.set_connect_options(...)` without dropping active HTTP/SSE handlers.
2. **Manifest Checks**:
   - `helm lint charts/agent-be` passes cleanly.
   - `rg "secretKeyRef|subPath" garden.yml charts/agent-be fluxcd-dev/` confirms zero `subPath` mounts and zero `secretKeyRef` DB env vars.
   - Verify `make agent-be-test` passes completely before marking `complete`.
