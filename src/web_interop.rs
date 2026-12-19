//! Pure logic extracted from the web module for cross-platform testing.
//!
//! These functions and types contain no web/WASM dependencies and can be
//! tested on any platform. They are used by `web::bridge` on wasm32 targets.

use crate::api::Quad;
use crate::layout::PositionedText;

/// Frame rate counter using a 1-second measurement window.
///
/// Tracks frame timestamps (in milliseconds, e.g. from `performance.now()`)
/// and computes FPS over each 1-second window.
pub(crate) struct FpsCounter {
    last_frame_time: f64,
    frame_count: u32,
    fps: f64,
}

impl FpsCounter {
    /// Creates a new FPS counter with default 60fps assumption.
    pub(crate) fn new() -> Self {
        Self {
            last_frame_time: 0.0,
            frame_count: 0,
            fps: 60.0,
        }
    }

    /// Update the FPS calculation with the current timestamp in milliseconds.
    ///
    /// Should be called once per frame. FPS is recalculated every 1-second window.
    pub(crate) fn update(&mut self, now_ms: f64) {
        self.frame_count += 1;

        let elapsed = now_ms - self.last_frame_time;
        if elapsed >= 1000.0 {
            self.fps = (self.frame_count as f64) / (elapsed / 1000.0);
            self.frame_count = 0;
            self.last_frame_time = now_ms;
        }
    }

    /// Returns the current FPS estimate.
    pub(crate) fn fps(&self) -> f64 {
        self.fps
    }
}

/// Flatten quads into JS-interop format: `[x, y, w, h, r, g, b, a, corner_radius]` per quad.
///
/// Each quad produces exactly 9 `f32` values in the output.
pub(crate) fn flatten_quads_for_js(quads: &[Quad]) -> Vec<f32> {
    let mut result = Vec::with_capacity(quads.len() * 9);

    for quad in quads {
        result.push(quad.position[0]);
        result.push(quad.position[1]);
        result.push(quad.size[0]);
        result.push(quad.size[1]);
        result.push(quad.style.background.r);
        result.push(quad.style.background.g);
        result.push(quad.style.background.b);
        result.push(quad.style.background.a);
        result.push(quad.style.corner_radii_px()[0]);
    }

    result
}

/// Flatten positioned text into JS-interop format.
///
/// Per item: `[x, y, font_size, line_height, r, g, b, a, content_byte_count, ...utf8_bytes]`
///
/// The content bytes are encoded as individual `f32` values (one per byte).
pub(crate) fn flatten_positioned_text_for_js(items: &[PositionedText]) -> Vec<f32> {
    let mut result = Vec::new();

    for item in items {
        result.push(item.x);
        result.push(item.y);
        result.push(item.font_size);
        result.push(item.line_height);
        result.push(item.color[0]);
        result.push(item.color[1]);
        result.push(item.color[2]);
        result.push(item.color[3]);
        // Content as UTF-8 bytes (length followed by bytes as f32)
        let bytes = item.text.as_bytes();
        result.push(bytes.len() as f32);
        for &b in bytes {
            result.push(b as f32);
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Color, Quad, TextOverflow, ViewId};
    use crate::layout::PositionedText;

    // ======================================================================
    // FpsCounter tests
    // ======================================================================

    #[test]
    fn fps_counter_initial_value() {
        let counter = FpsCounter::new();
        assert_eq!(counter.fps(), 60.0);
    }

    #[test]
    fn fps_counter_no_update_before_window() {
        let mut counter = FpsCounter::new();
        // Call update at 500ms — less than 1 second window
        counter.update(500.0);
        // FPS should still be the initial value since window hasn't elapsed
        assert_eq!(counter.fps(), 60.0);
    }

    #[test]
    fn fps_counter_update_after_one_second() {
        let mut counter = FpsCounter::new();
        // Simulate 60 frames over 1 second
        for i in 1..=60 {
            counter.update(i as f64 * (1000.0 / 60.0));
        }
        // After ~1 second, FPS should be ~60
        let fps = counter.fps();
        assert!((fps - 60.0).abs() < 1.0, "Expected ~60 FPS, got {fps}");
    }

    #[test]
    fn fps_counter_multiple_windows() {
        let mut counter = FpsCounter::new();
        // First window: 25 frames in 1 second (40ms intervals divide evenly)
        for i in 1..=25 {
            counter.update(i as f64 * 40.0);
        }
        let fps1 = counter.fps();
        assert!(
            (fps1 - 25.0).abs() < 1.0,
            "Expected ~25 FPS in first window, got {fps1}"
        );

        // Second window: 50 frames in 1 second (20ms intervals)
        let base = 1000.0;
        for i in 1..=50 {
            counter.update(base + i as f64 * 20.0);
        }
        let fps2 = counter.fps();
        assert!(
            (fps2 - 50.0).abs() < 1.0,
            "Expected ~50 FPS in second window, got {fps2}"
        );
    }

    #[test]
    fn fps_counter_zero_elapsed_time() {
        let mut counter = FpsCounter::new();
        // Multiple updates at the same timestamp
        counter.update(0.0);
        counter.update(0.0);
        counter.update(0.0);
        // No window has elapsed, FPS stays at initial value
        assert_eq!(counter.fps(), 60.0);
    }

    #[test]
    fn fps_counter_single_frame_at_boundary() {
        let mut counter = FpsCounter::new();
        // Single frame exactly at 1 second
        counter.update(1000.0);
        // 1 frame in 1 second = 1 FPS
        assert_eq!(counter.fps(), 1.0);
    }

    #[test]
    fn fps_counter_resets_frame_count_after_window() {
        let mut counter = FpsCounter::new();
        // 10 frames, then window elapses
        for i in 1..=10 {
            counter.update(i as f64 * 100.0);
        }
        let fps_after_first = counter.fps();
        assert!(
            (fps_after_first - 10.0).abs() < 0.5,
            "Expected ~10 FPS, got {fps_after_first}"
        );

        // Next 5 frames over 1 more second
        for i in 1..=5 {
            counter.update(1000.0 + i as f64 * 200.0);
        }
        let fps_after_second = counter.fps();
        assert!(
            (fps_after_second - 5.0).abs() < 0.5,
            "Expected ~5 FPS, got {fps_after_second}"
        );
    }

    // ======================================================================
    // flatten_quads_for_js tests
    // ======================================================================

    #[test]
    fn flatten_quads_empty() {
        let result = flatten_quads_for_js(&[]);
        assert!(result.is_empty());
    }

    #[test]
    fn flatten_quads_single() {
        let quad = Quad::new()
            .at(10.0, 20.0)
            .size(100.0, 50.0)
            .background(Color::linear(1.0, 0.5, 0.25, 0.8))
            .corner_radius(5.0);

        let result = flatten_quads_for_js(&[quad]);
        assert_eq!(result.len(), 9);
        assert_eq!(result[0], 10.0); // x
        assert_eq!(result[1], 20.0); // y
        assert_eq!(result[2], 100.0); // w
        assert_eq!(result[3], 50.0); // h
        assert_eq!(result[4], 1.0); // r
        assert_eq!(result[5], 0.5); // g
        assert_eq!(result[6], 0.25); // b
        assert_eq!(result[7], 0.8); // a
        assert_eq!(result[8], 5.0); // corner_radius
    }

    #[test]
    fn flatten_quads_multiple() {
        let q1 = Quad::new()
            .at(0.0, 0.0)
            .size(10.0, 10.0)
            .background(Color::RED);
        let q2 = Quad::new()
            .at(50.0, 60.0)
            .size(200.0, 100.0)
            .background(Color::BLUE)
            .corner_radius(12.0);

        let result = flatten_quads_for_js(&[q1, q2]);
        assert_eq!(result.len(), 18); // 2 quads × 9 floats

        // Second quad starts at index 9
        assert_eq!(result[9], 50.0); // x
        assert_eq!(result[10], 60.0); // y
        assert_eq!(result[11], 200.0); // w
        assert_eq!(result[12], 100.0); // h
        assert_eq!(result[17], 12.0); // corner_radius
    }

    #[test]
    fn flatten_quads_field_order() {
        // Verify the exact field order matches the documented format:
        // [x, y, w, h, r, g, b, a, corner_radius]
        let quad = Quad::new()
            .at(1.0, 2.0)
            .size(3.0, 4.0)
            .background(Color::linear(0.5, 0.6, 0.7, 0.8))
            .corner_radius(9.0);

        let result = flatten_quads_for_js(&[quad]);
        let expected = vec![1.0, 2.0, 3.0, 4.0, 0.5, 0.6, 0.7, 0.8, 9.0];
        assert_eq!(result, expected);
    }

    // ======================================================================
    // flatten_positioned_text_for_js tests
    // ======================================================================

    fn make_text(text: &str, x: f32, y: f32, font_size: f32, color: [f32; 4]) -> PositionedText {
        PositionedText {
            view_id: ViewId(0),
            text: text.to_string(),
            spans: Vec::new(),
            x,
            y,
            z_index: 0.0,
            width: 200.0,
            height: 20.0,
            font_size,
            line_height: font_size * 1.2,
            color,
            paper: None,
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            letter_spacing: 0.0,
            font_weight: None,
            font_style: None,
            font_features: None,
            render_layer: crate::backend::buffers::RenderLayer::Background,
            text_scale: 1.0,
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
            ..PositionedText::default()
        }
    }

    #[test]
    fn flatten_text_empty() {
        let result = flatten_positioned_text_for_js(&[]);
        assert!(result.is_empty());
    }

    #[test]
    fn flatten_text_single() {
        let item = make_text("Hi", 10.0, 20.0, 16.0, [1.0, 1.0, 1.0, 1.0]);
        let result = flatten_positioned_text_for_js(&[item]);

        // 8 header fields + 1 byte count + 2 bytes ("Hi")
        assert_eq!(result.len(), 11);
        assert_eq!(result[0], 10.0); // x
        assert_eq!(result[1], 20.0); // y
        assert_eq!(result[2], 16.0); // font_size
        assert_eq!(result[3], 16.0 * 1.2); // line_height
        assert_eq!(result[4], 1.0); // r
        assert_eq!(result[5], 1.0); // g
        assert_eq!(result[6], 1.0); // b
        assert_eq!(result[7], 1.0); // a
        assert_eq!(result[8], 2.0); // byte count
        assert_eq!(result[9], b'H' as f32);
        assert_eq!(result[10], b'i' as f32);
    }

    #[test]
    fn flatten_text_multiple() {
        let items = vec![
            make_text("A", 0.0, 0.0, 12.0, [0.0, 0.0, 0.0, 1.0]),
            make_text("BC", 50.0, 60.0, 24.0, [1.0, 0.0, 0.0, 1.0]),
        ];
        let result = flatten_positioned_text_for_js(&items);

        // Item 1: 8 + 1 + 1 = 10
        // Item 2: 8 + 1 + 2 = 11
        assert_eq!(result.len(), 21);

        // Second item starts at index 10
        assert_eq!(result[10], 50.0); // x
        assert_eq!(result[11], 60.0); // y
        assert_eq!(result[12], 24.0); // font_size
    }

    #[test]
    fn flatten_text_unicode() {
        // "日" is 3 bytes in UTF-8: E6 97 A5
        let item = make_text("日", 0.0, 0.0, 14.0, [0.0, 0.0, 0.0, 1.0]);
        let result = flatten_positioned_text_for_js(&[item]);

        // 8 header + 1 count + 3 bytes
        assert_eq!(result.len(), 12);
        assert_eq!(result[8], 3.0); // byte count
        assert_eq!(result[9], 0xE6 as f32);
        assert_eq!(result[10], 0x97 as f32);
        assert_eq!(result[11], 0xA5 as f32);
    }

    #[test]
    fn flatten_text_empty_string() {
        let item = make_text("", 5.0, 10.0, 16.0, [0.5, 0.5, 0.5, 1.0]);
        let result = flatten_positioned_text_for_js(&[item]);

        // 8 header + 1 count (0) + 0 bytes
        assert_eq!(result.len(), 9);
        assert_eq!(result[8], 0.0); // byte count
    }

    #[test]
    fn flatten_text_byte_roundtrip() {
        let original = "Hello, 世界!";
        let item = make_text(original, 0.0, 0.0, 16.0, [0.0, 0.0, 0.0, 1.0]);
        let result = flatten_positioned_text_for_js(&[item]);

        // Extract bytes back from the flattened format
        let byte_count = result[8] as usize;
        let bytes: Vec<u8> = result[9..9 + byte_count].iter().map(|&f| f as u8).collect();
        let reconstructed = String::from_utf8(bytes).unwrap();
        assert_eq!(reconstructed, original);
    }
}
