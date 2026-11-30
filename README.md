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
- **Floating Bar & Tray:** Drag the pill to snap to any screen edge, right-click for quick toggles, or open the dashboard from the tray.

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
.\target\release\murmur.exe --status       # Print daemon/worker state and RSS
.\target\release\murmur.exe --version      # Print version and build metadata
.\target\release\murmur.exe --check-update # Check Ed25519-signed release manifest
.\target\release\murmur.exe --update       # Download & apply update atomically
.\target\release\murmur.exe --quit         # Stop background service
.\target\release\murmur.exe --uninstall    # Remove installed binary & shortcuts
```

## Versioning, Packaging & Releasing

Murmur uses an orphan `releases` branch (`windows/latest.json`) + GitHub Releases (`windows-vX.Y.Z`) with Ed25519-signed manifests and Chrome-style silent background updates:

```powershell
cargo keygen                              # One-time: generate Ed25519 release keypair
cargo bump patch --commit                 # Bump [workspace.package] version, sync Cargo.lock & commit
cargo build-release                       # Clippy + tests + locked release build + dist/vX.Y.Z/
cargo release --dry-run                   # Verify artifacts, Ed25519 signature, and git/tag state
cargo release --bump patch --commit --build --notes "..."
                                          # Full one-command bump, build, sign & publish
cargo verify-cdn                          # Check Raw GitHub, jsDelivr CDN, and manifest signatures
cargo purge-cdn                           # Purge jsDelivr CDN cache (@releases)
```

Copy `.env.example` to `.env` and set `GITHUB_TOKEN` (or run `gh auth login`) before running `cargo release`.

## Documentation

See [`docs/`](docs/README.md) for the complete command reference:
- [App CLI, Installer & Model Setup Commands](docs/cli-commands.md)
- [Versioning, Build & Release Commands](docs/release-commands.md)
- [Hotkeys, Floating Bar & Voice Commands](docs/voice-and-controls.md)

## Development

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --manifest-path xtask/Cargo.toml
```

## License

[MIT](LICENSE) — provided as-is, with no warranty or commitments.
