//! Zero-allocation physics timeline recorder for debugging spring animations.
//!
//! Records spring state over time using a fixed-size ring buffer, enabling
//! timeline scrubbing and playback for animation debugging.
//!
//! # Design Goals
//!
//! 1. **Zero heap allocations** during active recording
//! 2. **Minimal memory footprint** (~4MB for 10 seconds at 240Hz)
//! 3. **No performance impact** when disabled
//! 4. **Usable on any hardware** - no minimum specs
//!
//! # Example
//!
//! ```ignore
//! use lumina::tools::{PhysicsRecorder, SpringSnapshot};
//! use lumina::math::Spring1D;
//!
//! // Setup
//! let mut recorder = PhysicsRecorder::new();
//! let mut button_scale = Spring1D::new(1.0);
//!
//! let scale_id = recorder.register_1d("button_scale", button_scale.transition);
//!
//! // Start recording
//! recorder.toggle();
//!
//! // In your update loop
//! if let Some(frame) = recorder.advance_playback(dt) {
//!     if let Some(snap) = frame.spring(scale_id) {
//!         button_scale.current = snap.position_1d();
//!         button_scale.velocity = snap.velocity_1d();
//!         button_scale.target = snap.target_1d();
//!     }
//! } else {
//!     button_scale.update(dt);
//!     recorder.record(alpha, |idx| match idx {
//!         0 => SpringSnapshot::from_1d(
//!             button_scale.position(),
//!             button_scale.velocity,
//!             button_scale.target,
//!             button_scale.is_animating(),
//!         ),
//!         _ => SpringSnapshot::default(),
//!     });
//! }
//!
//! // Export for bug reports (saves to .lumina/recordings/)
//! #[cfg(feature = "devtools")]
//! recorder.save_to_file(None).ok();
//! ```

use std::time::Duration;
use web_time::Instant;

use crate::api::Transition;

/// Maximum springs that can be tracked simultaneously.
pub const MAX_SPRINGS: usize = 64;

/// Maximum frames in the ring buffer (10s @ 240Hz).
const MAX_FRAMES: usize = 2400;

/// Recorder configuration.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct RecorderConfig {
    /// Most samples a second (default: 60): a `record` call sooner than
    /// `1 / sample_rate` after the last sample is skipped. 0 removes the cap,
    /// and every call samples.
    pub sample_rate: u32,
}

impl Default for RecorderConfig {
    fn default() -> Self {
        Self { sample_rate: 60 }
    }
}

impl RecorderConfig {
    /// Builds a recorder configuration by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this recorder configuration by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

/// Registered spring metadata (stored once, not per-frame).
#[derive(Debug, Clone)]
#[cfg_attr(feature = "devtools", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct SpringInfo {
    /// Display name for the spring
    pub name: String,
    /// The spring's duration in seconds
    pub duration: f32,
    /// The spring's bounce
    pub bounce: f32,
    /// Whether this is a 2D spring
    pub is_2d: bool,
}

/// Per-frame snapshot of a single spring (28 bytes, Copy).
/// Supports both 1D and 2D springs.
#[derive(Debug, Clone, Copy, Default)]
#[repr(C)]
#[cfg_attr(feature = "devtools", derive(serde::Serialize, serde::Deserialize))]
pub struct SpringSnapshot {
    /// Position [x, y] - for 1D springs, use [value, 0.0]
    pub position: [f32; 2],
    /// Velocity [x, y] - for 1D springs, use [value, 0.0]
    pub velocity: [f32; 2],
    /// Target [x, y] - for 1D springs, use [value, 0.0]
    pub target: [f32; 2],
    /// Flags: bit 0 = is_animating, bit 1 = is_2d
    flags: u8,
    _pad: [u8; 3],
}

impl SpringSnapshot {
    /// Create a snapshot from a 1D spring.
    #[inline]
    pub fn from_1d(position: f32, velocity: f32, target: f32, is_animating: bool) -> Self {
        Self {
            position: [position, 0.0],
            velocity: [velocity, 0.0],
            target: [target, 0.0],
            flags: if is_animating { 1 } else { 0 },
            _pad: [0; 3],
        }
    }

    /// Create a snapshot from a 2D spring.
    #[inline]
    pub fn from_2d(
        position: [f32; 2],
        velocity: [f32; 2],
        target: [f32; 2],
        is_animating: bool,
    ) -> Self {
        Self {
            position,
            velocity,
            target,
            flags: if is_animating { 0b11 } else { 0b10 }, // bit 1 = is_2d
            _pad: [0; 3],
        }
    }

    /// Whether the spring was animating at this frame.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.flags & 1 != 0
    }

    /// Whether this is a 2D spring snapshot.
    #[inline]
    pub fn is_2d(&self) -> bool {
        self.flags & 0b10 != 0
    }

    /// Get 1D position (x component).
    #[inline]
    pub fn position_1d(&self) -> f32 {
        self.position[0]
    }

    /// Get 1D velocity (x component).
    #[inline]
    pub fn velocity_1d(&self) -> f32 {
        self.velocity[0]
    }

    /// Get 1D target (x component).
    #[inline]
    pub fn target_1d(&self) -> f32 {
        self.target[0]
    }
}

/// A single recorded frame.
#[derive(Clone)]
#[non_exhaustive]
pub struct PhysicsFrame {
    /// Milliseconds since recording started.
    pub timestamp_ms: u32,
    /// Interpolation alpha at this frame.
    pub alpha: f32,
    /// Spring states (only first `spring_count` are valid).
    springs: [SpringSnapshot; MAX_SPRINGS],
    /// Number of valid springs in this frame.
    spring_count: u8,
}

impl PhysicsFrame {
    /// Valid recorded spring snapshots in this frame.
    #[inline]
    pub fn springs(&self) -> &[SpringSnapshot] {
        let count = (self.spring_count as usize).min(MAX_SPRINGS);
        &self.springs[..count]
    }

    /// Snapshot for a registered spring index, or `None` if out of range.
    #[inline]
    pub fn spring(&self, index: usize) -> Option<&SpringSnapshot> {
        self.springs().get(index)
    }
}

/// Serializable version of PhysicsFrame (uses Vec instead of fixed array).
#[cfg(feature = "devtools")]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct PhysicsFrameSerde {
    timestamp_ms: u32,
    alpha: f32,
    springs: Vec<SpringSnapshot>,
}

#[cfg(feature = "devtools")]
impl From<&PhysicsFrame> for PhysicsFrameSerde {
    fn from(frame: &PhysicsFrame) -> Self {
        Self {
            timestamp_ms: frame.timestamp_ms,
            alpha: frame.alpha,
            springs: frame.springs[..frame.spring_count as usize].to_vec(),
        }
    }
}

#[cfg(feature = "devtools")]
impl From<PhysicsFrameSerde> for PhysicsFrame {
    fn from(serde: PhysicsFrameSerde) -> Self {
        let mut frame = PhysicsFrame {
            timestamp_ms: serde.timestamp_ms,
            alpha: serde.alpha,
            spring_count: serde.springs.len().min(MAX_SPRINGS) as u8,
            ..Default::default()
        };
        for (i, snap) in serde.springs.into_iter().take(MAX_SPRINGS).enumerate() {
            frame.springs[i] = snap;
        }
        frame
    }
}

impl Default for PhysicsFrame {
    fn default() -> Self {
        Self {
            timestamp_ms: 0,
            alpha: 0.0,
            springs: [SpringSnapshot::default(); MAX_SPRINGS],
            spring_count: 0,
        }
    }
}

impl std::fmt::Debug for PhysicsFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhysicsFrame")
            .field("timestamp_ms", &self.timestamp_ms)
            .field("alpha", &self.alpha)
            .field("spring_count", &self.spring_count)
            .field("springs", &&self.springs[..self.spring_count as usize])
            .finish()
    }
}

/// Exportable recording data (for JSON serialization).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct RecordingExport {
    /// Spring metadata
    pub springs: Vec<SpringInfo>,
    /// Recorded frames
    pub frames: Vec<PhysicsFrame>,
    /// Recording duration in milliseconds
    pub duration_ms: u32,
}

/// Serializable version of RecordingExport.
#[cfg(feature = "devtools")]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct RecordingExportSerde {
    springs: Vec<SpringInfo>,
    frames: Vec<PhysicsFrameSerde>,
    duration_ms: u32,
}

#[cfg(feature = "devtools")]
impl From<&RecordingExport> for RecordingExportSerde {
    fn from(export: &RecordingExport) -> Self {
        Self {
            springs: export.springs.clone(),
            frames: export.frames.iter().map(PhysicsFrameSerde::from).collect(),
            duration_ms: export.duration_ms,
        }
    }
}

#[cfg(feature = "devtools")]
impl From<RecordingExportSerde> for RecordingExport {
    fn from(serde: RecordingExportSerde) -> Self {
        Self {
            springs: serde.springs,
            frames: serde.frames.into_iter().map(PhysicsFrame::from).collect(),
            duration_ms: serde.duration_ms,
        }
    }
}

/// Zero-allocation physics timeline recorder.
///
/// Uses a fixed-size ring buffer to record spring state over time.
/// When the buffer fills, older frames are overwritten.
pub struct PhysicsRecorder {
    /// Spring metadata (names, config) - allocated once at registration.
    registry: Vec<SpringInfo>,
    /// Pre-allocated ring buffer of frames.
    ///
    /// Stored as `Box<[PhysicsFrame]>` rather than `Box<[PhysicsFrame; MAX_FRAMES]>`
    /// because the latter cannot be infallibly constructed without going through
    /// either `unsafe` (forbidden crate-wide) or `Box::new(<array>)` (which
    /// materializes the ~4.3MB array on the stack first, blowing the test thread
    /// stack). All accesses use `% MAX_FRAMES` modulo so runtime bounds checks
    /// are guaranteed to succeed.
    frames: Box<[PhysicsFrame]>,
    /// Current write position in ring buffer.
    write_index: usize,
    /// Total frames recorded (may exceed MAX_FRAMES).
    total_frames: usize,
    /// Recording start time.
    start_time: Option<Instant>,
    /// Last sample time (for rate limiting).
    last_sample: Option<Instant>,
    /// Configuration.
    config: RecorderConfig,
    /// Whether recording is active.
    enabled: bool,
    /// Playback position in ms since recording start (`None` = live).
    /// Stored as `f64` so sub-millisecond high-refresh frame steps accumulate without drift.
    playback_position: Option<f64>,
    /// Whether playback is actively advancing in time (invariant: only true when
    /// `playback_position.is_some()`, `!enabled`, and `total_frames > 0`).
    playing: bool,
}

impl PhysicsRecorder {
    /// Create a new recorder with default config.
    pub fn new() -> Self {
        Self::with_config(RecorderConfig::default())
    }

    /// Create a new recorder with custom config.
    pub fn with_config(config: RecorderConfig) -> Self {
        // Build the ring buffer on the heap via Vec → Box<[T]>. This avoids
        // materializing the ~4.3MB `[PhysicsFrame; MAX_FRAMES]` on the stack
        // (which overflowed the default 2MB test thread stack) and sidesteps
        // the fallible `try_into::<Box<[T; N]>>()` conversion that previously
        // required a dead `Box::new(std::array::from_fn(...))` branch — whose
        // mere presence reserved stack space for the oversized array.
        let frames: Box<[PhysicsFrame]> = (0..MAX_FRAMES)
            .map(|_| PhysicsFrame::default())
            .collect::<Vec<_>>()
            .into_boxed_slice();

        Self {
            registry: Vec::new(),
            frames,
            write_index: 0,
            total_frames: 0,
            start_time: None,
            last_sample: None,
            config,
            enabled: false,
            playback_position: None,
            playing: false,
        }
    }

    /// Register a 1D spring for tracking. Returns the spring index.
    pub fn register_1d(&mut self, name: impl Into<String>, transition: Transition) -> usize {
        self.register(name.into(), transition, false)
    }

    /// Register a 2D spring for tracking. Returns the spring index.
    pub fn register_2d(&mut self, name: impl Into<String>, transition: Transition) -> usize {
        self.register(name.into(), transition, true)
    }

    fn register(&mut self, name: String, transition: Transition, is_2d: bool) -> usize {
        let index = self.registry.len();
        self.registry.push(SpringInfo {
            name,
            duration: transition.duration().as_secs_f32(),
            bounce: transition.bounce(),
            is_2d,
        });
        index
    }

    /// Start or stop recording.
    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
        if self.enabled {
            self.write_index = 0;
            self.total_frames = 0;
            self.start_time = Some(Instant::now());
            self.last_sample = None;
            self.playback_position = None;
            self.playing = false;
            tracing::info!("Physics recording started");
        } else {
            tracing::info!(frames = self.frame_count(), "Physics recording stopped");
        }
    }

    /// Start recording (no-op if already recording).
    pub fn start(&mut self) {
        if !self.enabled {
            self.toggle();
        }
    }

    /// Stop recording (no-op if not recording).
    pub fn stop(&mut self) {
        if self.enabled {
            self.toggle();
        }
    }

    /// Whether recording is active.
    #[inline]
    pub fn is_recording(&self) -> bool {
        self.enabled
    }

    /// Record a frame. Call this from your update loop.
    ///
    /// The `snapshot_fn` closure is called for each registered spring index
    /// and should return the current state of that spring.
    #[inline]
    pub fn record<F>(&mut self, alpha: f32, mut snapshot_fn: F)
    where
        F: FnMut(usize) -> SpringSnapshot,
    {
        if !self.enabled {
            return;
        }

        let now = Instant::now();
        let min_interval = Duration::from_secs(1)
            .checked_div(self.config.sample_rate)
            .unwrap_or(Duration::ZERO);

        if let Some(last) = self.last_sample
            && now.duration_since(last) < min_interval
        {
            return;
        }
        self.last_sample = Some(now);

        // Calculate timestamp
        let timestamp_ms = self
            .start_time
            .map(|start| now.duration_since(start).as_millis() as u32)
            .unwrap_or(0);

        // Write to ring buffer (no allocation)
        let frame = &mut self.frames[self.write_index];
        frame.timestamp_ms = timestamp_ms;
        frame.alpha = alpha;
        frame.spring_count = self.registry.len().min(MAX_SPRINGS) as u8;

        for i in 0..frame.spring_count as usize {
            frame.springs[i] = snapshot_fn(i);
        }

        // Advance ring buffer
        self.write_index = (self.write_index + 1) % MAX_FRAMES;
        self.total_frames += 1;
    }

    /// Number of frames currently stored.
    #[inline]
    pub fn frame_count(&self) -> usize {
        self.total_frames.min(MAX_FRAMES)
    }

    /// Timestamp (ms) of the earliest frame currently kept in the ring buffer.
    pub fn first_timestamp_ms(&self) -> u32 {
        if self.total_frames == 0 {
            return 0;
        }
        let start_index = if self.total_frames >= MAX_FRAMES {
            self.write_index
        } else {
            0
        };
        self.frames[start_index].timestamp_ms
    }

    /// Timestamp (ms) of the most recent frame in the ring buffer.
    pub fn last_timestamp_ms(&self) -> u32 {
        if self.total_frames == 0 {
            return 0;
        }
        let last_index = (self.write_index + MAX_FRAMES - 1) % MAX_FRAMES;
        self.frames[last_index].timestamp_ms
    }

    /// Total recorded span in milliseconds across the frames kept in the buffer.
    pub fn duration_ms(&self) -> u32 {
        self.last_timestamp_ms()
            .saturating_sub(self.first_timestamp_ms())
    }

    /// Start or resume real-time playback from the current position.
    ///
    /// Stops recording if active. If live or already at the end of the recording,
    /// restarts from the beginning. No-op when no frames have been recorded.
    pub fn play(&mut self) {
        if self.total_frames == 0 {
            return;
        }
        self.enabled = false;
        let first = f64::from(self.first_timestamp_ms());
        let last = f64::from(self.last_timestamp_ms());
        match self.playback_position {
            Some(pos) if pos < last => {}
            _ => self.playback_position = Some(first),
        }
        self.playing = true;
    }

    /// Pause playback at the current timestamp, staying in playback mode.
    pub fn pause(&mut self) {
        self.playing = false;
    }

    /// Toggle between active playback and paused playback.
    ///
    /// When live (with recorded frames), starts playing from the beginning.
    pub fn toggle_playback(&mut self) {
        if self.is_playing() {
            self.pause();
        } else {
            self.play();
        }
    }

    /// Whether playback is actively advancing through recorded frames.
    #[inline]
    pub fn is_playing(&self) -> bool {
        self.playing && self.playback_position.is_some()
    }

    /// Enter playback mode at a specific timestamp (ms).
    ///
    /// Stops recording if active.
    pub fn seek(&mut self, timestamp_ms: u32) {
        self.enabled = false;
        self.playback_position = Some(f64::from(timestamp_ms));
    }

    /// Scrub to a normalized position (`0.0`–`1.0`) across the recorded span.
    ///
    /// Stops recording and pauses playback so the scrubbed frame stays put.
    /// No-op when no frames have been recorded.
    pub fn scrub(&mut self, position: f32) {
        if self.total_frames == 0 {
            return;
        }
        self.enabled = false;
        self.playing = false;
        let first = f64::from(self.first_timestamp_ms());
        let duration = f64::from(self.duration_ms());
        let clamped = f64::from(position.clamp(0.0, 1.0));
        self.playback_position = Some(first + duration * clamped);
    }

    /// Advance playback by `dt_secs` seconds when playing, and return the frame to display.
    ///
    /// Returns `None` in live mode (the caller should step live physics and call
    /// [`record`](Self::record)). Returns `Some(frame)` whenever in playback mode — both
    /// while playing and while paused/scrubbed — so the caller applies recorded spring
    /// snapshots in one branch. Pauses cleanly at the final frame when playback finishes.
    pub fn advance_playback(&mut self, dt_secs: f32) -> Option<&PhysicsFrame> {
        if self.is_playing() && dt_secs.is_finite() && dt_secs > 0.0 {
            let last = f64::from(self.last_timestamp_ms());
            if let Some(pos) = self.playback_position.as_mut() {
                *pos += f64::from(dt_secs) * 1000.0;
                if *pos >= last {
                    *pos = last;
                    self.playing = false;
                }
            }
        }
        self.current_frame()
    }

    /// Exit playback mode and return to live physics.
    pub fn stop_playback(&mut self) {
        self.playback_position = None;
        self.playing = false;
    }

    /// Whether in playback mode (either playing or paused/scrubbed).
    #[inline]
    pub fn is_playing_back(&self) -> bool {
        self.playback_position.is_some()
    }

    /// Current playback timestamp in milliseconds, if in playback mode.
    pub fn playback_position_ms(&self) -> Option<u32> {
        self.playback_position.map(|ms| ms.round() as u32)
    }

    /// Elapsed playback time relative to the earliest kept frame (ms), if in playback mode.
    pub fn playback_elapsed_ms(&self) -> Option<u32> {
        let first = f64::from(self.first_timestamp_ms());
        self.playback_position
            .map(|ms| (ms - first).max(0.0).round() as u32)
    }

    /// Current playback position as normalized value (`0.0`–`1.0`).
    pub fn playback_progress(&self) -> f32 {
        match self.playback_position {
            Some(pos) => {
                let duration = self.duration_ms();
                if duration == 0 {
                    0.0
                } else {
                    let first = f64::from(self.first_timestamp_ms());
                    ((pos - first) / f64::from(duration)).clamp(0.0, 1.0) as f32
                }
            }
            None => 1.0,
        }
    }

    /// Get frame at current playback position.
    pub fn current_frame(&self) -> Option<&PhysicsFrame> {
        let target_ms = self.playback_position_ms()?;
        self.frame_at(target_ms)
    }

    /// Get frame closest to the given timestamp.
    pub fn frame_at(&self, timestamp_ms: u32) -> Option<&PhysicsFrame> {
        if self.total_frames == 0 {
            return None;
        }

        let count = self.frame_count();
        let start_index = if self.total_frames >= MAX_FRAMES {
            self.write_index
        } else {
            0
        };

        let mut best_index = start_index;
        let mut best_diff = u32::MAX;

        for i in 0..count {
            let index = (start_index + i) % MAX_FRAMES;
            let frame_ts = self.frames[index].timestamp_ms;
            let diff = frame_ts.abs_diff(timestamp_ms);

            if diff < best_diff {
                best_diff = diff;
                best_index = index;
            }

            if frame_ts > timestamp_ms && diff > best_diff {
                break;
            }
        }

        Some(&self.frames[best_index])
    }

    /// Get spring metadata by index.
    #[inline]
    pub fn spring_info(&self, index: usize) -> Option<&SpringInfo> {
        self.registry.get(index)
    }

    /// Number of registered springs.
    #[inline]
    pub fn spring_count(&self) -> usize {
        self.registry.len()
    }

    /// Iterate over all valid frames in chronological order.
    pub fn iter_frames(&self) -> impl Iterator<Item = &PhysicsFrame> {
        let count = self.frame_count();
        let start = if self.total_frames >= MAX_FRAMES {
            self.write_index
        } else {
            0
        };
        (0..count).map(move |i| &self.frames[(start + i) % MAX_FRAMES])
    }

    // ==================== Export/Import ====================

    /// Export recording to a serializable format.
    pub fn export(&self) -> RecordingExport {
        RecordingExport {
            springs: self.registry.clone(),
            frames: self.iter_frames().cloned().collect(),
            duration_ms: self.duration_ms(),
        }
    }

    /// Export recording as JSON string.
    #[cfg(feature = "devtools")]
    pub fn export_json(&self) -> Result<String, serde_json::Error> {
        let serde_export = RecordingExportSerde::from(&self.export());
        serde_json::to_string_pretty(&serde_export)
    }

    /// Export recording as compact JSON (no pretty printing).
    #[cfg(feature = "devtools")]
    pub fn export_json_compact(&self) -> Result<String, serde_json::Error> {
        let serde_export = RecordingExportSerde::from(&self.export());
        serde_json::to_string(&serde_export)
    }

    /// Import recording from JSON string.
    /// Replaces current recording data.
    #[cfg(feature = "devtools")]
    pub fn import_json(&mut self, json: &str) -> Result<(), serde_json::Error> {
        let serde_data: RecordingExportSerde = serde_json::from_str(json)?;
        let data: RecordingExport = serde_data.into();
        self.import(data);
        Ok(())
    }

    /// Returns the default output directory for physics recordings.
    ///
    /// This is `.lumina/recordings/` in the current working directory.
    /// The directory is gitignored by default.
    pub fn default_output_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(".lumina/recordings")
    }

    /// Returns the default file path for a physics recording.
    ///
    /// Uses `.lumina/recordings/physics_recording.json` by default.
    pub fn default_output_path() -> std::path::PathBuf {
        Self::default_output_dir().join("physics_recording.json")
    }

    /// Save recording to a file, creating directories as needed.
    ///
    /// If no path is provided, saves to `.lumina/recordings/physics_recording.json`.
    /// Returns the path where the file was saved.
    #[cfg(feature = "devtools")]
    pub fn save_to_file(
        &self,
        path: Option<&std::path::Path>,
    ) -> std::io::Result<std::path::PathBuf> {
        let path = path
            .map(std::path::PathBuf::from)
            .unwrap_or_else(Self::default_output_path);

        // Ensure parent directory exists
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let json = self
            .export_json()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

        std::fs::write(&path, json)?;
        tracing::info!(path = %path.display(), "Saved physics recording");
        Ok(path)
    }

    /// Load recording from a file.
    ///
    /// If no path is provided, loads from `.lumina/recordings/physics_recording.json`.
    #[cfg(feature = "devtools")]
    pub fn load_from_file(&mut self, path: Option<&std::path::Path>) -> std::io::Result<()> {
        let path = path
            .map(std::path::PathBuf::from)
            .unwrap_or_else(Self::default_output_path);

        let json = std::fs::read_to_string(&path)?;
        self.import_json(&json)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

        tracing::info!(path = %path.display(), frames = self.frame_count(), "Loaded physics recording");
        Ok(())
    }

    /// Import recording from export data.
    pub fn import(&mut self, data: RecordingExport) {
        self.registry = data.springs;
        self.write_index = 0;
        self.total_frames = 0;
        self.enabled = false;
        self.playback_position = None;
        self.playing = false;

        for (i, frame) in data.frames.into_iter().take(MAX_FRAMES).enumerate() {
            self.frames[i] = frame;
            self.total_frames += 1;
            self.write_index = (i + 1) % MAX_FRAMES;
        }

        tracing::info!(frames = self.total_frames, "Imported recording");
    }

    /// Clear all recorded data and registered springs.
    pub fn clear(&mut self) {
        self.registry.clear();
        self.write_index = 0;
        self.total_frames = 0;
        self.start_time = None;
        self.last_sample = None;
        self.enabled = false;
        self.playback_position = None;
        self.playing = false;
    }

    /// Returns the recorder configuration.
    pub fn config(&self) -> &RecorderConfig {
        &self.config
    }

    /// Returns a mutable reference to the configuration.
    pub fn config_mut(&mut self) -> &mut RecorderConfig {
        &mut self.config
    }
}

impl Default for PhysicsRecorder {
    fn default() -> Self {
        Self::new()
    }
}

// Test helpers (crate-visible for testing in other modules)
impl PhysicsRecorder {
    /// Set up test frames directly. Only for testing.
    #[cfg(test)]
    pub(crate) fn set_test_frames(&mut self, timestamps: &[u32]) {
        for (i, &ts) in timestamps.iter().enumerate().take(MAX_FRAMES) {
            self.frames[i].timestamp_ms = ts;
            self.frames[i].spring_count = self.registry.len().min(MAX_SPRINGS) as u8;
        }
        self.total_frames = timestamps.len();
        self.write_index = timestamps.len() % MAX_FRAMES;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // === Recorder creation tests ===

    #[test]
    fn recorder_starts_disabled() {
        let recorder = PhysicsRecorder::new();
        assert!(!recorder.is_recording());
        assert_eq!(recorder.frame_count(), 0);
        assert_eq!(recorder.spring_count(), 0);
    }

    #[test]
    fn recorder_default_is_same_as_new() {
        let recorder = PhysicsRecorder::default();
        assert!(!recorder.is_recording());
    }

    #[test]
    fn recorder_with_config_uses_custom_config() {
        let config = RecorderConfig { sample_rate: 120 };
        let recorder = PhysicsRecorder::with_config(config);
        assert_eq!(recorder.config().sample_rate, 120);
    }

    // === Toggle tests ===

    #[test]
    fn toggle_enables_recording() {
        let mut recorder = PhysicsRecorder::new();
        recorder.toggle();
        assert!(recorder.is_recording());
    }

    #[test]
    fn toggle_twice_disables() {
        let mut recorder = PhysicsRecorder::new();
        recorder.toggle();
        recorder.toggle();
        assert!(!recorder.is_recording());
    }

    #[test]
    fn start_enables_recording() {
        let mut recorder = PhysicsRecorder::new();
        recorder.start();
        assert!(recorder.is_recording());
    }

    #[test]
    fn stop_disables_recording() {
        let mut recorder = PhysicsRecorder::new();
        recorder.start();
        recorder.stop();
        assert!(!recorder.is_recording());
    }

    // === Registration tests ===

    #[test]
    fn register_1d_returns_sequential_indices() {
        let mut recorder = PhysicsRecorder::new();
        assert_eq!(recorder.register_1d("scale", Transition::SMOOTH), 0);
        assert_eq!(recorder.register_1d("opacity", Transition::BOUNCY), 1);
        assert_eq!(recorder.register_1d("rotation", Transition::GENTLE), 2);
        assert_eq!(recorder.spring_count(), 3);
    }

    #[test]
    fn register_2d_returns_sequential_indices() {
        let mut recorder = PhysicsRecorder::new();
        assert_eq!(recorder.register_2d("position", Transition::SMOOTH), 0);
        assert_eq!(recorder.register_2d("offset", Transition::BOUNCY), 1);
        assert_eq!(recorder.spring_count(), 2);
    }

    #[test]
    fn spring_info_retrieval() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("test_spring", Transition::BOUNCY);

        let info = recorder.spring_info(0).unwrap();
        assert_eq!(info.name, "test_spring");
        assert_eq!(info.duration, 0.3);
        assert_eq!(info.bounce, 0.3);
        assert!(!info.is_2d);
    }

    #[test]
    fn spring_info_none_for_invalid_index() {
        let recorder = PhysicsRecorder::new();
        assert!(recorder.spring_info(0).is_none());
        assert!(recorder.spring_info(100).is_none());
    }

    // === SpringSnapshot tests ===

    #[test]
    fn spring_snapshot_from_1d() {
        let snapshot = SpringSnapshot::from_1d(10.0, 5.0, 20.0, true);
        assert_eq!(snapshot.position_1d(), 10.0);
        assert_eq!(snapshot.velocity_1d(), 5.0);
        assert_eq!(snapshot.target_1d(), 20.0);
        assert!(snapshot.is_animating());
        assert!(!snapshot.is_2d());
    }

    #[test]
    fn spring_snapshot_from_2d() {
        let snapshot = SpringSnapshot::from_2d([10.0, 20.0], [5.0, 3.0], [30.0, 40.0], true);
        assert_eq!(snapshot.position, [10.0, 20.0]);
        assert_eq!(snapshot.velocity, [5.0, 3.0]);
        assert_eq!(snapshot.target, [30.0, 40.0]);
        assert!(snapshot.is_animating());
        assert!(snapshot.is_2d());
    }

    #[test]
    fn spring_snapshot_flags() {
        // 1D not animating
        let s1 = SpringSnapshot::from_1d(0.0, 0.0, 0.0, false);
        assert!(!s1.is_animating());
        assert!(!s1.is_2d());

        // 1D animating
        let s2 = SpringSnapshot::from_1d(0.0, 0.0, 0.0, true);
        assert!(s2.is_animating());
        assert!(!s2.is_2d());

        // 2D not animating
        let s3 = SpringSnapshot::from_2d([0.0; 2], [0.0; 2], [0.0; 2], false);
        assert!(!s3.is_animating());
        assert!(s3.is_2d());

        // 2D animating
        let s4 = SpringSnapshot::from_2d([0.0; 2], [0.0; 2], [0.0; 2], true);
        assert!(s4.is_animating());
        assert!(s4.is_2d());
    }

    #[test]
    fn spring_snapshot_default() {
        let snapshot = SpringSnapshot::default();
        assert_eq!(snapshot.position, [0.0, 0.0]);
        assert_eq!(snapshot.velocity, [0.0, 0.0]);
        assert_eq!(snapshot.target, [0.0, 0.0]);
        assert!(!snapshot.is_animating());
        assert!(!snapshot.is_2d());
    }

    // === Recording tests ===

    #[test]
    fn record_when_disabled_is_noop() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("test", Transition::SMOOTH);

        recorder.record(0.5, |_| SpringSnapshot::from_1d(1.0, 0.0, 1.0, false));
        assert_eq!(recorder.frame_count(), 0);
    }

    #[test]
    fn record_when_enabled_adds_frames() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("test", Transition::SMOOTH);
        recorder.toggle();

        // Record with no rate limiting for test
        recorder.config_mut().sample_rate = 1_000_000; // Very high rate
        recorder.record(0.5, |_| SpringSnapshot::from_1d(1.0, 0.0, 1.0, false));

        assert!(recorder.frame_count() >= 1);
    }

    #[test]
    fn zero_sample_rate_samples_every_call() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("test", Transition::SMOOTH);
        recorder.toggle();
        recorder.config_mut().sample_rate = 0;

        for _ in 0..3 {
            recorder.record(0.5, |_| SpringSnapshot::from_1d(1.0, 0.0, 1.0, false));
        }

        assert_eq!(recorder.frame_count(), 3);
    }

    // === Playback tests ===

    #[test]
    fn seek_sets_playback_position() {
        let mut recorder = PhysicsRecorder::new();
        recorder.seek(500);
        assert!(recorder.is_playing_back());
        assert_eq!(recorder.playback_position_ms(), Some(500));
    }

    #[test]
    fn stop_playback_clears_position() {
        let mut recorder = PhysicsRecorder::new();
        recorder.seek(500);
        recorder.stop_playback();
        assert!(!recorder.is_playing_back());
        assert_eq!(recorder.playback_position_ms(), None);
    }

    #[test]
    fn scrub_sets_proportional_position() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("test", Transition::SMOOTH);

        // Manually set up some frames to test scrubbing
        recorder.frames[0].timestamp_ms = 0;
        recorder.frames[1].timestamp_ms = 500;
        recorder.frames[2].timestamp_ms = 1000;
        recorder.total_frames = 3;
        recorder.write_index = 3;

        recorder.scrub(0.5);
        assert!(recorder.is_playing_back());
        assert_eq!(recorder.playback_position_ms(), Some(500));
    }

    #[test]
    fn current_frame_returns_none_when_not_playing() {
        let recorder = PhysicsRecorder::new();
        assert!(recorder.current_frame().is_none());
    }

    #[test]
    fn playback_progress_normalized() {
        let mut recorder = PhysicsRecorder::new();

        // Not playing back
        assert_eq!(recorder.playback_progress(), 1.0);

        // Set up frames
        recorder.frames[0].timestamp_ms = 0;
        recorder.frames[1].timestamp_ms = 1000;
        recorder.total_frames = 2;
        recorder.write_index = 2;

        recorder.seek(500);
        assert!((recorder.playback_progress() - 0.5).abs() < 0.01);
    }

    // === Duration tests ===

    #[test]
    fn duration_ms_zero_when_empty() {
        let recorder = PhysicsRecorder::new();
        assert_eq!(recorder.duration_ms(), 0);
    }

    #[test]
    fn duration_ms_returns_last_timestamp() {
        let mut recorder = PhysicsRecorder::new();
        recorder.frames[0].timestamp_ms = 0;
        recorder.frames[1].timestamp_ms = 100;
        recorder.frames[2].timestamp_ms = 250;
        recorder.total_frames = 3;
        recorder.write_index = 3;

        assert_eq!(recorder.duration_ms(), 250);
    }

    // === Ring buffer tests ===

    #[test]
    fn ring_buffer_wraps() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("test", Transition::SMOOTH);

        // Simulate filling past MAX_FRAMES
        recorder.total_frames = MAX_FRAMES + 100;
        recorder.write_index = 100;

        // Frame count should be capped
        assert_eq!(recorder.frame_count(), MAX_FRAMES);
    }

    #[test]
    fn iter_frames_chronological() {
        let mut recorder = PhysicsRecorder::new();

        // Set up 3 frames
        recorder.frames[0].timestamp_ms = 0;
        recorder.frames[1].timestamp_ms = 100;
        recorder.frames[2].timestamp_ms = 200;
        recorder.total_frames = 3;
        recorder.write_index = 3;

        let timestamps: Vec<u32> = recorder.iter_frames().map(|f| f.timestamp_ms).collect();
        assert_eq!(timestamps, vec![0, 100, 200]);
    }

    #[test]
    fn iter_frames_chronological_after_wrap() {
        let mut recorder = PhysicsRecorder::new();

        // Simulate wrapped buffer: write_index=2, buffer has frames at [0,1,2,...] but oldest is at index 2
        recorder.frames[0].timestamp_ms = 300;
        recorder.frames[1].timestamp_ms = 400;
        recorder.frames[2].timestamp_ms = 100;
        recorder.frames[3].timestamp_ms = 200;
        recorder.total_frames = MAX_FRAMES + 2; // Wrapped
        recorder.write_index = 2;

        let frames: Vec<&PhysicsFrame> = recorder.iter_frames().take(4).collect();
        // After wrap, oldest frame is at write_index
        assert_eq!(frames[0].timestamp_ms, 100);
        assert_eq!(frames[1].timestamp_ms, 200);
    }

    // === Frame lookup tests ===

    #[test]
    fn frame_at_finds_closest() {
        let mut recorder = PhysicsRecorder::new();

        recorder.frames[0].timestamp_ms = 0;
        recorder.frames[1].timestamp_ms = 100;
        recorder.frames[2].timestamp_ms = 200;
        recorder.total_frames = 3;
        recorder.write_index = 3;

        // Exact match
        let frame = recorder.frame_at(100).unwrap();
        assert_eq!(frame.timestamp_ms, 100);

        // Closest to 150 should be either 100 or 200
        let frame = recorder.frame_at(150).unwrap();
        assert!(frame.timestamp_ms == 100 || frame.timestamp_ms == 200);

        // Before first
        let frame = recorder.frame_at(0).unwrap();
        assert_eq!(frame.timestamp_ms, 0);

        // After last
        let frame = recorder.frame_at(300).unwrap();
        assert_eq!(frame.timestamp_ms, 200);
    }

    #[test]
    fn frame_at_none_when_empty() {
        let recorder = PhysicsRecorder::new();
        assert!(recorder.frame_at(100).is_none());
    }

    // === Export/Import tests ===

    #[test]
    fn export_creates_valid_data() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("test", Transition::SMOOTH);

        recorder.frames[0].timestamp_ms = 0;
        recorder.frames[0].spring_count = 1;
        recorder.frames[0].springs[0] = SpringSnapshot::from_1d(1.0, 0.0, 1.0, false);
        recorder.total_frames = 1;
        recorder.write_index = 1;

        let export = recorder.export();
        assert_eq!(export.springs.len(), 1);
        assert_eq!(export.frames.len(), 1);
        assert_eq!(export.duration_ms, 0);
    }

    #[test]
    fn import_restores_state() {
        let mut recorder = PhysicsRecorder::new();

        let data = RecordingExport {
            springs: vec![SpringInfo {
                name: "imported".to_string(),
                duration: 0.45,
                bounce: 0.2,
                is_2d: false,
            }],
            frames: vec![PhysicsFrame {
                timestamp_ms: 100,
                alpha: 0.5,
                springs: [SpringSnapshot::default(); MAX_SPRINGS],
                spring_count: 1,
            }],
            duration_ms: 100,
        };

        recorder.import(data);

        assert_eq!(recorder.spring_count(), 1);
        assert_eq!(recorder.spring_info(0).unwrap().name, "imported");
        assert_eq!(recorder.frame_count(), 1);
        assert!(!recorder.is_recording());
    }

    #[test]
    fn export_import_roundtrip() {
        let mut recorder1 = PhysicsRecorder::new();
        recorder1.register_1d("spring_a", Transition::SMOOTH);
        recorder1.register_2d("spring_b", Transition::BOUNCY);

        recorder1.frames[0].timestamp_ms = 0;
        recorder1.frames[0].alpha = 0.0;
        recorder1.frames[0].spring_count = 2;
        recorder1.frames[0].springs[0] = SpringSnapshot::from_1d(1.0, 0.5, 2.0, true);
        recorder1.frames[0].springs[1] =
            SpringSnapshot::from_2d([1.0, 2.0], [0.5, 0.5], [3.0, 4.0], true);

        recorder1.frames[1].timestamp_ms = 100;
        recorder1.frames[1].alpha = 0.5;
        recorder1.frames[1].spring_count = 2;

        recorder1.total_frames = 2;
        recorder1.write_index = 2;

        let export = recorder1.export();

        let mut recorder2 = PhysicsRecorder::new();
        recorder2.import(export);

        assert_eq!(recorder2.spring_count(), 2);
        assert_eq!(recorder2.frame_count(), 2);
        assert_eq!(recorder2.spring_info(0).unwrap().name, "spring_a");
        assert_eq!(recorder2.spring_info(1).unwrap().name, "spring_b");
    }

    // === Clear tests ===

    #[test]
    fn clear_resets_state() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("test", Transition::SMOOTH);
        recorder.toggle();
        recorder.seek(100);

        recorder.clear();

        assert!(!recorder.is_recording());
        assert!(!recorder.is_playing_back());
        assert_eq!(recorder.spring_count(), 0);
        assert_eq!(recorder.frame_count(), 0);
    }

    // === Config tests ===

    #[test]
    fn config_default_values() {
        let config = RecorderConfig::default();
        assert_eq!(config.sample_rate, 60);
    }

    #[test]
    fn config_mut_allows_modification() {
        let mut recorder = PhysicsRecorder::new();
        recorder.config_mut().sample_rate = 120;
        assert_eq!(recorder.config().sample_rate, 120);
    }

    // === Real-time playback & frame accessor tests ===

    #[test]
    fn play_on_empty_recorder_is_noop() {
        let mut recorder = PhysicsRecorder::new();
        recorder.play();
        assert!(!recorder.is_playing());
        assert!(!recorder.is_playing_back());
        assert!(recorder.advance_playback(0.016).is_none());
    }

    #[test]
    fn scrub_on_empty_recorder_is_noop() {
        let mut recorder = PhysicsRecorder::new();
        recorder.scrub(0.5);
        assert!(!recorder.is_playing_back());
        assert!(!recorder.is_playing());
    }

    #[test]
    fn play_stops_recording_and_advances_through_frames() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("scale", Transition::SMOOTH);
        recorder.set_test_frames(&[0, 100, 200, 300]);
        recorder.frames[0].springs[0] = SpringSnapshot::from_1d(1.0, 0.0, 1.0, false);
        recorder.frames[1].springs[0] = SpringSnapshot::from_1d(1.2, 2.0, 1.3, true);
        recorder.frames[2].springs[0] = SpringSnapshot::from_1d(1.3, 0.0, 1.0, true);
        recorder.frames[3].springs[0] = SpringSnapshot::from_1d(1.0, 0.0, 1.0, false);
        recorder.enabled = true;

        // Live mode returns None from advance_playback
        assert!(recorder.advance_playback(0.05).is_none());

        recorder.play();
        assert!(!recorder.is_recording());
        assert!(recorder.is_playing());
        assert!(recorder.is_playing_back());
        assert_eq!(recorder.playback_position_ms(), Some(0));

        // Advance 100ms -> frame 1
        let f1 = recorder.advance_playback(0.1).unwrap();
        assert_eq!(f1.timestamp_ms, 100);
        assert_eq!(f1.spring(0).unwrap().position_1d(), 1.2);
        assert!(f1.spring(1).is_none());

        // Advance past end -> clamps to last frame and pauses
        let f_end = recorder.advance_playback(0.5).unwrap();
        assert_eq!(f_end.timestamp_ms, 300);
        assert_eq!(recorder.playback_position_ms(), Some(300));
        assert!(!recorder.is_playing());
        assert!(recorder.is_playing_back());

        // Calling play again from the end restarts from frame 0
        recorder.play();
        assert!(recorder.is_playing());
        assert_eq!(recorder.playback_position_ms(), Some(0));
    }

    #[test]
    fn pause_and_toggle_playback_preserve_position() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("scale", Transition::SMOOTH);
        recorder.set_test_frames(&[0, 500, 1000]);

        recorder.toggle_playback();
        assert!(recorder.is_playing());
        recorder.advance_playback(0.5);
        assert_eq!(recorder.playback_position_ms(), Some(500));

        // Pause keeps position; advance_playback returns the paused frame without moving
        recorder.toggle_playback();
        assert!(!recorder.is_playing());
        assert!(recorder.is_playing_back());
        let paused = recorder.advance_playback(0.25).unwrap();
        assert_eq!(paused.timestamp_ms, 500);
        assert_eq!(recorder.playback_position_ms(), Some(500));

        // Resume continues from 500ms, not 0ms
        recorder.toggle_playback();
        assert!(recorder.is_playing());
        recorder.advance_playback(0.25);
        assert_eq!(recorder.playback_position_ms(), Some(750));
    }

    #[test]
    fn advance_playback_accumulates_sub_millisecond_steps() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("scale", Transition::SMOOTH);
        recorder.set_test_frames(&[0, 10, 20]);

        recorder.play();
        // 40 steps at 0.25ms each = 10ms total
        for _ in 0..40 {
            recorder.advance_playback(0.00025);
        }
        assert_eq!(recorder.playback_position_ms(), Some(10));
        assert!(recorder.is_playing());
    }

    #[test]
    fn scrub_pauses_active_playback_and_stops_recording() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("scale", Transition::SMOOTH);
        recorder.set_test_frames(&[0, 500, 1000]);

        recorder.play();
        assert!(recorder.is_playing());

        recorder.scrub(0.5);
        assert!(!recorder.is_playing());
        assert!(recorder.is_playing_back());
        assert_eq!(recorder.playback_position_ms(), Some(500));

        recorder.enabled = true;
        recorder.scrub(0.25);
        assert!(!recorder.is_recording());
        assert_eq!(recorder.playback_position_ms(), Some(250));
    }

    #[test]
    fn wrapped_ring_buffer_duration_and_scrub_use_kept_span() {
        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("scale", Transition::SMOOTH);

        // Simulate a wrapped buffer holding timestamps 5000..=15000
        // Oldest is at write_index (2), newest is at write_index - 1 (1).
        for i in 0..MAX_FRAMES {
            let order = (i + MAX_FRAMES - 2) % MAX_FRAMES;
            recorder.frames[i].timestamp_ms =
                5000 + (order as u32) * 10000 / (MAX_FRAMES as u32 - 1);
            recorder.frames[i].spring_count = 1;
        }
        recorder.total_frames = MAX_FRAMES + 2;
        recorder.write_index = 2;

        assert_eq!(recorder.first_timestamp_ms(), 5000);
        assert_eq!(recorder.last_timestamp_ms(), 15000);
        assert_eq!(recorder.duration_ms(), 10000);

        recorder.scrub(0.5);
        assert_eq!(recorder.playback_position_ms(), Some(10000));
        assert_eq!(recorder.playback_elapsed_ms(), Some(5000));
        assert!((recorder.playback_progress() - 0.5).abs() < 0.01);

        recorder.play();
        assert_eq!(recorder.playback_position_ms(), Some(10000));
    }

    #[test]
    fn physics_recorder_ignores_springs_past_max_springs() {
        let mut recorder = PhysicsRecorder::new();
        let total = MAX_SPRINGS + 4;
        for i in 0..total {
            assert_eq!(recorder.register_1d(format!("s{i}"), Transition::SMOOTH), i);
        }
        assert_eq!(recorder.spring_count(), total);

        recorder.start();
        recorder.record(0.0, |i| SpringSnapshot::from_1d(i as f32, 0.0, 1.0, true));
        assert_eq!(recorder.frame_count(), 1);
        let frame = recorder.frame_at(0).expect("recorded frame");
        assert_eq!(frame.springs().len(), MAX_SPRINGS);
        assert_eq!(
            frame.spring(MAX_SPRINGS - 1).unwrap().position[0],
            (MAX_SPRINGS - 1) as f32
        );
        assert!(frame.spring(MAX_SPRINGS).is_none());

        // Deserialized frames carrying more than MAX_SPRINGS snapshots also clamp cleanly.
        let mut oversupplied = PhysicsFrameSerde::from(frame);
        oversupplied
            .springs
            .push(SpringSnapshot::from_1d(99.0, 0.0, 99.0, false));
        oversupplied
            .springs
            .push(SpringSnapshot::from_1d(100.0, 0.0, 100.0, false));
        let clamped = PhysicsFrame::from(oversupplied);
        assert_eq!(clamped.springs().len(), MAX_SPRINGS);
    }
}
