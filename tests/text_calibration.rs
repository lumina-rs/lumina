//! The text calibration job: how far lumina's text sits from each
//! platform's own, in numbers.
//!
//! Every renderer draws the same lines (`text_calibration/plan.rs`) from the
//! same font files at 1x and 2x: lumina's raster glyphs, hinted and not, and
//! its distance-field glyphs, each on a gamma and on a linear target
//! (`lanes.rs`), and the references this machine has. `lumina::testing::text_calibration` scores each lane
//! against each reference: weight, density, structural similarity, line
//! width and subpixel offset for the stills, and flicker and tracking for a
//! line moved by fractions of a pixel. The references are scored against
//! each other too, which says how far apart the platform's own renderers
//! stand.
//!
//! A tool, not a test: the target is `test = false`, so no test sweep builds
//! it, and the job is `#[ignore]`d. Nothing is stored and nothing asserted
//! beyond the harness working: it draws, scores and prints.
//!
//! ```text
//! cargo test --features testing,text-sdf --test text_calibration -- --ignored --nocapture
//! ```
//!
//! Without `text-sdf` scalable text draws raster, so the distance-field
//! lanes are left out and the report says so.
//!
//! With `TEXT_CALIBRATION_DIR=<dir>` the job also writes `report.md` (what
//! it printed), `scores.tsv` (every still against every reference) and
//! `index.html` with every renderer's cells side by side.
//!
//! # References
//!
//! A reference is anything that implements `specimen::Renderer`. The two
//! kinds here run outside this process and link nothing into lumina:
//!
//! - `browser.rs`: a page that draws the sheet on canvases in headless Chrome
//!   (`LUMINA_CHROME`), headless Firefox (`LUMINA_FIREFOX`), and on macOS an
//!   offscreen `WKWebView` (`scripts/text_reference_webkit.swift`, Safari's
//!   WebKit engine).
//! - `script.rs`: a script in a language the platform ships, handed the
//!   sheet as a manifest (`manifest.rs`). Linux has
//!   `scripts/text_reference_pango.py`, Pango and cairo over FreeType; macOS
//!   has `scripts/text_reference_coretext.swift`, Core Text and Core
//!   Graphics; Windows has `scripts/text_reference_dwrite.ps1`, DirectWrite
//!   and Direct2D.
//!
//! A platform adds its own text by adding a script and a constructor for it
//! to [`references`]. A reference the machine cannot run is named in the
//! report as not measured.

#[path = "common/browser.rs"]
mod common_browser;

#[path = "text_calibration/browser.rs"]
mod browser;
#[path = "text_calibration/lanes.rs"]
mod lanes;
#[path = "text_calibration/manifest.rs"]
mod manifest;
#[path = "text_calibration/plan.rs"]
mod plan;
#[path = "text_calibration/report.rs"]
mod report;
#[path = "text_calibration/script.rs"]
mod script;
#[path = "text_calibration/specimen.rs"]
mod specimen;

use std::fmt::Write as _;
use std::path::PathBuf;

use lanes::Lane;
use plan::Plan;
use report::{Drawn, Run};
use specimen::{DrawError, Renderer, Sheet};

/// The pixel densities measured: an ordinary monitor's and a HiDPI one's, or
/// 2x (iPad) and 3x (iPhone) when `LUMINA_TEXT_CALIBRATION_IOS` is set on macOS.
fn scales() -> Vec<u32> {
    #[cfg(target_os = "macos")]
    if std::env::var_os("LUMINA_TEXT_CALIBRATION_IOS").is_some() {
        return vec![2, 3];
    }
    vec![1, 2]
}

/// The references this platform has.
fn references() -> Vec<Box<dyn Renderer>> {
    #[cfg(target_os = "macos")]
    if std::env::var_os("LUMINA_TEXT_CALIBRATION_IOS").is_some() {
        return vec![
            Box::new(browser::Browser::ios_safari()),
            Box::new(script::Script::ios_core_text("smoothed")),
            Box::new(script::Script::ios_core_text("unsmoothed")),
        ];
    }
    let mut references: Vec<Box<dyn Renderer>> = vec![
        Box::new(browser::Browser::chrome()),
        Box::new(browser::Browser::firefox()),
    ];
    #[cfg(target_os = "linux")]
    {
        references.push(Box::new(script::Script::pango("grayscale")));
        references.push(Box::new(script::Script::pango("subpixel")));
    }
    #[cfg(target_os = "macos")]
    {
        references.push(Box::new(browser::Browser::webkit()));
        references.push(Box::new(script::Script::core_text("smoothed")));
        references.push(Box::new(script::Script::core_text("unsmoothed")));
    }
    #[cfg(target_os = "windows")]
    {
        references.push(Box::new(script::Script::direct_write("cleartype")));
        references.push(Box::new(script::Script::direct_write("grayscale")));
    }
    references
}

/// One density's sheet drawn by every renderer, with what could not be.
struct Drawing {
    sheet: Sheet,
    glides: Vec<plan::Glide>,
    stills: usize,
    lanes: Vec<Drawn>,
    references: Vec<Drawn>,
    not_measured: Vec<String>,
}

fn draw(plan: &Plan, scale: u32) -> Drawing {
    let (sheet, glides) = plan.sheet(scale);
    let lanes = Lane::all()
        .into_iter()
        .map(|mut lane| {
            let cells = lane
                .draw(&sheet)
                .unwrap_or_else(|error| panic!("{}: {error:?}", lane.name()));
            Drawn {
                name: lane.name(),
                cells,
            }
        })
        .collect();

    let (mut drawn, mut not_measured) = (Vec::new(), Vec::new());
    for mut reference in references() {
        match reference.draw(&sheet) {
            Ok(cells) => drawn.push(Drawn {
                name: reference.name(),
                cells,
            }),
            Err(DrawError::Unavailable(why)) => {
                not_measured.push(format!("{}: {why}", reference.name()));
            }
            Err(DrawError::Failed(why)) => panic!("{}: {why}", reference.name()),
        }
    }
    Drawing {
        stills: plan.stills().len(),
        sheet,
        glides,
        lanes,
        references: drawn,
        not_measured,
    }
}

#[test]
#[ignore = "a tool: draws on the GPU and starts a browser; run it by name"]
fn text_calibration_report() {
    let plan = Plan::new();
    let scales = scales();
    let drawings: Vec<Drawing> = scales.iter().map(|&scale| draw(&plan, scale)).collect();
    let runs: Vec<Run<'_>> = drawings
        .iter()
        .map(|drawing| Run {
            sheet: &drawing.sheet,
            stills: drawing.stills,
            glides: &drawing.glides,
            lanes: &drawing.lanes,
            references: &drawing.references,
        })
        .collect();

    let mut text = String::from("# Text calibration\n\n");
    let _ = writeln!(
        text,
        "- Machine: {}, {}",
        std::env::consts::OS,
        lanes::adapter()
    );
    let faces: Vec<String> = plan
        .faces()
        .iter()
        .map(|face| format!("{} ({})", face.label(), face.file.display()))
        .collect();
    let _ = writeln!(text, "- Faces: {}", faces.join("; "));
    if !cfg!(feature = "text-sdf") {
        text.push_str("- Not measured: the distance-field lanes, built without `text-sdf`\n");
    }
    for drawing in &drawings {
        for missing in &drawing.not_measured {
            let _ = writeln!(
                text,
                "- Not measured at {}x: {missing}",
                drawing.sheet.scale
            );
        }
    }
    for run in &runs {
        assert!(
            !run.references.is_empty(),
            "no reference could draw at {}x, so there is nothing to measure against:\n{text}",
            run.sheet.scale
        );
        text.push_str(&report::tables(run).unwrap_or_else(|error| panic!("{error}")));
    }
    println!("{text}");

    let Some(dir) = std::env::var_os("TEXT_CALIBRATION_DIR").map(PathBuf::from) else {
        return;
    };
    let write = |name: &str, contents: String| {
        let path = dir.join(name);
        std::fs::write(&path, contents).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    };
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    write("report.md", text);
    write(
        "scores.tsv",
        report::scores_tsv(&runs).unwrap_or_else(|error| panic!("{error}")),
    );
    let sheets: String = runs
        .iter()
        .map(|run| report::write_sheets(&dir, run).unwrap_or_else(|error| panic!("{error}")))
        .collect();
    write("index.html", report::page(&sheets));
    println!("Renders and scores are in {}", dir.display());
}
