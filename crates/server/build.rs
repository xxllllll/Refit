//! Build script ensuring `rust-embed` (`../../web/dist`) and SQLite migrations
//! trigger incremental Cargo rebuilds whenever embedded assets change.

use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=migrations");
    println!("cargo:rerun-if-changed=../../web/dist");

    let dist_dir = Path::new("../../web/dist");
    if dist_dir.is_dir() {
        emit_dir_tree(dist_dir);
    }
}

fn emit_dir_tree(root: &Path) {
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries
            .filter_map(|res| res.ok().map(|entry| entry.path()))
            .collect();
        children.sort();

        for path in children {
            println!("cargo:rerun-if-changed={}", path.display());
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
}
