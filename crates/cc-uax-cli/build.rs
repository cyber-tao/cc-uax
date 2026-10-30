use std::path::{Path, PathBuf};
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn watch(path: &Path) {
    if path.exists() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

fn git_path(name: &str) -> Option<PathBuf> {
    git(&["rev-parse", "--git-path", name]).map(PathBuf::from)
}

fn watch_reference(path: &Path) {
    let mut existing = path;
    while !existing.exists() {
        let Some(parent) = existing.parent() else {
            return;
        };
        existing = parent;
    }
    // Packed branches have no loose file yet; its creation must invalidate Cargo's cache.
    watch(existing);
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let revision = git(&["rev-parse", "--short=12", "HEAD"])
        .filter(|revision| !revision.is_empty())
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=CC_UAX_GIT_REVISION={revision}");

    let Some(head) = git_path("HEAD") else {
        return;
    };
    watch(&head);
    if let Some(packed_refs) = git_path("packed-refs") {
        watch(&packed_refs);
    }
    if let Some(reference) = std::fs::read_to_string(&head).ok().and_then(|text| {
        text.strip_prefix("ref: ")
            .map(|name| name.trim().to_owned())
    }) && let Some(reference_path) = git_path(&reference)
    {
        watch_reference(&reference_path);
    }
}
