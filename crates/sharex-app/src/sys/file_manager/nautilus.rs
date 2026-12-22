//! Nautilus script (`~/.local/share/nautilus/scripts/<menu text>`): Nautilus passes the selected local files as
//! arguments, and shows the file name in its Scripts submenu.

use super::{header, sh_quote, Action};
use std::path::Path;

pub fn file_name(label: &str) -> String {
    let name: String = label.chars().map(|c| if matches!(c, '/' | '\0') { '-' } else { c }).collect();
    if name.trim().is_empty() { "ShareX".into() } else { name }
}

pub fn build(exe: &Path, action: Action) -> String {
    let exe = sh_quote(&exe.to_string_lossy());
    // Nautilus passes the selection relative to its working folder. Every argument becomes an absolute path first, so
    // a file named `-silent.png` is a path and not a switch (ShareX has no `--` that ends the switches).
    let absolutize = "[ \"$#\" -ge 1 ] || exit 0\nfor f; do\n  case $f in /*) ;; *) f=\"$PWD/$f\" ;; esac\n  set -- \"$@\" \"$f\"\n  shift\ndone\n";
    let command = match action {
        Action::Upload => format!("exec {exe} \"$@\"\n"),
        Action::EditImage => format!("exec {exe} -ImageEditor \"$1\"\n"),
    };
    format!("#!/bin/sh\n{}{absolutize}{command}", header(&[action]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_upload_script_makes_every_argument_an_absolute_path() {
        assert_eq!(
            build(Path::new("/opt/Share X/sharex"), Action::Upload),
            "#!/bin/sh\n# Created by ShareX\n# ShareX-Action: upload\n[ \"$#\" -ge 1 ] || exit 0\nfor f; do\n  case $f in /*) ;; *) f=\"$PWD/$f\" ;; esac\n  set -- \"$@\" \"$f\"\n  shift\ndone\nexec '/opt/Share X/sharex' \"$@\"\n"
        );
    }

    #[test]
    fn the_image_editor_script_passes_the_first_file_and_quotes_the_executable() {
        let text = build(Path::new("/home/it's me/sharex"), Action::EditImage);
        assert!(text.ends_with("exec '/home/it'\\''s me/sharex' -ImageEditor \"$1\"\n"), "{text}");
    }

    /// Runs the script with `sh` and a stand-in executable that prints its arguments, one per line.
    #[cfg(unix)]
    fn run(action: Action, cwd: &Path, args: &[&str]) -> Vec<String> {
        use std::os::unix::fs::PermissionsExt;
        let dir = cwd.join("bin dir");
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("sharex");
        std::fs::write(&fake, "#!/bin/sh\nfor a; do printf '%s\\n' \"$a\"; done\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let script = cwd.join("script.sh");
        std::fs::write(&script, build(&fake, action)).unwrap();
        let out = std::process::Command::new("sh").arg(&script).args(args).current_dir(cwd).output().unwrap();
        String::from_utf8(out.stdout).unwrap().lines().map(String::from).collect()
    }

    #[cfg(unix)]
    #[test]
    fn a_file_named_like_a_switch_or_with_spaces_reaches_the_executable_as_an_absolute_path() {
        let cwd = sharex_test_support::temp_dir("nautilus script");
        // The shell's `$PWD` has links resolved (macOS's temp folder is under the `/var` link).
        let cwd = cwd.canonicalize().unwrap();
        let c = cwd.display().to_string();
        let got = run(Action::Upload, &cwd, &["-silent.png", "my shot.png", "/abs/-x.png"]);
        assert_eq!(got, vec![format!("{c}/-silent.png"), format!("{c}/my shot.png"), "/abs/-x.png".to_string()]);
        let got = run(Action::EditImage, &cwd, &["-silent.png", "other.png"]);
        assert_eq!(got, vec!["-ImageEditor".to_string(), format!("{c}/-silent.png")]);
        assert!(run(Action::Upload, &cwd, &[]).is_empty());
        let _ = std::fs::remove_dir_all(&cwd);
    }

    #[test]
    fn the_script_name_is_the_menu_text_without_slashes() {
        assert_eq!(file_name("Upload with ShareX"), "Upload with ShareX");
        assert_eq!(file_name("A/B"), "A-B");
        assert_eq!(file_name(" "), "ShareX");
    }
}
