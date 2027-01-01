//! Cargo.lock builds one xcap, and it is the ShareX fork. Without this, a changed version or source in Cargo.toml
//! could bring the registry crate back, and its X11 speed and Wayland window bugs, with nothing failing.

const FORK: &str = "git+https://github.com/ShareX/xcap?rev=f5756fa83630efe6772c4e426bcdcc7ab3aeec5a#f5756fa83630efe6772c4e426bcdcc7ab3aeec5a";

#[test]
fn the_only_xcap_built_is_the_sharex_fork() {
    let lock = include_str!("../../../Cargo.lock").replace("\r\n", "\n");
    let sources: Vec<&str> = lock
        .split("[[package]]")
        .filter(|package| package.lines().any(|line| line == "name = \"xcap\""))
        .map(|package| package.lines().find_map(|line| line.strip_prefix("source = \"")?.strip_suffix('"')).unwrap_or("a local path"))
        .collect();
    assert_eq!(sources, [FORK]);
}
