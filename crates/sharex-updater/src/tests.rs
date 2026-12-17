//! The fixtures the tests share: a key to sign with, a keyring that holds it and a manifest to sign.

use crate::keys::ReleaseKey;
use ed25519_dalek::{Signer, SigningKey};

/// The seed of the key the tests sign with. It is a test key and it signs nothing outside the tests.
pub const TEST_SEED: [u8; 32] = [
    7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7,
];

/// The id the test keyring gives the test key.
pub const TEST_KEY_ID: &str = "sharex-release-2026-01";

/// The signing key of the tests.
pub fn test_signing_key() -> SigningKey {
    SigningKey::from_bytes(&TEST_SEED)
}

/// The keyring of the tests: the test key under the id the manifests name.
pub fn test_keyring() -> Vec<ReleaseKey> {
    vec![ReleaseKey {
        id: TEST_KEY_ID,
        key: test_signing_key().verifying_key().to_bytes(),
        valid_until: Some("2028-01-01"),
    }]
}

/// The keyring of the tests with the key under another id, to check that a key this build does not know is refused.
pub fn test_keyring_with_id(id: &'static str) -> Vec<ReleaseKey> {
    vec![ReleaseKey {
        id,
        key: test_signing_key().verifying_key().to_bytes(),
        valid_until: Some("2028-01-01"),
    }]
}

/// Signs bytes with the test key.
pub fn sign(bytes: &[u8]) -> Vec<u8> {
    test_signing_key().sign(bytes).to_bytes().to_vec()
}

/// Signs bytes with the test key and returns the bytes and the signature.
pub fn signed(bytes: &[u8]) -> (Vec<u8>, Vec<u8>) {
    (bytes.to_vec(), sign(bytes))
}

/// A manifest as the release page would serve it.
///
/// The names of the files are on purpose the wrong way round: the artifact of a system is chosen by the system it
/// names, never by the name of its file.
pub fn manifest_bytes() -> Vec<u8> {
    let json = r#"{
  "schema": 1,
  "product": "sharex-rust",
  "repo": "ShareX/ShareX-GPUI",
  "key_id": "sharex-release-2026-01",
  "seq": 17,
  "version": "0.3.0",
  "channel": "stable",
  "issued_at": "2026-12-11T00:00:00Z",
  "expires_at": "2027-06-11T00:00:00Z",
  "min_updater_version": "0.2.0",
  "artifacts": [
    {
      "id": "linux-x64-slot",
      "kind": "slot",
      "os": "linux",
      "arch": "x64",
      "file": "ShareX-0.3.0-windows-x64-slot.tar.gz",
      "size": 1234,
      "sha256": "1111111111111111111111111111111111111111111111111111111111111111",
      "files": [
        { "path": "sharex", "sha256": "2222222222222222222222222222222222222222222222222222222222222222", "size": 10 },
        { "path": "Models/model.onnx", "sha256": "3333333333333333333333333333333333333333333333333333333333333333", "size": 20 }
      ]
    },
    {
      "id": "windows-x64-slot",
      "kind": "slot",
      "os": "windows",
      "arch": "x64",
      "file": "ShareX-0.3.0-linux-x64-slot.zip",
      "size": 4321,
      "sha256": "4444444444444444444444444444444444444444444444444444444444444444",
      "files": [
        { "path": "sharex.exe", "sha256": "5555555555555555555555555555555555555555555555555555555555555555", "size": 30 }
      ]
    },
    {
      "id": "windows-x64-setup",
      "kind": "installer",
      "os": "windows",
      "arch": "x64",
      "file": "ShareX-0.3.0-setup-x64.exe",
      "size": 9999,
      "sha256": "6666666666666666666666666666666666666666666666666666666666666666"
    }
  ]
}"#;
    json.as_bytes().to_vec()
}
