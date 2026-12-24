# Architecture, Contracts & Platform Standards (`Angry-agent`)

This directory holds cross-cutting technical architecture documents, service-specific IAM bindings, and platform standards for **Angry-agent**. Product capabilities belong in [`spec/prds/`](../prds/README.md); ephemeral TDD implementation plans live in [`spec/specs/`](../specs/README.md).

## Service Architecture & Contracts

| Document | Scope |
| :--- | :--- |
| [keycloak-service-auth-contract.md](./keycloak-service-auth-contract.md) | `Angry-agent` JWKS validation, `angry-agent-api` client roles, and `angry-agent-sa` M2M credentials. Links to the canonical ecosystem OIDC contract owned by `PolecatWorks/Mfe-shell`. |
| [ARCHITECTURE.md](../ARCHITECTURE.md) | High-level system architecture overview. |

## Canonical Cross-Repo Contracts (Owned Elsewhere)
- **Keycloak OIDC & Realm Claims**: Owned by `PolecatWorks/Mfe-shell` (`spec/architecture/keycloak-oidc-and-claims-contract.md`).
- **Shared Canvas Protocol (`MfeCanvasController`)**: Owned by `PolecatWorks/Mfe-shell` (`spec/architecture/shared-canvas-protocol.md`).
- **Hot-Reloadable Kubernetes Secrets & `hams::watcher`**: Owned by `PolecatWorks/Graphrag` (`spec/architecture/secret-hot-reload-contract.md`) and implemented in `PolecatWorks/hams`.
- **Local Development Port Registry & Dev-Server Topology**: Owned by `PolecatWorks/Mfe-shell` (`spec/architecture/local-dev-port-registry.md`).
