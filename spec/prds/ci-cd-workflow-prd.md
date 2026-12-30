# PRD: Standardized CI/CD Workflow Lifecycle

**Status**: `active`  
**Owner**: Platform / Engineering  
**Last Updated**: 2026-12-30  
**Related Specs**: [ci-cd-workflow-patterns.md](../architecture/ci-cd-workflow-patterns.md)

## Problem Statement
Repositories need a consistent, predictable CI/CD lifecycle so pull requests receive fast feedback, expensive container/Helm builds and Kubernetes integration tests only run in the merge queue, and post-merge deployments and releases happen automatically without manual intervention.

## Personas & Access
- **Developer**: Opens PRs, reviews fast unit/lint feedback and integration test reports linked on the PR, and queues PRs for merge.
- **Repository Maintainer**: Configures branch rulesets requiring `*/ tests-complete` status checks and cuts SemVer release tags.

## Core Capabilities & User Journeys

```mermaid
flowchart TD
    PR[Open / Update PR] --> Fast[Fast PR Checks: Unit, Lint, Helm Lint]
    Fast --> Gate{All Required Checks Pass?}
    Gate -->|Yes| MQ[Enter Merge Queue]
    MQ --> Build[Build Docker & Helm Artifacts + Run Garden Integration Tests]
    Build --> Report[Publish HTML Report to gh-pages & Comment PR]
    Report --> Merge[Merge to main]
    Merge --> Deploy[Retag :main/:latest, Rollout Dev, Update FluxCD]
    Tag[Push SemVer Tag] --> Release[Retag Docker & Push SemVer Helm Chart]
```

1. **Pull Request (`pr-push`)**: Runs fast, path-filtered unit tests and linters (Rust, Node, Helm) and reports `tests-complete` for every required gate, skipping heavy artifact builds and integration tests.
2. **Merge Queue (`merge_group`)**: Re-verifies fast checks, builds multi-arch container images (including in-container tests), packages Helm charts, runs ephemeral Kubernetes integration tests, publishes HTML reports to `gh-pages`, and posts a report link comment on the PR.
3. **Post-Merge (`merge_branch`)**: Promotes tested artifacts to `:main` / `:latest`, restarts dev deployments, and updates FluxCD manifests.
4. **Release & Maintenance (`release`, `prune`)**: Promotes tested artifacts on SemVer tags and periodically prunes old `gh-pages` PR report directories.

## Product Invariants & UX Edge/Error States
- **Consistent Gate Reporting**: Required status checks (`*/ tests-complete`) must always be reported on both `pull_request` and `merge_group` (as `success` or `skipped`) so PRs never stall waiting for an unscheduled check.
- **PR Report Commenting**: A PR comment linking to the `gh-pages` integration report is only posted when `gh-pages` deployment succeeds, preventing broken links.
- **Clean Separation**: Heavy builds and cluster deployments never run on unapproved PRs.

## Explicit Non-Goals
- Defining repository-specific application build internals or Kubernetes cluster provisioning.

## Cross-Repo Boundaries
- **Canonical Workflow Owner**: `PolecatWorks/ci-workflows` owns all reusable workflow definitions; `Angry-agent` consumes them via thin caller workflows.
