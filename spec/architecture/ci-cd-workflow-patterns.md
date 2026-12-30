# CI/CD Workflow Patterns (`Angry-agent`)

This document captures the canonical CI/CD workflow conventions for **Angry-agent**, which consumes reusable workflows from `PolecatWorks/ci-workflows`.

## PR vs. Merge Queue Flow

```mermaid
flowchart LR
    PR["Pull Request (pr-push.yaml + merge_group.yaml)"] -->|"*/ tests-complete"| Gate["Branch Ruleset (GitHub Actions)"]
    Gate -->|"All checks pass"| MQ["Merge Queue (pr-push.yaml + merge_group.yaml)"]
    MQ -->|"Docker + Helm + Garden Integration"| Main["main (merge_branch.yaml)"]
```

- **File Naming**: All workflow files in `.github/workflows/` use `.yaml` (`pr-push.yaml`, `merge_group.yaml`, `merge_branch.yaml`, `release.yaml`, `prune.yaml`).
- **PR (`pr-push.yaml` + `merge_group.yaml`)**: Both trigger on `pull_request` and `merge_group`. `pr-push.yaml` runs fast unit/lint checks (`backend-test`, `frontend-test`, `helm-test`); `merge_group.yaml` skips heavy builds/integration on `pull_request` while still reporting `tests-complete`.
- **Merge Queue (`merge_group.yaml`)**: Builds Docker images (with in-Docker tests), packages & pushes Helm charts to GHCR OCI, and runs Garden integration tests on `polecatworks-runner`.
- **Post-Merge (`merge_branch.yaml`)**: Retags Docker images to `:main` / `:latest`, sets up `kubectl` (`azure/setup-kubectl@v4`) + kubeconfig for `rollout-dev`, and updates FluxCD manifests.

## Key Operational Rules

- **Branch Ruleset Source**: Required status checks (`backend-test / tests-complete`, `frontend-test / tests-complete`, `helm-test / tests-complete`, `integration-tests / tests-complete`, etc.) must be configured with source **GitHub Actions** (not **GitHub Merge Queue**), or PRs will be `BLOCKED` before entering the merge queue.
- **Helm OCI Push**: Reusable workflows lowercase `github.repository` and run `helm package` + `helm push` directly using `helm registry login ghcr.io`.
- **Docker Cache**: `docker/build-push-action` must pair `cache-from: type=gha,...` with `cache-to: type=gha,...,mode=max`.
- **Garden on `polecatworks-runner`**: Integration jobs install `garden`, `kubectl`, and `helm`, configure in-cluster `kubeconfig`, pass `PR_NUMBER`, `GARDEN_KUBECONTEXT=local`, `GHCR_TOKEN`, and `GHCR_USER` to `garden test`, extract reports to `integration-tests/reports/`, deploy to `gh-pages`, and comment on the PR via the GitHub REST API (`curl` + `jq`) if `gh-pages` deployment succeeded.
