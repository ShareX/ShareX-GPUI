# ShareX Release Artifact Naming & Payload Reference

Release assets use `ShareX-<version>-setup-<arch>.exe` and `ShareX-<version>-portable-<arch>.zip` on Windows (Phase 1, matching C# ShareX `v20` to `v22.5.0` auto-update rules) and `ShareX-<version>-<os>-<arch>` on macOS and Linux (`macos-`, `linux-`).

The updater accepts both Phase 1 (`ShareX-<version>-setup-<arch>.exe` / `portable-<arch>.zip`) and Phase 2 (`ShareX-<version>-windows-<arch>-setup.exe` / `portable.zip`) Windows names, and checks every asset against the SHA-256 digest the GitHub API lists for it (`crates/sharex-updater/src/release.rs`). Renaming an asset outside those accepted names stops installed copies from updating themselves.

- **Tag:** `vX.Y.Z`
- **GitHub Release Title:** `ShareX X.Y.Z`

## Required Release Assets

### Windows

| Artifact | Purpose |
| --- | --- |
| `ShareX-X.Y.Z-setup-x64.exe` | Windows x64 installer |
| `ShareX-X.Y.Z-portable-x64.zip` | Windows x64 portable archive |
| `ShareX-X.Y.Z-setup-arm64.exe` | Windows ARM64 installer |
| `ShareX-X.Y.Z-portable-arm64.zip` | Windows ARM64 portable archive |

Optional store/dev channel assets (matching `ShareX/ShareX` `build.yml`):
- `ShareX-X.Y.Z-debug-x64.zip`, `ShareX-X.Y.Z-debug-arm64.zip`
- `ShareX-X.Y.Z-Steam-x64.zip`
- `ShareX-X.Y.Z-MicrosoftStore-x64.appx`, `ShareX-X.Y.Z-MicrosoftStore-arm64.appx`
- `ShareX-X.Y.Z-MicrosoftStore-debug-x64.appx`, `ShareX-X.Y.Z-MicrosoftStore-debug-arm64.appx`

### macOS

| Artifact | Purpose |
| --- | --- |
| `ShareX-X.Y.Z-macos-arm64.dmg` | macOS Apple Silicon disk image |
| `ShareX-X.Y.Z-macos-arm64.zip` | macOS Apple Silicon `.app` archive |

macOS ARM64 packages are built and packaged on hosted `macos-latest` inside `.github/workflows/release.yml` for both release tags and manual test builds. Tag builds require Developer ID Application signing, accepted notarization, and stapler and Gatekeeper checks. Manual test builds use ad hoc signing. When a hosted macOS runner acquisition outage interrupts the tag run, `run-release-sequence.sh --monitor` reruns failed jobs until macOS succeeds and the draft release is assembled with all platforms.

Intel macOS (`ShareX-X.Y.Z-macos-x64.dmg` / `.zip`) is deferred: Microsoft's ONNX Runtime NuGet package, which `sharex-onnx`'s build ships next to the executables, has no Intel macOS library.

### Linux

| Artifact | Purpose |
| --- | --- |
| `ShareX-X.Y.Z-linux-x64.tar.gz` | Linux x64 tarball |
| `ShareX-X.Y.Z-linux-x64.deb` | Debian/Ubuntu x64 package |
| `ShareX-X.Y.Z-linux-x64.rpm` | Fedora/RHEL x64 package |
| `ShareX-X.Y.Z-linux-x64.AppImage` | Linux x64 AppImage |
| `ShareX-X.Y.Z-linux-arm64.tar.gz` | Linux ARM64 tarball |
| `ShareX-X.Y.Z-linux-arm64.deb` | Debian/Ubuntu ARM64 package |
| `ShareX-X.Y.Z-linux-arm64.rpm` | Fedora/RHEL ARM64 package |
| `ShareX-X.Y.Z-linux-arm64.AppImage` | Linux ARM64 AppImage |

### All platforms

| Artifact | Purpose |
| --- | --- |
| `sharex-release.json` | Release manifest read by the updater of 0.4.1 and earlier |

Optional when RPM signing is enabled:
- `RPM-GPG-KEY-ShareX.asc`

## Rust Binary Payload Checklist

A packaged Rust release folder ships:

- `sharex` (`sharex.exe` on Windows)
- `sharex-launcher` on Linux
- `sharex-trigger` (`sharex-trigger.exe` on Windows)
- `sharex-native-messaging-host` (`sharex-native-messaging-host.exe` on Windows)
- `host-manifest-chrome.json` and `host-manifest-firefox.json` (copied by `sharex-native-messaging-host/build.rs` on Windows)
- `ShareX_File_Icon.ico` (copied by `sharex/build.rs` on Windows)
- `Models/` (`PP-OCRv6_small_det` and `PP-OCRv6_small_rec`, copied by `sharex-ocr/build.rs`; the Cyrillic and Korean models are not packaged, ShareX downloads them when the user asks)
- ONNX Runtime for OCR and the Background remover (copied by `sharex-onnx/build.rs`): `onnxruntime.dll`, `onnxruntime_providers_shared.dll` and `DirectML.dll` on Windows, the `libonnxruntime` shared library elsewhere
- FFmpeg's shared libraries for screen recording and the video and audio tools (copied by `sharex-ffmpeg/build.rs`)
- `Licenses/`: `ThirdPartyNotices.txt` (written from `Cargo.lock` by `scripts/third-party-notices.py`), `libjpeg-turbo_license.txt`, `FFmpeg_license.txt` and the ONNX Runtime and DirectML licences and notices
- `Portable` (empty marker file at the root of `ShareX-X.Y.Z-portable-<arch>.zip` so ShareX stores settings in `ShareX/` beside the executable)

## GitHub Release Body Format

Built by `scripts/build-release-body.py` from the matching version section in root `CHANGELOG.md` (falling back to GitHub's generated release notes if a tag has no `CHANGELOG.md` entry yet), matching the `v0.4.1` release format. Never link to the C# ShareX changelog on `getsharex.com/changelog`.

```markdown
### Highlights

- **Feature or fix:** Plain-language summary of what changed in this release.

### Checksums (SHA-256)

| File | SHA256 |
| --- | --- |
| ShareX-X.Y.Z-linux-arm64.AppImage | `<sha256>` |
| ShareX-X.Y.Z-portable-x64.zip | `<sha256>` |
...
```

## Manual PowerShell Fallback (when bash is unavailable)

```powershell
# 1. Check branch and clean tree
git status -sb
git fetch --tags origin

# 2. Verify tag vX.Y.Z does not exist locally or remotely
git show-ref --verify --quiet "refs/tags/vX.Y.Z"
if ($LASTEXITCODE -eq 0) { throw "Tag vX.Y.Z already exists locally." }
git ls-remote --exit-code --tags origin "refs/tags/vX.Y.Z" | Out-Null
if ($LASTEXITCODE -eq 0) { throw "Tag vX.Y.Z already exists on origin." }

# 3. After updating CHANGELOG.md and Cargo.toml + Cargo.lock:
cargo test --workspace --lib --tests --bins --locked --profile ci
cargo check --release -p sharex -p sharex-launcher -p sharex-trigger -p sharex-native-messaging-host --locked
python3 scripts/third-party-notices.py --check
git add CHANGELOG.md Cargo.toml Cargo.lock
git commit -m "chore(release): vX.Y.Z"
git push origin HEAD
git tag -a "vX.Y.Z" -m "Release vX.Y.Z"
git push origin "vX.Y.Z"

# 4. Monitor workflow and publish release
gh run list --repo ShareX/ShareX-GPUI --limit 10 --json databaseId,workflowName,headBranch,status,conclusion,url
Start-Sleep -Seconds 120
gh run view <run-id> --repo ShareX/ShareX-GPUI --json status,conclusion,jobs,url
gh release view "vX.Y.Z" --repo ShareX/ShareX-GPUI --json url,isDraft,isPrerelease,assets,body
# Stable vX.Y.Z is published as the latest release; use --prerelease --latest=false only for -rc/-alpha/-beta tags.
gh release edit "vX.Y.Z" --repo ShareX/ShareX-GPUI --draft=false --prerelease=false --latest
```
