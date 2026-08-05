# Shiyong Development Guide

## Scope

These instructions apply to the entire repository.

## Architecture

- `apps/desktop`: Tauri 2 desktop shell and React/TypeScript UI.
- `apps/desktop/src-tauri`: Rust entry point and desktop integration.
- `crates/domain`: Core note models and validation.
- `crates/storage`: SQLite persistence and local search.

Keep business rules in Rust crates. Tauri commands should remain thin adapters,
and React should own presentation and transient UI state only.

## Commands

Run frontend commands from `apps/desktop`:

```powershell
npm install
npm run dev
npm run build
npm run typecheck
npm run tauri dev
```

Run Rust commands from the repository root:

```powershell
cargo fmt --all --check
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Conventions

- Preserve captured original text exactly. Validate with trimmed views, but do
  not trim or rewrite the stored source text.
- Local persistence must complete before optional AI enrichment starts.
- Do not log note content, clipboard content, credentials, or AI request bodies.
- Use semantic HTML and keep primary workflows keyboard accessible.
- Use OKLCH color tokens and respect reduced motion and Windows forced colors.
- Avoid unrelated formatting, dependency, or generated-file churn.

