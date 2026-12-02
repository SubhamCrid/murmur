# Versioning, Building & Releasing

All release commands are defined in `.cargo/config.toml` and implemented in `xtask/src/main.rs`.

## Prerequisites

* **For Cloud Releases (GitHub Actions):**
  1. Repository secret `MURMUR_SIGNING_KEY` set to your `.keys/murmur-release.key` hex string.
  2. Workflow permissions set to **Read and write permissions** (**Settings → Actions → General**).
* **For Local Releases (`cargo release`):**
  1. `.keys/murmur-release.key` present locally (generated via `cargo keygen`; public key embedded in `crates/flow-core/src/updater_pubkey.rs`).
  2. `GITHUB_TOKEN` in `.env` (see `.env.example`) or `gh auth login`.
  3. Clean `main` branch (`git status -s` empty).

---

## Release Workflows

### Option A — Local Bump → Cloud Build & Release (Recommended — Zero `git pull` Needed)

Bump locally right after committing your work, and let GitHub Actions compile, sign, and publish in the cloud—your local `main` stays 100% in sync with `origin/main`:

```powershell
# Bumps Cargo.toml + Cargo.lock, commits to main, tags windows-vX.Y.Z, and pushes both
cargo bump patch --commit --push --tag --notes "Summary of changes"
```
*(Replace `patch` with `minor`, `major`, or `0.2.0`; `--notes` is optional. Pushing the `windows-vX.Y.Z` tag automatically triggers `.github/workflows/release.yml`.)*

### Option B — One-Click GitHub Actions Release (Cloud UI)

Open **GitHub → Actions → Release → Run workflow**, choose `bump` (`patch`, `minor`, `major`, or `none`), optionally enter `notes`, and click **Run workflow**.

*(Note: if `bump` is not `none`, GitHub commits the version bump onto `origin/main`—run `git pull origin main` locally before your next commit.)*

### Option C — One-Command Local Release

Runs every step on your local PC—clean-tree check, version bump + commit, `clippy`, `test`, `--locked` build, signing, GitHub Release upload, and CDN purge/verify—from a clean `main`:

```powershell
cargo release --bump patch --commit --build --notes "Summary of changes"
```

*(Replace `patch` with `minor`, `major`, or an explicit version like `0.2.0`. Add `--critical` for important updates.)*

### Option D — Step-by-Step Local Release

```powershell
git status -s
cargo bump patch --commit          # Bump version & sync Cargo.lock
cargo build-release                # Run clippy + tests & package dist/vX.Y.Z/
cargo release --dry-run            # Preview signed manifest without modifying git/GitHub
cargo release --notes "Summary"    # Tag, upload release assets, update `releases` & verify CDN
```

---

## Command Reference

### `cargo bump` (`cargo xtask version`)

Updates `[workspace.package] version` in `Cargo.toml` and refreshes `Cargo.lock`.

| Argument / Flag | Effect |
| :--- | :--- |
| `patch` / `minor` / `major` | Increments the corresponding SemVer segment (`patch` is default). |
| `<X.Y.Z>` | Sets an explicit version (e.g. `0.2.0` or `0.2.0-rc.1`). |
| `--commit` | Stages and commits `Cargo.toml` and `Cargo.lock` to `main`. |
| `--tag` | Creates annotated tag `windows-vX.Y.Z` on the bump commit (requires `--commit`). |
| `--notes "<text>"` | Release notes stored in the annotated tag (automatically used by `release.yml`). |
| `--notes-file <path>` | Reads tag release notes from a file (used with `--tag`). |
| `--push` | Pushes `main` (and `windows-vX.Y.Z` if `--tag` is set) to `origin` (requires `--commit`). |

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
