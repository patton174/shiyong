# GitHub repository and release workflow

Shiyong is hosted in the public repository:

`https://github.com/patton174/shiyong`

## Branch policy

The active protection policy is versioned at `.github/branch-protection.json` and targets `main`:

- all changes arrive through a pull request;
- `verify-windows` must pass and the branch must be up to date;
- one approving review is required, stale approvals are dismissed, and the last push needs approval;
- conversations must be resolved;
- linear history is required;
- force pushes, branch deletion, and bypassing administrators are disabled.

The policy intentionally omits organization-only user and team restrictions because this repository is owned by a personal GitHub account. Administrators are still covered by the rule through `enforce_admins`.

To reapply the versioned policy after an intentional repository migration or protection reset:

```powershell
Get-Content -Raw -Encoding UTF8 .github/branch-protection.json |
  gh api --method PUT repos/patton174/shiyong/branches/main/protection --input -
```

## Repository settings

The repository is configured to prefer pull requests and squash merges:

- automatic head-branch deletion after merge is enabled;
- merge commits and rebase merges are disabled;
- squash merge uses the pull-request title and body;
- Dependabot checks npm, Cargo, and GitHub Actions dependencies;
- vulnerability alerts are enabled.

Issues remain enabled for support and release feedback. Wiki and Projects are not part of the product workflow.

## Verification CI

Pull requests, merge queue groups, and pushes to `main` run `.github/workflows/ci.yml`. The `verify-windows` job uses a Windows 2022 runner and checks:

- isolated npm installation, frontend typecheck, and production build;
- Rust formatting, locked workspace check, tests, and Clippy with warnings denied.

The `merge_group` trigger keeps the required check valid if a merge queue is enabled.

## Releases

Pushing a tag matching `vX.Y.Z` runs `.github/workflows/release-windows.yml`. The workflow builds an isolated frontend, compiles the launcher/runtime/AI/capture modules, generates dependency notices, validates the portable package, runs the MSI smoke test, and publishes the ZIP, MSI, and checksum file to a GitHub Release.

Public releases are fail-closed unless these repository secrets are configured:

- `WINDOWS_CERTIFICATE_PFX`: base64-encoded PFX certificate;
- `WINDOWS_CERTIFICATE_PASSWORD`: password for that PFX.

Unsigned builds can still be produced locally with `scripts/release-windows.ps1`; they are for development validation only. The release package keeps the launcher small and loads `lib/shiyong-runtime.dll`, `lib/shiyong-ai.dll`, and `lib/shiyong-capture.dll` on demand. The IA2 helper is isolated under `bin/`, configuration under `conf/`, user data under `data/`, and legal resources under `resources/`.

## Release command

```powershell
git tag v0.1.5
git push origin v0.1.5
```

The tag version must match the versions in `Cargo.toml`, `apps/desktop/package.json`, and both Tauri manifests. The workflow publishes only after the Windows build and smoke tests succeed.
