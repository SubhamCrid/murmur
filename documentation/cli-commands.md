# CLI, Installer & Model Setup Commands

## `murmur.exe`

| Command | Purpose |
| :--- | :--- |
| `murmur.exe` | Starts the background daemon + brief ready notice (or Onboarding on first run; focuses/opens Dashboard if already running). Applies any staged update first. |
| `murmur.exe --background` | Starts or keeps the background daemon only (used at Windows sign-in; never opens the Dashboard window). |
| `murmur.exe --ui` | Opens or focuses the single Dashboard & Settings window (auto-starts the background daemon if offline). |
| `murmur.exe --status` | Prints daemon state, STT/AI worker state, tray visibility, memory usage (MB), and any staged update. |
| `murmur.exe --show-tray` | Shows the system tray icon (live via IPC if running, or saved for next launch). |
| `murmur.exe --hide-tray` | Hides the system tray icon (live via IPC if running, or saved for next launch). |
| `murmur.exe --version` / `-V` | Prints version, short git SHA, and build date. |
| `murmur.exe --check-update` | Checks the Ed25519-signed `windows/latest.json` manifest for a newer release. |
| `murmur.exe --update` | Downloads, verifies, and applies an available update atomically. |
| `murmur.exe --install-preset <full\|speech\|tiny\|none>` | Installs a starter model/runtime bundle headlessly (`full` = Small Speech + Local AI) and marks onboarding complete. |
| `murmur.exe --quit` | Stops the daemon cleanly. Applies any staged update silently without relaunching. |
| `murmur.exe --uninstall` | Removes `%LOCALAPPDATA%\Programs\Murmur`, shortcuts, and registry entries (keeps user data). |
| `murmur.exe --uninstall --purge-data` | Full uninstall including `%LOCALAPPDATA%\Murmur` (database, models, logs, update state). |
| `murmur.exe --help` / `-h` | Prints CLI usage. |

> **Diagnostics & Logs:** Daemon, UI, worker, and panic logs are written automatically to `%LOCALAPPDATA%\Murmur\Murmur\data\logs\` (`murmur-daemon.log`, `murmur-ui.log`, `murmur-worker.log`, and `murmur-crash.log`, rotating at 2 MB).

<details>
<summary>Internal service & updater flags (invoked automatically by Murmur)</summary>

| Flag | Purpose |
| :--- | :--- |
| `--worker` | Runs the Moonshine ONNX speech-to-text child worker. |
| `--apply-update` | Performs the mutex-locked, path-synchronized `MoveFileExW` binary swap from a staged executable. |
| `--rollback-update` | Restores `murmur.exe.old` and blacklists a version if startup fails twice. |
| `--uninstall-worker` | Runs uninstallation from `%TEMP%` so the install directory can be deleted. |

</details>

---

## `Murmur-Setup-vX.Y.Z.exe`

Per-user installer targeting `%LOCALAPPDATA%\Programs\Murmur\murmur.exe` (keeps `%LOCALAPPDATA%\Murmur` data intact).

| Flag | Purpose |
| :--- | :--- |
| *(no flags)* | Interactive installer UI. |
| `--silent` / `/S` | Unattended installation with Start Menu shortcut, startup enabled, and uninstall registration. |
| `--preset <full\|speech\|tiny\|none>` | Model bundle to provision during silent install (default: `full`). |
| `--no-startup` | Disables **Launch at Windows sign-in** during silent install. |
| `--no-launch` | Do not start Murmur after silent install. |
| `--desktop-shortcut` | Create a Desktop shortcut during silent install. |

---

## `scripts/fetch-models.ps1`

Downloads gitignored speech models, DLLs, and optional local LLM assets into `models/` and `vendor/`.

| Flag | Purpose |
| :--- | :--- |
| *(no flags)* | Installs Moonshine v0.1.6 x64 DLLs plus `tiny` and `small` English streaming models. |
| `-MoonshineVersion "<ver>"` | PyPI `moonshine-voice` version to extract DLLs from (default: `"0.1.6"`). |
| `-IncludeMedium` | Also downloads `moonshine-medium-streaming-en` (~257 MB; exceeds 300 MB RAM budget). |
| `-IncludeLlmUltraLight` | Also downloads `llama-server.exe` (CPU) and `LFM2.5-350M-QAD-Q4_0.gguf` (~209 MB). |
