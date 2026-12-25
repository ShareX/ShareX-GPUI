//! The release of GitHub: its assets, what each one is called, and the digest that says whether a download is it.
//!
//! The GitHub API lists the assets of a release with the name, the size and the SHA-256 digest of each one. The asset
//! of this system is picked by its exact name ([`asset_name`]), so **the names of the assets are a contract with every
//! ShareX that is installed**: a release whose assets are called something else cannot be installed by them. The
//! release workflow (`.github/workflows/release.yml`) names the files, and a test here holds it to these names.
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

/// The name of the asset for a system (`os` and `arch` as Rust names them), or `None` when no release holds one.
pub fn asset_name(version: &Version, os: &str, arch: &str, kind: AssetKind) -> Option<String> {
    let arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let suffix = match (kind, os) {
        (AssetKind::Installer, "windows") => "-setup.exe",
        (AssetKind::Installer, _) => return None,
        (AssetKind::Slot, "windows") => "-portable.zip",
        (AssetKind::Slot, _) => ".tar.gz",
        (AssetKind::MacOsApp, "macos") => ".zip",
        (AssetKind::MacOsApp, _) => return None,
    };
    Some(format!("ShareX-{version}-{os}-{arch}{suffix}"))
}

/// The asset of a system in the assets of a release. One that GitHub gives no digest for is refused here, before it is
/// downloaded.
pub fn select_asset<'a>(assets: &'a [Asset], version: &Version, os: &str, arch: &str, kind: AssetKind) -> Result<&'a Asset> {
    let name = asset_name(version, os, arch, kind)
        .ok_or_else(|| UpdaterError::NotForUs(format!("there is no {kind:?} asset for {os} {arch}")))?;
    let asset = assets
        .iter()
        .find(|asset| asset.name == name)
        .ok_or_else(|| UpdaterError::NotForUs(format!("the release does not hold {name}")))?;
    asset.digest()?;
    Ok(asset)
}

/// Whether the assets are the ones of a Rust release: they name their system (`ShareX-0.5.0-windows-x64-setup.exe`),
/// which the ones of the C# app do not (`ShareX-18.0.0-setup.exe`).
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
        assert_eq!(name("windows", "x86_64", AssetKind::Installer).as_deref(), Some("ShareX-0.5.0-windows-x64-setup.exe"));
        assert_eq!(name("windows", "aarch64", AssetKind::Slot).as_deref(), Some("ShareX-0.5.0-windows-arm64-portable.zip"));
        assert_eq!(name("linux", "x86_64", AssetKind::Slot).as_deref(), Some("ShareX-0.5.0-linux-x64.tar.gz"));
        assert_eq!(name("macos", "aarch64", AssetKind::MacOsApp).as_deref(), Some("ShareX-0.5.0-macos-arm64.zip"));
        assert_eq!(name("linux", "x86_64", AssetKind::Installer), None);
        assert_eq!(name("windows", "x86", AssetKind::Installer), None);

        // Installed copies ask for these names: a workflow that writes others cuts them off from updates.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let workflow = std::fs::read_to_string(root.join(".github/workflows/release.yml")).expect("the release workflow");
        for file in [
            "ShareX-${{ env.VERSION }}-windows-${{ matrix.arch }}-setup.exe",
            "ShareX-${{ env.VERSION }}-windows-${{ matrix.arch }}-portable.zip",
            "ShareX-${{ env.VERSION }}-linux-${{ matrix.arch }}.tar.gz",
            "ShareX-$VERSION-macos-$ARCH\"",
        ] {
            assert!(workflow.contains(file), "release.yml does not write {file}");
        }
    }

    #[test]
    fn the_asset_of_the_system_is_selected_by_its_exact_name() {
        let v = version("0.5.0");
        let assets = [
            asset("ShareX-0.5.0-windows-arm64-setup.exe", b"arm"),
            asset("ShareX-0.5.0-windows-x64-setup.exe.sig", b"sig"),
            asset("ShareX-0.5.0-windows-x64-setup.exe", b"x64"),
        ];
        let found = select_asset(&assets, &v, "windows", "x86_64", AssetKind::Installer).expect("the installer is there");
        assert_eq!(found, &assets[2]);
        for (version, kind) in [(&v, AssetKind::Slot), (&version("0.5.1"), AssetKind::Installer)] {
            let error = select_asset(&assets, version, "windows", "x86_64", kind).expect_err("it is not there");
            assert!(matches!(error, UpdaterError::NotForUs(_)), "{error}");
        }
    }

    #[test]
    fn an_asset_without_a_digest_is_refused() {
        let mut one = asset("ShareX-0.5.0-windows-x64-setup.exe", b"x64");
        one.sha256 = None;
        assert!(matches!(one.verify(b"x64"), Err(UpdaterError::Digest(_))));
        let error = select_asset(&[one], &version("0.5.0"), "windows", "x86_64", AssetKind::Installer).expect_err("there is no digest");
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
