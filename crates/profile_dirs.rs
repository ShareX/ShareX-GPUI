// Included by the build scripts that put files next to the executables.

/// The profile folders such files go in: the build directory's, where the test binaries run, and the target
/// directory's, where Cargo puts the executables, when the build directory is somewhere else (the huacnlee/cargo fork
/// always builds in `~/.cargo/targets` and puts only the executables in `./target`).
pub fn profile_dirs() -> Vec<std::path::PathBuf> {
    let Some(out_dir) = std::env::var_os("OUT_DIR") else {
        return Vec::new();
    };
    let Some(build) = build_profile_dir(std::path::Path::new(&out_dir)) else {
        return Vec::new();
    };
    let target = target_profile_dirs(&build);
    std::iter::once(build).chain(target).collect()
}

/// `<build-dir>/<profile>`. OUT_DIR is `<build-dir>/<profile>/build/<pkg>-<hash>/out`,
/// `<build-dir>/<profile>/build/<pkg>/<hash>/out` with Cargo's newer build directory layout, or
/// `<build-dir>/<profile>/build/<pkg>/<hash>/build/script/out` with a layout that keeps a script's output under
/// `build/script` in its unit's folder.
fn build_profile_dir(out_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let parent = out_dir.parent()?;
    let unit = if parent.file_name().is_some_and(|n| n == "script")
        && parent.parent().and_then(std::path::Path::file_name).is_some_and(|n| n == "build")
    {
        parent.parent()?.parent()?
    } else {
        parent
    };
    unit.ancestors()
        .find(|a| a.file_name().is_some_and(|n| n == "build"))
        .and_then(std::path::Path::parent)
        .map(std::path::Path::to_path_buf)
}

/// `<target-dir>/[<triple>/]<profile>` when the build directory is not the target directory. Build scripts are not told
/// where the target directory is, so it is `target` in the workspace, and `CARGO_TARGET_DIR` when that is set and
/// there (the fork ignores it). Nothing is added when the build directory is already one of them.
fn target_profile_dirs(build_profile: &std::path::Path) -> Vec<std::path::PathBuf> {
    println!("cargo:rerun-if-env-changed=CARGO_TARGET_DIR");
    let set = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_absolute());
    let workspace = workspace_root().map(|root| root.join("target"));
    if [&set, &workspace].into_iter().flatten().any(|dir| build_profile.starts_with(dir)) {
        return Vec::new();
    }
    let (Some(profile), Ok(triple)) = (build_profile.file_name(), std::env::var("TARGET")) else {
        return Vec::new();
    };
    let cross = build_profile
        .parent()
        .and_then(std::path::Path::file_name)
        .is_some_and(|n| n == triple.as_str());
    // The fork's build directories are `~/.cargo/targets/<name>-<hash>`.
    let forked = build_profile.ancestors().any(|dir| dir.ends_with(".cargo/targets"));
    set.filter(|dir| dir.is_dir())
        .into_iter()
        .chain(workspace)
        .map(|dir| if cross { dir.join(&triple).join(profile) } else { dir.join(profile) })
        // The scripts run before Cargo puts the executables there, so with the fork the folder may not be there yet.
        // With a target directory set elsewhere in Cargo's configuration, no `target` folder is made in the workspace.
        .filter(|dir| dir.is_dir() || (forked && std::fs::create_dir_all(dir).is_ok()))
        .collect()
}

/// Dates a file that a build script writes and watches to when the script was compiled. Cargo runs a script again when a
/// file it watches is newer than the script's last start, and one the script has just written always is: the next Cargo
/// command would build every package above the script's again. A copy that is deleted or changed later still runs the
/// script. When the date can't be set, only that extra build is left.
#[allow(dead_code)] // Not every script that includes this file writes with a new date.
fn date_before_this_run(path: &std::path::Path) {
    let compiled = std::env::current_exe().and_then(std::fs::metadata).and_then(|exe| exe.modified());
    if let Ok(compiled) = compiled {
        let _ = std::fs::File::options().write(true).open(path).and_then(|file| file.set_modified(compiled));
    }
}

/// The nearest folder above the package whose `Cargo.toml` declares a workspace.
fn workspace_root() -> Option<std::path::PathBuf> {
    let manifest_dir = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR")?);
    manifest_dir
        .ancestors()
        .find(|dir| {
            std::fs::read_to_string(dir.join("Cargo.toml"))
                .is_ok_and(|toml| toml.lines().any(|l| l.trim() == "[workspace]"))
        })
        .map(std::path::Path::to_path_buf)
}
