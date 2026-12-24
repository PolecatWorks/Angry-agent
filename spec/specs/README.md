# Angry-Agent TDD Build Specifications Index

This directory contains the ordered Test-Driven Development (TDD) build specifications derived from [spec/prds/README.md](../prds/README.md).

## Specification Lifecycle Rules
- **`draft`**: Spec is actively being authored or refined prior to implementation.
- **`complete`**: Marked once the spec features and tests are fully implemented and verified.
- **`deprecated`**: Marked when a historical spec is superseded by a newer spec.

---

## Ordered Build Specifications

| Order | Spec File | Status | Derived From PRD | Summary |
| :--- | :--- | :--- | :--- | :--- |
| **01** | [01-ui-bidirectional-mfe-canvas-spec.md](./01-ui-bidirectional-mfe-canvas-spec.md) | `complete` | [bidirectional-shared-canvas-mfe-prd.md](../prds/bidirectional-shared-canvas-mfe-prd.md) | Upgrading `MfeRenderer` (`OnChanges` in-place `applyPatch`, `MfeCanvasController`), `VisualizationsPanel` (`trackByVizId`, silent state sync), and `ChatWindow` ("Point-and-Ask" focus pill & live `canvas_context` payload). |
| **02** | [02-be-shared-canvas-tools-and-endpoints-spec.md](./02-be-shared-canvas-tools-and-endpoints-spec.md) | `complete` | [bidirectional-shared-canvas-mfe-prd.md](../prds/bidirectional-shared-canvas-mfe-prd.md) | Adding `PATCH /api/threads/{thread_id}/visualizations/{viz_id}` for silent state sync, `canvas_context` ingestion in `POST /api/chat`, RFC 6902 `"patch"` reducer action, and generic `inspect_active_mfe`, `patch_active_mfe`, and `switch_active_mfe` LangGraph tools. |
| **03** | [03-keycloak-jwks-auth-and-claims-spec.md](./03-keycloak-jwks-auth-and-claims-spec.md) | `complete` | [keycloak-service-auth-contract.md](../architecture/keycloak-service-auth-contract.md) | Frontend `AuthInterceptor`, backend JWKS token validation, `angry-agent-api` role checks (`agent:execute`, `agent:create`, `agent:admin`), `DataAgentAdmins`/`DataAgentUsers` realm groups, and outbound `angry-agent-sa` M2M tokens. |
| **04** | [04-durable-messages-and-fe-be-contract-spec.md](./04-durable-messages-and-fe-be-contract-spec.md) | `complete` | [bidirectional-shared-canvas-mfe-prd.md](../prds/bidirectional-shared-canvas-mfe-prd.md) | Durable PostgreSQL `messages` table (`0002_messages`), assistant reply persistence without duplicate user turns, `mfe`/`provider` & role alignment, partial thread updates, empty `patches: []` sync, XSS fix, and repo hygiene. |
| **05** | [05-secret-hot-reload-and-mount-hygiene-spec.md](./05-secret-hot-reload-and-mount-hygiene-spec.md) | `complete` | Canonical `PolecatWorks/Graphrag` `spec/architecture/secret-hot-reload-contract.md` | Removing frozen `secretKeyRef` env vars from `garden.yml`, fixing `job-schema.yaml` volumeMounts, `hams::watcher` integration, live `PgPool::set_connect_options` & `M2mTokenClient` rotation, and HaMS `CancellationToken` graceful shutdown. |
| **06** | [06-local-dev-ports-watch-and-proxy-spec.md](./06-local-dev-ports-watch-and-proxy-spec.md) | `complete` | Canonical `PolecatWorks/Mfe-shell` `spec/architecture/local-dev-port-registry.md` | Dedicated local backend config (`:8082` HTTP, `:8092` HaMS), `make agent-be-watch`, Angular dev proxy (`proxy.conf.json`), and `angular.json` port alignment (`:3001`). |

