//! Embeds the C++ app's translation catalogs (`src/i18n/<language>.json`),
//! the one source for both apps' strings.

use std::path::Path;

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/i18n");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut entries: Vec<_> = std::fs::read_dir(&dir)
        .expect("src/i18n exists")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    entries.sort();
    let mut code = String::from("/// The catalogs, by language code.\npub const CATALOGS: &[(&str, &str)] = &[\n");
    for path in entries {
        println!("cargo:rerun-if-changed={}", path.display());
        let code_name = path.file_stem().and_then(|s| s.to_str()).expect("a UTF-8 file name");
        let absolute = path.canonicalize().expect("the catalog's path");
        code.push_str(&format!("    ({code_name:?}, include_str!({:?})),\n", absolute.display().to_string()));
    }
    code.push_str("];\n");
    let out = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("catalogs.rs");
    std::fs::write(out, code).expect("catalogs.rs is written");
}
