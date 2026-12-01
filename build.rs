//! Embeds the user docs: `docs/` without `docs/dev/` and `docs/internals/`, as a table of
//! (relative path, bytes) that `src/cli/help_docs.rs` writes out for `-h` to point at.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const NOT_SHIPPED: &[&str] = &["dev", "internals"];

fn main() {
    println!("cargo:rerun-if-changed=docs");
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("docs");
    let mut files = Vec::new();
    collect(&root, &root, &mut files);
    files.sort();
    let mut table = String::from("pub const FILES: &[(&str, &[u8])] = &[\n");
    for (relative, absolute) in files {
        writeln!(
            table,
            "    ({relative:?}, include_bytes!({:?})),",
            absolute.display().to_string()
        )
        .unwrap();
    }
    table.push_str("];\n");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("shipped_docs.rs");
    std::fs::write(out, table).unwrap();
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let relative = path.strip_prefix(root).unwrap();
        if path.is_dir() {
            if dir == root && NOT_SHIPPED.iter().any(|skip| relative == Path::new(skip)) {
                continue;
            }
            collect(root, &path, files);
        } else if path.extension().is_some_and(|ext| ext == "md") {
            let relative = relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            files.push((relative, path));
        }
    }
}
