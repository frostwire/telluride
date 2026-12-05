//! Generates the extractor registry.
//!
//! Every `src/extractor/<name>.rs` (or `<name>/mod.rs`) except `generic` and
//! `mod` is declared as a module and registered, alphabetically, ahead of
//! `generic::Generic`. Each such module must export
//! `pub static EXTRACTOR: <Type> = <Type>;` where `<Type>: Extractor`.
//! Adding a site is therefore one new file: no shared list to edit.

use std::fs;
use std::path::Path;

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/extractor");
    println!("cargo:rerun-if-changed={}", dir.display());
    // The generated registry holds absolute paths. Cargo shares build-script output between this
    // checkout and the unpacked copy `cargo package` verifies, so rerun when the directory differs.
    println!("cargo:rerun-if-env-changed=CARGO_MANIFEST_DIR");
    println!("cargo:rerun-if-changed=build.rs");
    let mut names: Vec<String> = fs::read_dir(&dir)
        .expect("src/extractor exists")
        .filter_map(Result::ok)
        .filter_map(|e| {
            let path = e.path();
            let name = path.file_stem()?.to_string_lossy().into_owned();
            let is_module =
                path.extension().is_some_and(|x| x == "rs") || path.join("mod.rs").is_file();
            (is_module && name != "mod" && name != "generic").then_some(name)
        })
        .collect();
    names.sort();
    names.dedup();

    let mut out = String::new();
    for n in &names {
        let file = dir.join(format!("{n}.rs"));
        let path = if file.is_file() {
            file
        } else {
            dir.join(n).join("mod.rs")
        };
        out.push_str(&format!(
            "#[doc(hidden)]\n#[path = {:?}]\npub mod {n};\n",
            path.display().to_string()
        ));
    }
    out.push_str(
        "\n/// Every extractor, most specific first; `Generic` accepts everything and is last.\n",
    );
    out.push_str("pub static REGISTRY: &[&dyn Extractor] = &[\n");
    for n in &names {
        out.push_str(&format!("    &{n}::EXTRACTOR,\n"));
    }
    out.push_str("    &generic::Generic,\n];\n");
    let target = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR set")).join("registry.rs");
    fs::write(target, out).expect("write registry");
}
