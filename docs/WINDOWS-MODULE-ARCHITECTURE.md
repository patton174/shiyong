# Windows Module Architecture

Shiyong ships a small launcher plus versioned feature DLLs. Modules are split
at business boundaries that can fail or load independently. A Rust crate is not
automatically a DLL: splitting every crate would duplicate the Rust standard
library and common dependencies without reducing the startup working set.

## Published layout

```text
Shiyong.exe
lib/
  shiyong-runtime.dll
  shiyong-ai.dll
  shiyong-capture.dll
bin/
  shiyong-ia2-helper.exe
conf/
data/
resources/
```

| Module | Ownership | Loading policy |
| --- | --- | --- |
| `shiyong-runtime.dll` | Tauri/WebView lifecycle, IPC, configuration, diagnostics, local persistence orchestration | Required at process start |
| `shiyong-ai.dll` | Provider HTTP/TLS, proxy handling, redaction, Embedding, planning, editing, JSON contract validation and one bounded repair | First AI operation |
| `shiyong-capture.dll` | Windows selection capture through UIA, IA2, OCR and controlled-copy fallback | When selection capture is enabled |
| `shiyong-ia2-helper.exe` | Isolated cross-process accessibility probing | Per capture attempt when required |

The AI module does not open the database and cannot persist notes. The runtime
persists the immutable capture first, selects bounded local context, calls the
AI module, validates job freshness, and commits only a validated result.

## ABI rules

- DLL boundaries use `extern "system"` functions and fixed-width scalar values.
- Variable data uses bounded UTF-8 JSON buffers.
- The allocating module always exports the matching buffer-free function.
- Rust `String`, `Vec`, `Result`, traits, futures and domain structs never cross
  the binary boundary directly.
- Every module exposes ABI version, product version hash and capabilities.
- The host loads an absolute product path and keeps the library alive while any
  exported function pointer or module-owned worker exists.
- Panics are caught inside the module and never unwind across the ABI.

## Planned boundaries

The next independently loadable business modules are:

1. `shiyong-assets.dll`: document/image inspection, preview generation, metadata
   extraction and future OCR import. Load on the first attachment operation.
2. `shiyong-update.dll`: GitHub release discovery, signature verification,
   package download and staged update. Load only from About/update workflows.
3. `shiyong-vector.dll`: sqlite-vec registration and semantic-index operations.
   Load when Embedding is configured; SQLite and FTS5 remain in core storage.

Basic SQLite note storage, FTS search and the domain invariants remain in the
runtime because every normal session uses them immediately. Moving the live
database connection through JSON ABI would add latency and duplicate SQLite
without creating a useful lazy-loading boundary.

## Release gates

- `Shiyong.exe` must not import `shiyong-runtime.dll`; it loads it explicitly.
- AI-disabled startup must not have `shiyong-ai.dll` in the process module list.
- Missing AI or capture modules must not break local entry, editing or search.
- Required exports, ABI version, product version, Authenticode signature and
  SHA-256 are checked for every packaged module.
- ZIP and MSI smoke tests validate module presence and lazy-loading behavior.
- Size and performance reports compare startup working set/private bytes and
  module lists before and after first use, not only file size.
