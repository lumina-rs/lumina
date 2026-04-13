//! Buffer upload tracing for rendering diagnostics.
//!
//! Provides structured `tracing` events at every GPU buffer upload point,
//! allowing developers to inspect exactly what data reaches the GPU.
//!
//! All summary computation is guarded by [`tracing::enabled!`] for zero cost
//! when tracing is not active at the TRACE level.
//!
//! # Usage
//!
//! Enable trace-level logging for this module to see upload summaries:
//! ```bash
//! RUST_LOG=lumina::compositor::diagnostics=trace cargo run --example basic
//! ```

use crate::backend::buffers::QuadInstance;

/// Summary of a quad buffer upload, emitted as a trace event.
#[derive(Debug)]
pub struct QuadUploadSummary {
    /// Number of quad instances uploaded.
    pub instance_count: u32,
    /// Number of render batches referencing these instances.
    pub batch_count: u32,
    /// (min, max) z-index range across all instances.
    pub z_range: (f32, f32),
    /// Whether any instance has backdrop blur enabled (flag bit check).
    pub has_blur: bool,
    /// Unique material IDs referenced by these instances.
    pub material_ids: Vec<u32>,
    /// Name of the target buffer (e.g. "background", "foreground", "rtt").
    pub buffer_name: &'static str,
}

impl QuadUploadSummary {
    /// Computes an upload summary from a slice of quad instances.
    pub fn from_instances(
        instances: &[QuadInstance],
        batch_count: u32,
        buffer_name: &'static str,
    ) -> Self {
        let instance_count = instances.len() as u32;

        let mut z_min = f32::MAX;
        let mut z_max = f32::MIN;
        let mut has_blur = false;
        let mut material_ids = Vec::new();

        for quad in instances {
            let z = quad.position[2];
            if z < z_min {
                z_min = z;
            }
            if z > z_max {
                z_max = z;
            }

            // Backdrop blur is indicated by flag bits — check material for blur-related flags
            // Bit 11 indicates backdrop blur in the flags field
            if quad.flags & (1 << 11) != 0 {
                has_blur = true;
            }

            let mid = quad.material_id;
            if !material_ids.contains(&mid) {
                material_ids.push(mid);
            }
        }

        if instances.is_empty() {
            z_min = 0.0;
            z_max = 0.0;
        }

        material_ids.sort_unstable();

        Self {
            instance_count,
            batch_count,
            z_range: (z_min, z_max),
            has_blur,
            material_ids,
            buffer_name,
        }
    }
}

/// Summary of a text buffer upload, emitted as a trace event.
#[derive(Debug)]
pub struct TextUploadSummary {
    /// Number of glyph instances uploaded.
    pub glyph_count: u32,
    /// Name of the text pipeline ("plain", "styled", "vibrant", "sdf").
    pub pipeline_name: &'static str,
}

impl TextUploadSummary {
    /// Creates a text upload summary.
    pub fn new(glyph_count: u32, pipeline_name: &'static str) -> Self {
        Self {
            glyph_count,
            pipeline_name,
        }
    }
}

/// Traces a quad buffer upload. Only computes summary when tracing is active.
///
/// Call this at each `queue.write_buffer()` site for quad instance data.
pub fn trace_quad_upload(instances: &[QuadInstance], batch_count: u32, buffer_name: &'static str) {
    if !tracing::enabled!(tracing::Level::TRACE) {
        return;
    }
    let summary = QuadUploadSummary::from_instances(instances, batch_count, buffer_name);
    tracing::trace!(
        instances = summary.instance_count,
        batches = summary.batch_count,
        z_min = summary.z_range.0,
        z_max = summary.z_range.1,
        has_blur = summary.has_blur,
        materials = ?summary.material_ids,
        buffer = summary.buffer_name,
        "quad buffer upload"
    );
}

/// Traces a text buffer upload. Only computes summary when tracing is active.
///
/// Call this at each `queue.write_buffer()` site for text instance data.
pub fn trace_text_upload(glyph_count: u32, pipeline_name: &'static str) {
    if !tracing::enabled!(tracing::Level::TRACE) {
        return;
    }
    let summary = TextUploadSummary::new(glyph_count, pipeline_name);
    tracing::trace!(
        glyphs = summary.glyph_count,
        pipeline = summary.pipeline_name,
        "text buffer upload"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::buffers::QuadInstance;

    #[test]
    fn quad_summary_empty() {
        let summary = QuadUploadSummary::from_instances(&[], 0, "background");
        assert_eq!(summary.instance_count, 0);
        assert_eq!(summary.batch_count, 0);
        assert_eq!(summary.z_range, (0.0, 0.0));
        assert!(!summary.has_blur);
        assert!(summary.material_ids.is_empty());
        assert_eq!(summary.buffer_name, "background");
    }

    #[test]
    fn quad_summary_tracks_z_range() {
        let quads = vec![
            QuadInstance::new().at(0.0, 0.0).z(5.0),
            QuadInstance::new().at(0.0, 0.0).z(15.0),
            QuadInstance::new().at(0.0, 0.0).z(10.0),
        ];
        let summary = QuadUploadSummary::from_instances(&quads, 1, "background");
        assert_eq!(summary.instance_count, 3);
        assert_eq!(summary.z_range.0, 5.0);
        assert_eq!(summary.z_range.1, 15.0);
    }

    #[test]
    fn quad_summary_deduplicates_material_ids() {
        let quads = vec![
            QuadInstance::new().material(2),
            QuadInstance::new().material(1),
            QuadInstance::new().material(2),
            QuadInstance::new().material(3),
        ];
        let summary = QuadUploadSummary::from_instances(&quads, 2, "foreground");
        assert_eq!(summary.material_ids, vec![1, 2, 3]);
    }

    #[test]
    fn text_summary_creation() {
        let summary = TextUploadSummary::new(42, "styled");
        assert_eq!(summary.glyph_count, 42);
        assert_eq!(summary.pipeline_name, "styled");
    }

    #[test]
    fn trace_quad_upload_noop_when_tracing_disabled() {
        // This just verifies the function doesn't panic when tracing is not active
        let quads = vec![QuadInstance::new()];
        trace_quad_upload(&quads, 1, "background");
    }

    #[test]
    fn trace_text_upload_noop_when_tracing_disabled() {
        trace_text_upload(10, "plain");
    }
}
