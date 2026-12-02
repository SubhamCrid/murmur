# Versioning, Building & Releasing

All release commands are defined in `.cargo/config.toml` and implemented in `xtask/src/main.rs`.

## Prerequisites (One-Time Setup)

1. **Signing key**: `.keys/murmur-release.key` (generated via `cargo keygen`; public key embedded in `crates/flow-core/src/updater_pubkey.rs`). Back up the `.keys/` file offline.
2. **GitHub credentials**: Add `GITHUB_TOKEN` to `.env` (see `.env.example`) or run `gh auth login`.
3. **Clean `main` branch**: Commit or stash pending work before releasing (`git status -s` should be empty).

---

## Release Workflows

### Option A — Step-by-Step (Bump → Build → Release)

Use this when you want to bump the version first, inspect or test the build, and publish separately:

```powershell
# 1. Ensure main is clean and up to date
git status -s
git pull origin main

# 2. Bump version in Cargo.toml, sync Cargo.lock, and commit to main
cargo bump patch --commit          # or: minor | major | 0.2.0

# 3. Run clippy + tests, build locked binaries, and package dist/vX.Y.Z/
cargo build-release

# 4. (Optional) Preview signed manifest without modifying git or GitHub
cargo release --dry-run

# 5. Push main, update orphan `releases` branch, tag windows-vX.Y.Z, upload release assets, purge & verify CDN
cargo release --notes "Summary of changes"
```

### Option B — One-Command Local Release

Runs every step above—clean-tree check, version bump + commit, `clippy`, `test`, `--locked` build, signing, GitHub Release upload, and CDN purge/verify—in one command from a clean `main`:

```powershell
cargo release --bump patch --commit --build --notes "Summary of changes"
```

*(Replace `patch` with `minor`, `major`, or an explicit version like `0.2.0`. Add `--critical` for important updates.)*

### Option C — One-Click GitHub Actions Release (Cloud Build & Publish)

With `MURMUR_SIGNING_KEY` added to GitHub Repository Secrets and workflow **Read and write permissions** enabled:

1. Open **GitHub → Actions → Release → Run workflow**.
2. Pick `bump` (`patch`, `minor`, `major`, or `none`), optionally paste release `notes`, and click **Run workflow**.
3. `release.yml` bumps & commits to `main`, runs `clippy` + tests, builds `--locked` binaries on `windows-latest`, signs `windows/latest.json`, updates `releases`, tags `windows-vX.Y.Z`, uploads the GitHub Release, and purges jsDelivr CDN.

*(You can also still trigger a release by bumping `Cargo.toml` on `main` and pushing a matching `windows-vX.Y.Z` tag.)*

---

## Command Reference

### `cargo bump` (`cargo xtask version`)

Updates `[workspace.package] version` in `Cargo.toml` and refreshes `Cargo.lock`.

| Argument / Flag | Effect |
| :--- | :--- |
| `patch` / `minor` / `major` | Increments the corresponding SemVer segment (`patch` is default). |
| `<X.Y.Z>` | Sets an explicit version (e.g. `0.2.0` or `0.2.0-rc.1`). |
| `--commit` | Stages and commits `Cargo.toml` and `Cargo.lock` to `main`. |
| `--push` | Pushes the commit to `origin HEAD` (requires `--commit`). |

### `cargo build-release` (`cargo xtask build`)

Runs quality gates, builds `flow-app` and `flow-setup` with `--release --locked`, and packages `dist/vX.Y.Z/` (`Murmur-vX.Y.Z-win64.exe`, `Murmur-vX.Y.Z-win64.zip`, `Murmur-Setup-vX.Y.Z.exe`, `SHA256SUMS.txt`).

| Flag | Effect |
| :--- | :--- |
| `--bump <target>` | Bumps version and refreshes `Cargo.lock` before building. |
| `--skip-checks` | Skips `clippy` and `test` (local iteration only). |

### `cargo release` (`cargo xtask release`)

Publishes signed manifests (`windows/latest.json`, `version.json`, `README.md`) to the orphan `releases` branch via `git worktree`, tags `windows-vX.Y.Z` on `main`, creates the GitHub Release, uploads assets, and refreshes CDN caches.

| Flag | Effect |
| :--- | :--- |
| `--bump <target>` | Bumps version before building (requires `--build`). |
| `--commit` | Commits bumped `Cargo.toml` and `Cargo.lock` to `main` before building. |
| `--build` | Runs `cargo build-release` before publishing. |
| `--notes "<text>"` | Inline release notes for the manifest and GitHub Release. |
| `--notes-file <path>` | Reads release notes from a file. |
| `--critical` | Marks the release as important (`isCritical: true`) and updates `lastCriticalVersion` so older clients jumping across it still see the Important indicator (without forcing a restart). |
| `--dry-run` | Prints the signed manifest and verifies hashes without changing git or GitHub. |
| `--force` | Overwrites an existing `windows-vX.Y.Z` tag and GitHub Release. |
| `--allow-dirty` | Bypasses the clean-working-tree check (local testing only). |
| `--skip-checks` | Skips `clippy` and `test` when used with `--build`. |
| `--ci-release` | CI mode: skips pushing to `main` (for PR-protected branches) while publishing to `releases` and GitHub Releases. |
| `--tag <tag>` | Validates that the pushed tag matches `windows-v{Cargo.toml version}` and skips re-creating/re-pushing the tag. |
| `--no-push` | Writes local `releases` branch and tag without pushing to `origin`. |

### Key, CDN & Utility Commands

| Command | Purpose |
| :--- | :--- |
| `cargo keygen [--force]` | Generates `.keys/murmur-release.key` and updates `updater_pubkey.rs` (`--force` rotates keys). |
| `cargo verify-cdn` | Verifies HTTP status, latency, version, and Ed25519 signature across Raw GitHub and jsDelivr (`@releases`). |
| `cargo purge-cdn [paths...]` | Invalidates jsDelivr CDN cache for `windows/latest.json` and `version.json` (or custom paths). |
| `cargo xtask icon` | Regenerates `assets/murmur.ico`. |
| `cargo clippy --workspace --all-targets -- -D warnings` | Workspace lint check (required before committing). |
| `cargo test --workspace` | Workspace unit and integration tests (required before committing). |
