//! macOS app bundles: the executable sits in `ShareX.app/Contents/MacOS`, a folder that belongs to the signed
//! bundle and, on the default case-insensitive file system, already holds the `sharex` executable under the name
//! portable mode wants for its `ShareX` folder.

use std::path::{Path, PathBuf};

/// The folder that holds the `.app` bundle when `folder` is a bundle's `Contents/MacOS`, otherwise `None`.
pub(super) fn app_bundle_parent(folder: &Path) -> Option<PathBuf> {
    let contents = folder.parent()?;
    let bundle = contents.parent()?;
    let is_bundle = folder.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension()?.eq_ignore_ascii_case("app");
    is_bundle.then(|| bundle.parent().map(Path::to_path_buf)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_executable_folder_maps_to_the_folder_holding_the_bundle() {
        assert_eq!(
            app_bundle_parent(Path::new("/Users/me/Apps/ShareX.app/Contents/MacOS")),
            Some(PathBuf::from("/Users/me/Apps"))
        );
        assert_eq!(
            app_bundle_parent(Path::new("/Volumes/USB/ShareX.APP/Contents/MacOS")),
            Some(PathBuf::from("/Volumes/USB"))
        );
    }

    #[test]
    fn a_plain_folder_is_not_a_bundle() {
        assert_eq!(app_bundle_parent(Path::new("/Users/me/ShareX-GPUI/target/debug")), None);
        assert_eq!(app_bundle_parent(Path::new("/Users/me/ShareX/Contents/MacOS")), None);
        assert_eq!(app_bundle_parent(Path::new("/Users/me/ShareX.app/Contents/Resources")), None);
        assert_eq!(app_bundle_parent(Path::new("/MacOS")), None);
    }
}
