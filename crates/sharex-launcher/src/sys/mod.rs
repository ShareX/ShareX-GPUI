//! What the launcher needs from the system: how a program is started, and where the slots are.
//!
//! Everything that is different between Windows, Linux and macOS lives here and nowhere else.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
mod platform {
    pub use super::unix::*;
}

#[cfg(windows)]
mod platform {
    pub use super::windows::*;
}

use sharex_updater::error::Result;
use sharex_updater::sys::AuthenticodeSigner;
use std::path::{Path, PathBuf};

/// Narrows the folders a DLL may be loaded from.
///
/// On Windows the search path of the DLLs is the folder of the program and the folders of the PATH, and either
/// of them may hold a program that is not ours. The call is made before anything else happens, so that only
/// the programs of the system and the ones next to the program itself may be loaded. The other systems have no
/// such call and do nothing.
pub fn restrict_dll_search_path() {
    platform::restrict_dll_search_path();
}

/// Starts a program, waits for it and gives the code it ended with.
pub fn run(program: &Path, arguments: &[String], folder: &Path, environment: &[(String, String)]) -> Result<i32> {
    platform::run(program, arguments, folder, environment)
}

/// The root of the slots, when it is not next to the launcher.
pub fn default_slot_root(launcher: &Path) -> Option<PathBuf> {
    platform::default_slot_root(launcher)
}

/// Checks that the program of a slot is signed like the launcher.
///
/// On Windows a launcher that carries a valid Authenticode signature starts only a program whose signature is valid
/// too and was made by the same publisher: the subject and the issuer of the two certificates are the same. A
/// launcher without a signature is a build of a developer and starts what it is given, as before. The other systems
/// have no such signature and check nothing here.
pub fn check_signed_like_launcher(launcher: &Path, program: &Path) -> Result<()> {
    platform::check_signed_like_launcher(launcher, program)
}

/// The rule of the signer, given who signed the launcher and the program.
///
/// The certificate itself is not pinned: the launcher is installed once and outlives the certificate it was signed
/// with, and a renewed certificate keeps the name of the publisher and of its authority but not its key.
#[cfg_attr(not(windows), allow(dead_code))]
fn require_same_signer(
    program: &Path,
    launcher_signer: Option<&AuthenticodeSigner>,
    program_signer: Option<&AuthenticodeSigner>,
) -> Result<()> {
    sharex_updater::sys::require_same_signer(program, "the launcher", launcher_signer, program_signer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signer(subject: &str, issuer: &str) -> AuthenticodeSigner {
        AuthenticodeSigner {
            subject: subject.to_string(),
            issuer: issuer.to_string(),
        }
    }

    #[test]
    fn a_signed_launcher_starts_only_a_program_of_the_same_publisher() {
        let program = Path::new("slot_a/sharex.exe");
        let publisher = signer("CN=ShareX, O=ShareX", "CN=Code Signing CA, O=Authority");

        // A renewed certificate of the same publisher from the same authority is the same signer: its key is not
        // part of the rule.
        let renewed = signer("CN=ShareX, O=ShareX", "CN=Code Signing CA, O=Authority");
        assert!(require_same_signer(program, Some(&publisher), Some(&renewed)).is_ok());

        let other = signer("CN=Somebody, O=Somebody", "CN=Code Signing CA, O=Authority");
        let error = require_same_signer(program, Some(&publisher), Some(&other)).expect_err("another publisher");
        assert!(error.to_string().contains("like the launcher"), "{error}");

        let other_authority = signer("CN=ShareX, O=ShareX", "CN=Another CA, O=Elsewhere");
        assert!(require_same_signer(program, Some(&publisher), Some(&other_authority)).is_err());

        let error = require_same_signer(program, Some(&publisher), None).expect_err("an unsigned program");
        assert!(error.to_string().contains("is not signed"), "{error}");
    }

    #[test]
    fn a_launcher_that_is_not_signed_starts_what_it_is_given() {
        let program = Path::new("slot_a/sharex.exe");
        assert!(require_same_signer(program, None, None).is_ok());
        assert!(require_same_signer(program, None, Some(&signer("CN=Somebody", "CN=Somebody"))).is_ok());
    }
}
