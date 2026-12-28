//! Renders collected for a person to review, instead of compared with stored
//! images.
//!
//! Lumina keeps no reference images. A visual test asserts what it can state
//! about its pixels, or compares two renders of one scene made in the same run
//! ([`compare_renders`](super::compare_renders)), and passes each render worth
//! a look to [`capture`]. Normally that does nothing. With `LUMINA_RENDER_DIR`
//! set, it writes the render to `<dir>/<name>.png`. Two such runs on one
//! machine, one at the merge-base and one on a branch, then agree byte for
//! byte wherever the branch changed nothing, so every scene it moved can be
//! shown side by side: [`write_review_page`] writes that page, and
//! `scripts/review_renders.sh` runs both and calls it.

use std::fs::OpenOptions;
use std::io::BufWriter;
use std::path::{Component, Path, PathBuf};

use image::ImageEncoder;
use image::codecs::png::PngEncoder;

mod page;

pub use page::{RenderReview, ReviewError, write_review_page};

/// The environment variable naming the directory renders are collected in.
pub const RENDER_DIR_VAR: &str = "LUMINA_RENDER_DIR";

/// The directory `LUMINA_RENDER_DIR` names; `None` when it is unset or empty.
pub fn render_dir() -> Option<PathBuf> {
    std::env::var_os(RENDER_DIR_VAR)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

/// Why a render could not be collected.
#[derive(Debug)]
#[non_exhaustive]
pub enum CaptureError {
    /// The name is empty or absolute, or climbs out of the render directory.
    InvalidName(String),
    /// The buffer does not hold `width × height` RGBA8 pixels.
    BufferSize {
        /// Bytes `width × height × 4` takes
        expected: usize,
        /// Bytes the buffer holds
        actual: usize,
    },
    /// An earlier render in this run took the name. Overwriting it would
    /// drop one of the two from the review without a trace.
    DuplicateName(PathBuf),
    /// Creating the directory or the file failed.
    Io(std::io::Error),
    /// PNG encoding failed.
    Encode(image::ImageError),
}

impl std::fmt::Display for CaptureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidName(name) => write!(
                f,
                "render name {name:?} must be a relative path that stays inside the render directory"
            ),
            Self::BufferSize { expected, actual } => write!(
                f,
                "render buffer holds {actual} bytes, but its size needs {expected}"
            ),
            Self::DuplicateName(path) => write!(
                f,
                "{} was already written in this run: give each render its own name, or empty the \
                 render directory before collecting again",
                path.display()
            ),
            Self::Io(error) => write!(f, "writing the render failed: {error}"),
            Self::Encode(error) => write!(f, "encoding the render failed: {error}"),
        }
    }
}

impl std::error::Error for CaptureError {}

/// Collects a render for review. `pixels` is `width × height` RGBA8. The
/// render is written to `<LUMINA_RENDER_DIR>/<name>.png`, and its path
/// returned. With the variable unset this does nothing and returns `Ok(None)`.
///
/// `name` is a `/`-separated path such as `accessibility/reduced_transparency`.
/// A review pairs the two runs' renders by name, so the name must not change
/// while the scene stays the same. A run writes each name once and refuses a
/// second render under it.
pub fn capture(
    name: &str,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> Result<Option<PathBuf>, CaptureError> {
    match render_dir() {
        Some(dir) => capture_into(&dir, name, pixels, width, height).map(Some),
        None => Ok(None),
    }
}

/// The file, beside a run's renders, naming the GPU that drew them.
pub const RENDERER_FILE: &str = "RENDERER";

/// Records the GPU this run renders on in [`RENDERER_FILE`], beside the
/// renders [`capture`] collects, and returns its path. With
/// `LUMINA_RENDER_DIR` unset this does nothing and returns `Ok(None)`.
///
/// Two runs' renders agree byte for byte only when one renderer drew both,
/// so a review that reuses earlier renders compares this record first. A
/// driver update counts as another renderer.
pub fn record_renderer(info: &wgpu::AdapterInfo) -> Result<Option<PathBuf>, CaptureError> {
    match render_dir() {
        Some(dir) => record_renderer_into(&dir, info).map(Some),
        None => Ok(None),
    }
}

/// [`record_renderer`] into an explicit directory.
fn record_renderer_into(dir: &Path, info: &wgpu::AdapterInfo) -> Result<PathBuf, CaptureError> {
    std::fs::create_dir_all(dir).map_err(CaptureError::Io)?;
    let path = dir.join(RENDERER_FILE);
    let driver = format!("{} {}", info.driver, info.driver_info);
    let record = match driver.trim() {
        "" => format!("{} ({:?})\n", info.name, info.backend),
        driver => format!("{} ({:?}, {driver})\n", info.name, info.backend),
    };
    std::fs::write(&path, record).map_err(CaptureError::Io)?;
    Ok(path)
}

/// [`capture`] into an explicit directory.
fn capture_into(
    dir: &Path,
    name: &str,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> Result<PathBuf, CaptureError> {
    let stays_inside = Path::new(name)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    if name.is_empty() || !stays_inside {
        return Err(CaptureError::InvalidName(name.to_owned()));
    }
    let expected = width as usize * height as usize * 4;
    if pixels.len() != expected {
        return Err(CaptureError::BufferSize {
            expected,
            actual: pixels.len(),
        });
    }

    let path = dir.join(format!("{name}.png"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(CaptureError::Io)?;
    }
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::AlreadyExists => CaptureError::DuplicateName(path.clone()),
            _ => CaptureError::Io(error),
        })?;
    let encoded = PngEncoder::new(BufWriter::new(file)).write_image(
        pixels,
        width,
        height,
        image::ExtendedColorType::Rgba8,
    );
    if let Err(error) = encoded {
        // A partial file would pass for this render in the review, and would
        // refuse the next run's write as a duplicate.
        let _ = std::fs::remove_file(&path);
        return Err(CaptureError::Encode(error));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIXELS: [u8; 16] = [
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 10, 20, 30, 40,
    ];

    #[test]
    fn writes_the_pixels_under_the_name() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = capture_into(dir.path(), "family/scene", &PIXELS, 2, 2).expect("captured");
        assert_eq!(path, dir.path().join("family/scene.png"));
        let read = image::open(&path).expect("decodes").to_rgba8();
        assert_eq!(read.dimensions(), (2, 2));
        assert_eq!(read.as_raw().as_slice(), PIXELS.as_slice());
    }

    #[test]
    fn refuses_a_second_render_under_one_name() {
        let dir = tempfile::tempdir().expect("temp dir");
        capture_into(dir.path(), "scene", &PIXELS, 2, 2).expect("first");
        let second = capture_into(dir.path(), "scene", &[0; 16], 2, 2);
        assert!(matches!(second, Err(CaptureError::DuplicateName(_))));
        let kept = image::open(dir.path().join("scene.png")).expect("decodes");
        assert_eq!(kept.to_rgba8().as_raw().as_slice(), PIXELS.as_slice());
    }

    #[test]
    fn refuses_names_outside_the_directory() {
        let dir = tempfile::tempdir().expect("temp dir");
        for name in ["", "/abs", "../up", "a/../../b", "./here"] {
            let result = capture_into(dir.path(), name, &PIXELS, 2, 2);
            assert!(
                matches!(result, Err(CaptureError::InvalidName(_))),
                "{name:?}: {result:?}"
            );
        }
    }

    #[test]
    fn the_renderer_record_names_the_gpu_and_its_driver() {
        let dir = tempfile::tempdir().expect("temp dir");
        let info = wgpu::AdapterInfo {
            name: "Test GPU".into(),
            vendor: 0,
            device: 0,
            device_type: wgpu::DeviceType::DiscreteGpu,
            device_pci_bus_id: String::new(),
            driver: "testdriver".into(),
            driver_info: "1.2.3".into(),
            backend: wgpu::Backend::Vulkan,
            subgroup_min_size: 0,
            subgroup_max_size: 0,
            transient_saves_memory: Some(false),
            limit_bucket: None,
        };
        let path = record_renderer_into(dir.path(), &info).expect("recorded");
        assert_eq!(path, dir.path().join(RENDERER_FILE));
        let record = std::fs::read_to_string(&path).expect("readable");
        assert_eq!(record, "Test GPU (Vulkan, testdriver 1.2.3)\n");

        // Metal reports no driver; the record leaves the gap out.
        let metal = wgpu::AdapterInfo {
            name: "Test GPU".into(),
            backend: wgpu::Backend::Metal,
            driver: String::new(),
            driver_info: String::new(),
            ..info
        };
        record_renderer_into(dir.path(), &metal).expect("recorded");
        let record = std::fs::read_to_string(&path).expect("readable");
        assert_eq!(record, "Test GPU (Metal)\n");
    }

    #[test]
    fn refuses_a_buffer_of_the_wrong_size() {
        let dir = tempfile::tempdir().expect("temp dir");
        let result = capture_into(dir.path(), "scene", &PIXELS[..12], 2, 2);
        assert!(matches!(
            result,
            Err(CaptureError::BufferSize {
                expected: 16,
                actual: 12
            })
        ));
        assert!(!dir.path().join("scene.png").exists());
    }
}
