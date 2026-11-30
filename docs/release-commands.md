# Versioning, Build & Release Commands

Defined in `.cargo/config.toml` and implemented in `xtask/src/main.rs`.

## 1. Workspace Quality Gates & Standard Cargo Commands

| Command | Description |
| :--- | :--- |
| `cargo clippy --workspace --all-targets -- -D warnings` | Runs Clippy across every crate, binary, and test target, failing on any warning. Required before committing or releasing. |
| `cargo test --workspace` | Runs all unit and integration tests across `audio-capture`, `flow-core`, `moonshine-ffi`, `os-bridge`, `flow-app`, `flow-setup`, and `xtask`. |
| `cargo build --release --locked` | Builds the default runtime crates (`flow-app`, `flow-core`, `os-bridge`, `audio-capture`, `moonshine-ffi`) using the exact versions pinned in `Cargo.lock`. |

---

## 2. Cargo Aliases & `xtask` Commands

### Key Generation (`cargo keygen`)
Alias for `cargo xtask keygen`.

| Command / Flag | Description |
| :--- | :--- |
| `cargo keygen` | Generates an Ed25519 signing keypair, writes the private seed to `.keys/murmur-release.key` (gitignored), and writes the embedded public key into `crates/flow-core/src/updater_pubkey.rs`. Refuses to overwrite an existing key. |
| `cargo keygen --force` | Rotates/overwrites the existing `.keys/murmur-release.key` and updates `updater_pubkey.rs`. |

---

### Version Bumping (`cargo bump`)
Alias for `cargo xtask version` (also accepts `cargo xtask bump`).

| Command / Flag | Description |
| :--- | :--- |
| `cargo bump patch` | Increments `[workspace.package] version` in `Cargo.toml` (`X.Y.Z` → `X.Y.(Z+1)`) and refreshes `Cargo.lock`. |
| `cargo bump minor` | Increments the minor version (`X.Y.Z` → `X.(Y+1).0`) and refreshes `Cargo.lock`. |
| `cargo bump major` | Increments the major version (`X.Y.Z` → `(X+1).0.0`) and refreshes `Cargo.lock`. |
| `cargo bump <X.Y.Z>` | Sets an explicit SemVer string (e.g., `0.2.0` or `0.2.0-rc.1`) in `Cargo.toml` and refreshes `Cargo.lock`. |
| `--commit` | Stages `Cargo.toml` and `Cargo.lock` and commits `chore(release): bump version to vX.Y.Z`. |
| `--push` | Pushes the bump commit to `origin HEAD` (used with `--commit`). |

---

### Reproducible Release Build (`cargo build-release`)
Alias for `cargo xtask build`.

| Command / Flag | Description |
| :--- | :--- |
| `cargo build-release` | Generates `assets/murmur.ico` if missing, runs `clippy` + `test`, builds `flow-app` (`murmur.exe`) and `flow-setup` (`murmur-setup.exe`) with `--release --locked`, and packages `dist/vX.Y.Z/` with `Murmur-vX.Y.Z-win64.exe`, `Murmur-vX.Y.Z-win64.zip`, `Murmur-Setup-vX.Y.Z.exe`, and `SHA256SUMS.txt`. |
| `--bump <patch\|minor\|major\|X.Y.Z>` | Bumps the workspace version and syncs `Cargo.lock` before building. |
| `--skip-checks` | Skips `cargo clippy` and `cargo test` (useful for fast local iteration; do not skip for production releases). |

---

### Release Publisher (`cargo release`)
Alias for `cargo xtask release`.

Publishes GitHub Releases (`windows-vX.Y.Z`) and updates live manifests (`windows/latest.json`, `version.json`, `README.md`) on the orphan `releases` branch via an isolated `git worktree` without committing release files to `main`.

| Command / Flag | Description |
| :--- | :--- |
| `cargo release` | Validates signing key, GitHub auth (`GITHUB_TOKEN` in `.env`/env or `gh`), clean working tree, and `dist/vX.Y.Z/` artifacts; pushes `main`; signs `windows/latest.json`; updates orphan `releases` branch; creates tag `windows-vX.Y.Z`; creates GitHub Release & uploads assets + `windows-latest.json`; purges jsDelivr CDN; and verifies CDN health. |
| `--bump <patch\|minor\|major\|X.Y.Z>` | Bumps the workspace version before building (requires `--build`). |
| `--commit` | Commits `Cargo.toml` and `Cargo.lock` from `--bump` to `main` before running the release build so `MURMUR_GIT_SHA` matches the release commit. |
| `--build` | Runs the full `build-release` pipeline before publishing. |
| `--notes "<text>"` | Sets inline Markdown release notes in `windows/latest.json` and the GitHub Release body. |
| `--notes-file <path>` | Reads release notes from a Markdown/text file. |
| `--critical` | Marks `"isCritical": true` in `windows/latest.json` (highlights the update in the UI/tray without force-restarting active sessions). |
| `--dry-run` | Prints the signed `windows/latest.json` manifest and verifies Ed25519 signature + SHA-256 hashes without mutating git or publishing. |
| `--force` | Overwrites an existing `windows-vX.Y.Z` git tag and GitHub Release. |
| `--allow-dirty` | Bypasses the clean-working-tree pre-flight check (for local testing only). |
| `--skip-checks` | Passed through to `--build` to skip `clippy` and `test`. |
| `--no-push` | Updates the local orphan `releases` branch and local tag without pushing to `origin` (skips GitHub credential requirement during local dry checks). |

**Recommended one-command release (from a clean `main` branch):**
```powershell
cargo release --bump patch --commit --build --notes "### What's New`n- Summary of changes"
```

---

### CDN & Utility Commands (`cargo purge-cdn`, `cargo verify-cdn`, `cargo xtask`)

| Command | Description |
| :--- | :--- |
| `cargo purge-cdn` | Sends cache-invalidation requests to `purge.jsdelivr.net` for `windows/latest.json` and `version.json` on the `@releases` branch. |
| `cargo purge-cdn <path...>` | Purges specific file paths on `@releases` (e.g., `cargo purge-cdn windows/latest.json`). |
| `cargo verify-cdn` | Checks HTTP status, response latency, version, and Ed25519 signature validity across Raw GitHub (`@releases`), jsDelivr CDN (`@releases`), and `version.json`. |
| `cargo xtask icon` | Regenerates the multi-resolution brand icon at `assets/murmur.ico`. |
| `cargo xtask --help` | Prints the built-in `xtask` command summary. |
