//! The release of GitHub: its assets, what each one is called, and the digest that says whether a download is it.
//!
//! The GitHub API lists the assets of a release with the name, the size and the SHA-256 digest of each one. The asset
//! of this system is picked by its exact name ([`asset_name`], [`asset_names`]), so **the names of the assets are a
//! contract with every ShareX that is installed**: a release whose assets are called something else cannot be installed
//! by them. The release workflow (`.github/workflows/release.yml`) names the files, and a test here holds it to these
//! names.
//!
//! The digest says that the bytes are the ones GitHub holds. Who made them is said by the code signing of the system
//! (Authenticode on Windows, Developer ID + notarization on macOS) and by the package managers on Linux.

use crate::error::{Result, UpdaterError};
use crate::version::Version;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// The repository the releases come from.
pub const REPO: &str = "ShareX/ShareX-GPUI";
/// The repository future Rust releases move to once merged.
pub const TARGET_REPO: &str = "ShareX/ShareX";
/// The repositories a release may come from (exact match).
pub const ALLOWED_REPOS: &[&str] = &[REPO, TARGET_REPO];

/// Whether `repo` is one of the repositories this build takes releases from.
pub fn is_allowed_repo(repo: &str) -> bool {
    ALLOWED_REPOS.contains(&repo)
}

/// A SHA-256 digest, as 64 hexadecimal characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Digest([u8; 32]);

impl Digest {
    /// The digest of bytes.
    pub fn of(bytes: &[u8]) -> Digest {
        use sha2::Digest as _;
        Digest(sha2::Sha256::digest(bytes).into())
    }

    /// The digest of 32 raw bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Digest {
        Digest(bytes)
    }

    /// The digest of an asset as the GitHub API writes it: `sha256:` and 64 hexadecimal characters.
    pub fn from_github(text: &str) -> Option<Digest> {
        parse_hex(text.strip_prefix("sha256:")?).map(Digest)
    }

    /// The digest as hexadecimal, in lower case.
    pub fn to_hex(&self) -> String {
        let mut hex = String::with_capacity(64);
        for byte in self.0 {
            hex.push_str(&format!("{byte:02x}"));
        }
        hex
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for Digest {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Digest, D::Error> {
        struct DigestVisitor;

        impl<'de> serde::de::Visitor<'de> for DigestVisitor {
            type Value = Digest;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("64 hexadecimal characters")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> std::result::Result<Digest, E> {
                parse_hex(value)
                    .map(Digest)
                    .ok_or_else(|| E::custom(format!("{value:?} is not a SHA-256 digest")))
            }
        }

        deserializer.deserialize_str(DigestVisitor)
    }
}

/// Reads 64 hexadecimal characters into 32 bytes.
fn parse_hex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut bytes = [0u8; 32];
    for (index, pair) in text.as_bytes().chunks_exact(2).enumerate() {
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        bytes[index] = (high * 16 + low) as u8;
    }
    Some(bytes)
}

/// What an install takes from a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetKind {
    /// A whole app tree for one system: the payload of a slot.
    Slot,
    /// The installer of Windows.
    Installer,
    /// The AppImage of Linux.
    AppImage,
    /// The app bundle of macOS.
    MacOsApp,
}

/// One file of a release, as the GitHub API lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    /// The name of the file.
    pub name: String,
    /// The size of the file.
    pub size: u64,
    /// The digest of the file. An asset without one is never installed.
    pub sha256: Option<Digest>,
}

impl Asset {
    /// What the file must hash to.
    pub fn digest(&self) -> Result<Digest> {
        self.sha256
            .ok_or_else(|| UpdaterError::Digest(format!("GitHub gives no SHA-256 digest for {}", self.name)))
    }

    /// Checks the bytes of a download against what the release says, before anything is written.
    pub fn verify(&self, bytes: &[u8]) -> Result<()> {
        let expected = self.digest()?;
        if bytes.len() as u64 != self.size {
            return Err(UpdaterError::Digest(format!(
                "the download is {} bytes, the release says {}",
                bytes.len(),
                self.size
            )));
        }
        let digest = Digest::of(bytes);
        if digest != expected {
            return Err(UpdaterError::Digest(format!("the download hashes to {digest}, the release says {expected}")));
        }
        Ok(())
    }
}

/// All accepted names of the asset for a system (`os` and `arch` as Rust names them), in preference order.
///
/// On Windows, both Phase 1 (`ShareX-{version}-setup-{arch}.exe`, `ShareX-{version}-portable-{arch}.zip`) and Phase 2
/// (`ShareX-{version}-windows-{arch}-setup.exe`, `ShareX-{version}-windows-{arch}-portable.zip`) names are accepted so
/// installed builds follow releases across the naming transition.
pub fn asset_names(version: &Version, os: &str, arch: &str, kind: AssetKind) -> Vec<String> {
    let arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return Vec::new(),
    };
    match (kind, os) {
        (AssetKind::Installer, "windows") => vec![
            format!("ShareX-{version}-setup-{arch}.exe"),
            format!("ShareX-{version}-windows-{arch}-setup.exe"),
        ],
        (AssetKind::Installer, _) => Vec::new(),
        (AssetKind::Slot, "windows") => vec![
            format!("ShareX-{version}-portable-{arch}.zip"),
            format!("ShareX-{version}-windows-{arch}-portable.zip"),
        ],
        (AssetKind::Slot, _) => vec![format!("ShareX-{version}-{os}-{arch}.tar.gz")],
        (AssetKind::AppImage, "linux") => vec![format!("ShareX-{version}-linux-{arch}.AppImage")],
        (AssetKind::AppImage, _) => Vec::new(),
        (AssetKind::MacOsApp, "macos") => vec![format!("ShareX-{version}-macos-{arch}.zip")],
        (AssetKind::MacOsApp, _) => Vec::new(),
    }
}

/// The primary name of the asset for a system (`os` and `arch` as Rust names them), or `None` when no release holds
/// one. On Windows this returns the current Phase 1 name.
pub fn asset_name(version: &Version, os: &str, arch: &str, kind: AssetKind) -> Option<String> {
    asset_names(version, os, arch, kind).into_iter().next()
}

/// The asset of a system in the assets of a release. Exact names are checked in [`asset_names`] preference order
/// (Phase 1 before Phase 2 on Windows). If the matched candidate has no digest from GitHub it is refused here with
/// [`UpdaterError::Digest`], before it is downloaded.
pub fn select_asset<'a>(assets: &'a [Asset], version: &Version, os: &str, arch: &str, kind: AssetKind) -> Result<&'a Asset> {
    let names = asset_names(version, os, arch, kind);
    if names.is_empty() {
        return Err(UpdaterError::NotForUs(format!("there is no {kind:?} asset for {os} {arch}")));
    }
    let asset = names
        .iter()
        .find_map(|name| assets.iter().find(|asset| asset.name == *name))
        .ok_or_else(|| UpdaterError::NotForUs(format!("the release does not hold {}", names.join(" or "))))?;
    asset.digest()?;
    Ok(asset)
}

/// Whether the assets are the ones of a Rust release: they name their system (`ShareX-0.5.0-windows-x64-setup.exe`,
/// `ShareX-0.5.0-linux-x64.tar.gz`, `ShareX-0.5.0-macos-arm64.zip`), which C# releases do not. Phase 1 Windows names
/// alone (`ShareX-0.5.0-setup-x64.exe`) intentionally do not match because C# v20-v22.5.0 releases use them.
pub fn is_rust_release(assets: &[Asset], version: &Version) -> bool {
    ["windows", "linux", "macos"].iter().any(|os| {
        let prefix = format!("ShareX-{version}-{os}-");
        assets.iter().any(|asset| asset.name.starts_with(&prefix))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).expect("a version")
    }

    fn asset(name: &str, bytes: &[u8]) -> Asset {
        Asset {
            name: name.to_string(),
            size: bytes.len() as u64,
            sha256: Some(Digest::of(bytes)),
        }
    }

    #[test]
    fn the_assets_are_named_as_the_release_workflow_names_them() {
        let v = version("v0.5.0");
        let name = |os, arch, kind| asset_name(&v, os, arch, kind);
        assert_eq!(name("windows", "x86_64", AssetKind::Installer).as_deref(), Some("ShareX-0.5.0-setup-x64.exe"));
        assert_eq!(name("windows", "aarch64", AssetKind::Installer).as_deref(), Some("ShareX-0.5.0-setup-arm64.exe"));
        assert_eq!(name("windows", "x86_64", AssetKind::Slot).as_deref(), Some("ShareX-0.5.0-portable-x64.zip"));
        assert_eq!(name("windows", "aarch64", AssetKind::Slot).as_deref(), Some("ShareX-0.5.0-portable-arm64.zip"));
        assert_eq!(name("linux", "x86_64", AssetKind::Slot).as_deref(), Some("ShareX-0.5.0-linux-x64.tar.gz"));
        assert_eq!(name("linux", "x86_64", AssetKind::AppImage).as_deref(), Some("ShareX-0.5.0-linux-x64.AppImage"));
        assert_eq!(name("linux", "aarch64", AssetKind::AppImage).as_deref(), Some("ShareX-0.5.0-linux-arm64.AppImage"));
        assert_eq!(name("macos", "aarch64", AssetKind::MacOsApp).as_deref(), Some("ShareX-0.5.0-macos-arm64.zip"));
        assert_eq!(name("linux", "x86_64", AssetKind::Installer), None);
        assert_eq!(name("windows", "x86_64", AssetKind::AppImage), None);
        assert_eq!(name("macos", "aarch64", AssetKind::AppImage), None);
        assert_eq!(name("windows", "x86", AssetKind::Installer), None);

        assert_eq!(
            asset_names(&v, "windows", "x86_64", AssetKind::Installer),
            vec!["ShareX-0.5.0-setup-x64.exe", "ShareX-0.5.0-windows-x64-setup.exe"]
        );
        assert_eq!(
            asset_names(&v, "windows", "aarch64", AssetKind::Slot),
            vec!["ShareX-0.5.0-portable-arm64.zip", "ShareX-0.5.0-windows-arm64-portable.zip"]
        );
        assert_eq!(
            asset_names(&v, "linux", "x86_64", AssetKind::Slot),
            vec!["ShareX-0.5.0-linux-x64.tar.gz"]
        );
        assert_eq!(
            asset_names(&v, "linux", "x86_64", AssetKind::AppImage),
            vec!["ShareX-0.5.0-linux-x64.AppImage"]
        );
        assert_eq!(
            asset_names(&v, "macos", "aarch64", AssetKind::MacOsApp),
            vec!["ShareX-0.5.0-macos-arm64.zip"]
        );
        assert!(asset_names(&v, "linux", "x86_64", AssetKind::Installer).is_empty());
        assert!(asset_names(&v, "windows", "x86_64", AssetKind::AppImage).is_empty());
        assert!(asset_names(&v, "windows", "x86", AssetKind::Installer).is_empty());

        // Installed copies ask for these names: a workflow that writes others cuts them off from updates.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let workflow = std::fs::read_to_string(root.join(".github/workflows/release.yml")).expect("the release workflow");
        for file in [
            "ShareX-${{ env.VERSION }}-setup-${{ matrix.arch }}.exe",
            "ShareX-${{ env.VERSION }}-portable-${{ matrix.arch }}.zip",
            "ShareX-${{ env.VERSION }}-linux-${{ matrix.arch }}.tar.gz",
            "ShareX-${{ env.VERSION }}-linux-${{ matrix.arch }}.AppImage",
        ] {
            assert!(workflow.contains(file), "release.yml does not write {file}");
        }
        let macos_packager = std::fs::read_to_string(root.join("packaging/macos/package-macos.sh")).expect("the macOS packaging script");
        assert!(macos_packager.contains("ShareX-$version-macos-$arch.zip"), "package-macos.sh does not write ShareX-$version-macos-$arch.zip");
        let macos_uploader = std::fs::read_to_string(root.join("scripts/upload-macos-release-assets.sh")).expect("the macOS upload script");
        assert!(macos_uploader.contains("ShareX-${VERSION}-macos-arm64"), "upload-macos-release-assets.sh does not reference ShareX-${{VERSION}}-macos-arm64");
    }

    #[test]
    fn the_asset_of_the_system_is_selected_by_its_exact_name() {
        let v = version("0.5.0");
        // Phase 2 names are accepted when Phase 1 is absent.
        let phase2 = [
            asset("ShareX-0.5.0-windows-arm64-setup.exe", b"arm"),
            asset("ShareX-0.5.0-windows-x64-setup.exe.sig", b"sig"),
            asset("ShareX-0.5.0-windows-x64-setup.exe", b"x64"),
            asset("ShareX-0.5.0-windows-arm64-portable.zip", b"arm-zip"),
        ];
        let found = select_asset(&phase2, &v, "windows", "x86_64", AssetKind::Installer).expect("the Phase 2 installer is there");
        assert_eq!(found, &phase2[2]);
        let found_slot = select_asset(&phase2, &v, "windows", "aarch64", AssetKind::Slot).expect("the Phase 2 slot is there");
        assert_eq!(found_slot, &phase2[3]);
        for (version, arch, kind) in [
            (&v, "x86_64", AssetKind::Slot),
            (&v, "x86", AssetKind::Installer),
            (&version("0.5.1"), "x86_64", AssetKind::Installer),
        ] {
            let error = select_asset(&phase2, version, "windows", arch, kind).expect_err("it is not there");
            assert!(matches!(error, UpdaterError::NotForUs(_)), "{error}");
        }

        // Phase 1 names are accepted when Phase 2 is absent.
        let phase1 = [
            asset("ShareX-0.5.0-setup-arm64.exe", b"arm1"),
            asset("ShareX-0.5.0-setup-x64.exe.sig", b"sig1"),
            asset("ShareX-0.5.0-setup-x64.exe", b"x64-1"),
            asset("ShareX-0.5.0-portable-x64.zip", b"x64-zip1"),
        ];
        assert_eq!(
            select_asset(&phase1, &v, "windows", "x86_64", AssetKind::Installer).expect("the Phase 1 installer is there"),
            &phase1[2]
        );
        assert_eq!(
            select_asset(&phase1, &v, "windows", "x86_64", AssetKind::Slot).expect("the Phase 1 slot is there"),
            &phase1[3]
        );
        assert!(matches!(
            select_asset(&phase1, &v, "windows", "aarch64", AssetKind::Slot),
            Err(UpdaterError::NotForUs(_))
        ));
        assert!(matches!(
            select_asset(&phase1, &version("0.5.1"), "windows", "x86_64", AssetKind::Installer),
            Err(UpdaterError::NotForUs(_))
        ));
    }

    #[test]
    fn phase1_is_preferred_deterministically_when_both_windows_names_exist() {
        let v = version("0.5.0");
        // Phase 2 listed first in the release JSON still resolves to Phase 1.
        let assets = [
            asset("ShareX-0.5.0-windows-x64-setup.exe", b"phase2"),
            asset("ShareX-0.5.0-setup-x64.exe", b"phase1"),
            asset("ShareX-0.5.0-windows-x64-portable.zip", b"phase2-zip"),
            asset("ShareX-0.5.0-portable-x64.zip", b"phase1-zip"),
        ];
        assert_eq!(
            select_asset(&assets, &v, "windows", "x86_64", AssetKind::Installer).unwrap().name,
            "ShareX-0.5.0-setup-x64.exe"
        );
        assert_eq!(
            select_asset(&assets, &v, "windows", "x86_64", AssetKind::Slot).unwrap().name,
            "ShareX-0.5.0-portable-x64.zip"
        );
    }

    #[test]
    fn an_asset_without_a_digest_is_refused() {
        let mut phase2 = asset("ShareX-0.5.0-windows-x64-setup.exe", b"x64");
        phase2.sha256 = None;
        assert!(matches!(phase2.verify(b"x64"), Err(UpdaterError::Digest(_))));
        let error = select_asset(&[phase2], &version("0.5.0"), "windows", "x86_64", AssetKind::Installer).expect_err("there is no digest");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");

        let mut phase1 = asset("ShareX-0.5.0-setup-x64.exe", b"x64-1");
        phase1.sha256 = None;
        let error = select_asset(&[phase1.clone()], &version("0.5.0"), "windows", "x86_64", AssetKind::Installer).expect_err("there is no digest");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");

        // A matched Phase 1 candidate without a digest must fail with Digest instead of silently falling back to Phase 2.
        let valid_phase2 = asset("ShareX-0.5.0-windows-x64-setup.exe", b"x64-2");
        let error = select_asset(&[valid_phase2, phase1], &version("0.5.0"), "windows", "x86_64", AssetKind::Installer)
            .expect_err("preferred candidate has no digest");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
    }

    #[test]
    fn a_download_has_to_be_the_asset() {
        let one = asset("x", b"the payload");
        one.verify(b"the payload").expect("the download is the asset");
        for bytes in [&b"the"[..], b"the pAyload"] {
            assert!(matches!(one.verify(bytes), Err(UpdaterError::Digest(_))));
        }
    }

    #[test]
    fn a_rust_release_is_told_from_a_c_sharp_one() {
        for name in ["ShareX-23.0.0-windows-x64-setup.exe", "ShareX-23.0.0-linux-arm64.deb", "ShareX-23.0.0-macos-arm64.dmg"] {
            assert!(is_rust_release(&[asset(name, b"")], &version("v23.0.0")), "{name}");
        }
        for name in ["ShareX-23.0.0-setup.exe", "ShareX-23.0.0-setup-x64.exe", "ShareX-23.0.0-portable-x64.zip", "ShareX-22.0.0-windows-x64-setup.exe"] {
            assert!(!is_rust_release(&[asset(name, b"")], &version("v23.0.0")), "{name}");
        }
        assert!(!is_rust_release(&[], &version("v23.0.0")));
    }

    #[test]
    fn the_repositories_match_exactly() {
        assert!(is_allowed_repo(REPO) && is_allowed_repo(TARGET_REPO));
        for bad in ["Other/Repo", "sharex/sharex", "ShareX/ShareX-Fork", "ShareX/ShareX "] {
            assert!(!is_allowed_repo(bad), "{bad}");
        }
    }

    #[test]
    fn the_digest_of_github_is_read() {
        let digest = Digest::of(b"sharex");
        assert_eq!(Digest::from_github(&format!("sha256:{digest}")), Some(digest));
        for bad in [digest.to_hex(), format!("sha512:{digest}"), "sha256:".into(), format!("sha256:{digest}0"), format!("sha256:{}", "g".repeat(64))] {
            assert_eq!(Digest::from_github(&bad), None, "{bad}");
        }
    }

    #[test]
    fn a_digest_is_read_as_bytes_and_written_as_hex() {
        let digest = Digest::of(b"sharex");
        assert_eq!(digest.to_hex().len(), 64);
        let json = serde_json::to_string(&digest).unwrap();
        assert_eq!(json, format!("\"{}\"", digest.to_hex()));
        let read: Digest = serde_json::from_str(&json).unwrap();
        assert_eq!(read, digest);
        assert!(serde_json::from_str::<Digest>("\"nothex\"").is_err());
        assert!(serde_json::from_str::<Digest>(&format!("\"{}\"", "a".repeat(63))).is_err());
    }
}
