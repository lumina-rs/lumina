//! Compares the renders two test runs collected, image by image, and writes a
//! page showing every scene the second run changed.
//!
//! Usage: `review-renders <review dir>`
//!
//! `<review dir>/base` and `<review dir>/head` each hold one run's renders,
//! written by tests that collect them with `lumina::testing::capture` while
//! `LUMINA_RENDER_DIR` is set: lumina's visual tests, or the tests of a crate
//! built on lumina. Both runs render on one machine, so an unchanged scene is
//! byte-identical and any difference at all counts. The page is
//! `<review dir>/index.html`, with diff images under `<review dir>/diff`;
//! `scripts/review_renders.sh` drives the whole review.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// What happened to one scene between the two runs.
enum Change {
    /// Same size, different pixels.
    Moved {
        /// Pixels where any channel differs
        pixels: usize,
        /// Pixels in the scene
        total: usize,
        /// Largest per-channel difference, in levels
        max: u8,
        /// Smallest rectangle holding every differing pixel, inclusive
        bounds: [u32; 4],
    },
    /// The scene changed size.
    Resized { base: (u32, u32), head: (u32, u32) },
    /// Only the head run rendered it.
    Added,
    /// Only the base run rendered it.
    Removed,
    /// A render or its diff could not be read or written.
    Unreadable(String),
}

/// Every PNG under `dir`, as paths relative to `root`.
fn pngs(root: &Path, dir: &Path, out: &mut BTreeSet<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            pngs(root, &path, out);
        } else if path.extension().is_some_and(|ext| ext == "png")
            && let Ok(relative) = path.strip_prefix(root)
        {
            out.insert(relative.to_path_buf());
        }
    }
}

/// Largest per-channel difference between two RGBA8 pixels.
fn pixel_difference(a: &[u8; 4], b: &[u8; 4]) -> u8 {
    a.iter()
        .zip(b)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0)
}

/// Compares one scene's two renders, writing a diff image to `diff` when they
/// differ. `None` when they are identical.
fn compare(base: &Path, head: &Path, diff: &Path) -> Option<Change> {
    let (base, head) = match (image::open(base), image::open(head)) {
        (Ok(base), Ok(head)) => (base.to_rgba8(), head.to_rgba8()),
        (Err(error), _) | (_, Err(error)) => return Some(Change::Unreadable(error.to_string())),
    };
    if base.dimensions() != head.dimensions() {
        return Some(Change::Resized {
            base: base.dimensions(),
            head: head.dimensions(),
        });
    }
    let width = base.width();
    let mut pixels = 0;
    let mut max = 0;
    let mut bounds: Option<[u32; 4]> = None;
    let mut picture = image::RgbaImage::new(width, base.height());
    for ((index, (a, b)), out) in base
        .pixels()
        .zip(head.pixels())
        .enumerate()
        .zip(picture.pixels_mut())
    {
        let difference = pixel_difference(&a.0, &b.0);
        if difference == 0 {
            // The base's luminance at a quarter, for context.
            let luma = (u16::from(a[0]) * 2 + u16::from(a[1]) * 5 + u16::from(a[2])) / 8;
            let dim = (luma / 4) as u8;
            out.0 = [dim, dim, dim, 255];
            continue;
        }
        // Bright enough to see at a single level.
        out.0 = [128u8.saturating_add(difference / 2), 0, 0, 255];
        pixels += 1;
        max = max.max(difference);
        let (x, y) = (index as u32 % width, index as u32 / width);
        bounds = Some(match bounds {
            None => [x, y, x, y],
            Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
        });
    }
    let bounds = bounds?;
    let saved = diff
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .map_err(|error| error.to_string())
        .and_then(|()| picture.save(diff).map_err(|error| error.to_string()));
    Some(match saved {
        Ok(()) => Change::Moved {
            pixels,
            total: (width * base.height()) as usize,
            max,
            bounds,
        },
        Err(error) => Change::Unreadable(format!("writing the diff failed: {error}")),
    })
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// One image in a scene's row, linked to itself at full size.
fn figure(html: &mut String, caption: &str, src: &str) {
    let src = escape(src);
    let _ = write!(
        html,
        "<figure><figcaption>{caption}</figcaption><a href=\"{src}\"><img src=\"{src}\" alt=\"{caption}\" loading=\"lazy\"></a></figure>"
    );
}

const STYLE: &str = "
:root { color-scheme: light dark; --bg: #f6f6f4; --fg: #1d1d1b; --muted: #6a6a66; --line: #dcdcd6; --card: #ffffff; }
@media (prefers-color-scheme: dark) {
  :root { --bg: #151514; --fg: #e9e9e6; --muted: #9a9a95; --line: #33332f; --card: #1e1e1c; }
}
* { box-sizing: border-box; }
body { margin: 0; padding: 24px 16px 48px; background: var(--bg); color: var(--fg); font: 14px/1.5 system-ui, sans-serif; }
main { max-width: 1400px; margin: 0 auto; }
h1 { font-size: 20px; margin: 0 0 4px; }
.summary { color: var(--muted); margin: 0 0 24px; }
section { background: var(--card); border: 1px solid var(--line); border-radius: 8px; padding: 12px 16px 16px; margin-bottom: 16px; }
h2 { font: 600 14px/1.4 ui-monospace, SFMono-Regular, Menlo, monospace; margin: 0; overflow-wrap: anywhere; }
.what { color: var(--muted); margin: 2px 0 12px; }
.row { display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 12px; }
figure { margin: 0; min-width: 0; }
figcaption { color: var(--muted); font-size: 12px; margin-bottom: 4px; }
img { display: block; max-width: 100%; height: auto; image-rendering: pixelated;
      background: repeating-conic-gradient(#8883 0 25%, transparent 0 50%) 0 0 / 16px 16px; }
";

fn main() -> ExitCode {
    let Some(review) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: review-renders <review dir holding base/ and head/>");
        return ExitCode::from(2);
    };
    let (base, head) = (review.join("base"), review.join("head"));
    let (mut base_names, mut head_names) = (BTreeSet::new(), BTreeSet::new());
    pngs(&base, &base, &mut base_names);
    pngs(&head, &head, &mut head_names);

    let mut changes = Vec::new();
    for name in base_names.union(&head_names) {
        let change = match (base_names.contains(name), head_names.contains(name)) {
            (true, false) => Some(Change::Removed),
            (false, true) => Some(Change::Added),
            _ => compare(
                &base.join(name),
                &head.join(name),
                &review.join("diff").join(name),
            ),
        };
        if let Some(change) = change {
            changes.push((name.clone(), change));
        }
    }
    let scenes = base_names.union(&head_names).count();
    let count = |pick: fn(&Change) -> bool| changes.iter().filter(|(_, c)| pick(c)).count();
    let moved = count(|c| matches!(c, Change::Moved { .. } | Change::Resized { .. }));
    let added = count(|c| matches!(c, Change::Added));
    let removed = count(|c| matches!(c, Change::Removed));
    let unreadable = count(|c| matches!(c, Change::Unreadable(_)));
    let summary = format!(
        "{scenes} scenes: {moved} moved, {added} new, {removed} gone, {unreadable} unreadable, {} unchanged",
        scenes - changes.len()
    );

    // The run writes which GPU drew it (lumina's `testing::RENDERER_FILE`);
    // both sides share it, since the script re-renders a base drawn elsewhere.
    let summary = match std::fs::read_to_string(head.join("RENDERER")) {
        Ok(renderer) => format!("{summary}. Rendered on {}", renderer.trim()),
        Err(_) => summary,
    };
    let mut html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>Render review</title><style>{STYLE}</style></head><body><main>\
         <h1>Render review</h1><p class=\"summary\">{}</p>",
        escape(&summary)
    );
    if base_names.is_empty() {
        html.push_str(
            "<p class=\"summary\">The base run collected nothing: it predates \
             <code>LUMINA_RENDER_DIR</code>, or its tests failed to build.</p>",
        );
    }
    for (name, change) in &changes {
        let path = name.to_string_lossy();
        let label = escape(path.trim_end_matches(".png"));
        let what = match change {
            Change::Moved {
                pixels,
                total,
                max,
                bounds: [x0, y0, x1, y1],
            } => format!(
                "{pixels} of {total} pixels moved ({:.2}%), by up to {max} levels, within ({x0}, {y0})–({x1}, {y1})",
                100.0 * *pixels as f64 / *total as f64
            ),
            Change::Resized { base, head } => format!(
                "resized from {}×{} to {}×{}",
                base.0, base.1, head.0, head.1
            ),
            Change::Added => "new in this branch".to_owned(),
            Change::Removed => "no longer rendered".to_owned(),
            Change::Unreadable(error) => format!("unreadable: {error}"),
        };
        let _ = write!(
            html,
            "<section><h2>{label}</h2><p class=\"what\">{}</p><div class=\"row\">",
            escape(&what)
        );
        if base_names.contains(name) {
            figure(&mut html, "base", &format!("base/{path}"));
        }
        if head_names.contains(name) {
            figure(&mut html, "branch", &format!("head/{path}"));
        }
        if matches!(change, Change::Moved { .. }) {
            figure(&mut html, "diff", &format!("diff/{path}"));
        }
        html.push_str("</div></section>");
    }
    html.push_str("</main></body></html>\n");

    let page = review.join("index.html");
    if let Err(error) = std::fs::write(&page, html) {
        eprintln!("writing {} failed: {error}", page.display());
        return ExitCode::FAILURE;
    }
    println!("{summary}");
    for (name, change) in &changes {
        let kind = match change {
            Change::Moved { .. } | Change::Resized { .. } => "moved",
            Change::Added => "new",
            Change::Removed => "gone",
            Change::Unreadable(_) => "unreadable",
        };
        println!(
            "  {kind:<10} {}",
            name.to_string_lossy().trim_end_matches(".png")
        );
    }
    println!("{}", page.display());
    ExitCode::SUCCESS
}
