//! Puts the Independent JPEG Group's notice in `Licenses/` beside the executables, where the packaging scripts ship it
//! with ONNX Runtime's. The JPEG writer (`src/image_converter/jpeg.rs`) adapts libjpeg-turbo's code, and the IJG
//! licence asks that a program built from it say so in its documentation (#1342; the other crates' notices are #1354).

use std::fs;
use std::path::Path;

include!("../profile_dirs.rs");

const README: &str = "src/image_converter/README.ijg";

fn main() {
    println!("cargo:rerun-if-changed={README}");
    println!("cargo:rerun-if-changed=build.rs");
    // Every failure stops the build: a build whose notice is missing or cut short must not reach a package.
    let profile_dirs = profile_dirs();
    assert!(!profile_dirs.is_empty(), "no target folder found for Licenses/libjpeg-turbo_license.txt");
    let readme = fs::read_to_string(README).unwrap_or_else(|e| panic!("could not read {README}: {e}"));
    let notice = format!(
        "ShareX's JPEG writer is based in part on the work of the Independent JPEG Group.\n\nIt adapts code from \
         libjpeg-turbo (https://libjpeg-turbo.org), used under the IJG licence in libjpeg-turbo's README.ijg below.\n\n\
         {readme}"
    );
    for profile_dir in profile_dirs {
        write_notice(&notice, &profile_dir);
    }
}

fn write_notice(notice: &str, profile_dir: &Path) {
    let target = profile_dir.join("Licenses").join("libjpeg-turbo_license.txt");
    // Written again when the copy is deleted.
    println!("cargo:rerun-if-changed={}", target.display());
    // Written only when it changes, so the folder's other files and timestamps stay as they are.
    if fs::read_to_string(&target).ok().as_deref() == Some(notice) {
        return;
    }
    // Written beside it and moved into place, so a failed write never leaves a cut-short notice beside binaries from
    // an earlier build. Not in OUT_DIR, which may be on another drive than the target folder.
    let staged = target.with_extension("tmp");
    if let Err(e) = fs::create_dir_all(profile_dir.join("Licenses"))
        .and_then(|()| fs::write(&staged, notice))
        .and_then(|()| fs::rename(&staged, &target))
    {
        panic!("could not write {}: {e}", target.display());
    }
    date_before_this_run(&target);
}
