# AI Agent Repository Guidelines

Welcome to the AI Agent application repository. This repository contains a full-stack AI agent application divided into two independent containers:
- `agent-ui-container`: An Angular Micro-Frontend (MFE) application.
- `agent-be-container`: A Rust Backend application powered by Axum, Tokio, rig-core, and sqlx.

When working within this repository as an automated agent, please follow the guidelines outlined below to ensure consistency, reliability, and maintainability of the codebase.

## 1. Document Taxonomy & PRD Maintenance

> [!IMPORTANT]
> **Core Workflow Rule**:
> - **Product & Feature Changes**: **Update PRD** (`spec/prds/`) $\rightarrow$ **Derive Spec** (`spec/specs/`) $\rightarrow$ **Build Out** (Strict TDD Implementation).
> - **Platform, Architecture, IAM, CI/CD, & Pure Refactors**: **Update Architecture / Contract** (`spec/architecture/`) $\rightarrow$ **Derive Spec** (`spec/specs/`) $\rightarrow$ **Build Out**. Do **not** force non-product engineering or ops changes into `spec/prds/`.

### Document Taxonomy

| Document Type | Location | Owns | Lifespan |
| :--- | :--- | :--- | :--- |
| **PRD** | `spec/prds/` | **Why & What (Product)**: Problem statement, personas, user journeys, behavioral invariants, UX edge/error states, measurable success metrics, explicit non-goals, and risks. **Zero** Rust structs, SQL DDL, TypeScript interfaces, Angular/Tailwind markup, CLI flags, CI/CD YAML, or unit-test checklists. | Living (`draft` → `active` → `deprecated`); updated only when product behavior changes |
| **Architecture / Contract / ADR** | `spec/architecture/` | **Cross-cutting technical & ops decisions**: CI/CD pipelines, backend chassis, Keycloak IAM contracts, shared MFE/canvas protocols, and system topology. Cross-repo contracts must have **one canonical owner repo**; other repos link to it rather than copy-pasting. | Living / versioned |
| **Build Spec** | `spec/specs/` | **How (Engineering & TDD)**: Schemas, structs, endpoints, module paths, payload contracts, and unit/integration test strategies. | Ephemeral (`draft` → `complete` → `deprecated`); frozen once `complete` |

### PRD Standards (`spec/prds/`)
- **Use the Canonical Template**: All new or refreshed PRDs MUST follow [`spec/prds/PRD_TEMPLATE.md`](./spec/prds/PRD_TEMPLATE.md) and include metadata (`Status`, `Owner`, `Last Updated`, `Related Specs`), Problem Statement, Personas & Access, Core Capabilities & User Journeys (with Mermaid diagrams), Product Invariants & UX Edge/Error States, Measurable Success Metrics, Explicit Non-Goals, Risks/Trade-offs/Open Questions, and Cross-Repo Boundaries.
- **No Implementation Leakage**: Keep code-level schemas, types, CSS classes, and ops runbooks out of PRDs so PRDs remain durable and do not drift from `spec/specs/`.
- **Root `spec/` Consolidation**: New PRDs and specs belong in root `spec/prds/` and `spec/specs/` (indexed in [`spec/prds/README.md`](./spec/prds/README.md) and [`spec/specs/README.md`](./spec/specs/README.md) with relative Markdown links, never `file:///`). Legacy container-level `agent-ui-container/spec/` and `agent-be-container/spec/` docs should be kept accurate only until consolidated into root `spec/`.
- **Feature Branch & PR Workflow**: Do **not** push directly to `main`. Create a dedicated feature branch, commit changes, push to `origin`, and open a Pull Request via `gh pr create`.

## 2. Container Independence

- The frontend (`agent-ui-container`) and backend (`agent-be-container`) are designed to run as independent Docker containers.
- **Do not use Docker Compose.** The user explicitly prohibits its use to facilitate future migration to Kubernetes.
- Changes in one container should be isolated as much as possible, relying on stable API contracts to communicate.

## 3. Frontend Guidelines (`agent-ui-container`)

- **Framework:** Angular and Angular Material.
- **Package Manager:** `npm`.
- **Architecture:** The application is configured as a Module Federation remote using `@angular-architects/native-federation`.
- **Routing:** Exposes functionality via route configurations (`./routes`) mapped to `remote.routes.ts` for internal navigation when embedded.
- **Testing:** Frontend tests are executed using `ng test --watch=false` (integrated with Vitest).
- **Authentication:** Currently mocked via headers (e.g., `X-User-ID`). *Note: Future plans involve migrating to OAuth2.*

## 4. Backend Guidelines (`agent-be-container` - Rust)

- **Framework:** Axum and Tokio.
- **Dependency Manager:** Cargo.
- **AI/Logic:** `rig-core` for agent logic and tools; `sqlx` (PostgreSQL) for persistence and checkpointing.
- **Execution Model:** Router, database connection pools, agent tools, and in-memory session/catalog stores are constructed at startup.
- **Atomic Operations:** When verifying access or constraints before modifying data, incorporate those criteria directly into the `UPDATE` or `DELETE` SQL statement (e.g., `WHERE id = $1 AND user_id = $2`). Avoid read-then-write anti-patterns to prevent race conditions.

## 5. General Development Principles

- **Testing:** Always ensure tests are passing (`make agent-be-test` / `make agent-ui-test`) before proposing a change. Attempt to write tests for new functionality.
- **Documentation:** Keep inline documentation and README files up to date.
- **Verification:** Always verify your work after modifying files by reading them back to ensure correctness.
- **Imports:** Prefer placing all imports at the top of the file rather than inside functions. This ensures missing or incorrect imports are caught when the module is parsed rather than during runtime execution.

## 6. Pre-commit Checks

Always perform the required pre-commit checks before submitting any changes. Verify functionality and ensure all tests pass.

## 7. Boot-Time Validation & Code Refinement Standards

- **Fail-Fast Boot Sequence**: Validate all CLI arguments, configuration files, secrets, database connectivity, and migrations **before** starting HaMS (`/hams/alive`, `/hams/ready`) or binding the HTTP listener: `Parse CLI -> Load & validate config -> Connect DB & run migrations -> Init domain stores/clients -> Start HaMS & mark ready -> Bind HTTP listener`.
- **No Config Defaults / No Soft-Fail**: Operational configuration fields must be explicitly defined and validated. Never use `#[serde(default)]` for required settings, and never fall back to a default value when validation or loading fails—treat it as a fatal boot error.
- **Minimize `Option<T>`**: Never use `Option<T>` for required runtime dependencies or CLI plumbing (e.g., `--config`, `--secrets`, DB pools, auth config). Use `Option<T>` only where absence is a valid domain state (e.g., optional query filters or lookup results).
- **Propagate Errors with `?` & Never Swallow Errors**: Use `thiserror` + `#[from]` and propagate via `?` instead of nested `match`/`if let` blocks. Translate errors only at system boundaries (`IntoResponse`). Never discard fallible results via `let _ = ...`, `.ok()`, or `.unwrap_or_default()` on DB/deserialization reads.
- **Parse, Don't Validate & Minimize Ambiguity**: Parse raw inputs into strong types (`Url`, `SocketAddr`, `Uuid`, domain enums) at the boundary; avoid stringly-typed flags, duplicate routes, or `200 OK` error payloads.

## 8. Build & Test Execution

- **Always Use `Makefile` Targets**: When running builds or tests, always use the `Makefile` rather than invoking `cargo`, `npm`, or `ng` directly. Run `make help` to see all available targets.
