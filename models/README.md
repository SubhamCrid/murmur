# Local Models & Runtimes

Model weights and compiled native DLLs are **not committed to git** due to repository size limits.

## Automatic Setup (Windows PowerShell)

Run from the repository root:

```powershell
.\scripts\fetch-models.ps1
```

Pass `-IncludeMedium` or `-IncludeLlmUltraLight` to download optional Speech or Local AI models, or install/uninstall them directly inside **Settings → Models & Memory**.

## Local Directory Layout (Gitignored)

### `models/`
- `moonshine-tiny-streaming-en/` (~43.3 MB) — Moonshine v2 Tiny Streaming `.ort` + `tokenizer.bin`
- `moonshine-small-streaming-en/` (~135.9 MB, default) — Moonshine v2 Small Streaming `.ort` + `tokenizer.bin`
- `moonshine-medium-streaming-en/` (~256.8 MB, optional, >300 MB RAM) — Moonshine v2 Medium Streaming `.ort` + `tokenizer.bin`
- `lfm2.5-350m-qad-q4_0/` (~209.1 MB, optional) — LiquidAI LFM2.5 350M local AI refiner & Command Mode (`.gguf`)

### `vendor/`
- `vendor/moonshine/windows-x86_64/` (`moonshine.dll`, `onnxruntime.dll`)
- `vendor/llama/windows-x86_64/` (`llama-server.exe` + CPU runtime DLLs, downloaded on demand with any AI model)
