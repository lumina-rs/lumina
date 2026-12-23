//! Decoding raster image sources to the size their box needs, on worker
//! threads when the host can be woken and inline when it cannot.
//!
//! A photograph decodes at its native resolution however small it is drawn:
//! nothing cheaper exists, because no decoder in the tree can decode to a
//! size. That cost — 29.6 ms for a 12 MP JPEG (`benches/raster_image.rs`) —
//! is three dropped frames at 120 Hz, arriving exactly when a gallery
//! scrolls. So the decode happens on a worker, the view renders without a
//! texture for a frame or two, and the finished pixels wake the host.
//!
//! Waking is the whole reason this is conditional. A host that cannot be
//! woken would never draw the frame that shows the image, so with no waker
//! installed every decode runs inline — which is also what keeps headless
//! rendering single-pass and its goldens deterministic.

use std::collections::HashSet;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use super::textures::{
    AnimatedImageData, Mipmaps, RedrawWaker, TextureError, decode_animated_image, is_animated_image,
};
use crate::api::ImageFit;

/// The smallest longest-edge size a raster image decodes to. The sizes above
/// it double up to the device's longest texture side ([`ladder_step`]): a
/// photograph in a thumbnail grid has no business occupying its native
/// resolution, and a box that grows by a pixel has no business re-decoding
/// it — the ladder buys both, at the cost of at most one step of
/// oversampling.
const RASTER_DECODE_FLOOR: u32 = 256;

/// Downscale ratio at or above which a box average replaces Lanczos3. Below
/// it the box is one or two pixels wide and aliases; above it Lanczos3 costs
/// 4-28x for a shrinking advantage (`benches/raster_image.rs`).
const BOX_AVERAGE_RATIO: f32 = 1.5;

/// Decodes encoded image bytes to RGBA8, applying the EXIF orientation the
/// file asks for.
///
/// `image::load_from_memory` skips orientation, which leaves every photograph
/// shot in portrait lying on its side. Going through the decoder costs nothing
/// measurable (`benches/raster_image.rs`) and is the only way to read the tag.
pub(crate) fn decode_rgba(bytes: &[u8]) -> Result<image::RgbaImage, TextureError> {
    use image::ImageDecoder;

    let decode_error = |e: image::ImageError| TextureError::Decode(e.to_string());
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| TextureError::Decode(e.to_string()))?
        .into_decoder()
        .map_err(decode_error)?;
    // A file with no EXIF chunk reports `NoTransforms`; only a malformed one
    // errors, and a photo that decodes is worth showing unrotated.
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    img.apply_orientation(orientation);
    Ok(img.into_rgba8())
}

/// The pixel size these bytes describe, with EXIF orientation applied — so a
/// photograph shot in portrait reports portrait.
///
/// Only the header is read; not one pixel is decoded. That is the whole point:
/// a gallery that sizes its tiles to the shapes of their images needs every
/// aspect ratio before it can place the first one, and learning them by
/// decoding would cost a folder's worth of milliseconds and a screen that
/// lays out twice.
pub fn image_dimensions(bytes: &[u8]) -> Result<(u32, u32), TextureError> {
    use image::ImageDecoder;
    use image::metadata::Orientation;

    let decode_error = |e: image::ImageError| TextureError::Decode(e.to_string());
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| TextureError::Decode(e.to_string()))?
        .into_decoder()
        .map_err(decode_error)?;
    // Same tolerance as `decode_rgba`: a missing EXIF chunk is not a failure,
    // and an image whose size is known is worth reporting untransposed.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let (width, height) = decoder.dimensions();

    Ok(match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (height, width),
        Orientation::NoTransforms
        | Orientation::Rotate180
        | Orientation::FlipHorizontal
        | Orientation::FlipVertical => (width, height),
    })
}

/// The longest edge `intrinsic` should decode to for a physical `box_size`
/// under `fit`: the first ladder step that covers what the fit needs, capped
/// at the image's own longest edge so an image is never scaled up to a step.
///
/// A zero-sized box asks for the smallest step rather than nothing — a view
/// mid-animation or briefly collapsed still resolves, just coarsely.
pub(crate) fn demanded_longest_edge(
    intrinsic: (u32, u32),
    box_size: (u32, u32),
    fit: ImageFit,
) -> f32 {
    let (src_w, src_h) = (intrinsic.0.max(1) as f32, intrinsic.1.max(1) as f32);
    let (box_w, box_h) = (box_size.0 as f32, box_size.1 as f32);
    let (fx, fy) = (box_w / src_w, box_h / src_h);

    // Cover crops, so the box is filled by the larger factor; Contain and
    // ScaleDown letterbox on the smaller. Fill stretches each axis
    // independently, and undersampling either one is visible.
    let factor = match fit {
        ImageFit::Cover | ImageFit::Fill => fx.max(fy),
        ImageFit::Contain | ImageFit::ScaleDown => fx.min(fy),
    };

    src_w.max(src_h) * factor.min(1.0)
}

/// The longest edge an image of `intrinsic` size decodes to for a box of
/// `box_size` physical pixels drawn with `fit`, on a device whose textures
/// stop at `max_side`: the first rung at or above what the box needs, the
/// rungs doubling from [`RASTER_DECODE_FLOOR`] up to `max_side`, and never
/// past the image itself. A box needing more than `max_side` gets `max_side`.
pub(crate) fn ladder_step(
    intrinsic: (u32, u32),
    box_size: (u32, u32),
    fit: ImageFit,
    max_side: u32,
) -> u32 {
    let needed = demanded_longest_edge(intrinsic, box_size, fit);
    let longest = intrinsic.0.max(intrinsic.1).max(1);
    let mut step = RASTER_DECODE_FLOOR.min(max_side);
    while (step as f32) < needed && step < max_side {
        step = step.saturating_mul(2).min(max_side);
    }
    step.min(longest)
}

/// `image` within `max_side` texels on its longest edge, and whether it had
/// to shrink to get there.
pub(crate) fn fit_to_side(image: image::RgbaImage, max_side: u32) -> (image::RgbaImage, bool) {
    let longest = image.width().max(image.height());
    if longest <= max_side {
        return (image, false);
    }
    (downscale_to_step(image, max_side), true)
}

/// [`fit_to_side`] for a float image, filtered linearly: its values are
/// radiance, so averaging them is exact where a gamma-space filter is not.
#[cfg(feature = "hdr")]
pub(crate) fn fit_float_to_side(
    image: image::Rgba32FImage,
    max_side: u32,
) -> (image::Rgba32FImage, bool) {
    let (w, h) = image.dimensions();
    let longest = w.max(h);
    if longest <= max_side {
        return (image, false);
    }
    let factor = max_side as f32 / longest as f32;
    let target_w = ((w as f32 * factor).round() as u32).clamp(1, max_side);
    let target_h = ((h as f32 * factor).round() as u32).clamp(1, max_side);
    let fitted = image::imageops::resize(
        &image,
        target_w,
        target_h,
        image::imageops::FilterType::Triangle,
    );
    (fitted, true)
}

/// How a decode at `step` should sample its mip chain when the draw needs
/// `needed` pixels along the longest edge.
///
/// The rungs double and `step` is the first one at or above `needed`, so above
/// the ladder's floor the decode is always inside 2x of the draw and mip 0 is
/// the only level at or above the drawn size — descending the chain there
/// blends in an upscale of mip 0 and softens the image for nothing.
///
/// The floor is where the two part company. A 64 px thumbnail of a 4000 px
/// photo still decodes to 256 because 256 is the smallest rung, and a draw that
/// minifies by 4x needs the chain to avoid aliasing.
pub(crate) fn mip_policy(step: u32, needed: f32) -> Mipmaps {
    if (step as f32) < 2.0 * needed {
        Mipmaps::TopLevelOnly
    } else {
        Mipmaps::Trilinear
    }
}

/// Scales `image` so its longest edge is `step`, preserving aspect ratio.
///
/// Returns the image untouched when it is already at or below the step, which
/// is what makes the top of the ladder a native decode rather than an upscale.
pub(crate) fn downscale_to_step(image: image::RgbaImage, step: u32) -> image::RgbaImage {
    let (w, h) = image.dimensions();
    let longest = w.max(h);
    if step >= longest {
        return image;
    }
    let factor = step as f32 / longest as f32;
    let target_w = ((w as f32 * factor).round() as u32).max(1);
    let target_h = ((h as f32 * factor).round() as u32).max(1);

    if longest as f32 / step as f32 >= BOX_AVERAGE_RATIO {
        image::imageops::thumbnail(&image, target_w, target_h)
    } else {
        image::imageops::resize(
            &image,
            target_w,
            target_h,
            image::imageops::FilterType::Lanczos3,
        )
    }
}

/// Decode workers are cheap next to the images they decode, but a photo
/// library is not a reason to own the machine. Four is enough to keep a
/// scroll fed without starving the frame it is feeding.
const MAX_DECODE_WORKERS: usize = 4;

/// Worker count for `cores` logical CPUs: leaves one core for the UI/render
/// thread and caps background decoding at [`MAX_DECODE_WORKERS`].
fn worker_count_for(cores: usize) -> usize {
    cores.saturating_sub(1).clamp(1, MAX_DECODE_WORKERS)
}

/// One image to decode, and the box that decides how much of it to keep.
struct DecodeJob {
    hash: u64,
    data: Arc<[u8]>,
    box_size: (u32, u32),
    fit: ImageFit,
    /// The device's longest texture side, which tops the ladder.
    max_side: u32,
}

/// A finished decode, ready to upload.
pub(crate) struct DecodedRaster {
    pub hash: u64,
    /// The ladder step the worker settled on, known only once the image's
    /// own dimensions were.
    pub step: u32,
    /// The mip policy that step implies for the box this decode was asked for.
    pub mipmaps: Mipmaps,
    pub intrinsic: (u32, u32),
    pub pixels: image::RgbaImage,
    /// Present when the source decoded into 2+ animation frames (GIF, APNG,
    /// animated WebP), already downscaled to `step`.
    pub animation: Option<AnimatedImageData>,
}

/// What a worker sends back: pixels, or the news that these bytes never
/// will be pixels.
enum DecodeOutcome {
    Ready(Box<DecodedRaster>),
    Failed { hash: u64, error: String },
}

/// A pool of decode workers and the bookkeeping that keeps one image from
/// being decoded twice at once.
pub(crate) struct RasterDecoder {
    jobs: Sender<DecodeJob>,
    finished: Receiver<DecodeOutcome>,
    /// Decodes handed to a worker and not yet collected. The step is `None`
    /// until the image's dimensions are known, which is the one request that
    /// cannot name its own step.
    in_flight: HashSet<(u64, Option<u32>)>,
    /// Sources that failed to decode. Without this the resolve pass would
    /// hand the same doomed bytes to a worker every frame, forever.
    failed: HashSet<u64>,
    /// Sources added to `failed` since the last [`take_new_failures`].
    ///
    /// [`take_new_failures`]: Self::take_new_failures
    new_failures: usize,
    _workers: Vec<JoinHandle<()>>,
}

impl RasterDecoder {
    /// Spawns the pool, or returns `None` on a platform with no threads to
    /// spawn — web, where decoding stays inline on the one thread there is.
    ///
    /// `wake` runs on a worker thread each time a decode finishes.
    pub(crate) fn new(wake: RedrawWaker) -> Option<Self> {
        let (jobs, job_rx) = channel::<DecodeJob>();
        let (done_tx, finished) = channel::<DecodeOutcome>();
        let job_rx = Arc::new(Mutex::new(job_rx));

        let count = std::thread::available_parallelism().map_or(1, |n| worker_count_for(n.get()));
        let workers: Vec<_> = (0..count)
            .filter_map(|i| {
                let jobs = Arc::clone(&job_rx);
                let done = done_tx.clone();
                let wake = Arc::clone(&wake);
                std::thread::Builder::new()
                    .name(format!("lumina-image-decode-{i}"))
                    .spawn(move || decode_worker(&jobs, &done, wake.as_ref()))
                    .inspect_err(|error| {
                        tracing::debug!("no image decode worker: {error}");
                    })
                    .ok()
            })
            .collect();
        if workers.is_empty() {
            return None;
        }

        Some(Self {
            jobs,
            finished,
            in_flight: HashSet::new(),
            failed: HashSet::new(),
            new_failures: 0,
            _workers: workers,
        })
    }

    /// Queues a decode unless this source is already in flight at this step,
    /// or has already failed. Returns whether anything was queued.
    ///
    /// `step` is the ladder step the caller expects, or `None` when the
    /// image's dimensions are not known yet and the worker has to pick.
    pub(crate) fn request(
        &mut self,
        hash: u64,
        step: Option<u32>,
        data: &Arc<[u8]>,
        box_size: (u32, u32),
        fit: ImageFit,
        max_side: u32,
    ) -> bool {
        if self.failed.contains(&hash) || !self.in_flight.insert((hash, step)) {
            return false;
        }
        let job = DecodeJob {
            hash,
            data: Arc::clone(data),
            box_size,
            fit,
            max_side,
        };
        if self.jobs.send(job).is_err() {
            // Every worker is gone; nothing will ever complete this.
            self.in_flight.remove(&(hash, step));
            if self.failed.insert(hash) {
                self.new_failures += 1;
            }
            return false;
        }
        true
    }

    /// Sources that failed to decode since the last call.
    pub(crate) fn take_new_failures(&mut self) -> usize {
        std::mem::take(&mut self.new_failures)
    }

    /// Collects every decode that has finished since the last call.
    pub(crate) fn collect(&mut self) -> Vec<DecodedRaster> {
        let mut ready = Vec::new();
        for outcome in self.finished.try_iter() {
            match outcome {
                DecodeOutcome::Ready(decoded) => {
                    self.in_flight.remove(&(decoded.hash, None));
                    self.in_flight.remove(&(decoded.hash, Some(decoded.step)));
                    ready.push(*decoded);
                }
                DecodeOutcome::Failed { hash, error } => {
                    self.in_flight.retain(|&(h, _)| h != hash);
                    if self.failed.insert(hash) {
                        self.new_failures += 1;
                    }
                    tracing::warn!("raster image decode failed, view renders without it: {error}");
                }
            }
        }
        ready
    }

    /// Whether this source has already been found undecodable.
    pub(crate) fn has_failed(&self, hash: u64) -> bool {
        self.failed.contains(&hash)
    }
}

fn decode_worker(
    jobs: &Mutex<Receiver<DecodeJob>>,
    done: &Sender<DecodeOutcome>,
    wake: &(dyn Fn() + Send + Sync),
) {
    loop {
        // The lock is held only long enough to take a job, never across a
        // decode, so the workers actually run in parallel.
        let job = {
            let Ok(rx) = jobs.lock() else {
                return; // A worker panicked mid-decode; the pool is done.
            };
            match rx.recv() {
                Ok(job) => job,
                Err(_) => return, // The manager dropped the sender.
            }
        };

        let outcome = if is_animated_image(&job.data) {
            match decode_animated_image(&job.data) {
                Ok(anim) if anim.is_animated() => {
                    let intrinsic = anim.dimensions();
                    let step = ladder_step(intrinsic, job.box_size, job.fit, job.max_side);
                    let scaled = anim.downscale_all_frames(step);
                    let (w, h) = scaled.dimensions();
                    let first_pixels = scaled
                        .frames()
                        .first()
                        .and_then(|f| image::RgbaImage::from_raw(w, h, f.pixels.clone()));
                    match first_pixels {
                        Some(pixels) => DecodeOutcome::Ready(Box::new(DecodedRaster {
                            hash: job.hash,
                            step,
                            mipmaps: Mipmaps::None,
                            intrinsic,
                            pixels,
                            animation: Some(scaled),
                        })),
                        None => DecodeOutcome::Failed {
                            hash: job.hash,
                            error: "animated image frame buffer size mismatch".into(),
                        },
                    }
                }
                Ok(single) => {
                    let intrinsic = single.dimensions();
                    let needed = demanded_longest_edge(intrinsic, job.box_size, job.fit);
                    let step = ladder_step(intrinsic, job.box_size, job.fit, job.max_side);
                    let first = single.into_frames().into_iter().next();
                    match first.and_then(|f| {
                        image::RgbaImage::from_raw(intrinsic.0, intrinsic.1, f.pixels)
                    }) {
                        Some(image) => DecodeOutcome::Ready(Box::new(DecodedRaster {
                            hash: job.hash,
                            step,
                            mipmaps: mip_policy(step, needed),
                            intrinsic,
                            pixels: downscale_to_step(image, step),
                            animation: None,
                        })),
                        None => DecodeOutcome::Failed {
                            hash: job.hash,
                            error: "empty animated image".into(),
                        },
                    }
                }
                Err(error) => DecodeOutcome::Failed {
                    hash: job.hash,
                    error: error.to_string(),
                },
            }
        } else {
            match decode_rgba(&job.data) {
                Ok(image) => {
                    let intrinsic = image.dimensions();
                    let needed = demanded_longest_edge(intrinsic, job.box_size, job.fit);
                    let step = ladder_step(intrinsic, job.box_size, job.fit, job.max_side);
                    DecodeOutcome::Ready(Box::new(DecodedRaster {
                        hash: job.hash,
                        step,
                        mipmaps: mip_policy(step, needed),
                        intrinsic,
                        pixels: downscale_to_step(image, step),
                        animation: None,
                    }))
                }
                Err(error) => DecodeOutcome::Failed {
                    hash: job.hash,
                    error: error.to_string(),
                },
            }
        };

        if done.send(outcome).is_err() {
            return; // The manager is gone.
        }
        wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A desktop GPU's longest texture side, past every rung these tests reach.
    const DESKTOP: u32 = 16384;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;

    // ==================== Decode Pool Tests ====================

    /// A decoder whose waker reports each wake over a channel.
    fn decoder_with_wake_signal() -> (RasterDecoder, Receiver<()>) {
        let (woke_tx, woke_rx) = channel();
        let waker: RedrawWaker = Arc::new(move || {
            let _ = woke_tx.send(());
        });
        (
            RasterDecoder::new(waker).expect("this platform has threads"),
            woke_rx,
        )
    }

    fn png_bytes(width: u32, height: u32) -> Arc<[u8]> {
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(width, height))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .expect("encode png");
        out.into()
    }

    /// Waits for one wake, then collects — the decode is only guaranteed to
    /// be visible after the wake that announces it.
    fn wait_for_decode(decoder: &mut RasterDecoder, woke: &Receiver<()>) -> Vec<DecodedRaster> {
        match woke.recv_timeout(Duration::from_secs(10)) {
            Ok(()) => decoder.collect(),
            Err(RecvTimeoutError::Timeout) => panic!("decode never woke the host"),
            Err(RecvTimeoutError::Disconnected) => panic!("the decode pool died"),
        }
    }

    /// A decode runs on a worker, wakes the host, and comes back sized to the
    /// box rather than to the image.
    #[test]
    fn decode_lands_sized_and_wakes_the_host() {
        let (mut decoder, woke) = decoder_with_wake_signal();
        let data = png_bytes(1024, 768);

        assert!(
            decoder.request(1, None, &data, (180, 180), ImageFit::Cover, DESKTOP),
            "an unseen source is queued"
        );

        let ready = wait_for_decode(&mut decoder, &woke);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].hash, 1);
        assert_eq!(ready[0].intrinsic, (1024, 768));
        assert_eq!(
            ready[0].step, 256,
            "the worker picks the step it decoded to"
        );
        assert_eq!(ready[0].pixels.dimensions(), (256, 192));
    }

    /// Two views of one photograph in a single pass decode it once.
    #[test]
    fn a_source_in_flight_is_not_queued_twice() {
        let (mut decoder, woke) = decoder_with_wake_signal();
        let data = png_bytes(512, 512);

        assert!(decoder.request(2, None, &data, (180, 180), ImageFit::Cover, DESKTOP));
        assert!(
            !decoder.request(2, None, &data, (180, 180), ImageFit::Cover, DESKTOP),
            "the second view of the same image waits on the first decode"
        );

        let ready = wait_for_decode(&mut decoder, &woke);
        assert_eq!(ready.len(), 1, "one decode, not two");

        // Once collected, the same source can be asked for again — at another
        // step, which is what a zoom does.
        assert!(decoder.request(2, Some(512), &data, (512, 512), ImageFit::Cover, DESKTOP));
    }

    /// Bytes that will never decode are attempted once. Retrying them every
    /// frame would keep a worker busy for as long as the view exists.
    #[test]
    fn a_failed_source_is_attempted_once() {
        let (mut decoder, woke) = decoder_with_wake_signal();
        let garbage: Arc<[u8]> = Arc::from(&b"this is not an image"[..]);

        assert!(decoder.request(3, None, &garbage, (180, 180), ImageFit::Cover, DESKTOP));
        let ready = wait_for_decode(&mut decoder, &woke);
        assert!(ready.is_empty(), "a failure yields no pixels");
        assert!(decoder.has_failed(3));
        assert!(
            !decoder.request(3, None, &garbage, (180, 180), ImageFit::Cover, DESKTOP),
            "a known-bad source is never queued again"
        );
    }

    /// A failure clears the in-flight mark it was holding, whatever step it
    /// was recorded under — otherwise a later, valid request for the same
    /// bytes would be silently swallowed.
    #[test]
    fn a_failure_releases_its_in_flight_slot() {
        let (mut decoder, woke) = decoder_with_wake_signal();
        let garbage: Arc<[u8]> = Arc::from(&b"still not an image"[..]);

        decoder.request(4, Some(256), &garbage, (180, 180), ImageFit::Cover, DESKTOP);
        wait_for_decode(&mut decoder, &woke);
        assert!(decoder.in_flight.is_empty(), "nothing is left in flight");
    }

    // ==================== Decode Ladder Tests ====================

    /// A 12 MP photo in a thumbnail box decodes at the smallest step, which is
    /// the whole point of the ladder.
    #[test]
    fn ladder_step_thumbnails_a_photo() {
        assert_eq!(
            ladder_step((4032, 3024), (180, 180), ImageFit::Cover, DESKTOP),
            256
        );
    }

    /// Cover fills the box on the longer factor, Contain on the shorter, so a
    /// square box over a 4:3 image asks Cover for more pixels than Contain.
    #[test]
    fn ladder_step_follows_the_fit_mode() {
        let cover = ladder_step((4032, 3024), (700, 700), ImageFit::Cover, DESKTOP);
        let contain = ladder_step((4032, 3024), (700, 700), ImageFit::Contain, DESKTOP);
        assert_eq!(cover, 1024, "cover scales until the short edge fills 700");
        assert_eq!(contain, 1024, "contain scales until the long edge fits 700");
        assert!(cover >= contain);

        // Widening the box separates them: cover now needs the width filled.
        let wide_cover = ladder_step((4032, 3024), (2000, 700), ImageFit::Cover, DESKTOP);
        let wide_contain = ladder_step((4032, 3024), (2000, 700), ImageFit::Contain, DESKTOP);
        assert_eq!(wide_cover, 2048);
        assert_eq!(wide_contain, 1024);
    }

    /// The step never exceeds the image, so the top of the ladder is a native
    /// decode rather than an upscale.
    #[test]
    fn ladder_step_never_upscales() {
        assert_eq!(
            ladder_step((96, 64), (4000, 4000), ImageFit::Cover, DESKTOP),
            96
        );
        assert_eq!(
            ladder_step((300, 200), (4000, 4000), ImageFit::Cover, DESKTOP),
            300
        );
    }

    /// The regression this policy exists for: a 320x160 source letterboxed into
    /// a 160x120 box draws at 160x80 from a 256-wide decode. Trilinear lands at
    /// LOD 0.68 and blends in mip 1 (128x64) upscaled back to 160x80.
    #[test]
    fn a_decode_sized_to_its_box_samples_only_the_top_level() {
        let src = (320, 160);
        let box_size = (160, 120);

        let needed = demanded_longest_edge(src, box_size, ImageFit::Contain);
        let step = ladder_step(src, box_size, ImageFit::Contain, DESKTOP);
        assert_eq!(needed, 160.0);
        assert_eq!(step, 256);
        assert_eq!(mip_policy(step, needed), Mipmaps::TopLevelOnly);

        // Cover on the same box was never blurred, and must not change.
        let needed = demanded_longest_edge(src, box_size, ImageFit::Cover);
        let step = ladder_step(src, box_size, ImageFit::Cover, DESKTOP);
        assert_eq!(needed, 240.0);
        assert_eq!(mip_policy(step, needed), Mipmaps::TopLevelOnly);
    }

    /// Above the floor the rungs double, so the decode is always inside 2x of
    /// the draw and the chain is never the right sample.
    #[test]
    fn above_the_floor_the_ladder_always_implies_top_level() {
        for needed in [257.0_f32, 400.0, 511.0, 512.0, 1023.0, 2048.0] {
            let src = (4000, 4000);
            let step = ladder_step(
                src,
                (needed as u32, needed as u32),
                ImageFit::Cover,
                DESKTOP,
            );
            assert_eq!(
                mip_policy(step, needed),
                Mipmaps::TopLevelOnly,
                "step {step} for a {needed}px draw should sample the top level"
            );
            assert!((step as f32) < 2.0 * needed);
        }
    }

    /// Below the floor a decode can be many times the draw, and there the chain
    /// is what stops it aliasing. Clamping everything would trade this bug for
    /// a worse one.
    #[test]
    fn below_the_floor_the_chain_is_still_needed() {
        // Cover fills the short edge, so a square box of `e` demands 4/3 e.
        let src = (4000, 3000);
        for box_edge in [16, 40, 64, 96] {
            let needed = demanded_longest_edge(src, (box_edge, box_edge), ImageFit::Cover);
            let step = ladder_step(src, (box_edge, box_edge), ImageFit::Cover, DESKTOP);
            assert_eq!(step, 256);
            assert_eq!(
                mip_policy(step, needed),
                Mipmaps::Trilinear,
                "a {box_edge}px draw of a 4000px photo minifies past 2x"
            );
        }
    }

    /// The boundary itself: 128px is exactly half the floor rung.
    #[test]
    fn the_policy_turns_over_at_half_the_rung() {
        assert_eq!(mip_policy(256, 128.0), Mipmaps::Trilinear);
        assert_eq!(mip_policy(256, 128.1), Mipmaps::TopLevelOnly);
    }

    /// A zero-sized box resolves coarsely rather than not at all, and must not
    /// divide by zero into a clamp.
    #[test]
    fn a_collapsed_box_keeps_the_chain() {
        let needed = demanded_longest_edge((800, 600), (0, 0), ImageFit::Cover);
        assert_eq!(needed, 0.0);
        assert_eq!(
            mip_policy(
                ladder_step((800, 600), (0, 0), ImageFit::Cover, DESKTOP),
                needed
            ),
            Mipmaps::Trilinear
        );
    }

    /// The rungs double up to the device's side, and a box needing more than
    /// the device holds decodes at the device's side.
    #[test]
    fn the_ladder_tops_out_at_the_devices_side() {
        let photo = (12_000, 9_000);
        assert_eq!(
            ladder_step(photo, (3000, 3000), ImageFit::Contain, 16384),
            4096
        );
        assert_eq!(
            ladder_step(photo, (6000, 6000), ImageFit::Contain, 16384),
            8192
        );
        assert_eq!(
            ladder_step(photo, (6000, 6000), ImageFit::Contain, 4096),
            4096
        );
        assert_eq!(ladder_step(photo, (100, 100), ImageFit::Contain, 128), 128);
    }

    #[test]
    fn an_image_past_the_devices_side_shrinks_to_it_keeping_its_shape() {
        let (fitted, shrunk) = fit_to_side(image::RgbaImage::new(600, 300), 512);
        assert!(shrunk);
        assert_eq!(fitted.dimensions(), (512, 256));
        let (kept, shrunk) = fit_to_side(image::RgbaImage::new(512, 300), 512);
        assert!(!shrunk);
        assert_eq!(kept.dimensions(), (512, 300));
    }

    #[cfg(feature = "hdr")]
    #[test]
    fn a_float_image_past_the_devices_side_shrinks_to_it_keeping_its_shape() {
        let (fitted, shrunk) = fit_float_to_side(image::Rgba32FImage::new(300, 900), 512);
        assert!(shrunk);
        assert_eq!(fitted.dimensions(), (171, 512));
    }

    /// Physical pixels come in already scaled, so a HiDPI box asks for more.
    #[test]
    fn ladder_step_climbs_with_the_box() {
        let intrinsic = (4032, 3024);
        assert_eq!(
            ladder_step(intrinsic, (180, 180), ImageFit::Cover, DESKTOP),
            256
        );
        assert_eq!(
            ladder_step(intrinsic, (360, 360), ImageFit::Cover, DESKTOP),
            512
        );
        assert_eq!(
            ladder_step(intrinsic, (1600, 1200), ImageFit::Cover, DESKTOP),
            2048
        );
        assert_eq!(
            ladder_step(intrinsic, (5000, 5000), ImageFit::Cover, DESKTOP),
            4032,
            "past the ladder is the image itself"
        );
    }

    /// A box that has not been laid out yet still resolves, coarsely.
    #[test]
    fn ladder_step_handles_a_zero_box() {
        assert_eq!(
            ladder_step((4032, 3024), (0, 0), ImageFit::Cover, DESKTOP),
            256
        );
    }

    /// Two boxes inside one step share a texture; crossing a step does not.
    ///
    /// Cover on a 4:3 image asks for a texture 4/3 the width of a square box,
    /// so the 256 step spans square boxes up to ~192 px rather than 256.
    #[test]
    fn ladder_step_is_stable_within_a_step() {
        let intrinsic = (4032, 3024);
        let a = ladder_step(intrinsic, (180, 180), ImageFit::Cover, DESKTOP);
        let b = ladder_step(intrinsic, (190, 190), ImageFit::Cover, DESKTOP);
        let c = ladder_step(intrinsic, (200, 200), ImageFit::Cover, DESKTOP);
        assert_eq!(
            a, b,
            "a grid that grows within a step re-decodes not at all"
        );
        assert_ne!(b, c, "crossing the step asks for the next one");
    }

    // ==================== Orientation Tests ====================

    /// A JPEG carrying EXIF orientation 6 (rotate 90° clockwise) with `left`
    /// filling its left half and `right` its right half.
    fn jpeg_with_orientation_6(left: [u8; 3], right: [u8; 3]) -> Vec<u8> {
        let mut source = image::RgbImage::new(16, 8);
        for (x, _y, px) in source.enumerate_pixels_mut() {
            *px = image::Rgb(if x < 8 { left } else { right });
        }
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(source)
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .expect("encode jpeg");

        // APP1 segment: "Exif\0\0", a little-endian TIFF header, and one IFD
        // entry — tag 0x0112 (Orientation), type 3 (SHORT), value 6.
        let app1: [u8; 36] = [
            0xFF, 0xE1, 0x00, 0x22, // marker, length (everything after the marker)
            b'E', b'x', b'i', b'f', 0x00, 0x00, //
            0x49, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00, // TIFF header, IFD0 at +8
            0x01, 0x00, // one entry
            0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, //
            0x00, 0x00, 0x00, 0x00, // no IFD1
        ];
        let mut out = Vec::with_capacity(jpeg.len() + app1.len());
        out.extend_from_slice(&jpeg[..2]); // SOI
        out.extend_from_slice(&app1);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    /// A photo shot in portrait renders upright: the tag transposes the image
    /// and carries the left half to the top.
    #[test]
    fn decode_applies_exif_orientation() {
        const RED: [u8; 3] = [220, 30, 30];
        const BLUE: [u8; 3] = [30, 30, 220];

        let decoded = decode_rgba(&jpeg_with_orientation_6(RED, BLUE)).expect("decode");
        assert_eq!(
            decoded.dimensions(),
            (8, 16),
            "orientation 6 transposes a 16x8 image"
        );

        let top = decoded.get_pixel(4, 2);
        let bottom = decoded.get_pixel(4, 13);
        assert!(
            top[0] > top[2],
            "the left half rotates to the top, red first: {top:?}"
        );
        assert!(
            bottom[2] > bottom[0],
            "the right half rotates to the bottom: {bottom:?}"
        );
    }

    /// A file with no EXIF at all still decodes rather than erroring on the
    /// missing tag.
    #[test]
    fn decode_handles_a_file_without_exif() {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(4, 3))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("encode png");
        assert_eq!(decode_rgba(&png).expect("decode").dimensions(), (4, 3));
    }

    /// The probe agrees with the decode about what the photo's shape is —
    /// the reason it can be trusted to lay a gallery out before any of it
    /// has been decoded.
    #[test]
    fn image_dimensions_transposes_an_exif_rotated_photo() {
        const RED: [u8; 3] = [220, 30, 30];
        const BLUE: [u8; 3] = [30, 30, 220];
        let bytes = jpeg_with_orientation_6(RED, BLUE);

        assert_eq!(image_dimensions(&bytes).expect("probe"), (8, 16));
        assert_eq!(
            image_dimensions(&bytes).expect("probe"),
            decode_rgba(&bytes).expect("decode").dimensions(),
        );
    }

    #[test]
    fn image_dimensions_reads_a_file_without_exif() {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(4, 3))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("encode png");
        assert_eq!(image_dimensions(&png).expect("probe"), (4, 3));
    }

    /// A directory scan meets files that are not images at all, and it wants
    /// the reason rather than a silently skipped entry.
    #[test]
    fn image_dimensions_reports_why_bytes_are_not_an_image() {
        let err = image_dimensions(b"this is not a picture").expect_err("not an image");
        assert!(
            matches!(err, TextureError::Decode(_)),
            "the probe reports a decode failure: {err:?}"
        );
    }

    // ==================== Downscale Tests ====================

    #[test]
    fn downscale_preserves_aspect_ratio() {
        let source = image::RgbaImage::new(4032, 3024);
        let scaled = downscale_to_step(source, 256);
        assert_eq!(scaled.dimensions(), (256, 192));
    }

    #[test]
    fn downscale_leaves_an_image_at_or_below_the_step_alone() {
        let source = image::RgbaImage::new(96, 64);
        let scaled = downscale_to_step(source, 256);
        assert_eq!(scaled.dimensions(), (96, 64), "no upscale to the step");
    }

    /// A very wide image scales by its long edge, and the short edge floors at
    /// one pixel rather than zero — a zero-dimension texture is not creatable.
    #[test]
    fn downscale_keeps_a_sliver_one_pixel_tall() {
        let source = image::RgbaImage::new(4000, 3);
        let scaled = downscale_to_step(source, 256);
        assert_eq!(scaled.dimensions(), (256, 1));
    }

    #[test]
    fn downscale_switches_between_lanczos_and_box_at_box_average_ratio() {
        // High-contrast vertical stripes distinguish Lanczos3 ringing from box
        // averaging (`thumbnail`) on either side of BOX_AVERAGE_RATIO (1.5).
        let make_stripes = |w: u32, h: u32| {
            image::RgbaImage::from_fn(w, h, |x, _| {
                if x % 2 == 0 {
                    image::Rgba([255, 255, 255, 255])
                } else {
                    image::Rgba([0, 0, 0, 255])
                }
            })
        };

        // At 1.5x (= BOX_AVERAGE_RATIO): takes the box-average `thumbnail` path.
        let at_ratio = make_stripes(150, 150);
        let expected_box = image::imageops::thumbnail(&at_ratio, 100, 100);
        let got_box = downscale_to_step(at_ratio, 100);
        assert_eq!(got_box.as_raw(), expected_box.as_raw());

        // Below 1.5x (1.4x): takes Lanczos3, matching `resize(..., Lanczos3)`.
        let below_ratio = make_stripes(140, 140);
        let expected_lanczos = image::imageops::resize(
            &below_ratio,
            100,
            100,
            image::imageops::FilterType::Lanczos3,
        );
        let got_lanczos = downscale_to_step(below_ratio, 100);
        assert_eq!(got_lanczos.as_raw(), expected_lanczos.as_raw());
    }

    #[test]
    fn decode_worker_count_clamps_and_pool_drains_past_max_workers() {
        assert_eq!(worker_count_for(0), 1);
        assert_eq!(worker_count_for(1), 1);
        assert_eq!(worker_count_for(2), 1);
        assert_eq!(worker_count_for(3), 2);
        assert_eq!(worker_count_for(MAX_DECODE_WORKERS + 1), MAX_DECODE_WORKERS);
        assert_eq!(worker_count_for(64), MAX_DECODE_WORKERS);

        // Submit more concurrent jobs than MAX_DECODE_WORKERS; the unbounded
        // queue must drain every job without dropping any.
        let wake: RedrawWaker = Arc::new(|| {});
        let mut decoder = RasterDecoder::new(wake).expect("worker pool");
        let job_count = MAX_DECODE_WORKERS + 2;
        for i in 0..job_count {
            let mut png = Vec::new();
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                8,
                8,
                image::Rgba([i as u8 * 30, 100, 200, 255]),
            ))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("encode png");
            let data: Arc<[u8]> = Arc::from(png);
            assert!(decoder.request(i as u64 + 1, None, &data, (8, 8), ImageFit::Fill, 4096));
        }

        let mut completed = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while completed.len() < job_count && std::time::Instant::now() < deadline {
            completed.extend(decoder.collect());
            if completed.len() < job_count {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        assert_eq!(
            completed.len(),
            job_count,
            "all {} queued decodes must complete past MAX_DECODE_WORKERS ({})",
            job_count,
            MAX_DECODE_WORKERS
        );
    }
}
