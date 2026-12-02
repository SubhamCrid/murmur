# Murmur Project Instructions (AGENTS.md)

Murmur is a 100% local, pure-Rust voice-to-text desktop tool for Windows (`SubhamCrid/murmur`).

## Repository & Workspace Layout
- `crates/moonshine-ffi`: Moonshine streaming ONNX C-FFI bindings.
- `crates/audio-capture`: `cpal` mic capture, resampler, VAD, media ducking.
- `crates/os-bridge`: Win32 hotkeys, active window/selection context, text injection.
- `crates/flow-core`: Config, SQLite WAL storage (`murmur.db`), text refiner, model catalog, Named Pipe IPC, and Ed25519-signed auto-updater (`updater.rs`).
- `crates/flow-app`: `murmur.exe` (daemon, tray, floating pill, `eframe` UI, STT worker, CLI).
- `crates/flow-setup`: `Murmur-Setup-vX.Y.Z.exe` native per-user Windows installer.
- `xtask`: Versioning, reproducible `--locked` packaging, Ed25519 signing, orphan `releases` branch publisher, and CDN tools.

## Required Quality Gates
Before committing or releasing any code change (note: CI runs `windows-latest` on latest `stable`, so keep `clippy` clean):
```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --manifest-path xtask/Cargo.toml   # when xtask/ or workflows change
```

## Critical Invariants
- **Never commit secrets, models, or build artifacts**: `.env`, `.keys/murmur-release.key`, `dist/`, `target/`, `models/*` (except `models/README.md`), and `vendor/` must stay untracked.
- **Never commit release manifests to `main`**: Update manifests (`windows/latest.json`, `version.json`, `README.md`) belong strictly on the orphan `releases` branch managed via `cargo release`.
- **Platform-scoped tags**: Windows releases use `windows-vX.Y.Z` (never bare `vX.Y.Z` or `/releases/latest`).
- **Chrome-style silent updates & integrity**: Never force-restart a running user session or show modal update prompts; never download/swap during active dictation or running workers; keep updater journal transitions at daemon startup, preserve Ed25519 + SHA-256 verification for staged updates and Moonshine models, and keep Win32 message pumping non-blocking during refinement.
- **Git & CI/CD workflow**: `main` is unprotected (work via clean, scoped commits on `main` or feature PRs; after any PR merge, switch to `main`, `git fetch --prune origin`, fast-forward `main`, and delete merged branches). `.github/workflows/ci.yml` checks every push/PR, and `.github/workflows/release.yml` builds/signs/publishes on `windows-v*` tags or `workflow_dispatch`.
- **For building, bumping, or publishing releases**: Load `.agents/skills/murmur-release/SKILL.md` (default release path is local `cargo bump <...> --commit --push --tag` so CI builds/publishes and local `main` stays in sync).
