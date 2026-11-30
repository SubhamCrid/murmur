# App CLI, Installer & Model Setup Commands

## 1. `murmur.exe` Runtime & CLI Commands

Implemented in `crates/flow-app/src/main.rs`.

### User-Facing Commands

| Command | Description |
| :--- | :--- |
| `murmur.exe` | Starts the background daemon (tray icon, floating pill, global hotkeys, Named Pipe IPC). If the daemon is already running, opens the dashboard UI (`--ui`) instead. Before starting, silently applies any staged auto-update found in `updates/`. |
| `murmur.exe --ui` | Opens the `eframe` dashboard & settings window. If the daemon is not running and a staged update is ready, applies the update first and relaunches both daemon and UI. |
| `murmur.exe --status` | Queries the running daemon over Named Pipe IPC (`\\.\pipe\murmur_daemon`) and prints daemon state, STT/AI worker status (`warm` / `unloaded`), RSS memory breakdown in MB, and any staged update version. |
| `murmur.exe --version` / `-V` | Prints the build version, short git commit SHA, and UTC build date (`murmur vX.Y.Z (<sha>, <date>)`). |
| `murmur.exe --check-update` | Fetches `windows/latest.json` (Raw GitHub `@releases` → jsDelivr CDN `@releases` → GitHub Releases API `windows-v*` fallback), verifies its Ed25519 signature, and prints whether a newer version is available. Exits with code `1` on network/verification error. |
| `murmur.exe --update` | Checks for updates, downloads the new binary with live console progress, verifies Ed25519 + SHA-256, stops the running daemon (if active), and triggers an atomic in-place binary swap. |
| `murmur.exe --quit` | Sends `IpcRequest::Shutdown` over Named Pipe IPC to cleanly stop the running daemon and workers. If a staged update is waiting (and not an OS shutdown), applies it silently with `--no-relaunch`. |
| `murmur.exe --uninstall` | Stops running Murmur processes, removes `%LOCALAPPDATA%\Programs\Murmur`, removes Start Menu and Desktop shortcuts, and deletes `HKCU\...\Run\Murmur` and `HKCU\...\Uninstall\Murmur` registry entries. Preserves local history, dictionary, snippets, and downloaded models in `%LOCALAPPDATA%\Murmur`. |
| `murmur.exe --uninstall --purge-data` | Performs a full uninstall and also deletes `%LOCALAPPDATA%\Murmur` (SQLite database `murmur.db`, models, and update state). |
| `murmur.exe --help` / `-h` | Prints CLI usage summary and current version. |

### Internal Service & Updater Sub-Modes

These flags are invoked automatically by Murmur itself and are not normally run manually:

| Flag | Description |
| :--- | :--- |
| `murmur.exe --worker` | Runs the isolated Moonshine ONNX speech-to-text worker child process (communicates over stdin/stdout JSON lines with the daemon). |
| `murmur.exe --apply-update --target <exe> --pid <pid> --prev-version <v> --new-version <v> [--sha256 <hex>] [--relaunch \| --relaunch-ui \| --no-relaunch]` | Executed from a staged binary in `updates/`. Acquires `Local\MurmurUpdateMutex`, waits for all matching `target` processes to exit, performs a same-directory `MoveFileExW` atomic swap (keeping `.old` until verified), writes `PendingVerification` to `update_journal.json`, syncs registry metadata, and relaunches according to the mode flag. |
| `murmur.exe --rollback-update --target <exe> --pid <pid> --failed-version <v> --prev-version <v>` | Executed from `murmur.exe.old` if a new version fails daemon startup twice. Atomically restores the previous binary, blacklists `failed-version` locally, records `RolledBack` in `update_journal.json`, and relaunches the previous version. |
| `murmur.exe --uninstall --uninstall-worker [--purge-data]` | Internal `%TEMP%` staging flag used when `--uninstall` is launched from inside `%LOCALAPPDATA%\Programs\Murmur` so Windows allows deleting the install directory. |

---

## 2. `Murmur-Setup-vX.Y.Z.exe` Installer Commands

Implemented in `crates/flow-setup/src/main.rs`. Installs per-user to `%LOCALAPPDATA%\Programs\Murmur\murmur.exe` (without modifying user data in `%LOCALAPPDATA%\Murmur`).

| Command / Flag | Description |
| :--- | :--- |
| `Murmur-Setup-vX.Y.Z.exe` | Launches the graphical installer window with options for a Desktop shortcut and launching Murmur after install. |
| `--silent` / `/S` | Runs a headless installation with no GUI window (creates Start Menu shortcut, registers Windows Apps & Features uninstall entry, and launches Murmur by default). |
| `--no-launch` | Skips launching `murmur.exe` and `murmur.exe --ui` after silent installation completes. |
| `--desktop-shortcut` | Also creates `Murmur.lnk` on the user's Desktop during silent installation. |

---

## 3. Model & Runtime Setup Script (`scripts/fetch-models.ps1`)

Downloads gitignored Moonshine ONNX DLLs/models and optional `llama.cpp` + local GGUF LLM weights into `models/` and `vendor/`.

| Command / Parameter | Description |
| :--- | :--- |
| `.\scripts\fetch-models.ps1` | Downloads Moonshine Voice Windows x64 DLLs (`moonshine.dll`, `onnxruntime.dll`) plus `moonshine-tiny-streaming-en` and `moonshine-small-streaming-en` models. |
| `-MoonshineVersion "<ver>"` | Overrides the PyPI `moonshine-voice` wheel version used to extract DLLs (default: `"0.1.6"`). |
| `-IncludeMedium` | Also downloads `moonshine-medium-streaming-en` (~257 MB; exceeds the 300 MB active RAM budget). |
| `-IncludeLlmUltraLight` | Also downloads the CPU `llama.cpp` Windows x64 runtime (`llama-server.exe`) and `LFM2.5-350M-QAD-Q4_0.gguf` (~209 MB) for local AI refinement and Command Mode. |
