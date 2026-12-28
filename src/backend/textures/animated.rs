//! Animated texture decoding (GIF, APNG, animated WebP) and deterministic
//! variable-delay frame playback.
//!
//! Animated images use a normal [`TextureId`](crate::api::TextureId) in
//! [`TextureManager`](super::TextureManager) whose GPU texture is updated in
//! place only when the active frame index advances. That keeps every existing
//! view effect (`ImageFit`, `clip_shape`, `alpha_mask`, rounded corners,
//! filters, shared-element morphs, partial damage tracking, and
//! `ContentLayerCache` invalidation via `TextureStamp::Versioned`) working
//! unchanged while letting `AppLoop` and UI runners sleep until the exact next
//! frame deadline via [`TextureManager::next_animated_texture_wake`].

use std::time::Duration;

use super::TextureError;

/// Maximum number of frames decoded from an untrusted animated image container
/// (GIF, APNG, animated WebP). Prevents a crafted multi-thousand-frame file
/// from exhausting memory during decode.
#[cfg_attr(not(feature = "raster-images"), allow(dead_code))]
pub(crate) const MAX_ANIMATED_FRAMES: usize = 512;

/// Maximum uncompressed RGBA8 byte budget decoded for a single animated image
/// (64 MiB). Once reached, decoding stops cleanly at the already-decoded frames
/// so a large-dimension, high-frame-count file cannot exhaust system RAM.
#[cfg_attr(not(feature = "raster-images"), allow(dead_code))]
pub(crate) const MAX_ANIMATED_DECODED_BYTES: usize = 64 * 1024 * 1024;

/// Maximum wall-clock `dt` applied in one automatic tick so resuming from
/// system sleep or a long background pause does not spin through minutes of
/// frames on the first wake.
pub(crate) const MAX_ANIMATED_TICK_DT: Duration = Duration::from_secs(1);

/// Container frame delays at or below this threshold (0–10 ms) are treated as
/// degenerate by browsers (WHATWG/HTML, Chrome, Safari, Firefox) and normalized
/// to [`DEFAULT_FRAME_DELAY`] (100 ms) so broken 0 ms GIFs do not spin at
/// 1000 FPS.
#[cfg_attr(not(feature = "raster-images"), allow(dead_code))]
const DEGENERATE_FRAME_DELAY_THRESHOLD: Duration = Duration::from_millis(10);

/// Fallback delay substituted for degenerate (`<= 10 ms`) container frame
/// delays (100 ms = 10 FPS, matching browser GIF/APNG/WebP behavior).
#[cfg_attr(not(feature = "raster-images"), allow(dead_code))]
const DEFAULT_FRAME_DELAY: Duration = Duration::from_millis(100);

/// Floor for explicit caller-supplied frame delays to avoid zero-duration
/// infinite loops inside [`AnimatedTextureState::advance`].
const MIN_EXPLICIT_FRAME_DELAY: Duration = Duration::from_millis(1);

/// How an animated texture repeats after reaching its final frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LoopMode {
    /// Repeat forever from frame 0.
    #[default]
    Loop,
    /// Bounce back and forth (`0 -> N-1 -> 0 -> ...`).
    PingPong,
    /// Play once (`0..N`), then reset to frame 0 and stop.
    Once,
    /// Play once (`0..N-1`), then hold on the final frame.
    OnceAndHold,
    /// Play `n` complete cycles (`0..N-1`), then hold on the final frame.
    /// `Repeat(0)` behaves like [`Loop`](Self::Loop); `Repeat(1)` behaves like
    /// [`OnceAndHold`](Self::OnceAndHold).
    Repeat(u32),
}

/// One RGBA8 frame of an animated texture along with its display duration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimatedFrame {
    /// Row-major RGBA8 pixel data (`width * height * 4` bytes).
    pub pixels: Vec<u8>,
    /// How long this frame stays displayed before advancing to the next frame.
    pub delay: Duration,
}

impl AnimatedFrame {
    /// Creates a frame from RGBA8 pixel bytes and a display duration.
    #[must_use]
    pub fn new(pixels: Vec<u8>, delay: Duration) -> Self {
        Self { pixels, delay }
    }
}

/// Decoded or procedurally constructed animated texture frames ready to upload
/// via [`TextureManager::create_animated_rgba`](super::TextureManager::create_animated_rgba).
#[derive(Debug, Clone)]
pub struct AnimatedImageData {
    width: u32,
    height: u32,
    frames: Vec<AnimatedFrame>,
    loop_mode: LoopMode,
}

impl AnimatedImageData {
    /// Validates and constructs an [`AnimatedImageData`] from explicit frames.
    ///
    /// # Errors
    ///
    /// - [`TextureError::Decode`] if `width == 0`, `height == 0`, or `frames` is empty.
    /// - [`TextureError::SizeMismatch`] if any frame's byte length is not `width * height * 4`.
    pub fn from_frames(
        width: u32,
        height: u32,
        mut frames: Vec<AnimatedFrame>,
        loop_mode: LoopMode,
    ) -> Result<Self, TextureError> {
        if width == 0 || height == 0 {
            return Err(TextureError::Decode(format!(
                "animated image has zero dimension: {width}x{height}"
            )));
        }
        if frames.is_empty() {
            return Err(TextureError::Decode(
                "animated image must contain at least one frame".into(),
            ));
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| {
                TextureError::Decode(format!(
                    "animated image dimensions overflow: {width}x{height}"
                ))
            })?;
        for frame in &mut frames {
            if frame.pixels.len() != expected {
                return Err(TextureError::SizeMismatch {
                    expected,
                    actual: frame.pixels.len(),
                });
            }
            if frame.delay < MIN_EXPLICIT_FRAME_DELAY {
                frame.delay = MIN_EXPLICIT_FRAME_DELAY;
            }
        }
        Ok(Self {
            width,
            height,
            frames,
            loop_mode,
        })
    }

    /// Convenience constructor for constant-frame-rate sprite or procedural
    /// sequences.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if `fps` is not finite/positive or if
    /// dimensions/frame count are invalid, or [`TextureError::SizeMismatch`] if
    /// any frame buffer has the wrong byte length.
    pub fn from_fps(
        width: u32,
        height: u32,
        frame_pixels: Vec<Vec<u8>>,
        fps: f32,
        loop_mode: LoopMode,
    ) -> Result<Self, TextureError> {
        if !fps.is_finite() || fps <= 0.0 {
            return Err(TextureError::Decode(format!(
                "animated texture fps must be finite and positive, got {fps}"
            )));
        }
        let delay = Duration::from_secs_f64((1.0 / f64::from(fps)).max(0.001));
        let frames = frame_pixels
            .into_iter()
            .map(|pixels| AnimatedFrame::new(pixels, delay))
            .collect();
        Self::from_frames(width, height, frames, loop_mode)
    }

    /// Frame width in pixels.
    #[inline]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Frame height in pixels.
    #[inline]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Frame dimensions `(width, height)` in pixels.
    #[inline]
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Decoded frames in playback order.
    #[inline]
    pub fn frames(&self) -> &[AnimatedFrame] {
        &self.frames
    }

    /// Number of frames.
    #[inline]
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Whether this image has more than one frame.
    #[inline]
    pub fn is_animated(&self) -> bool {
        self.frames.len() > 1
    }

    /// Repeat behavior resolved from container metadata or caller config.
    #[inline]
    pub fn loop_mode(&self) -> LoopMode {
        self.loop_mode
    }

    /// Total duration of one forward pass through all frames.
    pub fn total_duration(&self) -> Duration {
        self.frames.iter().map(|f| f.delay).sum()
    }

    /// Consumes this container and returns the owned frames.
    pub fn into_frames(self) -> Vec<AnimatedFrame> {
        self.frames
    }

    /// Downscales every frame in place to fit within `target_longest_edge`
    /// while preserving aspect ratio.
    #[cfg(feature = "raster-images")]
    pub(crate) fn downscale_all_frames(self, target_longest_edge: u32) -> Self {
        let longest = self.width.max(self.height);
        if longest <= target_longest_edge || target_longest_edge == 0 {
            return self;
        }
        let mut new_w = self.width;
        let mut new_h = self.height;
        let mut scaled_frames = Vec::with_capacity(self.frames.len());
        for frame in self.frames {
            let Some(img) = image::RgbaImage::from_raw(self.width, self.height, frame.pixels)
            else {
                continue;
            };
            let resized =
                crate::backend::raster_decode::downscale_to_step(img, target_longest_edge);
            new_w = resized.width();
            new_h = resized.height();
            scaled_frames.push(AnimatedFrame {
                pixels: resized.into_raw(),
                delay: frame.delay,
            });
        }
        Self {
            width: new_w,
            height: new_h,
            frames: scaled_frames,
            loop_mode: self.loop_mode,
        }
    }
}

/// Read-only playback snapshot for an animated texture held by
/// [`TextureManager`](super::TextureManager).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct AnimatedTextureInfo {
    /// Width of each frame in pixels.
    pub width: u32,
    /// Height of each frame in pixels.
    pub height: u32,
    /// Total number of frames.
    pub frame_count: usize,
    /// Currently displayed frame index (`0..frame_count`).
    pub current_frame: usize,
    /// Whether playback is currently running.
    pub playing: bool,
    /// Whether a finite [`LoopMode`] has completed.
    pub finished: bool,
    /// Active repeat mode.
    pub loop_mode: LoopMode,
    /// Playback speed multiplier (`1.0` = real time).
    pub speed: f32,
}

/// Runtime playback state owned by `TextureManager` for a single animated
/// `TextureId`.
pub(crate) struct AnimatedTextureState {
    width: u32,
    height: u32,
    frames: std::sync::Arc<[AnimatedFrame]>,
    loop_mode: LoopMode,
    /// Original container loop mode so clearing a view override restores it.
    #[cfg(feature = "raster-images")]
    default_loop_mode: LoopMode,
    current_frame: usize,
    elapsed_in_frame: Duration,
    completed_loops: u32,
    /// `+1` forward, `-1` backward (used by [`LoopMode::PingPong`]).
    direction: i8,
    playing: bool,
    finished: bool,
    speed: f32,
    frame_override: Option<usize>,
    /// True when this animated texture is owned by `raster_cache` (via
    /// `View::raster_image`) rather than explicitly created by the caller.
    pub(crate) cached_raster: bool,
    /// For `cached_raster` entries, whether any view referenced it in the most
    /// recent `resolve_images` pass. Unreferenced cached animations pause so
    /// offscreen GIFs in the LRU cache do not wake the event loop.
    pub(crate) active_this_pass: bool,
    /// True when the active `ViewTree` requests reduced motion; holds frame 0
    /// and suppresses wake deadlines.
    pub(crate) reduced_motion_paused: bool,
}

impl AnimatedTextureState {
    pub(crate) fn new(data: AnimatedImageData, cached_raster: bool) -> Self {
        let loop_mode = data.loop_mode;
        Self {
            width: data.width,
            height: data.height,
            frames: std::sync::Arc::from(data.frames),
            loop_mode,
            #[cfg(feature = "raster-images")]
            default_loop_mode: loop_mode,
            current_frame: 0,
            elapsed_in_frame: Duration::ZERO,
            completed_loops: 0,
            direction: 1,
            playing: true,
            finished: false,
            speed: 1.0,
            frame_override: None,
            cached_raster,
            active_this_pass: true,
            reduced_motion_paused: false,
        }
    }

    #[inline]
    pub(crate) fn displayed_frame(&self) -> usize {
        if self.reduced_motion_paused {
            return 0;
        }
        match self.frame_override {
            Some(idx) => idx.min(self.frames.len().saturating_sub(1)),
            None => self.current_frame,
        }
    }

    #[inline]
    pub(crate) fn current_pixels(&self) -> &[u8] {
        let idx = self.displayed_frame();
        &self.frames[idx].pixels
    }

    #[cfg(feature = "raster-images")]
    pub(crate) fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    #[cfg(feature = "raster-images")]
    pub(crate) fn frame_zero_pixels(&self) -> &[u8] {
        &self.frames[0].pixels
    }

    /// Creates an independent playback state sharing the same decoded frame
    /// buffers (`Arc<[AnimatedFrame]>`, zero pixel copies) for views displaying
    /// the same animated image with distinct `playing` or `loop_mode` settings.
    #[cfg(feature = "raster-images")]
    pub(crate) fn spawn_variant(&self, playing: bool, loop_mode: Option<LoopMode>) -> Self {
        let resolved_mode = loop_mode.unwrap_or(self.default_loop_mode);
        Self {
            width: self.width,
            height: self.height,
            frames: std::sync::Arc::clone(&self.frames),
            loop_mode: resolved_mode,
            default_loop_mode: self.default_loop_mode,
            current_frame: 0,
            elapsed_in_frame: Duration::ZERO,
            completed_loops: 0,
            direction: 1,
            playing,
            finished: false,
            speed: 1.0,
            frame_override: None,
            cached_raster: true,
            active_this_pass: true,
            reduced_motion_paused: self.reduced_motion_paused,
        }
    }

    #[cfg(feature = "raster-images")]
    pub(crate) fn cpu_bytes(&self) -> u64 {
        self.frames.iter().map(|f| f.pixels.len() as u64).sum()
    }

    pub(crate) fn info(&self) -> AnimatedTextureInfo {
        AnimatedTextureInfo {
            width: self.width,
            height: self.height,
            frame_count: self.frames.len(),
            current_frame: self.displayed_frame(),
            playing: self.playing && !self.reduced_motion_paused,
            finished: self.finished,
            loop_mode: self.loop_mode,
            speed: self.speed,
        }
    }

    pub(crate) fn set_playing(&mut self, playing: bool) {
        if playing && self.finished {
            // Restart from frame 0 when the caller explicitly resumes a
            // finished finite animation.
            self.current_frame = 0;
            self.elapsed_in_frame = Duration::ZERO;
            self.completed_loops = 0;
            self.direction = 1;
            self.finished = false;
        }
        self.playing = playing;
    }

    pub(crate) fn set_loop_mode(&mut self, mode: LoopMode) {
        if self.loop_mode != mode {
            self.loop_mode = mode;
            if matches!(
                mode,
                LoopMode::Loop | LoopMode::PingPong | LoopMode::Repeat(0)
            ) {
                self.finished = false;
            }
        }
    }

    #[cfg(feature = "raster-images")]
    pub(crate) fn sync_view_controls(&mut self, playing: bool, loop_mode: Option<LoopMode>) {
        self.playing = playing;
        let target_mode = loop_mode.unwrap_or(self.default_loop_mode);
        self.set_loop_mode(target_mode);
    }

    pub(crate) fn set_speed(&mut self, speed: f32) {
        self.speed = if speed.is_finite() && speed >= 0.0 {
            speed
        } else {
            0.0
        };
    }

    /// Sets or clears an explicit frame override. Returns `true` if the
    /// displayed frame index changed (requiring a GPU upload).
    pub(crate) fn set_frame_override(&mut self, frame: Option<usize>) -> bool {
        let before = self.displayed_frame();
        self.frame_override = frame.map(|idx| idx.min(self.frames.len().saturating_sub(1)));
        self.displayed_frame() != before
    }

    /// Updates `reduced_motion_paused`; returns `true` if the displayed frame
    /// changed (e.g. snapping back to frame 0 when reduced motion turns on).
    pub(crate) fn set_reduced_motion(&mut self, reduced: bool) -> bool {
        let before = self.displayed_frame();
        self.reduced_motion_paused = reduced;
        self.displayed_frame() != before
    }

    #[inline]
    fn can_tick(&self) -> bool {
        self.frames.len() > 1
            && self.playing
            && !self.finished
            && self.frame_override.is_none()
            && !self.reduced_motion_paused
            && (!self.cached_raster || self.active_this_pass)
            && self.speed > 0.0
    }

    /// Remaining wall-clock duration until the next frame transition, or `None`
    /// if no future frame change will happen on its own.
    pub(crate) fn time_until_next_frame(&self) -> Option<Duration> {
        if !self.can_tick() {
            return None;
        }
        let frame_delay = self.frames[self.current_frame].delay;
        let remaining_anim = frame_delay.saturating_sub(self.elapsed_in_frame);
        let wall_secs = remaining_anim.as_secs_f64() / f64::from(self.speed);
        if !wall_secs.is_finite() || wall_secs <= 0.0 {
            Some(Duration::ZERO)
        } else {
            Some(Duration::from_secs_f64(wall_secs))
        }
    }

    /// Advances playback by `dt`. Returns `true` iff the displayed frame index
    /// changed (meaning the GPU texture needs a `write_texture` upload).
    pub(crate) fn advance(&mut self, dt: Duration) -> bool {
        if !self.can_tick() || dt.is_zero() {
            return false;
        }
        let scaled_secs = dt.as_secs_f64() * f64::from(self.speed);
        if !scaled_secs.is_finite() || scaled_secs <= 0.0 {
            return false;
        }
        let mut remaining = Duration::from_secs_f64(scaled_secs);
        let before = self.current_frame;
        let n = self.frames.len();

        // Bound work on huge `dt` for infinite modes by folding whole cycles.
        match self.loop_mode {
            LoopMode::Loop | LoopMode::Repeat(0) => {
                let cycle: Duration = self.frames.iter().map(|f| f.delay).sum();
                if !cycle.is_zero() && remaining >= cycle {
                    let rem_nanos = remaining.as_nanos() % cycle.as_nanos();
                    remaining = Duration::from_nanos(rem_nanos as u64);
                }
            }
            LoopMode::PingPong => {
                // One full ping-pong cycle visits 0..N-1 forward and N-2..1 backward.
                let forward: Duration = self.frames.iter().map(|f| f.delay).sum();
                let backward: Duration = if n > 2 {
                    self.frames[1..n - 1].iter().map(|f| f.delay).sum()
                } else {
                    Duration::ZERO
                };
                let cycle = forward + backward;
                if !cycle.is_zero() && remaining >= cycle {
                    let rem_nanos = remaining.as_nanos() % cycle.as_nanos();
                    remaining = Duration::from_nanos(rem_nanos as u64);
                }
            }
            LoopMode::Once | LoopMode::OnceAndHold | LoopMode::Repeat(_) => {}
        }

        let mut total = self.elapsed_in_frame.saturating_add(remaining);
        while !self.finished {
            let delay = self.frames[self.current_frame].delay;
            if total < delay {
                self.elapsed_in_frame = total;
                break;
            }
            total = total.saturating_sub(delay);
            self.step_one_frame();
        }
        if self.finished {
            self.elapsed_in_frame = Duration::ZERO;
        }

        self.current_frame != before
    }

    fn step_one_frame(&mut self) {
        let last = self.frames.len().saturating_sub(1);
        match self.loop_mode {
            LoopMode::Loop | LoopMode::Repeat(0) => {
                self.current_frame = if self.current_frame >= last {
                    0
                } else {
                    self.current_frame + 1
                };
            }
            LoopMode::PingPong => {
                if self.direction >= 0 {
                    if self.current_frame >= last {
                        self.direction = -1;
                        self.current_frame = last.saturating_sub(1);
                    } else {
                        self.current_frame += 1;
                    }
                } else if self.current_frame == 0 {
                    self.direction = 1;
                    self.current_frame = 1.min(last);
                } else {
                    self.current_frame -= 1;
                }
            }
            LoopMode::Once => {
                if self.current_frame >= last {
                    self.current_frame = 0;
                    self.finished = true;
                } else {
                    self.current_frame += 1;
                }
            }
            LoopMode::OnceAndHold => {
                if self.current_frame >= last {
                    self.current_frame = last;
                    self.finished = true;
                } else {
                    self.current_frame += 1;
                }
            }
            LoopMode::Repeat(max_loops) => {
                if self.current_frame >= last {
                    self.completed_loops = self.completed_loops.saturating_add(1);
                    if self.completed_loops >= max_loops {
                        self.current_frame = last;
                        self.finished = true;
                    } else {
                        self.current_frame = 0;
                    }
                } else {
                    self.current_frame += 1;
                }
            }
        }
    }
}

// =============================================================================
// Container Decoding (GIF / APNG / animated WebP)
// =============================================================================

#[cfg(feature = "raster-images")]
fn normalize_container_delay(delay: image::Delay) -> Duration {
    let raw = Duration::from(delay);
    if raw <= DEGENERATE_FRAME_DELAY_THRESHOLD {
        DEFAULT_FRAME_DELAY
    } else {
        raw
    }
}

#[cfg(feature = "raster-images")]
fn map_loop_count(count: image::metadata::LoopCount) -> LoopMode {
    match count {
        image::metadata::LoopCount::Infinite => LoopMode::Loop,
        image::metadata::LoopCount::Finite(n) => match n.get() {
            1 => LoopMode::OnceAndHold,
            count => LoopMode::Repeat(count),
        },
    }
}

#[cfg(feature = "raster-images")]
fn collect_decoder_frames<'a>(
    decoder: impl image::AnimationDecoder<'a>,
) -> Result<AnimatedImageData, TextureError> {
    let loop_mode = map_loop_count(decoder.loop_count());
    let frames_iter = decoder.into_frames();

    let mut width = 0u32;
    let mut height = 0u32;
    let mut frames = Vec::new();
    let mut total_bytes = 0usize;

    for frame_res in frames_iter {
        let frame = frame_res.map_err(|e| TextureError::Decode(e.to_string()))?;
        let delay = normalize_container_delay(frame.delay());
        let buf = frame.into_buffer();
        let (fw, fh) = buf.dimensions();
        if frames.is_empty() {
            width = fw;
            height = fh;
        } else if fw != width || fh != height {
            // Defensive guard: all image-crate AnimationDecoders composite onto
            // the full logical canvas, so mismatched dimensions indicate a
            // malformed stream; resize to frame 0's canvas rather than failing.
            let resized =
                image::imageops::resize(&buf, width, height, image::imageops::FilterType::Triangle);
            let pixels = resized.into_raw();
            let next_bytes = total_bytes.saturating_add(pixels.len());
            if frames.len() >= MAX_ANIMATED_FRAMES || next_bytes > MAX_ANIMATED_DECODED_BYTES {
                tracing::warn!(
                    frames = frames.len(),
                    bytes = total_bytes,
                    "animated image truncated at safety limit"
                );
                break;
            }
            total_bytes = next_bytes;
            frames.push(AnimatedFrame { pixels, delay });
            continue;
        }
        let pixels = buf.into_raw();
        let next_bytes = total_bytes.saturating_add(pixels.len());
        if !frames.is_empty()
            && (frames.len() >= MAX_ANIMATED_FRAMES || next_bytes > MAX_ANIMATED_DECODED_BYTES)
        {
            tracing::warn!(
                frames = frames.len(),
                bytes = total_bytes,
                "animated image truncated at safety limit"
            );
            break;
        }
        total_bytes = next_bytes;
        frames.push(AnimatedFrame { pixels, delay });
    }

    AnimatedImageData::from_frames(width, height, frames, loop_mode)
}

/// Quickly checks whether encoded image bytes represent a multi-frame animation
/// (GIF with 2+ frames, APNG, or animated WebP) without decoding full frames
/// for PNG or WebP.
#[cfg(feature = "raster-images")]
pub fn is_animated_image(bytes: &[u8]) -> bool {
    let Ok(format) = image::guess_format(bytes) else {
        return false;
    };
    match format {
        image::ImageFormat::Png => image::codecs::png::PngDecoder::new(std::io::Cursor::new(bytes))
            .ok()
            .and_then(|d| d.is_apng().ok())
            .unwrap_or(false),
        image::ImageFormat::WebP => {
            image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes))
                .map(|d| d.has_animation())
                .unwrap_or(false)
        }
        image::ImageFormat::Gif => {
            let Ok(decoder) = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes))
            else {
                return false;
            };
            use image::AnimationDecoder;
            let mut frames = decoder.into_frames();
            frames.next().is_some() && frames.next().is_some()
        }
        _ => false,
    }
}

/// Decodes an encoded image into an [`AnimatedImageData`] sequence.
///
/// Supports animated **GIF**, **APNG**, and **animated WebP** (compositing all
/// disposal/blending ops onto full RGBA8 frames with normalized delays and
/// container loop counts). Static images (JPEG, non-animated PNG/WebP, 1-frame
/// GIF, etc.) decode cleanly as a 1-frame [`AnimatedImageData`] with EXIF
/// orientation applied.
///
/// # Errors
///
/// Returns [`TextureError::Decode`] if the bytes cannot be decoded.
#[cfg(feature = "raster-images")]
pub fn decode_animated_image(bytes: &[u8]) -> Result<AnimatedImageData, TextureError> {
    let format = image::guess_format(bytes).map_err(|e| TextureError::Decode(e.to_string()))?;
    match format {
        image::ImageFormat::Png => {
            let decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(bytes))
                .map_err(|e| TextureError::Decode(e.to_string()))?;
            if decoder
                .is_apng()
                .map_err(|e| TextureError::Decode(e.to_string()))?
            {
                let apng = decoder
                    .apng()
                    .map_err(|e| TextureError::Decode(e.to_string()))?;
                let data = collect_decoder_frames(apng)?;
                if data.frame_count() > 1 {
                    return Ok(data);
                }
            }
        }
        image::ImageFormat::WebP => {
            let decoder = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes))
                .map_err(|e| TextureError::Decode(e.to_string()))?;
            if decoder.has_animation() {
                let data = collect_decoder_frames(decoder)?;
                if data.frame_count() > 1 {
                    return Ok(data);
                }
            }
        }
        image::ImageFormat::Gif => {
            let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes))
                .map_err(|e| TextureError::Decode(e.to_string()))?;
            let data = collect_decoder_frames(decoder)?;
            return Ok(data);
        }
        _ => {}
    }

    let rgba = crate::backend::raster_decode::decode_rgba(bytes)?;
    let (width, height) = rgba.dimensions();
    AnimatedImageData::from_frames(
        width,
        height,
        vec![AnimatedFrame::new(rgba.into_raw(), DEFAULT_FRAME_DELAY)],
        LoopMode::OnceAndHold,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_frames(count: usize, delay_ms: u64) -> AnimatedImageData {
        let frames = (0..count)
            .map(|i| {
                let v = (i as u8).wrapping_mul(40);
                AnimatedFrame::new(
                    vec![
                        v, 10, 20, 255, v, 10, 20, 255, v, 10, 20, 255, v, 10, 20, 255,
                    ],
                    Duration::from_millis(delay_ms),
                )
            })
            .collect();
        AnimatedImageData::from_frames(2, 2, frames, LoopMode::Loop).expect("valid frames")
    }

    #[test]
    fn loop_mode_cycles_continuously_and_folds_large_dt() {
        let mut state = AnimatedTextureState::new(solid_frames(3, 100), false);
        assert_eq!(state.displayed_frame(), 0);
        assert_eq!(
            state.time_until_next_frame(),
            Some(Duration::from_millis(100))
        );

        // Half a frame: no change yet.
        assert!(!state.advance(Duration::from_millis(50)));
        assert_eq!(state.displayed_frame(), 0);
        assert_eq!(
            state.time_until_next_frame(),
            Some(Duration::from_millis(50))
        );

        // Cross into frame 1.
        assert!(state.advance(Duration::from_millis(60)));
        assert_eq!(state.displayed_frame(), 1);
        assert_eq!(
            state.time_until_next_frame(),
            Some(Duration::from_millis(90))
        );

        // Huge dt (10 seconds + 100ms) folds modulo 300ms cleanly.
        assert!(state.advance(Duration::from_millis(10_000)));
        assert_eq!(state.displayed_frame(), 2);
    }

    #[test]
    fn ping_pong_bounces_without_repeating_endpoints() {
        let mut data = solid_frames(4, 100);
        data.loop_mode = LoopMode::PingPong;
        let mut state = AnimatedTextureState::new(data, false);
        let mut seq = vec![state.displayed_frame()];
        for _ in 0..8 {
            state.advance(Duration::from_millis(100));
            seq.push(state.displayed_frame());
        }
        assert_eq!(seq, vec![0, 1, 2, 3, 2, 1, 0, 1, 2]);
    }

    #[test]
    fn once_and_once_and_hold_and_repeat_stop_and_clear_wake() {
        // Once: plays 0 -> 1 -> 2 -> resets to 0 and stops.
        let mut once_data = solid_frames(3, 50);
        once_data.loop_mode = LoopMode::Once;
        let mut once = AnimatedTextureState::new(once_data, false);
        assert!(once.advance(Duration::from_millis(50)));
        assert_eq!(once.displayed_frame(), 1);
        assert!(once.advance(Duration::from_millis(50)));
        assert_eq!(once.displayed_frame(), 2);
        assert!(once.advance(Duration::from_millis(50)));
        assert_eq!(once.displayed_frame(), 0);
        assert!(once.info().finished);
        assert_eq!(once.time_until_next_frame(), None);

        // OnceAndHold: stops on frame 2.
        let mut hold_data = solid_frames(3, 50);
        hold_data.loop_mode = LoopMode::OnceAndHold;
        let mut hold = AnimatedTextureState::new(hold_data, false);
        hold.advance(Duration::from_millis(500));
        assert_eq!(hold.displayed_frame(), 2);
        assert!(hold.info().finished);
        assert_eq!(hold.time_until_next_frame(), None);

        // Repeat(2): plays two full passes then holds frame 2.
        let mut rep_data = solid_frames(3, 50);
        rep_data.loop_mode = LoopMode::Repeat(2);
        let mut rep = AnimatedTextureState::new(rep_data, false);
        rep.advance(Duration::from_millis(150)); // end of loop 1 -> wraps to 0
        assert_eq!(rep.displayed_frame(), 0);
        assert!(!rep.info().finished);
        rep.advance(Duration::from_millis(150)); // end of loop 2 -> holds 2
        assert_eq!(rep.displayed_frame(), 2);
        assert!(rep.info().finished);
        assert_eq!(rep.time_until_next_frame(), None);
    }

    #[test]
    fn speed_pause_frame_override_and_reduced_motion_controls() {
        let mut state = AnimatedTextureState::new(solid_frames(4, 100), false);
        state.set_speed(2.0);
        assert_eq!(
            state.time_until_next_frame(),
            Some(Duration::from_millis(50))
        );
        assert!(state.advance(Duration::from_millis(50)));
        assert_eq!(state.displayed_frame(), 1);

        // Pause suppresses advance and wakeups.
        state.set_playing(false);
        assert_eq!(state.time_until_next_frame(), None);
        assert!(!state.advance(Duration::from_millis(500)));
        assert_eq!(state.displayed_frame(), 1);

        // Frame override scrubs immediately and suppresses wakeups.
        state.set_playing(true);
        assert!(state.set_frame_override(Some(3)));
        assert_eq!(state.displayed_frame(), 3);
        assert_eq!(state.time_until_next_frame(), None);
        assert!(state.set_frame_override(None));
        assert_eq!(state.displayed_frame(), 1);

        // Reduced motion holds frame 0 and suppresses wakeups.
        assert!(state.set_reduced_motion(true));
        assert_eq!(state.displayed_frame(), 0);
        assert_eq!(state.time_until_next_frame(), None);
        assert!(state.set_reduced_motion(false));
        assert_eq!(state.displayed_frame(), 1);
    }

    #[cfg(feature = "raster-images")]
    #[test]
    fn decode_animated_gif_reads_all_frames_delays_and_loop_count() {
        use image::codecs::gif::{GifEncoder, Repeat};
        use image::{Delay, Frame, Rgba, RgbaImage};

        let mut bytes = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut bytes);
            enc.set_repeat(Repeat::Infinite).expect("repeat");
            let f0 = Frame::from_parts(
                RgbaImage::from_pixel(4, 4, Rgba([255, 0, 0, 255])),
                0,
                0,
                Delay::from_numer_denom_ms(80, 1),
            );
            let f1 = Frame::from_parts(
                RgbaImage::from_pixel(4, 4, Rgba([0, 255, 0, 255])),
                0,
                0,
                Delay::from_numer_denom_ms(120, 1),
            );
            // Degenerate 0 ms delay must normalize to 100 ms.
            let f2 = Frame::from_parts(
                RgbaImage::from_pixel(4, 4, Rgba([0, 0, 255, 255])),
                0,
                0,
                Delay::from_numer_denom_ms(0, 1),
            );
            enc.encode_frames([f0, f1, f2]).expect("encode gif");
        }

        assert!(is_animated_image(&bytes));
        let decoded = decode_animated_image(&bytes).expect("decode animated gif");
        assert_eq!(decoded.dimensions(), (4, 4));
        assert_eq!(decoded.frame_count(), 3);
        assert_eq!(decoded.loop_mode(), LoopMode::Loop);
        assert_eq!(decoded.frames()[0].delay, Duration::from_millis(80));
        assert_eq!(decoded.frames()[1].delay, Duration::from_millis(120));
        assert_eq!(decoded.frames()[2].delay, DEFAULT_FRAME_DELAY);
        assert_eq!(&decoded.frames()[0].pixels[0..4], &[255, 0, 0, 255]);
        assert_eq!(&decoded.frames()[1].pixels[0..4], &[0, 255, 0, 255]);
        assert_eq!(&decoded.frames()[2].pixels[0..4], &[0, 0, 255, 255]);
    }

    #[cfg(feature = "raster-images")]
    #[test]
    fn animated_gif_truncates_past_max_animated_frames_and_byte_budget() {
        use image::codecs::gif::{GifEncoder, Repeat};
        use image::{Delay, Frame, Rgba, RgbaImage};

        // Drive past MAX_ANIMATED_FRAMES with tiny 1x1 frames.
        let mut bytes = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut bytes);
            enc.set_repeat(Repeat::Infinite).expect("repeat");
            let frames = (0..(MAX_ANIMATED_FRAMES + 10)).map(|i| {
                Frame::from_parts(
                    RgbaImage::from_pixel(1, 1, Rgba([(i % 255) as u8, 0, 0, 255])),
                    0,
                    0,
                    Delay::from_numer_denom_ms(20, 1),
                )
            });
            enc.encode_frames(frames)
                .expect("encode large-frame-count gif");
        }
        let decoded = decode_animated_image(&bytes).expect("decode truncated gif");
        assert_eq!(decoded.frame_count(), MAX_ANIMATED_FRAMES);

        // Drive past MAX_ANIMATED_DECODED_BYTES using 1024x1024 frames (4 MiB each -> 16 frames = 64 MiB).
        let frame_bytes = 1024 * 1024 * 4;
        let max_by_bytes = MAX_ANIMATED_DECODED_BYTES / frame_bytes;
        let mut big_bytes = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut big_bytes);
            enc.set_repeat(Repeat::Infinite).expect("repeat");
            let frames = (0..(max_by_bytes + 3)).map(|i| {
                Frame::from_parts(
                    RgbaImage::from_pixel(1024, 1024, Rgba([(i * 15) as u8, 128, 64, 255])),
                    0,
                    0,
                    Delay::from_numer_denom_ms(40, 1),
                )
            });
            enc.encode_frames(frames).expect("encode large-byte gif");
        }
        let decoded_big = decode_animated_image(&big_bytes).expect("decode byte-capped gif");
        assert_eq!(decoded_big.frame_count(), max_by_bytes);
        assert!(decoded_big.frame_count() * frame_bytes <= MAX_ANIMATED_DECODED_BYTES);
    }

    #[cfg(feature = "raster-images")]
    #[test]
    fn static_png_reports_not_animated_and_decodes_single_frame() {
        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            3,
            2,
            image::Rgba([12, 34, 56, 255]),
        ))
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .expect("encode png");

        assert!(!is_animated_image(&png_bytes));
        let decoded = decode_animated_image(&png_bytes).expect("decode static png");
        assert_eq!(decoded.dimensions(), (3, 2));
        assert_eq!(decoded.frame_count(), 1);
        assert!(!decoded.is_animated());
    }

    #[test]
    fn animated_tick_dt_clamps_past_max_animated_tick_dt() {
        // Clamping dt at MAX_ANIMATED_TICK_DT guarantees resuming from a long
        // sleep steps at most 1 second of animation time.
        let huge = MAX_ANIMATED_TICK_DT + Duration::from_secs(60);
        let clamped = huge.min(MAX_ANIMATED_TICK_DT);
        assert_eq!(clamped, MAX_ANIMATED_TICK_DT);

        let mut data = solid_frames(20, 100);
        data.loop_mode = LoopMode::OnceAndHold;
        let mut state = AnimatedTextureState::new(data, false);
        assert!(state.advance(clamped));
        assert_eq!(
            state.displayed_frame(),
            10,
            "clamped 1s tick across 100ms frames advances exactly 10 frames rather than finishing"
        );
        assert!(!state.info().finished);
    }

    #[cfg(feature = "raster-images")]
    #[test]
    fn decode_animated_apng_reads_all_frames_delays_and_loop_count() {
        // Build a valid 2-frame APNG from two encoded 4x4 PNGs by splicing
        // acTL, fcTL, and fdAT chunks (pure Rust, standard IEEE CRC-32).
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFFu32;
            for &b in bytes {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
            !crc
        }
        fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let crc_start = out.len();
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let crc = crc32(&out[crc_start..]);
            out.extend_from_slice(&crc.to_be_bytes());
        }
        fn extract_chunk(png: &[u8], target: &[u8; 4]) -> Vec<u8> {
            let mut pos = 8; // skip PNG signature
            let mut combined = Vec::new();
            while pos + 8 <= png.len() {
                let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
                let kind = &png[pos + 4..pos + 8];
                let data = &png[pos + 8..pos + 8 + len];
                if kind == target {
                    combined.extend_from_slice(data);
                }
                pos += 12 + len;
            }
            combined
        }
        fn make_fctl(seq: u32, w: u32, h: u32, delay_num: u16, delay_den: u16) -> Vec<u8> {
            let mut d = Vec::with_capacity(26);
            d.extend_from_slice(&seq.to_be_bytes());
            d.extend_from_slice(&w.to_be_bytes());
            d.extend_from_slice(&h.to_be_bytes());
            d.extend_from_slice(&0u32.to_be_bytes()); // x_offset
            d.extend_from_slice(&0u32.to_be_bytes()); // y_offset
            d.extend_from_slice(&delay_num.to_be_bytes());
            d.extend_from_slice(&delay_den.to_be_bytes());
            d.push(0); // APNG_DISPOSE_OP_NONE
            d.push(0); // APNG_BLEND_OP_SOURCE
            d
        }

        let encode_png = |rgba: [u8; 4]| -> Vec<u8> {
            let mut out = Vec::new();
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 4, image::Rgba(rgba)))
                .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .expect("encode png");
            out
        };
        let png0 = encode_png([255, 0, 0, 255]);
        let png1 = encode_png([0, 0, 255, 255]);
        let ihdr = extract_chunk(&png0, b"IHDR");
        let idat0 = extract_chunk(&png0, b"IDAT");
        let idat1 = extract_chunk(&png1, b"IDAT");

        let mut apng = Vec::new();
        apng.extend_from_slice(&png0[..8]); // PNG signature
        push_chunk(&mut apng, b"IHDR", &ihdr);
        let mut actl = Vec::new();
        actl.extend_from_slice(&2u32.to_be_bytes()); // num_frames = 2
        actl.extend_from_slice(&3u32.to_be_bytes()); // num_plays = 3
        push_chunk(&mut apng, b"acTL", &actl);
        push_chunk(&mut apng, b"fcTL", &make_fctl(0, 4, 4, 60, 1000));
        push_chunk(&mut apng, b"IDAT", &idat0);
        push_chunk(&mut apng, b"fcTL", &make_fctl(1, 4, 4, 140, 1000));
        let mut fdat = Vec::with_capacity(4 + idat1.len());
        fdat.extend_from_slice(&2u32.to_be_bytes()); // seq = 2
        fdat.extend_from_slice(&idat1);
        push_chunk(&mut apng, b"fdAT", &fdat);
        push_chunk(&mut apng, b"IEND", &[]);

        assert!(is_animated_image(&apng));
        let decoded = decode_animated_image(&apng).expect("decode APNG");
        assert_eq!(decoded.dimensions(), (4, 4));
        assert_eq!(decoded.frame_count(), 2);
        assert_eq!(decoded.loop_mode(), LoopMode::Repeat(3));
        assert_eq!(decoded.frames()[0].delay, Duration::from_millis(60));
        assert_eq!(decoded.frames()[1].delay, Duration::from_millis(140));
        assert_eq!(&decoded.frames()[0].pixels[0..4], &[255, 0, 0, 255]);
        assert_eq!(&decoded.frames()[1].pixels[0..4], &[0, 0, 255, 255]);
    }

    #[cfg(feature = "raster-images")]
    #[test]
    fn decode_animated_webp_reads_all_frames_delays_and_loop_count() {
        // Build a valid 2-frame animated WebP container (RIFF WEBP + VP8X +
        // ANIM + two ANMF chunks wrapping lossless VP8L payloads encoded by
        // `image`'s WebPEncoder).
        fn encode_vp8l_chunk(rgba: [u8; 4]) -> Vec<u8> {
            let mut webp = Vec::new();
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 4, image::Rgba(rgba)))
                .write_to(
                    &mut std::io::Cursor::new(&mut webp),
                    image::ImageFormat::WebP,
                )
                .expect("encode lossless webp");
            // Skip 12-byte RIFF header ("RIFF" + size + "WEBP") to grab VP8L chunk.
            webp[12..].to_vec()
        }
        fn push_riff_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
            out.extend_from_slice(tag);
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(payload);
            if payload.len() % 2 == 1 {
                out.push(0);
            }
        }
        fn make_anmf(w: u32, h: u32, delay_ms: u32, vp8l_chunk: &[u8]) -> Vec<u8> {
            let mut p = Vec::with_capacity(16 + vp8l_chunk.len());
            p.extend_from_slice(&[0, 0, 0]); // frame_x / 2
            p.extend_from_slice(&[0, 0, 0]); // frame_y / 2
            let wm1 = (w - 1).to_le_bytes();
            let hm1 = (h - 1).to_le_bytes();
            let dur = delay_ms.to_le_bytes();
            p.extend_from_slice(&wm1[..3]);
            p.extend_from_slice(&hm1[..3]);
            p.extend_from_slice(&dur[..3]);
            p.push(0x02); // do not blend (replace), dispose none
            p.extend_from_slice(vp8l_chunk);
            p
        }

        let vp8l_0 = encode_vp8l_chunk([0, 255, 0, 255]);
        let vp8l_1 = encode_vp8l_chunk([255, 255, 0, 255]);

        let mut body = Vec::new();
        body.extend_from_slice(b"WEBP");
        // VP8X: flags bit 1 (0x02) = animation, bit 4 (0x10) = alpha
        let mut vp8x = [0u8; 10];
        vp8x[0] = 0x12;
        vp8x[4..7].copy_from_slice(&3u32.to_le_bytes()[..3]); // width - 1 = 3
        vp8x[7..10].copy_from_slice(&3u32.to_le_bytes()[..3]); // height - 1 = 3
        push_riff_chunk(&mut body, b"VP8X", &vp8x);
        // ANIM: bg color (4 bytes) + loop_count u16 LE (0 = infinite)
        push_riff_chunk(&mut body, b"ANIM", &[0, 0, 0, 0, 0, 0]);
        push_riff_chunk(&mut body, b"ANMF", &make_anmf(4, 4, 75, &vp8l_0));
        push_riff_chunk(&mut body, b"ANMF", &make_anmf(4, 4, 125, &vp8l_1));

        let mut webp = Vec::with_capacity(8 + body.len());
        webp.extend_from_slice(b"RIFF");
        webp.extend_from_slice(&(body.len() as u32).to_le_bytes());
        webp.extend_from_slice(&body);

        assert!(is_animated_image(&webp));
        let decoded = decode_animated_image(&webp).expect("decode animated WebP");
        assert_eq!(decoded.dimensions(), (4, 4));
        assert_eq!(decoded.frame_count(), 2);
        assert_eq!(decoded.loop_mode(), LoopMode::Loop);
        assert_eq!(decoded.frames()[0].delay, Duration::from_millis(75));
        assert_eq!(decoded.frames()[1].delay, Duration::from_millis(125));
        assert_eq!(&decoded.frames()[0].pixels[0..4], &[0, 255, 0, 255]);
        assert_eq!(&decoded.frames()[1].pixels[0..4], &[255, 255, 0, 255]);
    }

    #[cfg(feature = "raster-images")]
    #[test]
    #[ignore = "requires GPU backend"]
    fn animated_gif_view_advances_frames_on_gpu_and_respects_reduced_motion() {
        use image::codecs::gif::{GifEncoder, Repeat};
        use image::{Delay, Frame, Rgba, RgbaImage};

        let mut gif_bytes = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut gif_bytes);
            enc.set_repeat(Repeat::Infinite).expect("repeat");
            enc.encode_frames([
                Frame::from_parts(
                    RgbaImage::from_pixel(16, 16, Rgba([255, 0, 0, 255])),
                    0,
                    0,
                    Delay::from_numer_denom_ms(80, 1),
                ),
                Frame::from_parts(
                    RgbaImage::from_pixel(16, 16, Rgba([0, 255, 0, 255])),
                    0,
                    0,
                    Delay::from_numer_denom_ms(80, 1),
                ),
            ])
            .expect("encode gif");
        }
        let gif_arc: std::sync::Arc<[u8]> = gif_bytes.into();

        let mut ctx = pollster::block_on(crate::HeadlessContext::new(crate::HeadlessConfig::new(
            32, 32,
        )))
        .expect("headless context");

        let root = crate::View::new()
            .style(crate::Style::new().width(32.0).height(32.0))
            .raster_image(std::sync::Arc::clone(&gif_arc));
        let mut tree = crate::ViewTree::new(root).expect("view tree");
        tree.compute_layout(32.0, 32.0).expect("layout");
        ctx.resolve_images(&mut tree, 1.0);

        assert_eq!(
            ctx.next_animated_texture_wake(),
            Some(Duration::from_millis(80))
        );

        let center_pixel = |pixels: &[u8]| -> [u8; 4] {
            let idx = (16 * 32 + 16) * 4;
            [
                pixels[idx],
                pixels[idx + 1],
                pixels[idx + 2],
                pixels[idx + 3],
            ]
        };

        // Frame 0 renders red.
        let frame0 = ctx
            .render_view_tree(&tree, wgpu::Color::BLACK)
            .expect("render frame 0");
        let px0 = center_pixel(&frame0);
        assert!(
            px0[0] > 230 && px0[1] < 20 && px0[2] < 20,
            "frame 0 must render red, got {px0:?}"
        );

        // Advance 85ms -> uploads frame 1 (green) and renders green on GPU.
        assert!(ctx.advance_animated_textures(Duration::from_millis(85)));
        let frame1 = ctx
            .render_view_tree(&tree, wgpu::Color::BLACK)
            .expect("render frame 1");
        let px1 = center_pixel(&frame1);
        assert!(
            px1[1] > 230 && px1[0] < 20 && px1[2] < 20,
            "frame 1 must render green after advance, got {px1:?}"
        );

        // Enabling reduced motion snaps back to frame 0 (red) and suppresses wakeups.
        tree.set_motion_preference(crate::MotionPreference::Reduce);
        ctx.resolve_images(&mut tree, 1.0);
        assert_eq!(ctx.next_animated_texture_wake(), None);
        let reduced = ctx
            .render_view_tree(&tree, wgpu::Color::BLACK)
            .expect("render reduced motion");
        let px_rm = center_pixel(&reduced);
        assert!(
            px_rm[0] > 230 && px_rm[1] < 20,
            "reduced motion must hold frame 0 (red), got {px_rm:?}"
        );
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn explicit_animated_rgba_supports_frame_override_and_ping_pong() {
        let mut ctx = pollster::block_on(crate::HeadlessContext::new(crate::HeadlessConfig::new(
            16, 16,
        )))
        .expect("headless context");

        let make_solid = |rgba: [u8; 4]| -> Vec<u8> {
            let mut v = Vec::with_capacity(4 * 4 * 4);
            for _ in 0..16 {
                v.extend_from_slice(&rgba);
            }
            v
        };
        let data = AnimatedImageData::from_fps(
            4,
            4,
            vec![
                make_solid([255, 0, 0, 255]),
                make_solid([0, 255, 0, 255]),
                make_solid([0, 0, 255, 255]),
            ],
            10.0,
            LoopMode::PingPong,
        )
        .expect("valid ping-pong frames");

        let id = ctx
            .create_animated_rgba(data, Some("ping-pong"))
            .expect("compositor")
            .expect("create animated rgba");
        let info = ctx.animated_texture_info(id).expect("info");
        assert_eq!(info.frame_count, 3);
        assert_eq!(info.current_frame, 0);
        assert_eq!(info.loop_mode, LoopMode::PingPong);

        // Step 0 -> 1 -> 2 -> 1
        assert!(ctx.advance_animated_textures(Duration::from_millis(100)));
        assert_eq!(ctx.animated_texture_info(id).unwrap().current_frame, 1);
        assert!(ctx.advance_animated_textures(Duration::from_millis(100)));
        assert_eq!(ctx.animated_texture_info(id).unwrap().current_frame, 2);
        assert!(ctx.advance_animated_textures(Duration::from_millis(100)));
        assert_eq!(ctx.animated_texture_info(id).unwrap().current_frame, 1);
    }

    #[cfg(feature = "raster-images")]
    #[test]
    #[ignore = "requires GPU backend"]
    fn same_gif_with_paused_and_playing_views_stays_isolated() {
        use image::codecs::gif::{GifEncoder, Repeat};
        use image::{Delay, Frame, Rgba, RgbaImage};

        let mut raw_gif = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut raw_gif);
            enc.set_repeat(Repeat::Infinite).expect("repeat");
            enc.encode_frames([
                Frame::from_parts(
                    RgbaImage::from_pixel(16, 16, Rgba([255, 0, 0, 255])),
                    0,
                    0,
                    Delay::from_numer_denom_ms(60, 1),
                ),
                Frame::from_parts(
                    RgbaImage::from_pixel(16, 16, Rgba([0, 255, 0, 255])),
                    0,
                    0,
                    Delay::from_numer_denom_ms(60, 1),
                ),
            ])
            .expect("encode gif");
        }
        let gif_bytes: std::sync::Arc<[u8]> = raw_gif.into();

        let mut ctx = pollster::block_on(crate::HeadlessContext::new(crate::HeadlessConfig::new(
            64, 32,
        )))
        .expect("headless context");

        // Left half: paused thumbnail; right half: playing OnceAndHold. Both
        // reference the exact same GIF bytes and ladder step.
        let paused_view = crate::View::new()
            .key("paused-thumb")
            .style(crate::Style::new().size(32.0, 32.0))
            .raster_image(std::sync::Arc::clone(&gif_bytes))
            .image_playing(false);
        let playing_view = crate::View::new()
            .key("playing-canvas")
            .style(crate::Style::new().size(32.0, 32.0))
            .raster_image(std::sync::Arc::clone(&gif_bytes))
            .image_playing(true)
            .image_loop_mode(LoopMode::OnceAndHold);
        let root = crate::View::new()
            .style(crate::Style::new().size(64.0, 32.0).row())
            .child(paused_view)
            .child(playing_view);

        let mut tree = crate::ViewTree::new(root).expect("tree");
        tree.compute_layout(64.0, 32.0).expect("layout");
        ctx.resolve_images(&mut tree, 1.0);

        let pixel_at = |buf: &[u8], x: usize, y: usize| -> [u8; 4] {
            let idx = (y * 64 + x) * 4;
            [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
        };

        // Advance past frame 0: paused left view must remain red while playing
        // right view advances to green.
        assert!(ctx.advance_animated_textures(Duration::from_millis(75)));
        let rendered = ctx
            .render_view_tree(&tree, wgpu::Color::BLACK)
            .expect("render isolated views");
        let left_px = pixel_at(&rendered, 16, 16);
        let right_px = pixel_at(&rendered, 48, 16);
        assert!(
            left_px[0] > 230 && left_px[1] < 20,
            "paused view must stay on frame 0 (red), got {left_px:?}"
        );
        assert!(
            right_px[1] > 230 && right_px[0] < 20,
            "playing view must advance to frame 1 (green), got {right_px:?}"
        );
    }
}
