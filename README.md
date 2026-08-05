# 拾用 (Shiyong)

拾用是一个 Windows 优先、本地优先的工作片段库。当前工程使用 Rust、
Tauri 2、React 和 TypeScript；`apps/native-prototype` 正在验证以 Slint
替换 WebView2 主界面的轻量化路线。

## Current milestone

The first vertical slice includes:

- exact-text capture through manual entry or Windows UI Automation;
- a non-activating selection-adjacent chip with automatic source app and window-title capture;
- purpose-first local records with edit support and draft recovery;
- SQLite persistence, schema versioning, FTS5 trigram search, and short-query fallback;
- a frameless management window with page-integrated drag, minimize, maximize, and close controls;
- a recursive JSON knowledge plan where one title can contain multiple records and child titles;
- OpenAI-compatible AI configuration with Windows DPAPI-protected credentials;
- asynchronous summary, tags, and deterministic knowledge placement after the local save succeeds;
- text-only AI providers work without an Embedding endpoint, using FTS5 plus the existing title tree;
- optional independent Embedding providers add statically linked sqlite-vec 0.1.9 cosine search and reciprocal-rank fusion;
- lightweight search summaries with full records loaded only when selected;
- a best-effort global search shortcut with conflict status and single-instance behavior;
- a best-effort `Ctrl+Alt+Space` keyboard path that captures the current selection and opens the record form;
- an allow-listed Enterprise WeChat exact-selection fallback that performs one bounded,
  isolated Copy transaction and restores every safely snapshotted clipboard format;
- a browser-only preview repository for frontend development.

UI Automation depends on the source application's accessibility provider. Elevated
applications may not expose their selection to a normally launched Shiyong process,
password controls are intentionally ignored, and applications without a text pattern
or standard native Edit/RichEdit selection semantics fall back to manual entry. The controlled
Copy path is enabled only for `WXWork.exe` / `WXWorkWeb.exe`; it does not monitor the clipboard,
does not log clipboard content, refuses unsupported snapshots, and remains subject to Windows
clipboard-change notifications received by other applications.

AI is disabled by default. When enabled, the configured text provider receives
the bounded note and retrieval context needed for enrichment. A separately
enabled Embedding provider receives only its bounded embedding input. Remote providers
must use HTTPS; plain HTTP is accepted only for loopback services such as a
local Ollama instance. Redirect following is disabled, API response bodies are
not logged, and the original note remains available if enrichment fails.
Windows releases use a small launcher, a same-version core runtime DLL and
versioned feature DLLs. The AI/TLS contract engine loads only on the first AI
operation; Windows capture has its own module and helper boundary. The automated
release path produces a portable ZIP and a standard WiX MSI; code signing is
enabled when a certificate is supplied. Optional
full-database encryption remains a later milestone.

## Prerequisites

- Rust stable with the MSVC toolchain
- Node.js 22 or newer (the release script and CI use the same major version)
- Microsoft Edge WebView2 Runtime
- Visual Studio Build Tools with Desktop development with C++

Install the MSVC v143 compiler and a Windows 10 or 11 SDK through that workload.
The repository pins the Rust MSVC toolchain in `rust-toolchain.toml`.

## Development

Install frontend dependencies:

```powershell
cd apps/desktop
npm install
```

Run the browser UI during frontend work:

```powershell
npm run dev
```

Run the desktop application:

```powershell
npm run tauri dev
```

Run the native Slint prototype:

```powershell
cargo run -p shiyong-native-prototype
```

## Verification

```powershell
cargo fmt --all --check
cargo check --workspace
cargo check --workspace --tests
cargo clippy --workspace --all-targets -- -D warnings
cd apps/desktop
npm run typecheck
npm run build
```

Build the complete production runtime, launcher and distributable Windows ZIP
and MSI from the repository root with:

```powershell
./scripts/release-windows.ps1 -Format All
```

See [`docs/WINDOWS-RELEASE.md`](docs/WINDOWS-RELEASE.md) for runtime layout,
portable and installed data paths, code signing, smoke testing and CI releases.

On Windows, the capture test binary combines global hooks, UI Automation,
`SendInput`, and clipboard restoration, which can trigger antivirus heuristics.
Do not whitelist an unsigned debug test executable merely to run it locally.

Application data is intended to remain local. Do not commit local databases,
credentials, captured content, or generated build directories.
