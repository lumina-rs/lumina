//! The page a review shows: two runs' renders compared image by image.
//!
//! A review directory holds one run's renders in `base/` and the other's in
//! `head/`, as [`capture`](super::capture) wrote them. Both runs render on one
//! machine, so an unchanged scene is byte-identical and any difference at all
//! counts.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use super::{RENDER_DIR_VAR, RENDERER_FILE};

/// What happened to one scene between the two runs.
#[derive(Debug, PartialEq)]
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

impl Change {
    /// The word the terminal report files it under.
    fn kind(&self) -> &'static str {
        match self {
            Self::Moved { .. } | Self::Resized { .. } => "moved",
            Self::Added => "new",
            Self::Removed => "gone",
            Self::Unreadable(_) => "unreadable",
        }
    }

    /// What the page says happened.
    fn describe(&self) -> String {
        match self {
            Self::Moved {
                pixels,
                total,
                max,
                bounds: [x0, y0, x1, y1],
            } => format!(
                "{pixels} of {total} pixels moved ({:.2}%), by up to {max} levels, within ({x0}, {y0})–({x1}, {y1})",
                100.0 * *pixels as f64 / *total as f64
            ),
            Self::Resized { base, head } => format!(
                "resized from {}×{} to {}×{}",
                base.0, base.1, head.0, head.1
            ),
            Self::Added => "new in this branch".to_owned(),
            Self::Removed => "no longer rendered".to_owned(),
            Self::Unreadable(error) => format!("unreadable: {error}"),
        }
    }
}

/// Two runs' renders compared by [`write_review_page`]. It displays as the
/// terminal's report: the summary, each scene that changed, and the page.
#[derive(Debug)]
pub struct RenderReview {
    /// Scenes either run rendered
    scenes: usize,
    /// Every scene that differs, by name, in name order
    changes: Vec<(String, Change)>,
    /// The GPU the head run recorded in [`RENDERER_FILE`]
    renderer: Option<String>,
    /// `index.html` in the review directory
    page: PathBuf,
}

impl RenderReview {
    fn count(&self, pick: fn(&Change) -> bool) -> usize {
        self.changes
            .iter()
            .filter(|(_, change)| pick(change))
            .count()
    }

    /// How many scenes moved, appeared, went or could not be read, and on
    /// which GPU.
    fn summary(&self) -> String {
        let moved = self.count(|c| matches!(c, Change::Moved { .. } | Change::Resized { .. }));
        let added = self.count(|c| matches!(c, Change::Added));
        let removed = self.count(|c| matches!(c, Change::Removed));
        let unreadable = self.count(|c| matches!(c, Change::Unreadable(_)));
        let summary = format!(
            "{} scenes: {moved} moved, {added} new, {removed} gone, {unreadable} unreadable, {} unchanged",
            self.scenes,
            self.scenes - self.changes.len()
        );
        // Both runs share one renderer (the review script re-renders a base
        // another one drew), so the head's record names it.
        match &self.renderer {
            Some(renderer) => format!("{summary}. Rendered on {renderer}"),
            None => summary,
        }
    }

    fn html(&self) -> String {
        let mut html = format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
             <title>Render review</title><style>{STYLE}</style></head><body><main>\
             <h1>Render review</h1><p class=\"summary\">{}</p>",
            escape(&self.summary())
        );
        if self.count(|c| matches!(c, Change::Added)) == self.scenes {
            let _ = write!(
                html,
                "<p class=\"summary\">The base run collected nothing: it predates \
                 <code>{RENDER_DIR_VAR}</code>, or its tests failed to build.</p>"
            );
        }
        for (name, change) in &self.changes {
            let _ = write!(
                html,
                "<section><h2>{}</h2><p class=\"what\">{}</p><div class=\"row\">",
                escape(name),
                escape(&change.describe())
            );
            if *change != Change::Added {
                figure(&mut html, "base", &format!("base/{name}.png"));
            }
            if *change != Change::Removed {
                figure(&mut html, "branch", &format!("head/{name}.png"));
            }
            if matches!(change, Change::Moved { .. }) {
                figure(&mut html, "diff", &format!("diff/{name}.png"));
            }
            html.push_str("</div></section>");
        }
        html.push_str("</main></body></html>\n");
        html
    }
}

impl std::fmt::Display for RenderReview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "{}", self.summary())?;
        for (name, change) in &self.changes {
            writeln!(f, "  {:<10} {name}", change.kind())?;
        }
        write!(f, "{}", self.page.display())
    }
}

/// The review page could not be written.
#[derive(Debug)]
pub struct ReviewError {
    page: PathBuf,
    error: std::io::Error,
}

impl std::fmt::Display for ReviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "writing {} failed: {}", self.page.display(), self.error)
    }
}

impl std::error::Error for ReviewError {}

/// Compares the renders under `<dir>/base` with those under `<dir>/head`, scene
/// by scene, and writes `<dir>/index.html`: every scene that moved, appeared or
/// went, with the base, the branch and, for a scene that moved, a diff
/// (written under `<dir>/diff`) side by side.
///
/// A render that cannot be read, or whose diff cannot be written, is listed on
/// the page as unreadable; only failing to write the page is an error.
pub fn write_review_page(dir: &Path) -> Result<RenderReview, ReviewError> {
    let (base, head) = (dir.join("base"), dir.join("head"));
    let (mut base_names, mut head_names) = (BTreeSet::new(), BTreeSet::new());
    renders(&base, &base, &mut base_names);
    renders(&head, &head, &mut head_names);

    let mut changes = Vec::new();
    for name in base_names.union(&head_names) {
        let file = format!("{name}.png");
        let change = match (base_names.contains(name), head_names.contains(name)) {
            (true, false) => Some(Change::Removed),
            (false, true) => Some(Change::Added),
            _ => compare(
                &base.join(&file),
                &head.join(&file),
                &dir.join("diff").join(&file),
            ),
        };
        if let Some(change) = change {
            changes.push((name.clone(), change));
        }
    }
    let review = RenderReview {
        scenes: base_names.union(&head_names).count(),
        changes,
        renderer: std::fs::read_to_string(head.join(RENDERER_FILE))
            .ok()
            .map(|renderer| renderer.trim().to_owned()),
        page: dir.join("index.html"),
    };
    match std::fs::write(&review.page, review.html()) {
        Ok(()) => Ok(review),
        Err(error) => Err(ReviewError {
            page: review.page,
            error,
        }),
    }
}

/// Every render under `dir`, by the name [`capture`](super::capture) wrote
/// it under: its path below `root` without `.png`, `/`-separated on every OS.
fn renders(root: &Path, dir: &Path, out: &mut BTreeSet<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            renders(root, &path, out);
        } else if path.extension().is_some_and(|ext| ext == "png")
            && let Ok(relative) = path.with_extension("").strip_prefix(root)
        {
            let parts: Vec<_> = relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect();
            out.insert(parts.join("/"));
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
    let mut pixels = 0;
    let mut max = 0;
    let mut bounds: Option<[u32; 4]> = None;
    let mut picture = image::RgbaImage::new(base.width(), base.height());
    for ((x, y, a), (b, out)) in base
        .enumerate_pixels()
        .zip(head.pixels().zip(picture.pixels_mut()))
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
            total: base.width() as usize * base.height() as usize,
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

#[cfg(test)]
mod tests {
    use super::super::capture_into;
    use super::*;

    const GREY: [u8; 4] = [100, 100, 100, 255];

    /// A `width × height` render of one colour.
    fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        rgba.repeat(width as usize * height as usize)
    }

    /// Writes a render into one run of the review in `dir`, as a test would.
    fn render(dir: &Path, run: &str, name: &str, pixels: &[u8], width: u32, height: u32) {
        capture_into(&dir.join(run), name, pixels, width, height).expect("render written");
    }

    fn page(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("index.html")).expect("page written")
    }

    #[test]
    fn identical_runs_change_nothing() {
        let dir = tempfile::tempdir().expect("temp dir");
        for run in ["base", "head"] {
            render(dir.path(), run, "family/scene", &solid(4, 3, GREY), 4, 3);
        }
        let review = write_review_page(dir.path()).expect("page written");
        assert_eq!(review.scenes, 1);
        assert_eq!(review.changes, []);
        assert!(!dir.path().join("diff").exists());
        let page = page(dir.path());
        assert!(page.contains("1 scenes: 0 moved, 0 new, 0 gone, 0 unreadable, 1 unchanged"));
        assert!(!page.contains("<section>"));
        assert!(!page.contains("collected nothing"));
    }

    #[test]
    fn a_moved_scene_is_measured_and_diffed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let base = solid(4, 3, GREY);
        let mut head = base.clone();
        // (1, 1) moves green by 3 levels, (2, 2) red by 10.
        head[(4 + 1) * 4 + 1] = 103;
        head[(2 * 4 + 2) * 4] = 90;
        render(dir.path(), "base", "scene", &base, 4, 3);
        render(dir.path(), "head", "scene", &head, 4, 3);

        let review = write_review_page(dir.path()).expect("page written");
        assert_eq!(
            review.changes,
            [(
                "scene".to_owned(),
                Change::Moved {
                    pixels: 2,
                    total: 12,
                    max: 10,
                    bounds: [1, 1, 2, 2]
                }
            )]
        );

        // Each moved pixel red at half its difference above 128; the rest the
        // base's luminance at a quarter (100 / 4).
        let diff = image::open(dir.path().join("diff/scene.png"))
            .expect("diff written")
            .to_rgba8();
        assert_eq!(diff.get_pixel(1, 1).0, [129, 0, 0, 255]);
        assert_eq!(diff.get_pixel(2, 2).0, [133, 0, 0, 255]);
        assert_eq!(diff.get_pixel(0, 0).0, [25, 25, 25, 255]);

        let page = page(dir.path());
        assert!(
            page.contains(
                "2 of 12 pixels moved (16.67%), by up to 10 levels, within (1, 1)–(2, 2)"
            )
        );
        for src in ["base/scene.png", "head/scene.png", "diff/scene.png"] {
            assert!(page.contains(&format!("src=\"{src}\"")), "{src}");
        }
    }

    #[test]
    fn a_scene_one_run_lacks_is_new_or_gone() {
        let dir = tempfile::tempdir().expect("temp dir");
        render(dir.path(), "base", "old", &solid(2, 2, GREY), 2, 2);
        render(dir.path(), "head", "family/new", &solid(2, 2, GREY), 2, 2);

        let review = write_review_page(dir.path()).expect("page written");
        assert_eq!(
            review.changes,
            [
                ("family/new".to_owned(), Change::Added),
                ("old".to_owned(), Change::Removed),
            ]
        );
        let page = page(dir.path());
        assert!(page.contains("src=\"head/family/new.png\""));
        assert!(!page.contains("src=\"base/family/new.png\""));
        assert!(page.contains("src=\"base/old.png\""));
        assert!(!page.contains("src=\"head/old.png\""));
        assert!(!page.contains("src=\"diff/"));
    }

    #[test]
    fn a_resized_scene_is_not_diffed() {
        let dir = tempfile::tempdir().expect("temp dir");
        render(dir.path(), "base", "scene", &solid(2, 2, GREY), 2, 2);
        render(dir.path(), "head", "scene", &solid(3, 2, GREY), 3, 2);

        let review = write_review_page(dir.path()).expect("page written");
        assert_eq!(
            review.changes,
            [(
                "scene".to_owned(),
                Change::Resized {
                    base: (2, 2),
                    head: (3, 2)
                }
            )]
        );
        assert!(!dir.path().join("diff").exists());
        assert!(page(dir.path()).contains("resized from 2×2 to 3×2"));
    }

    #[test]
    fn an_unreadable_render_is_listed_not_fatal() {
        let dir = tempfile::tempdir().expect("temp dir");
        render(dir.path(), "base", "broken", &solid(2, 2, GREY), 2, 2);
        render(dir.path(), "base", "fine", &solid(2, 2, GREY), 2, 2);
        render(dir.path(), "head", "fine", &solid(2, 2, GREY), 2, 2);
        std::fs::write(dir.path().join("head/broken.png"), b"not a png").expect("written");

        let review = write_review_page(dir.path()).expect("page written");
        assert_eq!(review.changes.len(), 1);
        assert!(matches!(
            &review.changes[0],
            (name, Change::Unreadable(_)) if name == "broken"
        ));
        assert!(
            page(dir.path())
                .contains("2 scenes: 0 moved, 0 new, 0 gone, 1 unreadable, 1 unchanged")
        );
    }

    #[test]
    fn a_diff_that_cannot_be_written_leaves_the_scene_unreadable() {
        let dir = tempfile::tempdir().expect("temp dir");
        render(dir.path(), "base", "scene", &solid(2, 2, GREY), 2, 2);
        render(
            dir.path(),
            "head",
            "scene",
            &solid(2, 2, [0, 0, 0, 255]),
            2,
            2,
        );
        // A file where the diff directory goes.
        std::fs::write(dir.path().join("diff"), b"").expect("written");

        let review = write_review_page(dir.path()).expect("page written");
        assert!(matches!(
            &review.changes[..],
            [(_, Change::Unreadable(error))] if error.starts_with("writing the diff failed")
        ));
    }

    #[test]
    fn a_base_run_that_collected_nothing_is_called_out() {
        let dir = tempfile::tempdir().expect("temp dir");
        render(dir.path(), "head", "scene", &solid(2, 2, GREY), 2, 2);

        write_review_page(dir.path()).expect("page written");
        let page = page(dir.path());
        assert!(page.contains("The base run collected nothing"));
        assert!(page.contains(&format!("<code>{RENDER_DIR_VAR}</code>")));
    }

    #[test]
    fn the_summary_names_the_head_runs_renderer() {
        let dir = tempfile::tempdir().expect("temp dir");
        render(dir.path(), "head", "scene", &solid(2, 2, GREY), 2, 2);
        std::fs::write(
            dir.path().join("head").join(RENDERER_FILE),
            "Test GPU (Vulkan, testdriver 1.2.3)\n",
        )
        .expect("written");

        let review = write_review_page(dir.path()).expect("page written");
        assert!(
            review
                .summary()
                .ends_with(". Rendered on Test GPU (Vulkan, testdriver 1.2.3)")
        );
    }

    #[test]
    fn names_are_escaped_in_the_page() {
        assert_eq!(
            escape(r#"<a href="x">&"#),
            "&lt;a href=&quot;x&quot;&gt;&amp;"
        );
        let dir = tempfile::tempdir().expect("temp dir");
        render(dir.path(), "head", "salt&pepper", &solid(2, 2, GREY), 2, 2);

        write_review_page(dir.path()).expect("page written");
        let page = page(dir.path());
        assert!(page.contains("<h2>salt&amp;pepper</h2>"));
        assert!(page.contains("src=\"head/salt&amp;pepper.png\""));
    }

    #[test]
    fn the_report_lists_each_change_then_the_page() {
        let dir = tempfile::tempdir().expect("temp dir");
        render(dir.path(), "base", "gone", &solid(2, 2, GREY), 2, 2);
        render(dir.path(), "base", "moved", &solid(2, 2, GREY), 2, 2);
        render(
            dir.path(),
            "head",
            "moved",
            &solid(2, 2, [0, 0, 0, 255]),
            2,
            2,
        );
        render(dir.path(), "head", "family/new", &solid(2, 2, GREY), 2, 2);

        let review = write_review_page(dir.path()).expect("page written");
        assert_eq!(
            review.to_string(),
            format!(
                "3 scenes: 1 moved, 1 new, 1 gone, 0 unreadable, 0 unchanged\n  \
                 new        family/new\n  \
                 gone       gone\n  \
                 moved      moved\n{}",
                dir.path().join("index.html").display()
            )
        );
    }

    #[test]
    fn a_page_that_cannot_be_written_is_an_error() {
        let dir = tempfile::tempdir().expect("temp dir");
        let missing = dir.path().join("missing");
        let error = write_review_page(&missing).expect_err("no directory to write into");
        assert!(error.to_string().starts_with(&format!(
            "writing {} failed: ",
            missing.join("index.html").display()
        )));
    }
}
