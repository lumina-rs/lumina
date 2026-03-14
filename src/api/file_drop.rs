//! OS-level file drop handling.
//!
//! This module provides a state machine for handling file drag-and-drop operations
//! from the operating system (e.g., dragging files from the desktop into the app window).
//! It integrates with winit's drag and drop events.
//!
//! For internal view-to-view drag and drop, see [`super::drag`].
//!
//! # Example
//!
//! ```rust
//! use lumina::{FileDropHandler, FileDropState};
//! use std::path::PathBuf;
//!
//! // Create a handler that accepts image files
//! let mut handler = FileDropHandler::new()
//!     .accept_extensions(&["png", "jpg", "jpeg", "gif"]);
//!
//! // In your event loop, forward winit drag events:
//! // - WindowEvent::HoveredFile(path) -> handler.on_hover(x, y, vec![path])
//! // - WindowEvent::HoveredFileCancelled -> handler.on_leave()
//! // - WindowEvent::DroppedFile(path) -> handler.on_drop(x, y, vec![path])
//!
//! // Check for dropped files
//! if let Some((x, y, paths)) = handler.take_dropped() {
//!     for path in paths {
//!         println!("Dropped: {:?} at ({}, {})", path, x, y);
//!     }
//! }
//! ```

use std::path::PathBuf;

/// Type alias for file acceptance filter predicates.
pub type FileFilter = Box<dyn Fn(&PathBuf) -> bool + Send + Sync>;

/// State of a drag operation.
///
/// The drag state machine transitions between:
/// - `None` -> `Hovering` (when files enter the window)
/// - `Hovering` -> `Hovering` (when files move within the window)
/// - `Hovering` -> `None` (when files leave the window)
/// - `Hovering` -> `Dropped` (when files are released)
/// - `Dropped` -> `None` (after files are taken via `take_dropped()`)
#[derive(Debug, Clone)]
#[derive(Default)]
pub enum FileDropState {
    /// No drag operation in progress.
    #[default]
    None,
    /// Files are being dragged over the window.
    Hovering {
        /// Position of the cursor in logical pixels.
        position: (f32, f32),
        /// The file paths being dragged.
        paths: Vec<PathBuf>,
    },
    /// Files have been dropped on the window.
    Dropped {
        /// Position where the files were dropped in logical pixels.
        position: (f32, f32),
        /// The dropped file paths.
        paths: Vec<PathBuf>,
    },
}

impl FileDropState {
    /// Check if this is the `None` state.
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// Check if files are hovering.
    pub fn is_hovering(&self) -> bool {
        matches!(self, Self::Hovering { .. })
    }

    /// Check if files were just dropped.
    pub fn is_dropped(&self) -> bool {
        matches!(self, Self::Dropped { .. })
    }

    /// Get the current position if hovering or dropped.
    pub fn position(&self) -> Option<(f32, f32)> {
        match self {
            Self::None => None,
            Self::Hovering { position, .. } => Some(*position),
            Self::Dropped { position, .. } => Some(*position),
        }
    }

    /// Get the paths if hovering or dropped.
    pub fn paths(&self) -> Option<&[PathBuf]> {
        match self {
            Self::None => None,
            Self::Hovering { paths, .. } => Some(paths),
            Self::Dropped { paths, .. } => Some(paths),
        }
    }
}


/// Handler for drag and drop operations.
///
/// This handler maintains the current drag state and optionally filters
/// which files are accepted based on their extensions or custom predicates.
///
/// # Filtering
///
/// You can filter which files are accepted:
///
/// ```rust
/// use lumina::FileDropHandler;
///
/// // Accept only specific extensions
/// let handler = FileDropHandler::new()
///     .accept_extensions(&["png", "jpg"]);
///
/// // Or use a custom filter
/// let handler = FileDropHandler::new()
///     .filter(|path| {
///         path.file_name()
///             .and_then(|n| n.to_str())
///             .map(|n| n.starts_with("report_"))
///             .unwrap_or(false)
///     });
/// ```
pub struct FileDropHandler {
    state: FileDropState,
    accept_filter: Option<FileFilter>,
}

impl FileDropHandler {
    /// Create a new drag and drop handler that accepts all files.
    pub fn new() -> Self {
        Self {
            state: FileDropState::None,
            accept_filter: None,
        }
    }

    /// Set a custom filter for accepted files.
    ///
    /// Only files passing the filter will be tracked.
    pub fn filter<F>(mut self, predicate: F) -> Self
    where
        F: Fn(&PathBuf) -> bool + Send + Sync + 'static,
    {
        self.accept_filter = Some(Box::new(predicate));
        self
    }

    /// Accept only files with specific extensions.
    ///
    /// Extensions are matched case-insensitively.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::FileDropHandler;
    ///
    /// let handler = FileDropHandler::new()
    ///     .accept_extensions(&["png", "jpg", "jpeg", "gif"]);
    /// ```
    pub fn accept_extensions(self, extensions: &[&'static str]) -> Self {
        let extensions: Vec<String> = extensions.iter().map(|s| s.to_lowercase()).collect();
        self.filter(move |path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| extensions.contains(&ext.to_lowercase()))
                .unwrap_or(false)
        })
    }

    /// Accept only directories.
    pub fn accept_directories(self) -> Self {
        self.filter(|path| path.is_dir())
    }

    /// Accept only files (not directories).
    pub fn accept_files_only(self) -> Self {
        self.filter(|path| path.is_file())
    }

    /// Called when files enter or move within the window.
    ///
    /// Typically connected to `WindowEvent::HoveredFile` from winit.
    /// If you receive multiple files, call this once with all paths.
    pub fn on_hover(&mut self, x: f32, y: f32, paths: Vec<PathBuf>) {
        let filtered = self.filter_paths(paths);
        if !filtered.is_empty() {
            self.state = FileDropState::Hovering {
                position: (x, y),
                paths: filtered,
            };
        }
    }

    /// Called when files leave the window without being dropped.
    ///
    /// Typically connected to `WindowEvent::HoveredFileCancelled` from winit.
    pub fn on_leave(&mut self) {
        self.state = FileDropState::None;
    }

    /// Called when files are dropped on the window.
    ///
    /// Typically connected to `WindowEvent::DroppedFile` from winit.
    pub fn on_drop(&mut self, x: f32, y: f32, paths: Vec<PathBuf>) {
        let filtered = self.filter_paths(paths);
        if !filtered.is_empty() {
            self.state = FileDropState::Dropped {
                position: (x, y),
                paths: filtered,
            };
        }
    }

    /// Reset to the None state.
    pub fn reset(&mut self) {
        self.state = FileDropState::None;
    }

    /// Get the current drag state.
    pub fn state(&self) -> &FileDropState {
        &self.state
    }

    /// Take dropped files, resetting to None state.
    ///
    /// Returns the drop position and paths if files were dropped.
    pub fn take_dropped(&mut self) -> Option<(f32, f32, Vec<PathBuf>)> {
        if let FileDropState::Dropped { position, paths } = &self.state {
            let result = Some((position.0, position.1, paths.clone()));
            self.state = FileDropState::None;
            result
        } else {
            None
        }
    }

    /// Check if files are currently hovering over the window.
    pub fn is_hovering(&self) -> bool {
        self.state.is_hovering()
    }

    /// Check if files were just dropped.
    pub fn is_dropped(&self) -> bool {
        self.state.is_dropped()
    }

    /// Get the current hover position, if hovering.
    pub fn hover_position(&self) -> Option<(f32, f32)> {
        if let FileDropState::Hovering { position, .. } = &self.state {
            Some(*position)
        } else {
            None
        }
    }

    /// Get the paths currently being hovered, if any.
    pub fn hover_paths(&self) -> Option<&[PathBuf]> {
        if let FileDropState::Hovering { paths, .. } = &self.state {
            Some(paths)
        } else {
            None
        }
    }

    /// Check if a specific point is being hovered with files.
    ///
    /// Useful for implementing drop zone highlighting.
    pub fn is_hovering_at(&self, x: f32, y: f32, width: f32, height: f32) -> bool {
        if let FileDropState::Hovering { position, .. } = &self.state {
            position.0 >= x
                && position.0 < x + width
                && position.1 >= y
                && position.1 < y + height
        } else {
            false
        }
    }

    fn filter_paths(&self, paths: Vec<PathBuf>) -> Vec<PathBuf> {
        match &self.accept_filter {
            Some(filter) => paths.into_iter().filter(|p| filter(p)).collect(),
            None => paths,
        }
    }
}

impl Default for FileDropHandler {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for FileDropHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileDropHandler")
            .field("state", &self.state)
            .field("has_filter", &self.accept_filter.is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    // FileDropState tests

    #[test]
    fn test_drag_state_none_default() {
        let state = FileDropState::default();
        assert!(state.is_none());
        assert!(!state.is_hovering());
        assert!(!state.is_dropped());
    }

    #[test]
    fn test_drag_state_none_has_no_position() {
        let state = FileDropState::None;
        assert!(state.position().is_none());
        assert!(state.paths().is_none());
    }

    #[test]
    fn test_drag_state_hovering() {
        let state = FileDropState::Hovering {
            position: (100.0, 200.0),
            paths: vec![PathBuf::from("/test/file.txt")],
        };
        assert!(!state.is_none());
        assert!(state.is_hovering());
        assert!(!state.is_dropped());
        assert_eq!(state.position(), Some((100.0, 200.0)));
        assert_eq!(state.paths().unwrap().len(), 1);
    }

    #[test]
    fn test_drag_state_dropped() {
        let state = FileDropState::Dropped {
            position: (150.0, 250.0),
            paths: vec![
                PathBuf::from("/test/file1.txt"),
                PathBuf::from("/test/file2.txt"),
            ],
        };
        assert!(!state.is_none());
        assert!(!state.is_hovering());
        assert!(state.is_dropped());
        assert_eq!(state.position(), Some((150.0, 250.0)));
        assert_eq!(state.paths().unwrap().len(), 2);
    }

    // FileDropHandler tests

    #[test]
    fn test_handler_new() {
        let handler = FileDropHandler::new();
        assert!(handler.state().is_none());
        assert!(!handler.is_hovering());
        assert!(!handler.is_dropped());
    }

    #[test]
    fn test_handler_default() {
        let handler = FileDropHandler::default();
        assert!(handler.state().is_none());
    }

    #[test]
    fn test_handler_on_hover() {
        let mut handler = FileDropHandler::new();
        handler.on_hover(50.0, 75.0, vec![PathBuf::from("/test/file.txt")]);

        assert!(handler.is_hovering());
        assert_eq!(handler.hover_position(), Some((50.0, 75.0)));
        assert_eq!(handler.hover_paths().unwrap().len(), 1);
    }

    #[test]
    fn test_handler_on_leave() {
        let mut handler = FileDropHandler::new();
        handler.on_hover(50.0, 75.0, vec![PathBuf::from("/test/file.txt")]);
        assert!(handler.is_hovering());

        handler.on_leave();
        assert!(!handler.is_hovering());
        assert!(handler.state().is_none());
    }

    #[test]
    fn test_handler_on_drop() {
        let mut handler = FileDropHandler::new();
        handler.on_drop(100.0, 150.0, vec![PathBuf::from("/test/file.txt")]);

        assert!(handler.is_dropped());
        assert!(!handler.is_hovering());
    }

    #[test]
    fn test_handler_take_dropped() {
        let mut handler = FileDropHandler::new();
        handler.on_drop(
            100.0,
            150.0,
            vec![
                PathBuf::from("/test/file1.txt"),
                PathBuf::from("/test/file2.txt"),
            ],
        );

        let result = handler.take_dropped();
        assert!(result.is_some());
        let (x, y, paths) = result.unwrap();
        assert_eq!(x, 100.0);
        assert_eq!(y, 150.0);
        assert_eq!(paths.len(), 2);

        // State should be reset
        assert!(handler.state().is_none());
        assert!(handler.take_dropped().is_none());
    }

    #[test]
    fn test_handler_take_dropped_when_not_dropped() {
        let mut handler = FileDropHandler::new();
        handler.on_hover(50.0, 75.0, vec![PathBuf::from("/test/file.txt")]);

        assert!(handler.take_dropped().is_none());
    }

    #[test]
    fn test_handler_reset() {
        let mut handler = FileDropHandler::new();
        handler.on_drop(100.0, 150.0, vec![PathBuf::from("/test/file.txt")]);
        assert!(handler.is_dropped());

        handler.reset();
        assert!(handler.state().is_none());
    }

    #[test]
    fn test_handler_is_hovering_at() {
        let mut handler = FileDropHandler::new();

        // Not hovering initially
        assert!(!handler.is_hovering_at(0.0, 0.0, 100.0, 100.0));

        // Hover at (50, 50)
        handler.on_hover(50.0, 50.0, vec![PathBuf::from("/test/file.txt")]);

        // Inside the region
        assert!(handler.is_hovering_at(0.0, 0.0, 100.0, 100.0));
        assert!(handler.is_hovering_at(50.0, 50.0, 10.0, 10.0));

        // Outside the region
        assert!(!handler.is_hovering_at(100.0, 100.0, 50.0, 50.0));
        assert!(!handler.is_hovering_at(0.0, 0.0, 49.0, 49.0));
    }

    // Filter tests

    #[test]
    fn test_handler_filter_all_accepted() {
        let mut handler = FileDropHandler::new();
        handler.on_hover(
            50.0,
            75.0,
            vec![
                PathBuf::from("/test/file1.txt"),
                PathBuf::from("/test/file2.png"),
            ],
        );

        // Without filter, all files accepted
        assert_eq!(handler.hover_paths().unwrap().len(), 2);
    }

    #[test]
    fn test_handler_accept_extensions() {
        let mut handler = FileDropHandler::new().accept_extensions(&["png", "jpg"]);

        handler.on_hover(
            50.0,
            75.0,
            vec![
                PathBuf::from("/test/file1.txt"),
                PathBuf::from("/test/file2.png"),
                PathBuf::from("/test/file3.jpg"),
            ],
        );

        // Only png and jpg should be accepted
        let paths = handler.hover_paths().unwrap();
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().all(|p| {
            let ext = p.extension().unwrap().to_str().unwrap();
            ext == "png" || ext == "jpg"
        }));
    }

    #[test]
    fn test_handler_accept_extensions_case_insensitive() {
        let mut handler = FileDropHandler::new().accept_extensions(&["png"]);

        handler.on_hover(
            50.0,
            75.0,
            vec![
                PathBuf::from("/test/file.PNG"),
                PathBuf::from("/test/file.Png"),
                PathBuf::from("/test/file.png"),
            ],
        );

        assert_eq!(handler.hover_paths().unwrap().len(), 3);
    }

    #[test]
    fn test_handler_filter_custom() {
        let mut handler =
            FileDropHandler::new().filter(|path| path.to_string_lossy().contains("keep"));

        handler.on_hover(
            50.0,
            75.0,
            vec![
                PathBuf::from("/test/keep_this.txt"),
                PathBuf::from("/test/discard.txt"),
                PathBuf::from("/test/also_keep.png"),
            ],
        );

        let paths = handler.hover_paths().unwrap();
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().all(|p| p.to_string_lossy().contains("keep")));
    }

    #[test]
    fn test_handler_filter_rejects_all() {
        let mut handler = FileDropHandler::new().accept_extensions(&["nonexistent"]);

        handler.on_hover(
            50.0,
            75.0,
            vec![
                PathBuf::from("/test/file1.txt"),
                PathBuf::from("/test/file2.png"),
            ],
        );

        // All filtered out, so state remains None
        assert!(handler.state().is_none());
    }

    #[test]
    fn test_handler_filter_applies_to_drop() {
        let mut handler = FileDropHandler::new().accept_extensions(&["png"]);

        handler.on_drop(
            100.0,
            150.0,
            vec![
                PathBuf::from("/test/file1.txt"),
                PathBuf::from("/test/file2.png"),
            ],
        );

        let (_, _, paths) = handler.take_dropped().unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(
            paths[0].extension().unwrap().to_str().unwrap(),
            "png"
        );
    }

    #[test]
    fn test_handler_empty_paths_not_accepted() {
        let mut handler = FileDropHandler::new();

        handler.on_hover(50.0, 75.0, vec![]);
        assert!(handler.state().is_none());

        handler.on_drop(100.0, 150.0, vec![]);
        assert!(handler.state().is_none());
    }

    // Debug trait test

    #[test]
    fn test_handler_debug() {
        let handler = FileDropHandler::new();
        let debug_str = format!("{:?}", handler);
        assert!(debug_str.contains("FileDropHandler"));
        assert!(debug_str.contains("state"));
        assert!(debug_str.contains("has_filter"));
    }

    #[test]
    fn test_handler_debug_with_filter() {
        let handler = FileDropHandler::new().accept_extensions(&["png"]);
        let debug_str = format!("{:?}", handler);
        assert!(debug_str.contains("has_filter"));
    }

    // State transition tests

    #[test]
    fn test_state_transitions() {
        let mut handler = FileDropHandler::new();

        // None -> Hovering
        assert!(handler.state().is_none());
        handler.on_hover(10.0, 20.0, vec![PathBuf::from("/a.txt")]);
        assert!(handler.state().is_hovering());

        // Hovering -> Hovering (position update)
        handler.on_hover(30.0, 40.0, vec![PathBuf::from("/b.txt")]);
        assert!(handler.state().is_hovering());
        assert_eq!(handler.hover_position(), Some((30.0, 40.0)));

        // Hovering -> None (leave)
        handler.on_leave();
        assert!(handler.state().is_none());

        // Hovering -> Dropped
        handler.on_hover(50.0, 60.0, vec![PathBuf::from("/c.txt")]);
        handler.on_drop(50.0, 60.0, vec![PathBuf::from("/c.txt")]);
        assert!(handler.state().is_dropped());

        // Dropped -> None (take)
        handler.take_dropped();
        assert!(handler.state().is_none());
    }
}
