# Murmur

Offline voice-to-text dictation for Windows, powered by Moonshine Voice streaming models.

## Setup

Download the Moonshine runtime DLLs and streaming models into `vendor/` and `models/`:

```powershell
.\scripts\fetch-models.ps1
```

Build the release binary:

```powershell
cargo build --release
```

## Usage

Run the daemon:

```powershell
.\target\release\murmur.exe
```

- Hold `Right Alt` for push-to-talk, or tap once to toggle dictation (`Esc` cancels).
- Open the settings and history window from the tray icon or with `murmur.exe --ui`.
- Check status or stop the daemon with `murmur.exe --status` and `murmur.exe --quit`.

## Development

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## License

[MIT](LICENSE)
