use std::path::{Path, PathBuf};
use std::time::Duration;

use hams::watcher::{SecretSnapshot, SecretWatcherConfig, SecretWatcherHandle};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, PgConnection, PgPool};
use thiserror::Error;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use crate::auth::M2mTokenClient;
use crate::config::ServiceConfig;
use crate::error::ConfigError;

/// Explicit runtime settings for `hams::watcher::SecretWatcher` and the
/// application secret reload loop. All fields must be explicitly configured
/// with zero hardcoded operational defaults.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct SecretsWatcherSettings {
    pub name: String,
    pub debounce_ms: u64,
    pub poll_interval_seconds: u64,
    pub max_walk_depth: usize,
    pub transient_retry_delay_ms: u64,
    pub probe_timeout_seconds: u64,
    pub retry_initial_backoff_seconds: u64,
    pub retry_max_backoff_seconds: u64,
}

impl SecretsWatcherSettings {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.name.trim().is_empty() {
            return Err(ConfigError::InvalidSecretsWatcherConfig(
                "secrets_watcher.name cannot be empty".to_string(),
            ));
        }
        if self.debounce_ms == 0 {
            return Err(ConfigError::InvalidSecretsWatcherConfig(
                "secrets_watcher.debounce_ms must be greater than 0".to_string(),
            ));
        }
        if self.poll_interval_seconds == 0 {
            return Err(ConfigError::InvalidSecretsWatcherConfig(
                "secrets_watcher.poll_interval_seconds must be greater than 0".to_string(),
            ));
        }
        if self.max_walk_depth == 0 {
            return Err(ConfigError::InvalidSecretsWatcherConfig(
                "secrets_watcher.max_walk_depth must be greater than 0".to_string(),
            ));
        }
        if self.transient_retry_delay_ms == 0 {
            return Err(ConfigError::InvalidSecretsWatcherConfig(
                "secrets_watcher.transient_retry_delay_ms must be greater than 0".to_string(),
            ));
        }
        if self.probe_timeout_seconds == 0 {
            return Err(ConfigError::InvalidSecretsWatcherConfig(
                "secrets_watcher.probe_timeout_seconds must be greater than 0".to_string(),
            ));
        }
        if self.retry_initial_backoff_seconds == 0 {
            return Err(ConfigError::InvalidSecretsWatcherConfig(
                "secrets_watcher.retry_initial_backoff_seconds must be greater than 0".to_string(),
            ));
        }
        if self.retry_max_backoff_seconds < self.retry_initial_backoff_seconds {
            return Err(ConfigError::InvalidSecretsWatcherConfig(
                "secrets_watcher.retry_max_backoff_seconds must be >= retry_initial_backoff_seconds"
                    .to_string(),
            ));
        }
        Ok(())
    }

    pub fn to_watcher_config(&self, watch_dir: PathBuf) -> SecretWatcherConfig {
        SecretWatcherConfig {
            name: self.name.clone(),
            watch_dir,
            debounce: Duration::from_millis(self.debounce_ms),
            poll_interval: Duration::from_secs(self.poll_interval_seconds),
            max_walk_depth: self.max_walk_depth,
            transient_retry_delay: Duration::from_millis(self.transient_retry_delay_ms),
        }
    }
}

#[derive(Debug, Error)]
pub enum ReloadError {
    #[error("Failed to reload configuration and secrets: {0}")]
    Config(#[from] ConfigError),

    #[error("Reloaded configuration is missing database connection settings")]
    MissingDbConnection,

    #[error("Database credential probe timed out after {timeout_secs}s")]
    ProbeTimeout { timeout_secs: u64 },

    #[error("Database credential probe connection failed: {0}")]
    ProbeConnect(#[source] sqlx::Error),

    #[error("Database credential probe SELECT 1 failed: {0}")]
    ProbeQuery(#[source] sqlx::Error),
}

pub async fn reload_once(
    config_path: &Path,
    secrets_dir: &Path,
    pool: Option<&PgPool>,
    m2m_client: Option<&M2mTokenClient>,
    probe_timeout: Duration,
) -> Result<(), ReloadError> {
    let reloaded = ServiceConfig::from_yaml_and_secrets(config_path, Some(secrets_dir))?;

    if let Some(pg_pool) = pool {
        let db_cfg = reloaded
            .persistence
            .as_ref()
            .and_then(|p| p.db.as_ref())
            .ok_or(ReloadError::MissingDbConnection)?;
        let conn_cfg = db_cfg
            .connection
            .as_ref()
            .ok_or(ReloadError::MissingDbConnection)?;

        let new_opts = conn_cfg.connect_options(db_cfg.role.as_deref())?;

        let mut probe_conn =
            tokio::time::timeout(probe_timeout, PgConnection::connect_with(&new_opts))
                .await
                .map_err(|_| ReloadError::ProbeTimeout {
                    timeout_secs: probe_timeout.as_secs(),
                })?
                .map_err(ReloadError::ProbeConnect)?;

        tokio::time::timeout(
            probe_timeout,
            sqlx::query("SELECT 1").execute(&mut probe_conn),
        )
        .await
        .map_err(|_| ReloadError::ProbeTimeout {
            timeout_secs: probe_timeout.as_secs(),
        })?
        .map_err(ReloadError::ProbeQuery)?;

        if let Err(err) = probe_conn.close().await {
            warn!("Failed to close probe PostgreSQL connection cleanly: {err}");
        }

        pg_pool.set_connect_options(new_opts);
        info!("Rotated PostgreSQL PgPool connect options after successful credential probe");
    }

    if let (Some(client), Some(secret)) = (
        m2m_client,
        reloaded
            .auth
            .as_ref()
            .and_then(|a| a.m2m_client_secret.as_ref()),
    ) {
        client.update_client_secret(secret.clone()).await;
        info!("Rotated M2M client secret and invalidated cached OAuth2 token");
    }

    Ok(())
}

pub struct ReloadContext {
    pub config_path: PathBuf,
    pub secrets_dir: PathBuf,
    pub settings: SecretsWatcherSettings,
    pub pool: Option<PgPool>,
    pub m2m_client: Option<M2mTokenClient>,
}

pub async fn run_reload_loop(
    ctx: ReloadContext,
    mut rx: watch::Receiver<SecretSnapshot>,
    handle: SecretWatcherHandle,
    ct: CancellationToken,
) {
    let probe_timeout = Duration::from_secs(ctx.settings.probe_timeout_seconds);
    let initial_backoff = Duration::from_secs(ctx.settings.retry_initial_backoff_seconds);
    let max_backoff = Duration::from_secs(ctx.settings.retry_max_backoff_seconds);

    // Mark the initial snapshot seen at startup so we only reload on subsequent changes.
    let _ = rx.borrow_and_update();

    let mut pending_retry = false;
    let mut backoff = initial_backoff;

    loop {
        if pending_retry {
            tokio::select! {
                _ = ct.cancelled() => {
                    info!("Secret reload loop cancelled during retry backoff");
                    break;
                }
                changed = rx.changed() => {
                    if changed.is_err() {
                        info!("Secret watcher channel closed; stopping reload loop");
                        break;
                    }
                    backoff = initial_backoff;
                }
                _ = tokio::time::sleep(backoff) => {}
            }
        } else {
            tokio::select! {
                _ = ct.cancelled() => {
                    info!("Secret reload loop cancelled");
                    break;
                }
                changed = rx.changed() => {
                    if changed.is_err() {
                        info!("Secret watcher channel closed; stopping reload loop");
                        break;
                    }
                    backoff = initial_backoff;
                }
            }
        }

        let snapshot = rx.borrow_and_update().clone();
        info!(
            generation = snapshot.generation,
            file_count = snapshot.file_count,
            "Secret snapshot update received; reloading credentials"
        );

        let result = reload_once(
            &ctx.config_path,
            &ctx.secrets_dir,
            ctx.pool.as_ref(),
            ctx.m2m_client.as_ref(),
            probe_timeout,
        )
        .await;

        match result {
            Ok(()) => {
                if let Err(err) = handle.record_reload_result(Ok::<(), &ReloadError>(())) {
                    warn!("Failed to record secret reload success metric: {err}");
                }
                pending_retry = false;
                backoff = initial_backoff;
            }
            Err(ref err) => {
                error!(
                    generation = snapshot.generation,
                    retry_in_secs = backoff.as_secs(),
                    "Secret credential reload failed; retaining active credentials: {err}"
                );
                if let Err(metric_err) = handle.record_reload_result(Err(err)) {
                    warn!("Failed to record secret reload failure metric: {metric_err}");
                }
                pending_retry = true;
                backoff = next_backoff(backoff, max_backoff);
            }
        }
    }
}

fn next_backoff(current: Duration, max: Duration) -> Duration {
    current.saturating_mul(2).min(max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hams::watcher::SecretWatcher;

    fn sample_settings() -> SecretsWatcherSettings {
        SecretsWatcherSettings {
            name: "secrets".to_string(),
            debounce_ms: 50,
            poll_interval_seconds: 1,
            max_walk_depth: 16,
            transient_retry_delay_ms: 10,
            probe_timeout_seconds: 2,
            retry_initial_backoff_seconds: 1,
            retry_max_backoff_seconds: 4,
        }
    }

    #[test]
    fn settings_validation_rejects_zero_values_and_inverted_backoff() {
        let valid = sample_settings();
        assert!(valid.validate().is_ok());

        let mut bad = valid.clone();
        bad.name = "  ".to_string();
        assert!(bad.validate().is_err());

        let mut bad = valid.clone();
        bad.debounce_ms = 0;
        assert!(bad.validate().is_err());

        let mut bad = valid.clone();
        bad.max_walk_depth = 0;
        assert!(bad.validate().is_err());

        let mut bad = valid.clone();
        bad.retry_initial_backoff_seconds = 10;
        bad.retry_max_backoff_seconds = 5;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn backoff_doubles_and_caps_at_max() {
        let max = Duration::from_secs(10);
        assert_eq!(
            next_backoff(Duration::from_secs(2), max),
            Duration::from_secs(4)
        );
        assert_eq!(
            next_backoff(Duration::from_secs(4), max),
            Duration::from_secs(8)
        );
        assert_eq!(
            next_backoff(Duration::from_secs(8), max),
            Duration::from_secs(10)
        );
        assert_eq!(
            next_backoff(Duration::from_secs(10), max),
            Duration::from_secs(10)
        );
    }

    #[tokio::test]
    async fn reload_loop_records_failure_metric_when_config_reload_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let secrets_dir = tmp.path().join("secrets");
        std::fs::create_dir_all(&secrets_dir).unwrap();
        std::fs::write(secrets_dir.join("token"), "v1").unwrap();

        let settings = sample_settings();
        let watcher = std::sync::Arc::new(
            SecretWatcher::new(settings.to_watcher_config(secrets_dir.clone())).unwrap(),
        );
        let rx = watcher.subscribe();
        let handle = watcher.handle();
        let ct = CancellationToken::new();

        let watcher_task = tokio::spawn({
            let watcher = watcher.clone();
            let watcher_ct = ct.clone();
            async move { watcher.run(watcher_ct).await }
        });

        // Point to a missing YAML file so reload_once fails deterministically.
        let missing_cfg = tmp.path().join("does-not-exist.yaml");
        let task = tokio::spawn(run_reload_loop(
            ReloadContext {
                config_path: missing_cfg,
                secrets_dir: secrets_dir.clone(),
                settings,
                pool: None,
                m2m_client: None,
            },
            rx,
            handle.clone(),
            ct.clone(),
        ));

        tokio::time::sleep(Duration::from_millis(120)).await;
        std::fs::write(secrets_dir.join("token"), "v2").unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while handle.metrics().reloads_failed_total == 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        ct.cancel();
        let _ = task.await;
        let _ = watcher_task.await;

        let metrics = handle.metrics();
        assert!(
            metrics.reloads_failed_total >= 1,
            "expected reload failure counter >= 1, got {:?}",
            metrics
        );
        assert_eq!(metrics.reloads_succeeded_total, 0);
    }
}
