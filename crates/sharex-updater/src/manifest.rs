//! The release manifest: what a release says it is, and the checks that say whether this build may take it.
//!
//! The manifest is one JSON file (`sharex-release.json`) for one product, one repository and one channel. It lists an
//! artifact for each system (`os` and `arch`), and [`select_artifact`] picks this system's. It carries a `seq` that
//! only ever grows, so an old manifest cannot be played again, and a `version` that has to be newer than the one that
//! is running, so an old release cannot be installed over a newer one. Platform trust comes from OS code signing
//! (Authenticode on Windows, Developer ID + notarization on macOS) and package managers on Linux.
//!
//! Everything here is a pure function of its arguments: the clock is passed in, so every rule is tested.

use crate::error::{Result, UpdaterError};
use crate::version::Version;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// The product a manifest must be for.
pub const PRODUCT: &str = "sharex-rust";
/// The repository a manifest originally comes from.
pub const REPO: &str = "ShareX/ShareX-GPUI";
/// The repository future Rust releases move to once merged.
pub const TARGET_REPO: &str = "ShareX/ShareX";
/// The repositories a manifest may come from (exact match).
pub const ALLOWED_REPOS: &[&str] = &[REPO, TARGET_REPO];
/// The schema this build reads.
pub const SCHEMA: u32 = 1;
/// How far in the future a manifest may be dated before it is refused. A clock that is a little out is normal; a
/// clock that is a day out is not.
pub const MAX_FUTURE_SKEW: Duration = Duration::hours(24);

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

/// The channel a release is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// A release anyone may take.
    Stable,
    /// A pre-release: it is offered to the people who follow the pre-release channel and installed only when they
    /// ask for it.
    Prerelease,
}

/// What an artifact is: the payload of a slot, an installer, an AppImage or a macOS bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArtifactKind {
    /// A whole app tree for one system: the payload of a slot.
    #[serde(rename = "slot")]
    Slot,
    /// An installer to run.
    #[serde(rename = "installer")]
    Installer,
    /// An AppImage file.
    #[serde(rename = "appimage")]
    AppImage,
    /// A macOS app bundle.
    #[serde(rename = "macos-app")]
    MacOsApp,
}

impl ArtifactKind {
    /// The name of the kind in the manifest.
    pub fn as_str(&self) -> &'static str {
        match self {
            ArtifactKind::Slot => "slot",
            ArtifactKind::Installer => "installer",
            ArtifactKind::AppImage => "appimage",
            ArtifactKind::MacOsApp => "macos-app",
        }
    }
}

/// One file of an artifact: where it is in the archive, how big it is and what it must hash to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestFile {
    /// The path in the archive, with `/` between the folders.
    pub path: String,
    /// The digest of the file's bytes.
    pub sha256: Digest,
    /// The size of the file's bytes.
    pub size: u64,
}

/// One downloadable thing of a release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    /// The id of the artifact, for the log and for the release page.
    pub id: String,
    /// What the artifact is.
    pub kind: ArtifactKind,
    /// The system it is for (`linux`, `windows`, `macos`).
    pub os: String,
    /// The architecture it is for (`x86_64`, `aarch64`).
    pub arch: String,
    /// The name of the file to download.
    pub file: String,
    /// The size of the downloaded file.
    pub size: u64,
    /// The digest of the downloaded file.
    pub sha256: Digest,
    /// The files of the payload, one by one. A slot artifact lists them all: only these are unpacked, and each one
    /// is hashed again after it is written.
    #[serde(default)]
    pub files: Vec<ManifestFile>,
}

/// The manifest of a release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseManifest {
    /// The schema of the manifest. Only `1` is read.
    pub schema: u32,
    /// The product the release is for.
    pub product: String,
    /// The repository the release comes from.
    pub repo: String,
    /// The number of the manifest. It only ever grows, over every channel, so an old manifest cannot be played again.
    pub seq: u64,
    /// The version of the release.
    pub version: String,
    /// The channel the release is on.
    pub channel: Channel,
    /// When the manifest was written, as RFC 3339.
    pub issued_at: String,
    /// When the manifest stops being good, as RFC 3339. It is a warning and not a refusal: a computer with the wrong
    /// clock must not be left without updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// The oldest updater that understands this manifest. A newer one is refused with "update the updater first".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_updater_version: Option<String>,
    /// What can be downloaded.
    pub artifacts: Vec<Artifact>,
}

/// A manifest that passed the updater's checks (schema, product, repository, dates, and minimum updater version).
#[derive(Debug, Clone)]
pub struct ParsedManifest {
    /// The manifest itself.
    pub manifest: ReleaseManifest,
    /// When it says it expires.
    pub expires_at: Option<DateTime<Utc>>,
    /// Whether it is already past that day. A warning, not a refusal.
    pub expired: bool,
}

/// The version of the updater that is running.
///
/// It is the version of this build: the launcher may be a program of its own, and it is the launcher that tells the
/// updater which version it is.
pub fn running_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Whether `repo` is one of the repositories this build accepts manifests from.
pub fn is_allowed_repo(repo: &str) -> bool {
    ALLOWED_REPOS.contains(&repo)
}

/// Ensures the parsed manifest came from the exact repository the release was downloaded from.
pub fn check_repo(manifest: &ReleaseManifest, expected_repo: &str) -> Result<()> {
    if !is_allowed_repo(expected_repo) {
        return Err(UpdaterError::NotForUs(format!(
            "the expected repository {expected_repo:?} is not allowed"
        )));
    }
    if manifest.repo != expected_repo {
        return Err(UpdaterError::NotForUs(format!(
            "the manifest is from {}, not {expected_repo}",
            manifest.repo
        )));
    }
    Ok(())
}

/// Reads and validates a release manifest.
///
/// The version of the updater that reads the manifest is passed in and not read from the build: the manifest says the
/// oldest updater that may take it, and the launcher may be a program of its own.
pub fn parse_at(
    bytes: &[u8],
    now: DateTime<Utc>,
    updater_version: &str,
) -> Result<ParsedManifest> {
    let manifest: ReleaseManifest = serde_json::from_slice(bytes)
        .map_err(|error| UpdaterError::Manifest(format!("the manifest is not readable: {error}")))?;
    if manifest.schema != SCHEMA {
        return Err(UpdaterError::NotForUs(format!("the manifest is schema {}, this build reads schema {SCHEMA}", manifest.schema)));
    }
    if manifest.product != PRODUCT {
        return Err(UpdaterError::NotForUs(format!("the manifest is for {}, not {PRODUCT}", manifest.product)));
    }
    if !is_allowed_repo(&manifest.repo) {
        return Err(UpdaterError::NotForUs(format!(
            "the manifest is from {}, not one of {}",
            manifest.repo,
            ALLOWED_REPOS.join(", ")
        )));
    }

    let issued_at = parse_time(&manifest.issued_at)
        .ok_or_else(|| UpdaterError::Manifest(format!("the manifest is dated {:?}", manifest.issued_at)))?;
    if issued_at > now + MAX_FUTURE_SKEW {
        return Err(UpdaterError::NotForUs(format!("the manifest is dated {issued_at}, which is in the future")));
    }

    let expires_at = manifest.expires_at.as_deref().and_then(parse_time);
    let expired = expires_at.is_some_and(|expires| now > expires);

    if let Some(minimum) = manifest.min_updater_version.as_deref() {
        let Some(minimum) = Version::parse(minimum) else {
            return Err(UpdaterError::Manifest(format!("the manifest needs updater {minimum:?}, which is not a version")));
        };
        let running = Version::parse(updater_version).unwrap_or_else(|| Version::parse("0.0.0").expect("a version"));
        if minimum > running {
            return Err(UpdaterError::NotForUs(format!("this manifest needs updater {minimum}, this one is {running}: update the updater first")));
        }
    }

    Ok(ParsedManifest {
        manifest,
        expires_at,
        expired,
    })
}

/// Whether the release is for the channel the user follows.
///
/// The channel is the one the manifest names, not the flag of the release page. A stable release is offered on both
/// channels, since someone who follows the pre-releases may take it; a pre-release only on the pre-release channel.
pub fn check_channel(manifest: &ReleaseManifest, channel: Channel) -> Result<()> {
    if manifest.channel == Channel::Prerelease && channel != Channel::Prerelease {
        return Err(UpdaterError::Channel("a pre-release is not for the stable channel".into()));
    }
    Ok(())
}

/// Whether the version of the release is on the skiplist of the slots.
///
/// A version that failed to start twice is not offered again, whatever the manifest says about it.
pub fn check_not_failed(manifest: &ReleaseManifest, failed_versions: &[String]) -> Result<()> {
    if failed_versions.iter().any(|failed| failed == &manifest.version) {
        return Err(UpdaterError::Downgrade(format!(
            "the version {} failed to start and is not offered again",
            manifest.version
        )));
    }
    Ok(())
}

/// The artifact of this system and this kind.
///
/// The system comes from the build (`std::env::consts`), never from the name of the file: a file name is written by
/// whoever made the release, and the release page says what it likes. Two artifacts that fit are refused as well: the
/// updater does not guess which one was meant.
pub fn select_artifact<'a>(manifest: &'a ReleaseManifest, os: &str, arch: &str, kind: ArtifactKind) -> Result<&'a Artifact> {
    let mut found = manifest
        .artifacts
        .iter()
        .filter(|artifact| artifact.kind == kind && os_matches(&artifact.os, os) && arch_matches(&artifact.arch, arch));
    let first = found.next().ok_or_else(|| {
        UpdaterError::NotForUs(format!("the manifest holds no {} artifact for {os} {arch}", kind.as_str()))
    })?;
    if found.next().is_some() {
        return Err(UpdaterError::NotForUs(format!("the manifest holds more than one {} artifact for {os} {arch}", kind.as_str())));
    }
    Ok(first)
}

/// Whether the system of the manifest is this one.
///
/// The names of the manifest (`windows`, `linux`, `macos`) are the ones Rust uses, with the other spellings of
/// macOS and Windows accepted.
pub fn os_matches(manifest_os: &str, os: &str) -> bool {
    let manifest_os = manifest_os.trim().to_ascii_lowercase();
    let os = os.trim().to_ascii_lowercase();
    match os.as_str() {
        "macos" | "darwin" | "osx" => matches!(manifest_os.as_str(), "macos" | "darwin" | "osx" | "mac"),
        "windows" => manifest_os == "windows" || manifest_os == "win",
        "linux" => manifest_os == "linux",
        _ => manifest_os == os,
    }
}

/// Whether the architecture of the manifest is this one.
///
/// The manifest may say `x64` where Rust says `x86_64`, and `arm64` where Rust says `aarch64`: both spellings
/// name the same machine.
pub fn arch_matches(manifest_arch: &str, arch: &str) -> bool {
    let manifest_arch = manifest_arch.trim().to_ascii_lowercase();
    let arch = arch.trim().to_ascii_lowercase();
    match arch.as_str() {
        "x86_64" => matches!(manifest_arch.as_str(), "x86_64" | "x64" | "amd64"),
        "aarch64" => matches!(manifest_arch.as_str(), "aarch64" | "arm64"),
        "x86" => matches!(manifest_arch.as_str(), "x86" | "i386" | "i686"),
        "arm" => matches!(manifest_arch.as_str(), "arm" | "armv7" | "armhf"),
        _ => manifest_arch == arch,
    }
}

/// Reads an RFC 3339 time.
fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text.trim())
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::manifest_bytes;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-11T00:00:00Z").unwrap().with_timezone(&Utc)
    }

    #[test]
    fn a_valid_manifest_is_read() {
        let bytes = manifest_bytes();
        let parsed = parse_at(&bytes, now(), running_version()).expect("the manifest parses");
        assert_eq!(parsed.manifest.version, "0.3.0");
        assert_eq!(parsed.manifest.seq, 17);
        assert!(!parsed.expired);
    }

    #[test]
    fn an_unknown_field_is_refused() {
        let text = String::from_utf8(manifest_bytes()).unwrap();
        let bytes = text.replace("\"seq\": 17", "\"seq\": 17, \"extra\": 1").into_bytes();
        let error = parse_at(&bytes, now(), running_version()).expect_err("the manifest holds a field we do not know");
        assert!(matches!(error, UpdaterError::Manifest(_)), "{error}");
    }

    #[test]
    fn a_repeated_field_is_refused() {
        let text = String::from_utf8(manifest_bytes()).unwrap();
        let bytes = text.replace("\"seq\": 17", "\"seq\": 17, \"seq\": 18").into_bytes();
        let error = parse_at(&bytes, now(), running_version()).expect_err("the manifest holds the same field twice");
        assert!(matches!(error, UpdaterError::Manifest(_)), "{error}");
    }

    #[test]
    fn a_manifest_of_another_product_is_refused() {
        let text = String::from_utf8(manifest_bytes()).unwrap();
        let bytes = text.replace("\"product\": \"sharex-rust\"", "\"product\": \"sharex-csharp\"").into_bytes();
        let error = parse_at(&bytes, now(), running_version()).expect_err("the manifest is for another product");
        assert!(matches!(error, UpdaterError::NotForUs(_)), "{error}");
    }

    #[test]
    fn a_manifest_of_target_repo_is_read() {
        let text = String::from_utf8(manifest_bytes()).unwrap();
        let bytes = text
            .replace("\"repo\": \"ShareX/ShareX-GPUI\"", "\"repo\": \"ShareX/ShareX\"")
            .into_bytes();
        let parsed = parse_at(&bytes, now(), running_version()).expect("the target repo manifest parses");
        assert_eq!(parsed.manifest.repo, TARGET_REPO);
        check_repo(&parsed.manifest, TARGET_REPO).expect("matching target repo passes");
    }

    #[test]
    fn a_manifest_of_another_repo_is_refused() {
        let text = String::from_utf8(manifest_bytes()).unwrap();
        for bad_repo in ["Other/Repo", "sharex/sharex", "ShareX/ShareX-Fork", "ShareX/ShareX "] {
            let bytes = text
                .replace("\"repo\": \"ShareX/ShareX-GPUI\"", &format!("\"repo\": \"{bad_repo}\""))
                .into_bytes();
            let error = parse_at(&bytes, now(), running_version()).expect_err("the manifest is for another repo");
            assert!(matches!(error, UpdaterError::NotForUs(_)), "{bad_repo}: {error}");
        }
    }

    #[test]
    fn check_repo_refuses_cross_repo_and_disallowed_repos() {
        let gpui: ReleaseManifest = serde_json::from_slice(&manifest_bytes()).unwrap();
        check_repo(&gpui, REPO).expect("matching source repo passes");
        let error = check_repo(&gpui, TARGET_REPO).expect_err("cross-repo replay must be refused");
        assert!(matches!(error, UpdaterError::NotForUs(_)), "{error}");
        let error = check_repo(&gpui, "Other/Repo").expect_err("disallowed repo must be refused");
        assert!(matches!(error, UpdaterError::NotForUs(_)), "{error}");
        assert!(is_allowed_repo(REPO));
        assert!(is_allowed_repo(TARGET_REPO));
        assert!(!is_allowed_repo("Other/Repo"));
    }

    #[test]
    fn a_manifest_of_another_schema_is_refused() {
        let text = String::from_utf8(manifest_bytes()).unwrap();
        let bytes = text.replace("\"schema\": 1", "\"schema\": 2").into_bytes();
        let error = parse_at(&bytes, now(), running_version()).expect_err("the manifest is another schema");
        assert!(matches!(error, UpdaterError::NotForUs(_)), "{error}");
    }

    #[test]
    fn a_manifest_dated_in_the_future_is_refused() {
        let text = String::from_utf8(manifest_bytes()).unwrap();
        let bytes = text.replace("2026-12-11T00:00:00Z", "2026-12-20T00:00:00Z").into_bytes();
        let error = parse_at(&bytes, now(), running_version()).expect_err("the manifest is dated in the future");
        assert!(matches!(error, UpdaterError::NotForUs(_)), "{error}");
    }

    #[test]
    fn an_expired_manifest_is_only_a_warning() {
        let text = String::from_utf8(manifest_bytes()).unwrap();
        let bytes = text.replace("2027-06-11T00:00:00Z", "2026-01-01T00:00:00Z").into_bytes();
        let parsed = parse_at(&bytes, now(), running_version()).expect("the manifest parses");
        assert!(parsed.expired);
    }

    #[test]
    fn a_manifest_that_needs_a_newer_updater_is_refused() {
        let text = String::from_utf8(manifest_bytes()).unwrap();
        let bytes = text.replace("\"min_updater_version\": \"0.2.0\"", "\"min_updater_version\": \"99.0.0\"").into_bytes();
        let error = parse_at(&bytes, now(), running_version()).expect_err("the manifest needs a newer updater");
        assert!(matches!(error, UpdaterError::NotForUs(_)), "{error}");
    }

    #[test]
    fn a_manifest_that_needs_a_newer_updater_than_the_one_that_reads_it_is_refused() {
        let bytes = manifest_bytes();
        // The manifest needs updater 0.2.0 and the updater that reads it is 0.1.0: the version of the updater that
        // runs is passed in, so the rule is the same for every build of it.
        let error = parse_at(&bytes, now(), "0.1.0").expect_err("the manifest needs a newer updater");
        assert!(matches!(error, UpdaterError::NotForUs(_)), "{error}");
    }

    #[test]
    fn a_version_that_failed_to_start_is_not_offered_again() {
        let manifest: ReleaseManifest = serde_json::from_slice(&manifest_bytes()).unwrap();
        let error = check_not_failed(&manifest, &["0.3.0".to_string()]).expect_err("the version is on the skiplist");
        assert!(matches!(error, UpdaterError::Downgrade(_)), "{error}");
        check_not_failed(&manifest, &["0.2.0".to_string()]).expect("another version failed");
    }

    #[test]
    fn a_pre_release_is_only_for_the_pre_release_channel() {
        let text = String::from_utf8(manifest_bytes()).unwrap();
        let manifest = text.replace("\"channel\": \"stable\"", "\"channel\": \"prerelease\"").into_bytes();
        let manifest: ReleaseManifest = serde_json::from_slice(&manifest).unwrap();
        let error = check_channel(&manifest, Channel::Stable).expect_err("a pre-release is not for the stable channel");
        assert!(matches!(error, UpdaterError::Channel(_)), "{error}");
        check_channel(&manifest, Channel::Prerelease).expect("the user follows the pre-releases");
    }

    #[test]
    fn the_artifact_is_chosen_by_the_system_and_not_by_the_name() {
        let manifest: ReleaseManifest = serde_json::from_slice(&manifest_bytes()).unwrap();
        // The file of the Linux slot is named after Windows and the file of the Windows slot after Linux: the
        // system of the manifest decides, the name of the file is nothing.
        let artifact = select_artifact(&manifest, "linux", "x86_64", ArtifactKind::Slot).expect("the linux slot is there");
        assert_eq!(artifact.id, "linux-x64-slot");
        assert!(artifact.file.contains("windows"), "the name of the file says something else");
        let artifact = select_artifact(&manifest, "windows", "x86_64", ArtifactKind::Slot).expect("the windows slot is there");
        assert_eq!(artifact.id, "windows-x64-slot");
        assert!(artifact.file.contains("linux"), "the name of the file says something else");
        // The installer of the manifest is for Windows alone.
        assert!(select_artifact(&manifest, "linux", "x86_64", ArtifactKind::Installer).is_err());
    }

    #[test]
    fn two_artifacts_for_one_system_are_refused() {
        let mut manifest = manifest_bytes();
        let text = String::from_utf8(manifest.clone()).unwrap();
        let extra = r#"{ "id": "linux-x64-slot-2", "kind": "slot", "os": "linux", "arch": "x64", "file": "b.zip", "size": 1, "sha256": "0000000000000000000000000000000000000000000000000000000000000000" },"#;
        manifest = text.replace("\"artifacts\": [", &format!("\"artifacts\": [{extra}")).into_bytes();
        let manifest: ReleaseManifest = serde_json::from_slice(&manifest).unwrap();
        let error = select_artifact(&manifest, "linux", "x86_64", ArtifactKind::Slot).expect_err("two artifacts fit");
        assert!(matches!(error, UpdaterError::NotForUs(_)), "{error}");
    }

    #[test]
    fn the_system_names_are_the_ones_rust_uses() {
        assert!(os_matches("macos", "macos"));
        assert!(os_matches("macos", "darwin"));
        assert!(!os_matches("windows", "linux"));
        assert!(arch_matches("x64", "x86_64"));
        assert!(arch_matches("x86_64", "x86_64"));
        assert!(arch_matches("arm64", "aarch64"));
        assert!(!arch_matches("x64", "aarch64"));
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
