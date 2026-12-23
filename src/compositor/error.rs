//! Compositor error types.

use crate::backend::pipelines::Pipeline;

/// Errors that can occur during compositor operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CompositorError {
    /// The compositor has not been initialized.
    ///
    /// Call [`Compositor::initialize`](super::Compositor::initialize) before attempting to render.
    #[error(
        "Compositor not initialized - call initialize(device, queue, width, height, format) first"
    )]
    NotInitialized,

    /// The compositor has zero physical size.
    ///
    /// This typically means [`Compositor::initialize`](super::Compositor::initialize) was not called, or
    /// the window has been minimized to zero size.
    #[error("Compositor has zero size - call initialize() or check window is not minimized")]
    ZeroSize,

    /// A frame or target is larger than the device can hold.
    #[error(transparent)]
    OverDeviceLimit(#[from] crate::backend::OverDeviceLimit),

    /// The text pipeline is not available.
    ///
    /// Call [`Compositor::initialize`](super::Compositor::initialize) to set up the text pipeline.
    #[error("Text pipeline not initialized - call initialize() first")]
    TextPipelineNotInitialized,

    /// High-level text support is not enabled.
    ///
    /// Use [`CompositorBuilder::with_text()`](super::CompositorBuilder::with_text) to enable the high-level text API,
    /// or use [`Compositor::render_text()`](super::Compositor::render_text) for manual text rendering.
    #[error(
        "High-level text support not enabled - use CompositorBuilder::with_text() or render_text() for manual control"
    )]
    TextNotEnabled,

    /// The vibrant text pipeline is not available.
    ///
    /// This usually means the compositor was not built with text support.
    /// Use [`CompositorBuilder::with_text()`](super::CompositorBuilder::with_text) to enable vibrant text.
    #[error("Vibrant text pipeline not initialized - use CompositorBuilder::with_text() to enable")]
    VibrantTextPipelineNotInitialized,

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
    /// Use [`Compositor::render`](super::Compositor::render) with backdrop regions
    /// for backdrop effects.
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
    /// Call [`ViewTree::compute_layout`](crate::ViewTree::compute_layout) before rendering.
    #[error("Layout not computed - call compute_layout() on the ViewTree first")]
    LayoutNotComputed,

    /// Shared GPU resources were compiled for a different texture format than
    /// the compositor requested.
    #[error(
        "SharedGpuResources format mismatch: shared resources target {shared:?}, \
         but compositor requested {requested:?}"
    )]
    IncompatibleSharedFormat {
        /// Surface format the [`SharedGpuResources`](super::SharedGpuResources) were built for.
        shared: wgpu::TextureFormat,
        /// Surface format requested for the compositor.
        requested: wgpu::TextureFormat,
    },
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
    fn compositor_error_text_not_enabled_display() {
        let error = CompositorError::TextNotEnabled;
        let msg = format!("{}", error);
        assert!(msg.contains("text support not enabled"));
        assert!(msg.contains("with_text()"));
    }
}
