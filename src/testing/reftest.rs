//! Two renders that should agree, compared in the run that made them.
//!
//! A reftest draws one picture two ways: the route under test, and a
//! simpler route known to draw the same thing. Both renders come from one
//! GPU in one run and are compared with each other, so no stored image is
//! involved and the test runs on any GPU.

use std::path::{Path, PathBuf};

/// How far two renders may disagree and still match: at most `max_pixels`
/// pixels may differ at all, and none by more than `max_difference` levels in
/// any channel. This is the shape of a Firefox reftest's
/// `fuzzy(maxDifference, totalPixels)`. A test that needs fuzz states why
/// beside the value, because fuzz is where a real difference can hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fuzz {
    /// Largest per-channel difference, in levels (0–255), any pixel may have
    pub max_difference: u8,
    /// How many pixels may differ at all
    pub max_pixels: usize,
}

impl Fuzz {
    /// Byte-identical.
    pub const EXACT: Self = Self {
        max_difference: 0,
        max_pixels: 0,
    };
}

/// How two renders of one size differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderDiff {
    /// Pixels where any channel differs
    pub differing_pixels: usize,
    /// Largest per-channel difference, in levels
    pub max_difference: u8,
    /// Smallest rectangle holding every differing pixel, as inclusive
    /// `[x0, y0, x1, y1]`; `None` when the renders are identical
    pub bounds: Option<[u32; 4]>,
}

impl RenderDiff {
    /// Compares two RGBA8 buffers of one size, `width` pixels per row.
    fn between(reference: &[u8], test: &[u8], width: u32) -> Self {
        let mut diff = Self {
            differing_pixels: 0,
            max_difference: 0,
            bounds: None,
        };
        let pixels = reference
            .as_chunks::<4>()
            .0
            .iter()
            .zip(test.as_chunks::<4>().0);
        for (index, (a, b)) in pixels.enumerate() {
            let difference = pixel_difference(a, b);
            if difference == 0 {
                continue;
            }
            diff.differing_pixels += 1;
            diff.max_difference = diff.max_difference.max(difference);
            let (x, y) = (
                (index % width as usize) as u32,
                (index / width as usize) as u32,
            );
            diff.bounds = Some(match diff.bounds {
                None => [x, y, x, y],
                Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
            });
        }
        diff
    }

    /// Whether the difference stays inside `fuzz`.
    pub fn within(&self, fuzz: Fuzz) -> bool {
        self.differing_pixels <= fuzz.max_pixels && self.max_difference <= fuzz.max_difference
    }
}

/// Largest per-channel difference between two RGBA8 pixels.
fn pixel_difference(a: &[u8], b: &[u8]) -> u8 {
    a.iter()
        .zip(b)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0)
}

/// Two renders that should agree, and don't.
///
/// `Debug` prints the same message as `Display`, so a failed `expect` reads
/// as the explanation rather than a field dump.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RenderMismatch {
    /// A buffer does not hold `width × height` RGBA8 pixels.
    Size {
        /// The comparison's name
        name: String,
        /// Bytes `width × height × 4` takes
        expected: usize,
        /// Bytes in the reference render
        reference: usize,
        /// Bytes in the render under test
        test: usize,
    },
    /// The renders differ by more than the fuzz allows.
    Pixels {
        /// The comparison's name
        name: String,
        /// How they differ
        diff: RenderDiff,
        /// What was allowed
        fuzz: Fuzz,
        /// Where the reference, test and diff images were saved, or why
        /// saving them failed
        saved: Result<PathBuf, String>,
    },
}

impl std::fmt::Display for RenderMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Size {
                name,
                expected,
                reference,
                test,
            } => write!(
                f,
                "{name}: the reference render holds {reference} bytes and the test render \
                 {test}, but the size needs {expected}"
            ),
            Self::Pixels {
                name,
                diff,
                fuzz,
                saved,
            } => {
                write!(
                    f,
                    "{name}: {} pixels differ, by up to {} levels",
                    diff.differing_pixels, diff.max_difference
                )?;
                if let Some([x0, y0, x1, y1]) = diff.bounds {
                    write!(f, ", within ({x0}, {y0})–({x1}, {y1})")?;
                }
                write!(
                    f,
                    "; allowed: {} pixels by up to {} levels. ",
                    fuzz.max_pixels, fuzz.max_difference
                )?;
                match saved {
                    Ok(dir) => write!(
                        f,
                        "reference.png, test.png and diff.png are under {}",
                        dir.display()
                    ),
                    Err(error) => write!(f, "saving the renders failed: {error}"),
                }
            }
        }
    }
}

impl std::fmt::Debug for RenderMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for RenderMismatch {}

/// Compares two RGBA8 renders of one `width × height` frame. They match when
/// they differ by no more than `fuzz` allows.
///
/// On a mismatch the reference, the test render and a diff image are saved
/// under `<target>/render-mismatch/<name>/`, where `<target>` is
/// `CARGO_TARGET_DIR` or `target`, and the error says where.
pub fn compare_renders(
    name: &str,
    reference: &[u8],
    test: &[u8],
    width: u32,
    height: u32,
    fuzz: Fuzz,
) -> Result<RenderDiff, RenderMismatch> {
    let target = std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into());
    compare_saving_under(
        &Path::new(&target).join("render-mismatch"),
        name,
        reference,
        test,
        (width, height),
        fuzz,
    )
}

/// [`compare_renders`], saving a mismatch under `root/<name>/`.
fn compare_saving_under(
    root: &Path,
    name: &str,
    reference: &[u8],
    test: &[u8],
    (width, height): (u32, u32),
    fuzz: Fuzz,
) -> Result<RenderDiff, RenderMismatch> {
    let expected = width as usize * height as usize * 4;
    if reference.len() != expected || test.len() != expected {
        return Err(RenderMismatch::Size {
            name: name.to_owned(),
            expected,
            reference: reference.len(),
            test: test.len(),
        });
    }
    let diff = RenderDiff::between(reference, test, width);
    if diff.within(fuzz) {
        return Ok(diff);
    }
    let dir = root.join(name);
    let saved = save_mismatch(&dir, reference, test, width, height)
        .map(|()| dir)
        .map_err(|error| error.to_string());
    Err(RenderMismatch::Pixels {
        name: name.to_owned(),
        diff,
        fuzz,
        saved,
    })
}

/// Writes `reference.png`, `test.png` and `diff.png` into `dir`.
fn save_mismatch(
    dir: &Path,
    reference: &[u8],
    test: &[u8],
    width: u32,
    height: u32,
) -> Result<(), image::ImageError> {
    std::fs::create_dir_all(dir).map_err(image::ImageError::IoError)?;
    let save = |file: &str, pixels: &[u8]| {
        image::save_buffer(
            dir.join(file),
            pixels,
            width,
            height,
            image::ColorType::Rgba8,
        )
    };
    save("reference.png", reference)?;
    save("test.png", test)?;
    save("diff.png", &diff_image(reference, test))
}

/// A picture of where two renders differ: the reference's luminance dimmed
/// to a quarter for context, and each differing pixel in red, bright enough
/// to see even when it differs by a single level.
fn diff_image(reference: &[u8], test: &[u8]) -> Vec<u8> {
    reference
        .as_chunks::<4>()
        .0
        .iter()
        .zip(test.as_chunks::<4>().0)
        .flat_map(|(a, b)| match pixel_difference(a, b) {
            0 => {
                let luma = (u16::from(a[0]) * 2 + u16::from(a[1]) * 5 + u16::from(a[2])) / 8;
                let dim = (luma / 4) as u8;
                [dim, dim, dim, 255]
            }
            difference => [128u8.saturating_add(difference / 2), 0, 0, 255],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(pixels: &[[u8; 4]]) -> Vec<u8> {
        pixels.iter().flatten().copied().collect()
    }

    #[test]
    fn identical_renders_match_exactly() {
        let a = frame(&[[1, 2, 3, 255]; 4]);
        let diff = compare_renders("same", &a, &a, 2, 2, Fuzz::EXACT).expect("match");
        assert_eq!(diff.differing_pixels, 0);
        assert_eq!(diff.bounds, None);
    }

    #[test]
    fn reports_count_size_and_place_of_a_difference() {
        let a = frame(&[[0, 0, 0, 255]; 6]);
        let mut b = a.clone();
        b[4 * 4] = 3; // pixel 4: (1, 1) in a 3-wide frame
        b[5 * 4 + 2] = 9; // pixel 5: (2, 1)
        let diff = RenderDiff::between(&a, &b, 3);
        assert_eq!(diff.differing_pixels, 2);
        assert_eq!(diff.max_difference, 9);
        assert_eq!(diff.bounds, Some([1, 1, 2, 1]));
    }

    #[test]
    fn fuzz_bounds_both_the_count_and_the_size() {
        let diff = RenderDiff {
            differing_pixels: 2,
            max_difference: 9,
            bounds: Some([0, 0, 1, 0]),
        };
        let fuzz = |max_difference, max_pixels| Fuzz {
            max_difference,
            max_pixels,
        };
        assert!(diff.within(fuzz(9, 2)));
        assert!(!diff.within(fuzz(8, 2)), "a pixel past the difference");
        assert!(!diff.within(fuzz(9, 1)), "more pixels than allowed");
        assert!(!diff.within(Fuzz::EXACT));
    }

    #[test]
    fn a_mismatch_saves_both_renders_and_a_diff() {
        let root = tempfile::tempdir().expect("temp dir");
        let a = frame(&[[0, 0, 0, 255]; 4]);
        let mut b = a.clone();
        b[0] = 40;
        let error = compare_saving_under(root.path(), "family/case", &a, &b, (2, 2), Fuzz::EXACT)
            .expect_err("differs");
        let dir = root.path().join("family/case");
        assert!(
            matches!(&error, RenderMismatch::Pixels { saved: Ok(saved), .. } if *saved == dir),
            "{error}"
        );
        for file in ["reference.png", "test.png"] {
            assert!(dir.join(file).exists(), "{file}");
        }
        let diff = image::open(dir.join("diff.png")).expect("diff").to_rgba8();
        assert_eq!(diff.get_pixel(0, 0).0, [148, 0, 0, 255]);
        assert_eq!(diff.get_pixel(1, 0).0, [0, 0, 0, 255]);
    }

    #[test]
    fn a_wrong_sized_buffer_is_a_size_mismatch() {
        let a = frame(&[[0; 4]; 4]);
        let error = compare_renders("short", &a, &a[..12], 2, 2, Fuzz::EXACT).expect_err("size");
        assert!(matches!(error, RenderMismatch::Size { test: 12, .. }));
    }

    #[test]
    fn the_message_names_what_differs_and_where_to_look() {
        let error = RenderMismatch::Pixels {
            name: "family/scene".into(),
            diff: RenderDiff {
                differing_pixels: 3,
                max_difference: 7,
                bounds: Some([4, 5, 6, 7]),
            },
            fuzz: Fuzz::EXACT,
            saved: Ok(PathBuf::from("target/render-mismatch/family/scene")),
        };
        assert_eq!(
            format!("{error:?}"),
            "family/scene: 3 pixels differ, by up to 7 levels, within (4, 5)–(6, 7); allowed: \
             0 pixels by up to 0 levels. reference.png, test.png and diff.png are under \
             target/render-mismatch/family/scene"
        );
    }
}
