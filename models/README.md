# Local Models & Runtimes

Model weights and compiled native DLLs are **not committed to git** due to repository size limits.

## Automatic Setup (Windows PowerShell)

Run from the repository root:

```powershell
.\scripts\fetch-models.ps1
```

Pass `-IncludeMedium` if you also want `moonshine-medium-streaming-en` (257 MB).

## Local Directory Layout (Gitignored)

### `models/`
- `moonshine-tiny-streaming-en/` (~43.3 MB) — Moonshine v2 Tiny Streaming `.ort` + `tokenizer.bin`
- `moonshine-small-streaming-en/` (~135.9 MB, default) — Moonshine v2 Small Streaming `.ort` + `tokenizer.bin`
- `moonshine-medium-streaming-en/` (~256.8 MB, optional) — Moonshine v2 Medium Streaming `.ort` + `tokenizer.bin`

### `vendor/moonshine/windows-x86_64/`
Extracted from `moonshine-voice` `0.1.6` (`win_amd64` wheel):
- `moonshine.dll`
- `onnxruntime.dll`
