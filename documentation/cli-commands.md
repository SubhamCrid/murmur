# CLI, Installer & Model Setup Commands

## `murmur.exe`

| Command | Purpose |
| :--- | :--- |
| `murmur.exe` | Starts the background daemon (or opens `--ui` if already running). Applies any staged update first. |
| `murmur.exe --ui` | Opens the dashboard and settings window. |
| `murmur.exe --status` | Prints daemon state, STT/AI worker state, memory usage (MB), and any staged update. |
| `murmur.exe --version` / `-V` | Prints version, short git SHA, and build date. |
| `murmur.exe --check-update` | Checks the Ed25519-signed `windows/latest.json` manifest for a newer release. |
| `murmur.exe --update` | Downloads, verifies, and applies an available update atomically. |
| `murmur.exe --quit` | Stops the daemon cleanly. Applies any staged update silently without relaunching. |
| `murmur.exe --uninstall` | Removes `%LOCALAPPDATA%\Programs\Murmur`, shortcuts, and registry entries (keeps user data). |
| `murmur.exe --uninstall --purge-data` | Full uninstall including `%LOCALAPPDATA%\Murmur` (database, models, update state). |
| `murmur.exe --help` / `-h` | Prints CLI usage. |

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
| `--silent` / `/S` | Unattended installation with Start Menu shortcut and uninstall registration. |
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
