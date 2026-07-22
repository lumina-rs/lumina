//! Parameter structs for the render pipeline.
//!
//! These structs replace long positional parameter lists in render functions,
//! grouping semantically related parameters into named types. This eliminates
//! silent transposition bugs between parameters of the same type (e.g., multiple
//! `u32` or `[f32; 4]` values) and makes call sites self-documenting.

/// Physical viewport dimensions and scale factor.
///
/// Groups the surface dimensions and DPI scale that are passed together
/// through the render pipeline. Used wherever `width, height, scale` appeared
/// as three separate parameters.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Viewport {
    /// Surface width in physical pixels.
    pub width: u32,
    /// Surface height in physical pixels.
    pub height: u32,
    /// DPI scale factor (logical → physical).
    pub scale: f32,
}

/// Geometry for a composite region operation.
///
/// Groups the four rect arrays that define how a backdrop region is composited:
/// where to sample, where to scissor, the physical bounds, and corner radii.
/// Bundling these four `[f32/u32; 4]` arrays in one struct — rather than passing
/// them as four consecutive positional parameters — prevents silently transposing them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CompositeGeometry {
    /// UV source rect for sampling the blurred region texture.
    pub source_rect: [f32; 4],
    /// Scissor rect in physical pixels (may include displacement padding).
    pub scissor_rect: [u32; 4],
    /// Physical rect for the region bounds.
    pub physical_rect: [u32; 4],
    /// Corner radii in physical pixels [top-left, top-right, bottom-right, bottom-left].
    pub corner_radii: [f32; 4],
}

/// Instance range within a GPU buffer.
///
/// Identifies a contiguous slice of instances to draw. Replaces the
/// `start: u32, count: u32` pair that appeared in batch and feedback functions.
// Only the glyph passes draw pre-uploaded instance ranges.
#[cfg(feature = "text")]
#[derive(Clone, Copy, Debug)]
pub(crate) struct InstanceRange {
    /// First instance index in the buffer.
    pub start: u32,
    /// Number of instances to draw.
    pub count: u32,
}

#[cfg(feature = "text")]
impl InstanceRange {
    /// Number of instances actually drawable given the buffer's current `capacity`.
    ///
    /// A batch range can exceed the uploaded instance count when
    /// `text_buffer_needs_growth` is set and the growth hasn't happened yet, so
    /// this clamps to what the buffer holds — 0 if the range starts past the end.
    pub fn count_within(self, capacity: u32) -> u32 {
        if self.start >= capacity {
            0
        } else {
            self.count.min(capacity - self.start)
        }
    }
}

/// Feedback target selection.
///
/// Identifies which ping-pong buffer to render feedback effects into.
/// Wraps the `current_buffer: usize` index to give it a semantic name
/// and prevent confusion with other `usize` parameters.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FeedbackTarget {
    /// Index of the current feedback buffer (ping-pong selection).
    pub current_buffer: usize,
}

#[cfg(all(test, feature = "text"))]
mod tests {
    use super::InstanceRange;

    fn range(start: u32, count: u32) -> InstanceRange {
        InstanceRange { start, count }
    }

    #[test]
    fn count_within_clamps_to_capacity() {
        // Fully inside capacity: the whole range draws.
        assert_eq!(range(10, 5).count_within(100), 5);
        // Exact fit draws everything.
        assert_eq!(range(0, 100).count_within(100), 100);
        // Overruns the end: clamped to what remains.
        assert_eq!(range(98, 5).count_within(100), 2);
        // Starts at or past capacity (the pre-growth race): draws nothing.
        assert_eq!(range(100, 5).count_within(100), 0);
        assert_eq!(range(200, 5).count_within(100), 0);
    }
}
