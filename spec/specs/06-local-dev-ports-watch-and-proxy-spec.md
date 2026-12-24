# Spec 06: Local Dev Ports, `cargo watch`, and Angular Dev Proxy

**Status:** `complete`  
**Derived From:** Canonical `PolecatWorks/Mfe-shell` `spec/architecture/local-dev-port-registry.md`  
**Last Updated:** 2026-12-24  

## Objective

Align `Angry-agent` with the ecosystem local development port registry so `agent-be` (`:8082` HTTP, `:8092` HaMS) and `agent-ui` (`:3001`) run in parallel with all other PolecatWorks dev servers with live watch/HMR enabled, without mutating Helm chart defaults (`8080`/`8079`).

## Changes

1. **Dedicated Local Backend Config (`agent-be-container/config/local.yaml`)**:
   - `webservice.url: http://0.0.0.0:8082`
   - `hams.url: http://0.0.0.0:8092`, `hams.port: 8092`
   - `auth.jwks_url: "http://keycloak.k8s/auth/realms/data-agent/protocol/openid-connect/certs"` (reachable from developer workstation outside cluster DNS)
   - Leaves `charts/agent-be/configs/config.yaml` unchanged for Kubernetes/Helm.
2. **Angular Dev Proxy & Port Alignment (`agent-ui-container`)**:
   - Add `agent-ui-container/proxy.conf.json` forwarding `/api` → `http://localhost:8082`.
   - Update `agent-ui-container/angular.json` `serve-original.options` to `"port": 3001` and `"proxyConfig": "proxy.conf.json"`.
3. **Makefile Watch Target & Scoped Ports (`Makefile`)**:
   - Set `agent-be_PORT ?= 8082`, `agent-be_HEALTH_PORT ?= 8092`, `agent-ui_PORT ?= 3001`.
   - Point `agent-be-dev` to `config/local.yaml`.
   - Add `agent-be-watch` (`cargo watch -w src -w config -x 'run -- start --config config/local.yaml'`).
   - Use `npx ng serve` in `agent-ui-dev`.

## Test & Verification Strategy

- Run `make agent-be-test` and `make agent-ui-test` to verify all backend and frontend tests pass.
- Validate YAML (`agent-be-container/config/local.yaml`) and JSON (`proxy.conf.json`, `angular.json`) syntax.
