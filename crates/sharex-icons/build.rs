//! Embeds every SVG under `icons/` (the three icon packs and the language flags) and generates a sorted lookup table.

use std::{env, fs, path::Path};

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("icons");
    println!("cargo:rerun-if-changed={}", root.display());

    let mut entries = Vec::new();
    for pack in ["modern", "vivid", "legacy", "flags"] {
        let dir = root.join(pack);
        for entry in fs::read_dir(&dir).expect("icon pack folder") {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "svg") {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                entries.push((format!("{pack}/{name}"), path));
            }
        }
    }
    entries.sort();

    let mut out = String::from("pub(crate) static ICON_FILES: &[(&str, &[u8])] = &[\n");
    for (key, path) in &entries {
        out.push_str(&format!(
            "    ({key:?}, include_bytes!({:?})),\n",
            path.to_string_lossy()
        ));
    }
    out.push_str("];\n");

    let dest = Path::new(&env::var("OUT_DIR").unwrap()).join("icon_files.rs");
    fs::write(dest, out).unwrap();
}
