//! The fixtures the tests share: a release manifest as the release page would serve it.

/// A manifest as the release page would serve it.
///
/// The names of the files are on purpose the wrong way round: the artifact of a system is chosen by the system it
/// names, never by the name of its file.
pub fn manifest_bytes() -> Vec<u8> {
    let json = r#"{
  "schema": 1,
  "product": "sharex-rust",
  "repo": "ShareX/ShareX-GPUI",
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
      "file": "ShareX-0.3.0-windows-x64-setup.exe",
      "size": 9999,
      "sha256": "6666666666666666666666666666666666666666666666666666666666666666"
    }
  ]
}"#;
    json.as_bytes().to_vec()
}
