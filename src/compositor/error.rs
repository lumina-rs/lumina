//! Compositor error types.

use crate::backend::pipelines::Pipeline;

/// Errors that can occur during compositor operations.
#[derive(Debug, thiserror::Error)]
pub enum CompositorError {
    /// The compositor has not been initialized.
    ///
    /// Call [`Compositor::initialize`] before attempting to render.
    #[error(
        "Compositor not initialized - call initialize(device, queue, width, height, format) first"
    )]
    NotInitialized,

    /// The compositor has zero physical size.
    ///
    /// This typically means [`Compositor::initialize`] was not called, or
    /// the window has been minimized to zero size.
    #[error("Compositor has zero size - call initialize() or check window is not minimized")]
    ZeroSize,

    /// A required pipeline was not pre-warmed.
    ///
    /// Use [`Compositor::builder().prewarm()`] to include this pipeline,
    /// or call [`Compositor::prewarm_pipelines()`] before rendering.
    #[error(
        "{pipeline:?} pipeline not ready - add it to your PipelineSet or call prewarm_pipelines().\nHint: Use PipelineSet::all() if you need all blur algorithms, or PipelineSet::standard().with(Pipeline::{pipeline:?})"
    )]
    PipelineNotReady {
        /// The pipeline that was not pre-warmed
        pipeline: Pipeline,
    },

    /// A pipeline required by the backdrop configuration is not available.
    ///
    /// This error provides detailed context about which effect triggered the
    /// requirement and how to resolve it.
    #[error("{pipeline:?} pipeline required by {effect} but not initialized.\nHint: {hint}")]
    MissingPipeline {
        /// The pipeline that is missing
        pipeline: Pipeline,
        /// Description of the effect that requires this pipeline
        effect: String,
        /// Actionable hint for resolving the error
        hint: String,
    },

    /// The text pipeline is not available.
    ///
    /// Call [`Compositor::initialize`] to set up the text pipeline.
    #[error("Text pipeline not initialized - call initialize() first")]
    TextPipelineNotInitialized,

    /// High-level text support is not enabled.
    ///
    /// Use [`CompositorBuilder::with_text()`] to enable the high-level text API,
    /// or use [`Compositor::render_text()`] for manual text rendering.
    #[error(
        "High-level text support not enabled - use CompositorBuilder::with_text() or render_text() for manual control"
    )]
    TextNotEnabled,

    /// The vibrant text pipeline is not available.
    ///
    /// This usually means the compositor was not built with text support.
    /// Use [`CompositorBuilder::with_text()`] to enable vibrant text.
    #[error("Vibrant text pipeline not initialized - use CompositorBuilder::with_text() to enable")]
    VibrantTextPipelineNotInitialized,

    /// Too many backdrop regions requested.
    ///
    /// Call [`Compositor::set_max_backdrop_regions`] to increase capacity,
    /// or reduce the number of regions in your render call.
    #[error(
        "Too many backdrop regions: requested {requested}, capacity {capacity}. Call set_max_backdrop_regions() to increase capacity"
    )]
    TooManyBackdropRegions {
        /// Number of regions requested
        requested: usize,
        /// Current pool capacity
        capacity: usize,
    },

    /// Pipeline compilation failed.
    ///
    /// This usually indicates a GPU driver issue. Try updating your graphics drivers.
    #[error(
        "Failed to compile {pipeline:?} pipeline: {message}\nHint: Try updating your graphics drivers."
    )]
    PipelineCompilationFailed {
        /// The pipeline that failed to compile
        pipeline: Pipeline,
        /// Error message from the GPU driver
        message: String,
    },

    /// Backdrop rendering is not yet supported in the unified render API.
    ///
    /// Use [`Compositor::render_with_backdrop_regions`] for backdrop effects
    /// until the unified API is fully implemented.
    #[error(
        "Backdrop rendering not yet supported in render_unified(). Use render_with_backdrop_regions() instead"
    )]
    BackdropNotSupported,

    /// Compositor initialization failed.
    ///
    /// This can occur if GPU resource creation fails.
    #[error("Compositor initialization failed: {0}")]
    InitializationFailed(String),

    /// Rendering failed.
    ///
    /// This can occur if GPU operations fail during rendering.
    #[error("Rendering failed: {0}")]
    RenderFailed(String),

    /// Layout has not been computed for the ViewTree.
    ///
    /// Call [`ViewTree::compute_layout`] before rendering.
    #[error("Layout not computed - call compute_layout() on the ViewTree first")]
    LayoutNotComputed,

    /// Resource pool is exhausted.
    ///
    /// Too many render targets requested. The default limit is 4 concurrent
    /// RTT ViewTrees per frame. Options:
    /// - Reduce the number of ViewTrees with active render transforms
    /// - Call `reset_view_tree_targets()` between render groups
    /// - Increase the limit with `set_max_view_tree_targets(n)`
    #[error(
        "Resource pool exhausted - too many offscreen render targets. Use set_max_view_tree_targets() to increase limit"
    )]
    ResourcePoolExhausted,
}

impl CompositorError {
    /// Creates a `PipelineNotReady` error for the given pipeline.
    #[inline]
    pub fn pipeline_not_ready(pipeline: Pipeline) -> Self {
        Self::PipelineNotReady { pipeline }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compositor_error_not_initialized_display() {
        let error = CompositorError::NotInitialized;
        let msg = format!("{}", error);
        assert!(msg.contains("not initialized"));
        assert!(msg.contains("initialize"));
    }

    #[test]
    fn compositor_error_zero_size_display() {
        let error = CompositorError::ZeroSize;
        let msg = format!("{}", error);
        assert!(msg.contains("zero size"));
    }

    #[test]
    fn compositor_error_text_pipeline_display() {
        let error = CompositorError::TextPipelineNotInitialized;
        let msg = format!("{}", error);
        assert!(msg.contains("Text pipeline"));
    }

    #[test]
    fn compositor_error_pipeline_compilation_display() {
        let error = CompositorError::PipelineCompilationFailed {
            pipeline: Pipeline::Sdf,
            message: "shader validation failed".to_string(),
        };
        let msg = format!("{}", error);
        assert!(msg.contains("Sdf"));
        assert!(msg.contains("shader validation failed"));
        assert!(msg.contains("drivers"));
    }

    #[test]
    fn compositor_error_pipeline_not_ready_display() {
        let error = CompositorError::pipeline_not_ready(Pipeline::Blur);
        let msg = format!("{}", error);
        assert!(msg.contains("Blur"));
        assert!(msg.contains("not ready"));
        assert!(msg.contains("PipelineSet"));
        assert!(msg.contains("prewarm"));
    }

    #[test]
    fn compositor_error_missing_pipeline_display() {
        let error = CompositorError::MissingPipeline {
            pipeline: Pipeline::Material,
            effect: "frosted_glass()".to_string(),
            hint: "Use PipelineSet::rich() or PipelineSet::standard().with(Pipeline::Material)"
                .to_string(),
        };
        let msg = format!("{}", error);
        assert!(msg.contains("Material"));
        assert!(msg.contains("frosted_glass()"));
        assert!(msg.contains("Hint:"));
        assert!(msg.contains("PipelineSet::rich()"));
    }

    #[test]
    fn compositor_error_text_not_enabled_display() {
        let error = CompositorError::TextNotEnabled;
        let msg = format!("{}", error);
        assert!(msg.contains("text support not enabled"));
        assert!(msg.contains("with_text()"));
    }
}
