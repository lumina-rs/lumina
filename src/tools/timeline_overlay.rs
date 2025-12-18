//! Minimal debug overlay for physics timeline visualization.
//!
//! A lightweight scrubber UI for viewing and navigating physics recordings.
//! Built directly in lumina for zero external dependencies.
//!
//! # Design
//!
//! ```text
//! +---------------------------------------------------------------------+
//! | Window                                                               |
//! |                                                                      |
//! |                         [User's UI]                                  |
//! |                                                                      |
//! +---------------------------------------------------------------------+
//! | [>] |################*-----------------------| 6.2s/10.0s | [X] [S] |
//! +---------------------------------------------------------------------+
//!   ^                    ^                                  ^       ^
//!   Play/Pause      Scrubber handle                       Stop   Export
//! ```
//!
//! # Example
//!
//! ```ignore
//! use lumina::tools::{TimelineOverlay, PhysicsRecorder};
//!
//! let mut overlay = TimelineOverlay::new();
//! let mut recorder = PhysicsRecorder::new();
//!
//! // In your event loop:
//! overlay.update_layout(screen_width, screen_height);
//!
//! // Handle mouse events
//! if mouse_down {
//!     overlay.handle_mouse_down(x, y, &mut recorder);
//! }
//! if mouse_moved && overlay.is_dragging() {
//!     overlay.handle_mouse_move(x, y, &mut recorder);
//! }
//! if mouse_up {
//!     overlay.handle_mouse_up();
//! }
//!
//! // Render
//! let quads = overlay.render(&recorder);
//! ```

use super::physics_recorder::PhysicsRecorder;
use crate::backend::buffers::QuadInstance;

/// Timeline overlay configuration.
#[derive(Debug, Clone)]
pub struct TimelineConfig {
    /// Height of the timeline bar in pixels
    pub height: f32,
    /// Padding from screen edges
    pub padding: f32,
    /// Background color
    pub background: [f32; 4],
    /// Track color (unfilled portion)
    pub track_color: [f32; 4],
    /// Progress color (filled portion)
    pub progress_color: [f32; 4],
    /// Scrubber handle color
    pub handle_color: [f32; 4],
    /// Button color
    pub button_color: [f32; 4],
    /// Text color
    pub text_color: [f32; 4],
}

impl Default for TimelineConfig {
    fn default() -> Self {
        Self {
            height: 48.0,
            padding: 16.0,
            background: [0.1, 0.1, 0.1, 0.95],
            track_color: [0.2, 0.2, 0.2, 1.0],
            progress_color: [0.3, 0.6, 1.0, 1.0],
            handle_color: [1.0, 1.0, 1.0, 1.0],
            button_color: [0.3, 0.3, 0.3, 1.0],
            text_color: [1.0, 1.0, 1.0, 1.0],
        }
    }
}

/// Hit test result for timeline interaction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TimelineHit {
    /// No hit
    None,
    /// Play/pause button
    PlayPause,
    /// Track (with normalized x position 0.0-1.0)
    Track {
        /// Normalized position along the track
        normalized_x: f32,
    },
    /// Scrubber handle
    Handle,
    /// Stop button
    Stop,
    /// Export button
    Export,
}

/// Simple rectangle for layout.
#[derive(Debug, Clone, Copy, Default)]
struct Rect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Rect {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.width && y >= self.y && y <= self.y + self.height
    }
}

/// Timeline overlay state.
///
/// Provides a minimal debug UI for scrubbing through physics recordings.
pub struct TimelineOverlay {
    config: TimelineConfig,
    visible: bool,
    dragging: bool,

    // Computed layout (updated on resize)
    screen_width: f32,
    screen_height: f32,
    bar_rect: Rect,
    play_button_rect: Rect,
    track_rect: Rect,
    stop_button_rect: Rect,
    export_button_rect: Rect,
}

impl TimelineOverlay {
    /// Create a new timeline overlay with default configuration.
    pub fn new() -> Self {
        Self::with_config(TimelineConfig::default())
    }

    /// Create a new timeline overlay with custom configuration.
    pub fn with_config(config: TimelineConfig) -> Self {
        Self {
            config,
            visible: false,
            dragging: false,
            screen_width: 0.0,
            screen_height: 0.0,
            bar_rect: Rect::default(),
            play_button_rect: Rect::default(),
            track_rect: Rect::default(),
            stop_button_rect: Rect::default(),
            export_button_rect: Rect::default(),
        }
    }

    /// Show or hide the overlay.
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Returns whether the overlay is visible.
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Toggle visibility.
    pub fn toggle(&mut self) {
        self.visible = !self.visible;
    }

    /// Returns whether the user is currently dragging the scrubber.
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// Returns the current configuration.
    pub fn config(&self) -> &TimelineConfig {
        &self.config
    }

    /// Returns a mutable reference to the configuration.
    pub fn config_mut(&mut self) -> &mut TimelineConfig {
        &mut self.config
    }

    /// Update layout when screen size changes.
    pub fn update_layout(&mut self, screen_width: f32, screen_height: f32) {
        self.screen_width = screen_width;
        self.screen_height = screen_height;

        let padding = self.config.padding;
        let height = self.config.height;
        let button_size = height - 16.0;

        // Main bar at bottom of screen
        self.bar_rect = Rect {
            x: padding,
            y: screen_height - height - padding,
            width: screen_width - padding * 2.0,
            height,
        };

        // Play/pause button (left)
        self.play_button_rect = Rect {
            x: self.bar_rect.x + 8.0,
            y: self.bar_rect.y + 8.0,
            width: button_size,
            height: button_size,
        };

        // Export button (right)
        self.export_button_rect = Rect {
            x: self.bar_rect.x + self.bar_rect.width - button_size - 8.0,
            y: self.bar_rect.y + 8.0,
            width: button_size,
            height: button_size,
        };

        // Stop button (left of export)
        self.stop_button_rect = Rect {
            x: self.export_button_rect.x - button_size - 8.0,
            y: self.bar_rect.y + 8.0,
            width: button_size,
            height: button_size,
        };

        // Track fills the middle (with space for time label)
        let track_left = self.play_button_rect.x + self.play_button_rect.width + 16.0;
        let track_right = self.stop_button_rect.x - 100.0; // Space for time label
        self.track_rect = Rect {
            x: track_left,
            y: self.bar_rect.y + height / 2.0 - 4.0,
            width: (track_right - track_left).max(50.0), // Minimum width
            height: 8.0,
        };
    }

    /// Hit test a point against the overlay.
    pub fn hit_test(&self, x: f32, y: f32) -> TimelineHit {
        if !self.visible {
            return TimelineHit::None;
        }

        if self.play_button_rect.contains(x, y) {
            return TimelineHit::PlayPause;
        }
        if self.stop_button_rect.contains(x, y) {
            return TimelineHit::Stop;
        }
        if self.export_button_rect.contains(x, y) {
            return TimelineHit::Export;
        }
        if self.track_rect.contains(x, y) {
            let normalized = (x - self.track_rect.x) / self.track_rect.width;
            return TimelineHit::Track {
                normalized_x: normalized.clamp(0.0, 1.0),
            };
        }

        TimelineHit::None
    }

    /// Handle mouse down. Returns the hit result for the caller to act on.
    ///
    /// For PlayPause, Stop actions, this method handles the recorder interaction.
    /// For Export, the caller should handle it (e.g., save to file).
    pub fn handle_mouse_down(&mut self, x: f32, y: f32, recorder: &mut PhysicsRecorder) -> TimelineHit {
        let hit = self.hit_test(x, y);

        match hit {
            TimelineHit::PlayPause => {
                if recorder.is_playing_back() {
                    recorder.stop_playback();
                } else if recorder.frame_count() > 0 {
                    recorder.scrub(0.0);
                }
            }
            TimelineHit::Track { normalized_x } => {
                self.dragging = true;
                recorder.scrub(normalized_x);
            }
            TimelineHit::Stop => {
                recorder.stop_playback();
            }
            TimelineHit::Export | TimelineHit::Handle | TimelineHit::None => {
                // Export handled by caller, Handle/None ignored
            }
        }

        hit
    }

    /// Handle mouse move during drag.
    pub fn handle_mouse_move(&mut self, x: f32, _y: f32, recorder: &mut PhysicsRecorder) {
        if self.dragging {
            let normalized = (x - self.track_rect.x) / self.track_rect.width;
            recorder.scrub(normalized.clamp(0.0, 1.0));
        }
    }

    /// Handle mouse up.
    pub fn handle_mouse_up(&mut self) {
        self.dragging = false;
    }

    /// Generate the time label text (e.g., "6.2s / 10.0s").
    pub fn time_label(&self, recorder: &PhysicsRecorder) -> String {
        let current_ms = recorder.playback_position_ms().unwrap_or(recorder.duration_ms());
        let total_ms = recorder.duration_ms();
        format!(
            "{:.1}s / {:.1}s",
            current_ms as f32 / 1000.0,
            total_ms as f32 / 1000.0
        )
    }

    /// Position for the time label.
    pub fn time_label_position(&self) -> (f32, f32) {
        (
            self.stop_button_rect.x - 90.0,
            self.bar_rect.y + self.bar_rect.height / 2.0 - 8.0,
        )
    }

    /// Returns the bar bounds for overlay rendering.
    pub fn bar_bounds(&self) -> (f32, f32, f32, f32) {
        (
            self.bar_rect.x,
            self.bar_rect.y,
            self.bar_rect.width,
            self.bar_rect.height,
        )
    }

    /// Generate quads for rendering.
    ///
    /// Returns an empty vector if the overlay is hidden.
    pub fn render(&self, recorder: &PhysicsRecorder) -> Vec<QuadInstance> {
        if !self.visible {
            return vec![];
        }

        let mut quads = Vec::with_capacity(8);

        // Background bar
        quads.push(self.quad(self.bar_rect, self.config.background, 8.0));

        // Track background
        quads.push(self.quad(self.track_rect, self.config.track_color, 4.0));

        // Track progress
        let progress = recorder.playback_progress();
        if progress > 0.0 {
            let progress_rect = Rect {
                x: self.track_rect.x,
                y: self.track_rect.y,
                width: self.track_rect.width * progress,
                height: self.track_rect.height,
            };
            quads.push(self.quad(progress_rect, self.config.progress_color, 4.0));
        }

        // Scrubber handle
        let handle_x = self.track_rect.x + self.track_rect.width * progress - 6.0;
        let handle_rect = Rect {
            x: handle_x,
            y: self.track_rect.y - 4.0,
            width: 12.0,
            height: 16.0,
        };
        quads.push(self.quad(handle_rect, self.config.handle_color, 2.0));

        // Play/pause button
        quads.push(self.quad(self.play_button_rect, self.config.button_color, 4.0));

        // Stop button
        quads.push(self.quad(self.stop_button_rect, self.config.button_color, 4.0));

        // Export button
        quads.push(self.quad(self.export_button_rect, self.config.button_color, 4.0));

        quads
    }

    fn quad(&self, rect: Rect, color: [f32; 4], radius: f32) -> QuadInstance {
        QuadInstance {
            position: [rect.x, rect.y],
            size: [rect.width, rect.height],
            color: color.into(),
            radii: [radius; 4],
            border_shadow_sizes: [0.0, 0.0], // [border_width, shadow_softness]
            border_color: [0.0; 4].into(),
            shadow_color: [0.0; 4].into(),
            shadow_offset: [0.0; 2],
            transform_style: [0.0; 4],
            texture_params: [0.0; 4],
            gradient_start: [0.0; 4].into(),
            gradient_end: [0.0; 4].into(),
            gradient_params: [0.0; 4],
            transform_origin: [0.5, 0.5],
        }
    }
}

impl Default for TimelineOverlay {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // === Creation tests ===

    #[test]
    fn overlay_starts_hidden() {
        let overlay = TimelineOverlay::new();
        assert!(!overlay.is_visible());
        assert!(!overlay.is_dragging());
    }

    #[test]
    fn overlay_default_is_same_as_new() {
        let overlay = TimelineOverlay::default();
        assert!(!overlay.is_visible());
    }

    #[test]
    fn overlay_with_config_uses_custom_config() {
        let config = TimelineConfig {
            height: 64.0,
            ..Default::default()
        };
        let overlay = TimelineOverlay::with_config(config);
        assert_eq!(overlay.config().height, 64.0);
    }

    // === Visibility tests ===

    #[test]
    fn toggle_shows_overlay() {
        let mut overlay = TimelineOverlay::new();
        overlay.toggle();
        assert!(overlay.is_visible());
    }

    #[test]
    fn toggle_twice_hides_overlay() {
        let mut overlay = TimelineOverlay::new();
        overlay.toggle();
        overlay.toggle();
        assert!(!overlay.is_visible());
    }

    #[test]
    fn set_visible_true_shows() {
        let mut overlay = TimelineOverlay::new();
        overlay.set_visible(true);
        assert!(overlay.is_visible());
    }

    #[test]
    fn set_visible_false_hides() {
        let mut overlay = TimelineOverlay::new();
        overlay.set_visible(true);
        overlay.set_visible(false);
        assert!(!overlay.is_visible());
    }

    // === Layout tests ===

    #[test]
    fn update_layout_computes_rects() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(800.0, 600.0);

        // Bar should be at bottom
        let (x, y, w, h) = overlay.bar_bounds();
        assert!(x > 0.0);
        assert!(y > 500.0); // Near bottom
        assert!(w > 700.0); // Most of width
        assert!(h > 0.0);
    }

    #[test]
    fn update_layout_handles_small_screen() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(200.0, 100.0);

        // Should not panic, track should have minimum width
        let (_, _, w, _) = overlay.bar_bounds();
        assert!(w > 0.0);
    }

    // === Hit test tests ===

    #[test]
    fn hit_test_returns_none_when_hidden() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(800.0, 600.0);
        // Not visible
        assert_eq!(overlay.hit_test(400.0, 550.0), TimelineHit::None);
    }

    #[test]
    fn hit_test_play_button() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(800.0, 600.0);
        overlay.set_visible(true);

        // Play button is at left side of bar
        let hit = overlay.hit_test(
            overlay.play_button_rect.x + 5.0,
            overlay.play_button_rect.y + 5.0,
        );
        assert_eq!(hit, TimelineHit::PlayPause);
    }

    #[test]
    fn hit_test_stop_button() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(800.0, 600.0);
        overlay.set_visible(true);

        let hit = overlay.hit_test(
            overlay.stop_button_rect.x + 5.0,
            overlay.stop_button_rect.y + 5.0,
        );
        assert_eq!(hit, TimelineHit::Stop);
    }

    #[test]
    fn hit_test_export_button() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(800.0, 600.0);
        overlay.set_visible(true);

        let hit = overlay.hit_test(
            overlay.export_button_rect.x + 5.0,
            overlay.export_button_rect.y + 5.0,
        );
        assert_eq!(hit, TimelineHit::Export);
    }

    #[test]
    fn hit_test_track() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(800.0, 600.0);
        overlay.set_visible(true);

        // Middle of track
        let mid_x = overlay.track_rect.x + overlay.track_rect.width / 2.0;
        let mid_y = overlay.track_rect.y + overlay.track_rect.height / 2.0;
        let hit = overlay.hit_test(mid_x, mid_y);

        match hit {
            TimelineHit::Track { normalized_x } => {
                assert!((normalized_x - 0.5).abs() < 0.1);
            }
            _ => panic!("Expected Track hit"),
        }
    }

    #[test]
    fn hit_test_outside_bar() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(800.0, 600.0);
        overlay.set_visible(true);

        // Way outside
        assert_eq!(overlay.hit_test(400.0, 100.0), TimelineHit::None);
    }

    // === Render tests ===

    #[test]
    fn render_returns_empty_when_hidden() {
        let overlay = TimelineOverlay::new();
        let recorder = PhysicsRecorder::new();

        let quads = overlay.render(&recorder);
        assert!(quads.is_empty());
    }

    #[test]
    fn render_returns_quads_when_visible() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(800.0, 600.0);
        overlay.set_visible(true);

        let recorder = PhysicsRecorder::new();
        let quads = overlay.render(&recorder);

        // Should have: background, track, handle, play, stop, export (at least 6)
        assert!(quads.len() >= 6);
    }

    #[test]
    fn render_includes_progress_when_playing() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(800.0, 600.0);
        overlay.set_visible(true);

        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("test", 180.0, 1.0);

        // Set up frames and seek to middle
        recorder.set_test_frames(&[0, 1000]);
        recorder.seek(500);

        let quads = overlay.render(&recorder);
        // Should have progress bar (7 quads instead of 6)
        assert!(quads.len() >= 7);
    }

    // === Interaction tests ===

    #[test]
    fn handle_mouse_down_on_track_starts_dragging() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(800.0, 600.0);
        overlay.set_visible(true);

        let mut recorder = PhysicsRecorder::new();
        recorder.register_1d("test", 180.0, 1.0);
        recorder.set_test_frames(&[0, 1000]);

        let mid_x = overlay.track_rect.x + overlay.track_rect.width / 2.0;
        let mid_y = overlay.track_rect.y + overlay.track_rect.height / 2.0;

        overlay.handle_mouse_down(mid_x, mid_y, &mut recorder);

        assert!(overlay.is_dragging());
        assert!(recorder.is_playing_back());
    }

    #[test]
    fn handle_mouse_up_stops_dragging() {
        let mut overlay = TimelineOverlay::new();
        overlay.dragging = true;
        overlay.handle_mouse_up();
        assert!(!overlay.is_dragging());
    }

    #[test]
    fn handle_mouse_move_scrubs_when_dragging() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(800.0, 600.0);
        overlay.dragging = true;

        let mut recorder = PhysicsRecorder::new();
        recorder.set_test_frames(&[0, 1000]);

        // Move to end of track
        let end_x = overlay.track_rect.x + overlay.track_rect.width;
        overlay.handle_mouse_move(end_x, 0.0, &mut recorder);

        assert!(recorder.is_playing_back());
        assert!((recorder.playback_progress() - 1.0).abs() < 0.01);
    }

    // === Time label tests ===

    #[test]
    fn time_label_formats_correctly() {
        let overlay = TimelineOverlay::new();
        let mut recorder = PhysicsRecorder::new();

        recorder.set_test_frames(&[0, 10000]); // 10 seconds
        recorder.seek(6200); // 6.2 seconds

        let label = overlay.time_label(&recorder);
        assert!(label.contains("6.2"));
        assert!(label.contains("10.0"));
    }

    #[test]
    fn time_label_position_returns_coordinates() {
        let mut overlay = TimelineOverlay::new();
        overlay.update_layout(800.0, 600.0);

        let (x, y) = overlay.time_label_position();
        assert!(x > 0.0);
        assert!(y > 0.0);
    }

    // === Config tests ===

    #[test]
    fn config_default_values() {
        let config = TimelineConfig::default();
        assert_eq!(config.height, 48.0);
        assert_eq!(config.padding, 16.0);
    }

    #[test]
    fn config_mut_allows_modification() {
        let mut overlay = TimelineOverlay::new();
        overlay.config_mut().height = 64.0;
        assert_eq!(overlay.config().height, 64.0);
    }
}
