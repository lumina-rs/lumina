//! Compositor error types.

use crate::backend::pipelines::Pipeline;

/// Errors that can occur during compositor operations.
#[derive(Debug, thiserror::Error)]
pub enum CompositorError {
    /// The compositor has not been initialized.
    ///
    /// Call [`Compositor::initialize`] before attempting to render.
    #[error("Compositor not initialized - call initialize(device, queue, width, height, format) first")]
    NotInitialized,

    /// The compositor has zero physical size.
    ///
    /// This typically means [`Compositor::initialize`] was not called, or
    /// the window has been minimized to zero size.
    #[error("Compositor has zero size - call initialize() or check window is not minimized")]
    ZeroSize,

    /// The text pipeline is not available.
    ///
    /// Call [`Compositor::initialize`] to set up the text pipeline.
    #[error("Text pipeline not initialized - call initialize() first")]
    TextPipelineNotInitialized,

    /// Too many backdrop regions requested.
    ///
    /// Call [`Compositor::set_max_backdrop_regions`] to increase capacity,
    /// or reduce the number of regions in your render call.
    #[error("Too many backdrop regions: requested {requested}, capacity {capacity}. Call set_max_backdrop_regions() to increase capacity")]
    TooManyBackdropRegions {
        /// Number of regions requested
        requested: usize,
        /// Current pool capacity
        capacity: usize,
    },

    /// Pipeline compilation failed.
    ///
    /// This usually indicates a GPU driver issue. Try updating your graphics drivers.
    #[error("Failed to compile {pipeline:?} pipeline: {message}\nHint: Try updating your graphics drivers.")]
    PipelineCompilationFailed {
        /// The pipeline that failed to compile
        pipeline: Pipeline,
        /// Error message from the GPU driver
        message: String,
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
}
