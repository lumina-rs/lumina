//! The browser's own text: a page draws the sheet on canvases and posts the
//! pixels back.
//!
//! Canvas text, not a screenshot of DOM text, so the answer is exact bytes
//! with no window to size. Headless Chromium 156 on Linux stores the same
//! bytes either way at 1x and 2x, checked when this was written; the page
//! itself works in any browser that is pointed at it.

use std::collections::HashMap;
use std::time::Duration;

use crate::common_browser::{self, File, Site};
use crate::manifest;
use crate::specimen::{Cell, DrawError, Renderer, Sheet};

/// A browser starts, loads the fonts and draws a few hundred short lines in
/// about a second; the rest is for a loaded machine.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

const PAGE: &str = r#"<!doctype html>
<meta charset="utf-8">
<title>Lumina text calibration</title>
<script type="module">
const post = (path, body) => fetch(path, { method: "POST", body });
const rgb = c => `rgb(${c[0]} ${c[1]} ${c[2]})`;

async function draw() {
  const sheet = await (await fetch("/manifest.json")).json();
  // A browser chooses how it places glyphs by the page's pixel density, so
  // a canvas scaled on a page of another density is not that density's text.
  if (window.devicePixelRatio !== sheet.scale) {
    throw new Error(`the page runs at ${window.devicePixelRatio}x, the sheet is ${sheet.scale}x`);
  }
  for (const font of sheet.fonts) {
    // A browser sets a variable font's `wght` from the weight and its optical
    // size from the font size; the sheet states every axis but `wght`.
    const pinned = Object.entries(font.variations).map(([axis, value]) => `"${axis}" ${value}`);
    const face = new FontFace(font.family, `url(${font.url})`, {
      weight: String(font.weight),
      variationSettings: pinned.join(", ") || "normal",
    });
    document.fonts.add(await face.load());
  }
  await post("/agent", navigator.userAgent);

  const cells = [];
  for (const cell of sheet.cells) {
    const canvas = document.createElement("canvas");
    canvas.width = cell.width * sheet.scale;
    canvas.height = cell.height * sheet.scale;
    // Opaque, as a page's own text is drawn: a browser that antialiases
    // text by LCD subpixels only does so where nothing shows through.
    const g = canvas.getContext("2d", { alpha: false });
    g.fillStyle = rgb(cell.paper);
    g.fillRect(0, 0, canvas.width, canvas.height);
    g.scale(sheet.scale, sheet.scale);
    g.font = `${cell.weight} ${cell.size}px "${cell.family}"`;
    if (!document.fonts.check(g.font, cell.text)) {
      throw new Error(`${g.font} would draw in a fallback font`);
    }
    g.fillStyle = rgb(cell.ink);
    g.fillText(cell.text, cell.x, cell.y);
    cells.push(g.getImageData(0, 0, canvas.width, canvas.height).data);
  }
  return new Blob(cells);
}

draw().then(pixels => post("/pixels", pixels), error => post("/error", String(error)));
</script>
"#;

/// Headless Chrome or Chromium, drawing as its pages do.
#[derive(Default)]
pub struct Browser {
    /// The browser's own name for itself, known once it has drawn.
    agent: Option<String>,
}

impl Renderer for Browser {
    fn name(&self) -> String {
        match &self.agent {
            Some(agent) => format!("browser canvas, {agent}"),
            None => "browser canvas".to_string(),
        }
    }

    fn draw(&mut self, sheet: &Sheet) -> Result<Vec<Cell>, DrawError> {
        let chrome = common_browser::find_chrome().ok_or_else(|| {
            DrawError::Unavailable(
                "no Chrome or Chromium is installed (LUMINA_CHROME names one)".to_string(),
            )
        })?;

        let mut files = HashMap::new();
        files.insert(
            "/manifest.json".to_string(),
            File {
                content_type: "application/json",
                body: manifest::json(sheet).to_string().into_bytes(),
            },
        );
        for (index, face) in manifest::faces(sheet).into_iter().enumerate() {
            let body = std::fs::read(&face.file).map_err(|error| {
                DrawError::Failed(format!("font {}: {error}", face.file.display()))
            })?;
            let file = File {
                content_type: "font/ttf",
                body,
            };
            files.insert(manifest::font_url(index), file);
        }
        let site = Site {
            page: PAGE.to_string(),
            files,
        };
        let (port, posts) = common_browser::serve(site);

        let density = format!("--force-device-scale-factor={}", sheet.scale);
        // Software raster: the pixels read back are the ones the rasterizer
        // made, whatever GPU the machine has.
        let _running = common_browser::launch(
            &chrome,
            &format!("http://127.0.0.1:{port}/"),
            &["--disable-gpu", &density],
        )
        .map_err(|error| {
            DrawError::Unavailable(format!("{} does not start: {error}", chrome.display()))
        })?;

        loop {
            let post = posts.recv_timeout(ANSWER_TIMEOUT).map_err(|_| {
                DrawError::Failed(format!(
                    "{} answered nothing within {} s",
                    chrome.display(),
                    ANSWER_TIMEOUT.as_secs()
                ))
            })?;
            match post.path.as_str() {
                "/agent" => self.agent = Some(product(&String::from_utf8_lossy(&post.body))),
                "/pixels" => return manifest::cells(sheet, &post.body),
                _ => {
                    return Err(DrawError::Failed(
                        String::from_utf8_lossy(&post.body).into_owned(),
                    ));
                }
            }
        }
    }
}

/// The token of a user agent string that names the browser itself, as
/// `HeadlessChrome/156.0.0.0`: every browser also claims its ancestors.
fn product(agent: &str) -> String {
    let token = |name: &str| agent.split_whitespace().find(|token| token.contains(name));
    ["Chrome/", "Firefox/", "Version/"]
        .into_iter()
        .find_map(token)
        .unwrap_or(agent)
        .to_string()
}
