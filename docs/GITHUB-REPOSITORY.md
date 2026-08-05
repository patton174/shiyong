# GitHub repository and release workflow

The source repository is intended to be private while Shiyong is under commercial development.

## Branches

- `main` is the protected integration branch.
- Feature work should use a short-lived branch and merge through a pull request.
- Direct pushes to `main`, force pushes, and branch deletion are disabled by repository protection.

## Required checks

Pull requests must pass the `verify-windows` check from `.github/workflows/ci.yml`. The check includes the frontend typecheck/build, Rust formatting, workspace check, tests, and Clippy with warnings denied.

## Releases

Pushing a tag matching `vX.Y.Z` runs `.github/workflows/release-windows.yml`. The workflow builds an isolated frontend, compiles the launcher/runtime/AI/capture modules, generates dependency notices, validates the portable package, runs the MSI smoke test, and publishes the ZIP, MSI, and checksum file to a GitHub Release.

Public releases are fail-closed unless these repository secrets are configured:

- `WINDOWS_CERTIFICATE_PFX`: base64 encoded PFX certificate.
- `WINDOWS_CERTIFICATE_PASSWORD`: password for that PFX.

Unsigned builds can still be produced locally with `scripts/release-windows.ps1`; they are for development validation only.

## Release command

```powershell
git tag v0.1.5
git push origin v0.1.5
```

The tag version must match the versions in `Cargo.toml`, `apps/desktop/package.json`, and both Tauri manifests.
