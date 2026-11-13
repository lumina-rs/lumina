//! The sheet as a renderer outside this process is handed it, and the pixels
//! it hands back.
//!
//! A manifest is JSON, sizes in logical pixels and colours in sRGB bytes:
//!
//! ```json
//! {
//!   "scale": 2,
//!   "fonts": [{ "family": "Inter", "weight": 400,
//!               "file": "/abs/fonts/Inter-Regular.ttf", "url": "/fonts/0",
//!               "variations": {} }],
//!   "cells": [{ "text": "Hamburgefonstiv", "family": "Inter", "weight": 400,
//!               "size": 14, "ink": [0, 0, 0], "paper": [255, 255, 255],
//!               "width": 184, "height": 37, "x": 8, "y": 22 }]
//! }
//! ```
//!
//! `x`, `y` is the left end of the line's baseline in its cell. A font is
//! read from `file`, or fetched from `url` by a page the harness serves. A
//! variable font is drawn with `wght` at its `weight` and every other axis at
//! the value `variations` gives it, as `{ "opsz": 28.0 }`. The
//! answer is every cell's RGBA pixels, `width * scale` by `height * scale`,
//! row by row and one cell after another in the manifest's order.

use serde_json::{Map, Value, json};

use crate::specimen::{Cell, DrawError, Face, Sheet};

/// The distinct faces of `sheet`, in the order the manifest lists them.
pub fn faces(sheet: &Sheet) -> Vec<&Face> {
    let mut faces: Vec<&Face> = Vec::new();
    for specimen in &sheet.specimens {
        if !faces.contains(&&specimen.face) {
            faces.push(&specimen.face);
        }
    }
    faces
}

/// The URL path the harness serves the manifest's `index`th font under.
pub fn font_url(index: usize) -> String {
    format!("/fonts/{index}")
}

/// `sheet` as a manifest.
pub fn json(sheet: &Sheet) -> Value {
    let fonts: Vec<Value> = faces(sheet)
        .iter()
        .enumerate()
        .map(|(index, face)| {
            let variations: Map<String, Value> = face
                .instance
                .iter()
                .map(|(axis, value)| (axis.clone(), json!(value)))
                .collect();
            json!({
                "family": face.family,
                "weight": face.weight,
                "file": face.file,
                "url": font_url(index),
                "variations": variations,
            })
        })
        .collect();
    let cells: Vec<Value> = sheet
        .specimens
        .iter()
        .map(|specimen| {
            let [width, height] = specimen.cell();
            let [x, y] = specimen.baseline_origin(sheet.scale);
            json!({
                "text": specimen.text,
                "family": specimen.face.family,
                "weight": specimen.face.weight,
                "size": specimen.size,
                "ink": specimen.colours.ink,
                "paper": specimen.colours.paper,
                "width": width,
                "height": height,
                "x": x,
                "y": y,
            })
        })
        .collect();
    json!({ "scale": sheet.scale, "fonts": fonts, "cells": cells })
}

/// Cuts the pixels a renderer answered `sheet`'s manifest with into its
/// cells.
pub fn cells(sheet: &Sheet, pixels: &[u8]) -> Result<Vec<Cell>, DrawError> {
    let mut rest = pixels;
    let mut cells = Vec::with_capacity(sheet.specimens.len());
    for specimen in &sheet.specimens {
        let [width, height] = specimen.cell().map(|side| side * sheet.scale);
        let length = (width * height) as usize * 4;
        let Some((rgba, after)) = rest.split_at_checked(length) else {
            return Err(DrawError::Failed(format!(
                "{} bytes answer a sheet of more: they end inside cell {}",
                pixels.len(),
                cells.len()
            )));
        };
        cells.push(Cell {
            width,
            height,
            rgba: rgba.to_vec(),
        });
        rest = after;
    }
    if rest.is_empty() {
        Ok(cells)
    } else {
        Err(DrawError::Failed(format!(
            "{} bytes answer a sheet of {}",
            pixels.len(),
            pixels.len() - rest.len()
        )))
    }
}
