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
Before committing or releasing any code change:
```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Critical Invariants
- **Never commit secrets, models, or build artifacts**: `.env`, `.keys/murmur-release.key`, `dist/`, `target/`, `models/*` (except `models/README.md`), and `vendor/` must stay untracked.
- **Never commit release manifests to `main`**: Update manifests (`windows/latest.json`, `version.json`, `README.md`) belong strictly on the orphan `releases` branch managed via `cargo release`.
- **Platform-scoped tags**: Windows releases use `windows-vX.Y.Z` (never bare `vX.Y.Z` or `/releases/latest`).
- **Chrome-style silent updates**: Never force-restart a running user session or show modal update prompts; never download/swap during active dictation or running workers; keep updater journal transitions restricted to the daemon startup path.
- **Git & PR branch hygiene**: After any PR is merged, immediately switch to `main`, `git fetch --prune origin`, fast-forward `main` to `origin/main`, and delete the merged local and remote feature branches so only `main` (plus the orphan `releases` branch once published) remains and the working tree is clean and in sync before starting new work.
- **For building, bumping, or publishing releases**: Load and follow `.agents/skills/murmur-release/SKILL.md`.
