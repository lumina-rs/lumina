//! Keeps the examples honest about text sizes.
//!
//! Spacing and radius literals no longer typecheck, so a bare pixel size on
//! text is the one measured value an example can still reach for. Every
//! file that does so is named in `tests/font_size_allowlist.txt` with its
//! reason, so a new one is a review decision rather than a habit copied
//! from the nearest demo.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const ALLOWLIST: &str = "tests/font_size_allowlist.txt";
const NEEDLE: &str = "font_size(";

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .expect("under the crate root")
        .to_string_lossy()
        .replace('\\', "/")
}

fn allowlisted(root: &Path) -> BTreeSet<String> {
    let text = fs::read_to_string(root.join(ALLOWLIST)).expect("allowlist");
    text.lines()
        .map(|line| line.split('#').next().unwrap_or("").trim())
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect()
}

#[test]
fn font_size_in_examples_is_allowlisted() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let allowlist = allowlisted(root);
    for entry in &allowlist {
        assert!(
            root.join(entry).is_file(),
            "{ALLOWLIST} names {entry}, which does not exist"
        );
    }

    let mut files = Vec::new();
    rust_files(&root.join("examples"), &mut files);
    files.sort();

    let mut unsanctioned = Vec::new();
    let mut sanctioned = BTreeSet::new();
    for file in &files {
        let source = fs::read_to_string(file).expect("example source");
        let lines: Vec<usize> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| line.contains(NEEDLE))
            .map(|(i, _)| i + 1)
            .collect();
        if lines.is_empty() {
            continue;
        }
        let path = relative(root, file);
        if allowlist.contains(&path) {
            sanctioned.insert(path);
        } else {
            unsanctioned.push(format!("  {path}: lines {lines:?}"));
        }
    }

    assert!(
        unsanctioned.is_empty(),
        "`{NEEDLE}` outside the allowlist:\n{}\n\
         Ask for a tier (`.text_tier(TextTier::…)`) instead; if the size is \
         glyph geometry or a specimen, add the file to {ALLOWLIST} with the reason.",
        unsanctioned.join("\n")
    );

    let stale: Vec<&String> = allowlist.difference(&sanctioned).collect();
    assert!(
        stale.is_empty(),
        "{ALLOWLIST} names files that no longer call `{NEEDLE}`: {stale:?}"
    );
}
