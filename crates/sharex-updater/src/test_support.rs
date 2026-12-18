//! For tests only, of this crate and of the app: folders the updater takes as slot roots.

use std::path::Path;

/// Makes the folder at `path` the user's alone, as a slot root must be.
///
/// On Windows a new folder takes the access list of the folder it is made in, and the temporary folder of a profile
/// can give another account the right to write (a sandbox account given Modify on it): the updater then rightly
/// refuses every folder of the tests as one others may write. The folder gets an access list of its own instead, the
/// user's full control and nothing handed down. On Unix a new folder is already the user's (the umask takes write
/// away from the others).
pub fn make_private(path: &Path) {
    #[cfg(windows)]
    {
        let sid = crate::sys::current_user_sid().expect("the user's account is read");
        let windows = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
        let status = std::process::Command::new(windows.join("System32").join("icacls.exe"))
            .arg(path)
            .args(["/inheritance:r", "/grant:r", &format!("*{sid}:(OI)(CI)F")])
            .stdout(std::process::Stdio::null())
            .status()
            .expect("icacls runs");
        assert!(status.success(), "the access list of {} is not set", path.display());
    }
    #[cfg(not(windows))]
    let _ = path;
}
