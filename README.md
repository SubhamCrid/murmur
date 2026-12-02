# Murmur

A personal, 100% local voice-to-text tool for Windows.

I'm building this to keep dictation completely on-device and as light on RAM and CPU as possible. No cloud APIs, no accounts, no telemetry, and no grand promises—just a small Rust tool I'm actively tinkering on for my own workflow.

## What It Does

- **Offline Speech-to-Text:** Uses [Moonshine Voice](https://github.com/moonshine-ai/moonshine) streaming ONNX models (`tiny` / `small` / `medium` English) with live preview on a floating pill bar.
- **Built to Stay Light:**
  - Unloads inference workers after 15s of idle (`Eco-Async`) so background RAM stays low (~20–30 MB daemon only).
  - Starts mic capture right away and warms Moonshine in the background while you speak.
  - Sequential-swaps workers so active speech + optional local AI refinement stay under ~300 MB RAM.
- **Optional Local AI Refiner & Command Mode:**
  - Uses deterministic Rust cleanup (`<1 ms`, 0 MB) for fillers, stutters, spoken formatting (`"new line"`, `"bullet point"`), snippets, and dictionary terms.
  - Optionally installs `llama.cpp` (CPU) + `Liquid LFM2.5 350M (QAD Q4_0)` (~209 MB) locally to handle mid-sentence self-corrections and **Command Mode** (rewrite selected text in-place, or generate text at the cursor).
- **Per-App Rules & Local Data:** Saves history, notes, dictionary terms (with alias/phonetic matching), snippets (`"insert <cue>"`), and per-app tone/paste rules in a local SQLite database (`murmur.db`).

## Controls

- **Dictation (`Right Alt` by default):** Hold for push-to-talk, or tap once to toggle hands-free (`Esc` cancels).
- **Command Mode (`Right Alt + Space` by default):** Hold/tap with text highlighted to rewrite it in-place, or with nothing selected to write from a voice prompt.
- **Floating Bar & Tray:** Click-through visual Floating Bar (docked or only while dictating), plus a system tray icon (toggleable off in **Settings → General**) for quick mode, memory, pause, update, and dashboard access.

All shortcuts, trigger modes, and per-app rules are configurable in **Settings**.

## Setup & Building

Models and native binaries (`.ort`, `.gguf`, `.dll`, `llama-server.exe`) are gitignored and never committed to the repo.

### 1. Download Speech Models & Runtime
```powershell
.\scripts\fetch-models.ps1
```
Optional flags:
- `-IncludeLlmUltraLight` — also downloads `LFM2.5-350M-QAD-Q4_0.gguf` (~209 MB) and the CPU `llama.cpp` binary.
- `-IncludeMedium` — also downloads `moonshine-medium-streaming-en` (~257 MB, exceeds 300 MB active RAM).

You can also skip the script and install/uninstall models directly inside the app under **Settings → Models & Memory**.

### 2. Build
```powershell
cargo build --release
```

### 3. Run
```powershell
.\target\release\murmur.exe                # Start background service
.\target\release\murmur.exe --ui           # Open dashboard & settings
.\target\release\murmur.exe --status       # Print daemon/worker/tray state and RSS
.\target\release\murmur.exe --show-tray    # Show the system tray icon
.\target\release\murmur.exe --hide-tray    # Hide the system tray icon
.\target\release\murmur.exe --version      # Print version and build metadata
.\target\release\murmur.exe --check-update # Check Ed25519-signed release manifest
.\target\release\murmur.exe --update       # Download & apply update atomically
.\target\release\murmur.exe --quit         # Stop background service
.\target\release\murmur.exe --uninstall    # Remove installed binary & shortcuts
```

## Versioning, Packaging & Releasing

Murmur hosts signed manifests on an orphan `releases` branch (`windows/latest.json`) and binary assets on GitHub Releases (`windows-vX.Y.Z`). CI runs automatically on every push/PR to `main` via GitHub Actions.

**Recommended — Local Bump → Cloud Build & Release (zero `git pull` needed):**
```powershell
cargo bump patch --commit --push --tag --notes "Release summary"
```
This bumps `Cargo.toml` + `Cargo.lock` locally, commits to `main`, creates `windows-vX.Y.Z`, and pushes both—GitHub Actions (`release.yml`) automatically builds `--locked` `.exe`/`.zip`/`Setup.exe`, signs `windows/latest.json`, publishes the GitHub Release, updates `releases`, and purges jsDelivr CDN.

**Or trigger manually on GitHub:** Open **Actions → Release → Run workflow** (note: bumping in the cloud adds a commit to `origin/main` that you'll `git pull` later).

**Or build & release locally** (requires `GITHUB_TOKEN` in `.env` or `gh auth login`, plus `.keys/murmur-release.key`):
```powershell
cargo release --bump patch --commit --build --notes "Release summary"
```

## Documentation

See [documentation/](documentation/README.md) for the complete reference:
- [CLI, Installer & Setup Commands](documentation/cli-commands.md)
- [Versioning, Building & Releasing](documentation/release-commands.md)
- [Hotkeys, Floating Bar & Voice Commands](documentation/voice-and-controls.md)

## Development

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --manifest-path xtask/Cargo.toml
```

## License

[MIT](LICENSE) — provided as-is, with no warranty or commitments.
