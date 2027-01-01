use std::{collections::HashSet, env, fs, path::PathBuf};

fn main() {
    // Single source of IDs, collection keys, original and preview names.
    // No images are decoded by the shell at startup.
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let catalog = root.join("../src/wallpaper-catalog.tsv");
    println!("cargo:rerun-if-changed={}", catalog.display());
    let manifest = fs::read_to_string(&catalog).expect("wallpaper catalog");
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    let mut rows = String::from("static CATALOG: &[Wallpaper] = &[\n");
    for line in manifest.lines().filter(|line| !line.trim().is_empty() && !line.starts_with('#')) {
        let columns: Vec<_> = line.split('\t').collect();
        assert_eq!(columns.len(), 4, "invalid wallpaper row: {line}");
        let id: u8 = columns[0].parse().expect("wallpaper ID");
        assert!(id > 0 && ids.insert(id), "duplicate or zero wallpaper ID");
        assert!(!columns[1].trim().is_empty() && columns[1] != "all" && !columns[3].trim().is_empty(), "empty collection or title");
        let name = columns[2];
        assert!(name.ends_with(".jpg") && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) && names.insert(name), "unsafe or duplicate wallpaper filename");
        let image = root.join("../wallpapers").join(name);
        let preview = root.join("../src/assets/wallpapers").join(name);
        assert!(image.is_file() && preview.is_file(), "missing original or thumbnail: {name}");
        println!("cargo:rerun-if-changed={}", image.display());
        println!("cargo:rerun-if-changed={}", preview.display());
        rows.push_str(&format!("Wallpaper {{ id: {id}, name: {name:?}, bytes: include_bytes!({:?}) }},\n", image.to_string_lossy()));
    }
    rows.push_str("];\n");
    fs::write(PathBuf::from(env::var_os("OUT_DIR").expect("out dir")).join("wallpaper_catalog.rs"), rows).expect("generated catalog");
    tauri_build::build();
}
