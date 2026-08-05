# Windows release architecture

## Runtime layout

The Windows release intentionally separates the process entry point from the
application runtime:

```text
Shiyong.exe
bin/
  shiyong-ia2-helper.exe
conf/
  defaults.json
  release-manifest.json
data/
lib/
  shiyong-runtime.dll
  shiyong-ai.dll
  shiyong-capture.dll
resources/
  icons/
  legal/
    THIRD_PARTY_NOTICES.md
    licenses/
```

`Shiyong.exe` is a small, signed launcher. It loads only the same-version
`lib/shiyong-runtime.dll` by absolute path with
`LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32`. This avoids
the unsafe current-directory DLL search order and prevents a mismatched runtime
from silently starting.

The runtime DLL contains the Rust/Tauri shell, local SQLite/FTS5 and sqlite-vec
integration, job orchestration and embedded frontend. Provider networking,
Embedding, privacy redaction, structured-output validation, bounded repair and
the production contract harness are isolated in `lib/shiyong-ai.dll`; it is not
loaded until the first AI operation. Windows selection capture is isolated in
`lib/shiyong-capture.dll` behind a versioned C ABI, with the bounded IA2 helper
in `bin/`. If an optional feature module is absent or fails, manual entry and
search still start normally. Disabling automatic selection capture keeps the
capture module unloaded until the capture shortcut is first used. Rust
`prefer-dynamic` is deliberately not used: it would distribute compiler-private
Rust standard-library DLLs without reducing total installed size or memory.
The private MSVC CRT is linked statically into the runtime so a clean Windows
installation does not also need `VCRUNTIME140.dll`; the release script rejects
the build if `dumpbin` finds such a dependency.

WebView2 is used as the Windows system Evergreen Runtime. The MSI downloads its
small bootstrapper only when WebView2 is missing; it never embeds the roughly
127 MiB offline runtime. The portable ZIP expects WebView2 to be present.

The React entry point separately lazy-loads the management UI or overlay UI, so
an overlay window does not parse and initialize the management surface.

Every release regenerates `licenses/DEPENDENCY-LICENSES.txt` from the locked,
Windows-reachable Rust graph and the installed frontend production graph. It
contains a package inventory plus the original license documents, deduplicated
by content hash. Packaging fails if a dependency has neither license metadata
nor a license file; both ZIP and MSI include the generated report.

## Writable data

MSI installations use standard per-user Windows locations:

```text
%LOCALAPPDATA%/com.shiyong.desktop/data/shiyong.db
%LOCALAPPDATA%/com.shiyong.desktop/cache/source-icons.json
%LOCALAPPDATA%/com.shiyong.desktop/logs/shiyong.log
%LOCALAPPDATA%/com.shiyong.desktop/backups/
%LOCALAPPDATA%/com.shiyong.desktop/temp/
%APPDATA%/com.shiyong.desktop/config/
```

On the first upgraded launch, the application safely copies the legacy database
and its WAL files from `%APPDATA%/com.shiyong.desktop/` before removing the old
copy. An existing new-layout database always wins, so migration never overwrites
newer data. The legacy source-icon cache and bounded diagnostic logs are moved to
their new categories as well.

The ZIP contains `portable.marker`. When present, all writable state is placed
under `data/{config,cache,logs,backups,temp}` beside the application, with the
SQLite database directly under `data/`. The first upgraded launch migrates the
previous `user-data/` tree only after SQLite integrity validation succeeds.
Moving the ZIP installation therefore requires moving the entire directory.

## Build commands

Run a complete local release from the repository root:

```powershell
./scripts/release-windows.ps1 -Format All
```

Available formats are `All`, `Zip` and `Msi`. `-SkipChecks` exists only for
iterating on packaging after the full test suite has already passed. Output is
written to `artifacts/windows/` with `SHA256SUMS.txt`.

By default the script copies the frontend sources into a unique directory under
`<repository-drive>/.shiyong-release-tmp`, outside this repository's non-ASCII path, runs a locked `npm ci` there,
builds the UI, and generates license evidence from that exact dependency tree.
Node.js 22 or newer is required and CI is pinned to Node.js 22. This keeps a
running Vite preview from locking or partially replacing the release toolchain.
The runtime build receives that isolated `dist` through Tauri's `TAURI_CONFIG`
override; it does not replace `apps/desktop/dist` or touch the running preview.
`-ReuseFrontendDependencies` is an explicit local-only shortcut; it first
requires `npm ls --depth=0` to pass and is not used by CI.

The release script enforces the same version in:

- `Cargo.toml` `[workspace.package]`
- `apps/desktop/package.json`
- `apps/desktop/src-tauri/tauri.conf.json`
- `apps/windows-launcher/tauri.conf.json`

The portable release can be verified without enabling global capture hooks:

```powershell
./scripts/smoke-test-windows-release.ps1
```

The smoke test validates every manifest hash, loads the packaged AI DLL through
the restricted Windows search policy and executes its content-free contract
self-test. It then starts the dynamically linked runtime in visual-QA mode,
waits for the packaged React frontend to mount and complete a Tauri IPC call,
verifies SQLite initialization and confirms the AI module was not loaded into
the app process before first use. It stops only the PID it created and removes
its bounded temporary directory.

CI additionally runs `scripts/smoke-test-windows-msi.ps1`, which installs the
MSI into an isolated runner directory, starts that installed launcher through the
same frontend-ready check, silently uninstalls it, and verifies the install
directory was removed. For tagged releases, CI downloads the newest older stable
MSI, verifies its Authenticode signature, performs an `N-1 -> N` upgrade, checks
the installed file version and confirms per-user application data survives. A
first release with no older MSI falls back to the normal install test.

## MSI identity and signing

The WiX UpgradeCode is fixed at
`669d4a3a-7e46-50c7-a2aa-b075e0564dbc`. It must never change for the lifetime of
the product, even if the display name changes. Downgrades are blocked.

The published MSI defaults to current-user installation (`ALLUSERS=2` and
`MSIINSTALLPERUSER=1`), so a normal install does not require administrator
rights. The release pipeline applies these defaults before the final MSI
signature and the MSI smoke test rejects a package that loses them.

For a signed local build, install the signing certificate in the current user's
Windows certificate store and pass its SHA-1 thumbprint:

```powershell
./scripts/release-windows.ps1 -Format All `
  -CertificateThumbprint "CERTIFICATE_THUMBPRINT"
```

The script signs the staged runtime DLL, AI module, capture plugin and IA2 helper
with SHA-256 and RFC 3161 timestamping; Tauri signs the launcher and MSI with the
same certificate. The release verifies the Authenticode trust result, signer
thumbprint and `signtool /pa` status before any artifact is published.

The GitHub Actions workflow `.github/workflows/release-windows.yml` builds on
version tags such as `v0.1.0`, uploads both artifacts, and creates the GitHub
release. Public tag releases fail closed when signing secrets are absent; manual
workflow runs may still produce clearly internal unsigned artifacts. Signing
uses these repository secrets:

- `WINDOWS_CERTIFICATE_PFX`: base64-encoded PFX bytes
- `WINDOWS_CERTIFICATE_PASSWORD`: PFX password

The temporary PFX is deleted immediately after import and the imported
certificate is removed from the runner in an `always()` cleanup step.

CI release publication is implemented. An in-application updater is not yet
enabled; it needs a signed update manifest and an explicit launcher-to-runtime
bundle-type/version protocol before it is safe to add.
