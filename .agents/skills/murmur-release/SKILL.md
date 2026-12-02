---
name: murmur-release
description: >-
  Reproducible versioning, Windows build packaging, Ed25519 manifest signing,
  orphan `releases` branch publishing, GitHub Releases upload, and CDN health
  verification for Murmur (`SubhamCrid/murmur`). Use whenever asked to bump a
  version, build release binaries, publish a release, or check update mirrors.
---

# Murmur Release & Versioning Runbook

Follow this exact procedure to bump, build, sign, and release Murmur cleanly and deterministically.

## 1. Pre-Flight Checklist
Run these checks before starting a release:
1. **Clean working tree on `main`**:
   ```powershell
   git status -s
   ```
   All intended source changes must be committed on `main` first. (`cargo release` refuses to run on a dirty working tree unless `--allow-dirty` is explicitly passed for local dry tests.)
2. **Signing key & GitHub credentials**:
   - **Cloud releases (default via `cargo bump ... --push --tag`):** Signing uses the `MURMUR_SIGNING_KEY` GitHub secret and `GITHUB_TOKEN` inside `.github/workflows/release.yml` (no local `.env` or `.keys/` needed).
   - **Local releases (`cargo release`):** Confirm `.keys/murmur-release.key` exists (or `MURMUR_SIGNING_KEY` is set) matching `RELEASE_SIGNING_PUBKEY_HEX` in `crates/flow-core/src/updater_pubkey.rs`, and `.env` contains `GITHUB_TOKEN` (or `gh auth status` is logged in).
   - **Never** print or log `GITHUB_TOKEN` or `.keys/murmur-release.key` contents.

## 2. Cloud Release via Local Bump + Tag Push (Recommended, Zero `git pull` Needed)
When `main` is clean and GitHub Actions (`MURMUR_SIGNING_KEY` secret + Read/Write workflow permissions) is configured:

```powershell
cargo bump patch --commit --push --tag --notes "Concise summary of changes"
```
- Replace `patch` with `minor`, `major`, or an explicit semver like `0.2.0`.
- Pushing `windows-vX.Y.Z` automatically triggers `.github/workflows/release.yml` on `windows-latest`, which builds `--locked`, signs `windows/latest.json`, updates `releases`, publishes the GitHub Release, and purges CDN while keeping local `main` in sync with `origin/main`.
- For critical updates or cloud-only `Run workflow`, trigger **Actions → Release → Run workflow** (`critical: true` if needed).

## 3. Standard One-Command Local Release (From Clean `main`)
When `main` is clean and you want to bump, commit the bump, run all checks, build locked binaries, sign, publish to GitHub Releases + orphan `releases` branch, and verify CDN:

```powershell
cargo release --bump patch --commit --build --notes "### What's New`n- Concise summary of changes"
```
- Replace `patch` with `minor`, `major`, or an explicit semver like `0.2.0`.
- Add `--critical` only for urgent security/data-safety fixes (highlights in UI/tray without forcing a restart).
- Pass `--notes-file <path>` for multi-line release notes instead of inline `--notes`.

### What `--bump <...> --commit --build` Does Automatically
1. Verifies signing key, GitHub credentials, and clean git working tree before mutating anything.
2. Updates `[workspace.package] version` in `Cargo.toml` and refreshes `Cargo.lock`, committing both to `main`.
3. Runs `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.
4. Compiles `flow-app` (`murmur.exe`) and `flow-setup` (`murmur-setup.exe`) with `--release --locked` and packages `dist/vX.Y.Z/`:
   - `Murmur-vX.Y.Z-win64.exe`
   - `Murmur-vX.Y.Z-win64.zip`
   - `Murmur-Setup-vX.Y.Z.exe`
   - `SHA256SUMS.txt`
5. Pushes `main` to `origin`.
6. Signs the canonical manifest payload with Ed25519 and verifies it against `RELEASE_SIGNING_PUBKEY_HEX`.
7. Uses an isolated `git worktree` on the orphan `releases` branch to overwrite `windows/latest.json`, `version.json`, and `README.md`, commits, and pushes `origin releases`.
8. Creates annotated tag `windows-vX.Y.Z` on `main` `HEAD` and pushes it.
9. Creates GitHub Release `windows-vX.Y.Z` and uploads the 3 binaries plus `windows-latest.json`.
10. Purges jsDelivr CDN (`@releases`) and runs CDN verification.

## 4. Releasing Current Version Without Bumping (e.g. Initial `v0.1.0`)
If `Cargo.toml` is already at the target version and committed on `main`:
```powershell
cargo build-release
cargo release --dry-run
cargo release --notes "### Murmur v0.1.0`n- Initial Windows release"
```

## 5. Build-Only (No GitHub Publish)
```powershell
cargo build-release                  # Uses current Cargo.toml version
cargo build-release --bump patch     # Bumps version locally, runs gates, packages dist/
```

## 6. CDN & Manifest Verification / Recovery
- Verify Raw GitHub, jsDelivr CDN, and Ed25519 signature:
  ```powershell
  cargo verify-cdn
  ```
- Manually purge jsDelivr edge cache:
  ```powershell
  cargo purge-cdn
  ```
- Re-publish/repair an existing release tag (`windows-vX.Y.Z`) after fixing packaging:
  ```powershell
  cargo release --force --notes "..."
  ```
