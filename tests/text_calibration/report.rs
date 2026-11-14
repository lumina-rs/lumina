//! What the job says about a run: tables in Markdown, and on request every
//! score and every render.

use std::fmt::{Display, Write as _};
use std::path::Path;

use lumina::testing::text_calibration::{Axis, InkMap, Motion, Score, motion, score};

use crate::plan::Glide;
use crate::specimen::{Cell, Sheet, Specimen};

/// One renderer's cells of a sheet.
pub struct Drawn {
    pub name: String,
    pub cells: Vec<Cell>,
}

/// One pixel density's sheet as every renderer drew it.
pub struct Run<'a> {
    pub sheet: &'a Sheet,
    /// How many of the sheet's specimens are stills; the glides follow.
    pub stills: usize,
    pub glides: &'a [Glide],
    pub lanes: &'a [Drawn],
    pub references: &'a [Drawn],
}

/// A renderer's scores against one reference, a score per still.
struct Scored<'a> {
    name: &'a str,
    scores: Vec<Score>,
}

fn ink(drawn: &Drawn, index: usize, specimen: &Specimen) -> Result<InkMap, String> {
    drawn
        .cells
        .get(index)
        .and_then(|cell| cell.ink(specimen))
        .ok_or_else(|| format!("{}: no cell for specimen {index}", drawn.name))
}

impl Run<'_> {
    fn stills(&self) -> &[Specimen] {
        self.sheet.specimens.get(..self.stills).unwrap_or(&[])
    }

    /// Everything scored against `reference`: the lanes, then the other
    /// references, whose distance from this one says how far apart the
    /// platform's own renderers stand.
    fn scored(&self, reference: &Drawn) -> Result<Vec<Scored<'_>>, String> {
        let others = self
            .references
            .iter()
            .filter(|other| !std::ptr::eq(*other, reference));
        self.lanes
            .iter()
            .chain(others)
            .map(|subject| {
                let scores = self
                    .stills()
                    .iter()
                    .enumerate()
                    .map(|(index, specimen)| {
                        let test = ink(subject, index, specimen)?;
                        let refer = ink(reference, index, specimen)?;
                        score(&test, &refer).ok_or_else(|| {
                            format!(
                                "{} or {} drew no line for {:?} in {} at {} px, {}",
                                subject.name,
                                reference.name,
                                specimen.text,
                                specimen.face.label(),
                                specimen.size,
                                specimen.colours.name,
                            )
                        })
                    })
                    .collect::<Result<Vec<Score>, String>>()?;
                Ok(Scored {
                    name: &subject.name,
                    scores,
                })
            })
            .collect()
    }

    fn glided(&self, drawn: &Drawn, glide: &Glide) -> Result<Motion, String> {
        let maps = glide
            .cells
            .clone()
            .map(|index| {
                let specimen = self
                    .sheet
                    .specimens
                    .get(index)
                    .ok_or_else(|| format!("no specimen {index}"))?;
                let moved = match glide.axis {
                    Axis::Horizontal => specimen.nudge[0],
                    Axis::Vertical => specimen.nudge[1],
                };
                Ok((moved, ink(drawn, index, specimen)?))
            })
            .collect::<Result<Vec<(f32, InkMap)>, String>>()?;
        let steps: Vec<(f32, &InkMap)> = maps.iter().map(|(moved, map)| (*moved, map)).collect();
        motion(glide.axis, &steps)
            .ok_or_else(|| format!("{} drew no line on a glide's step", drawn.name))
    }
}

fn mean(values: impl Iterator<Item = f64>) -> f64 {
    let (sum, count) = values.fold((0.0, 0_u32), |(sum, count), value| (sum + value, count + 1));
    if count == 0 {
        f64::NAN
    } else {
        sum / f64::from(count)
    }
}

fn row(out: &mut String, cells: impl IntoIterator<Item = String>) {
    let cells: Vec<String> = cells.into_iter().collect();
    let _ = writeln!(out, "| {} |", cells.join(" | "));
}

fn head(out: &mut String, title: &str, columns: &[String]) {
    let _ = writeln!(out, "\n{title}\n");
    row(out, columns.iter().cloned());
    row(out, columns.iter().map(|_| "---".to_string()));
}

/// The distinct values of `key` over `specimens`, in the order they appear.
fn distinct<K: PartialEq>(specimens: &[Specimen], key: impl Fn(&Specimen) -> K) -> Vec<K> {
    let mut keys = Vec::new();
    for specimen in specimens {
        let key = key(specimen);
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// A table of `value`'s mean per renderer, a column for each value of `key`
/// among the stills that pass `keep`.
fn grouped<K: PartialEq + Display>(
    out: &mut String,
    title: &str,
    stills: &[Specimen],
    scored: &[Scored<'_>],
    keep: impl Fn(&Specimen) -> bool,
    key: impl Fn(&Specimen) -> K,
    value: impl Fn(&Score) -> f64,
) {
    let keys = distinct(stills, &key);
    let mut columns = vec!["renderer".to_string()];
    columns.extend(keys.iter().map(K::to_string));
    head(out, title, &columns);
    for subject in scored {
        let means = keys.iter().map(|wanted| {
            let values = stills
                .iter()
                .zip(&subject.scores)
                .filter(|(specimen, _)| keep(specimen) && key(specimen) == *wanted)
                .map(|(_, score)| value(score));
            format!("{:.3}", mean(values))
        });
        row(out, std::iter::once(subject.name.to_string()).chain(means));
    }
}

/// The run's tables.
pub fn tables(run: &Run<'_>) -> Result<String, String> {
    let scale = run.sheet.scale;
    let stills = run.stills();
    let mut out = String::new();
    for reference in run.references {
        let scored = run.scored(reference)?;
        let _ = writeln!(out, "\n## {scale}x against {}", reference.name);

        let columns = [
            "renderer",
            "weight",
            "lightest",
            "heaviest",
            "density",
            "similarity",
            "width",
            "offset x",
            "offset y",
        ];
        let title = format!(
            "Every still ({}), means; offsets are mean distances in px.",
            stills.len()
        );
        head(&mut out, &title, &columns.map(str::to_string));
        for subject in &scored {
            let scores = &subject.scores;
            let over = |value: fn(&Score) -> f64| mean(scores.iter().map(value));
            let weights = || scores.iter().map(|score| score.weight);
            row(
                &mut out,
                [
                    subject.name.to_string(),
                    format!("{:.3}", over(|score| score.weight)),
                    format!("{:.3}", weights().fold(f64::INFINITY, f64::min)),
                    format!("{:.3}", weights().fold(0.0, f64::max)),
                    format!("{:.3}", over(|score| score.density)),
                    format!("{:.3}", over(|score| score.similarity)),
                    format!("{:.3}", over(|score| score.width)),
                    format!("{:.2}", over(|score| score.offset[0].abs())),
                    format!("{:.2}", over(|score| score.offset[1].abs())),
                ],
            );
        }

        let all = |_: &Specimen| true;
        let colours = |specimen: &Specimen| specimen.colours.name;
        let face = |specimen: &Specimen| specimen.face.label();
        let size = |specimen: &Specimen| specimen.size;
        let weight = |score: &Score| score.weight;
        grouped(
            &mut out,
            "Weight by colours.",
            stills,
            &scored,
            all,
            colours,
            weight,
        );
        grouped(
            &mut out,
            "Weight by face.",
            stills,
            &scored,
            all,
            face,
            weight,
        );
        for name in distinct(stills, colours) {
            let title = format!("Weight by size in px, {name}.");
            let these = |specimen: &Specimen| specimen.colours.name == name;
            grouped(&mut out, &title, stills, &scored, these, size, weight);
        }
        let density = |score: &Score| score.density;
        let similarity = |score: &Score| score.similarity;
        grouped(
            &mut out,
            "Density by size in px.",
            stills,
            &scored,
            all,
            size,
            density,
        );
        grouped(
            &mut out,
            "Similarity by size in px.",
            stills,
            &scored,
            all,
            size,
            similarity,
        );
    }

    let _ = writeln!(out, "\n## {scale}x in motion");
    let mut columns = vec!["renderer".to_string()];
    for glide in run.glides {
        let axis = match glide.axis {
            Axis::Horizontal => "along",
            Axis::Vertical => "across",
        };
        columns.push(format!("{} px {axis}: flicker", glide.size));
        columns.push("tracking px".to_string());
    }
    head(
        &mut out,
        "A word moved one device pixel in eighths, along its line and across it.",
        &columns,
    );
    for drawn in run.lanes.iter().chain(run.references) {
        let mut cells = vec![drawn.name.clone()];
        for glide in run.glides {
            let motion = run.glided(drawn, glide)?;
            cells.push(format!("{:.1}%", motion.flicker * 100.0));
            cells.push(format!("{:.2}", motion.tracking));
        }
        row(&mut out, cells);
    }
    Ok(out)
}

/// Every still's score against every reference, tab-separated, for whatever
/// fits a correction to them.
pub fn scores_tsv(runs: &[Run<'_>]) -> Result<String, String> {
    let mut out = String::from(
        "scale\treference\trenderer\ttext\tface\tsize\tcolours\t\
         weight\tdensity\tsimilarity\twidth\toffset_x\toffset_y\n",
    );
    for run in runs {
        for reference in run.references {
            for subject in run.scored(reference)? {
                for (specimen, score) in run.stills().iter().zip(&subject.scores) {
                    let _ = writeln!(
                        out,
                        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.4}\t{:.4}\t{:.4}\t{:.4}\t{:.3}\t{:.3}",
                        run.sheet.scale,
                        reference.name,
                        subject.name,
                        specimen.text,
                        specimen.face.label(),
                        specimen.size,
                        specimen.colours.name,
                        score.weight,
                        score.density,
                        score.similarity,
                        score.width,
                        score.offset[0],
                        score.offset[1],
                    );
                }
            }
        }
    }
    Ok(out)
}

/// Writes each renderer's cells of `run` into `dir` as one image, cell under
/// cell, and returns the page that shows the images side by side.
pub fn write_sheets(dir: &Path, run: &Run<'_>) -> Result<String, String> {
    let scale = run.sheet.scale;
    let mut page = format!("<h2>{scale}x</h2>\n<div class=\"sheets\">\n");
    for (index, drawn) in run.lanes.iter().chain(run.references).enumerate() {
        let width = drawn.cells.iter().map(|cell| cell.width).max().unwrap_or(1);
        let height: u32 = drawn.cells.iter().map(|cell| cell.height).sum();
        let mut strip = Vec::with_capacity((width * height) as usize * 4);
        for (cell, specimen) in drawn.cells.iter().zip(&run.sheet.specimens) {
            let [r, g, b] = specimen.colours.paper;
            for line in cell.rgba.chunks_exact(cell.width as usize * 4) {
                strip.extend_from_slice(line);
                for _ in cell.width..width {
                    strip.extend_from_slice(&[r, g, b, 255]);
                }
            }
        }
        let file = format!("{scale}x_{index}.png");
        image::save_buffer(
            dir.join(&file),
            &strip,
            width,
            height,
            image::ColorType::Rgba8,
        )
        .map_err(|error| format!("{file}: {error}"))?;
        let _ = writeln!(
            page,
            "<figure><figcaption>{}</figcaption><img src=\"{file}\" width=\"{width}\"></figure>",
            drawn.name
        );
    }
    page.push_str("</div>\n");
    Ok(page)
}

/// The review page around `sheets`, the output of [`write_sheets`] for each
/// run. Images show at one image pixel per CSS pixel times the zoom, with no
/// smoothing: on a display that is not 1x the page says so in its heading,
/// since the browser then resamples them.
pub fn page(sheets: &str) -> String {
    format!(
        r#"<!doctype html>
<meta charset="utf-8">
<title>Text calibration renders</title>
<style>
  body {{ font: 13px system-ui, sans-serif; margin: 16px; background: #777; color: #fff; }}
  .sheets {{ display: flex; gap: 12px; align-items: flex-start; }}
  figure {{ margin: 0; }}
  figcaption {{ position: sticky; top: 0; background: #333; padding: 4px 6px; max-width: 240px; }}
  img {{ image-rendering: pixelated; zoom: var(--zoom, 1); display: block; }}
</style>
<h1>Text calibration renders</h1>
<p>Each column is one renderer; each row one specimen, in the sheet's order.
Zoom <input type="range" min="1" max="6" value="1"
  oninput="document.body.style.setProperty('--zoom', this.value)">
<span id="density"></span></p>
{sheets}
<script>
  document.getElementById("density").textContent = devicePixelRatio === 1
    ? "" : `This display is ${{devicePixelRatio}}x: the images are resampled.`;
</script>
"#
    )
}
