//! Native file dialog integration.
//!
//! This module provides cross-platform native file dialogs (open, save, folder)
//! and message boxes using the `rfd` crate.
//!
//! # Example
//!
//! ```rust,ignore
//! use lumina::{FileDialog, FileDialogConfig, FileFilter};
//!
//! // Open a single file
//! let config = FileDialogConfig::new()
//!     .title("Open Image")
//!     .filter(FileFilter::IMAGE);
//!
//! if let Some(path) = FileDialog::open_file(config) {
//!     println!("Selected: {:?}", path);
//! }
//!
//! // Save a file
//! let config = FileDialogConfig::new()
//!     .title("Save Document")
//!     .default_name("untitled.txt")
//!     .filter(FileFilter::TEXT);
//!
//! if let Some(path) = FileDialog::save_file(config) {
//!     println!("Save to: {:?}", path);
//! }
//!
//! // Show a confirmation dialog
//! if FileDialog::confirm("Delete File", "Are you sure you want to delete this file?") {
//!     println!("User confirmed deletion");
//! }
//! ```

use std::path::PathBuf;

/// File filter for specific file types in dialogs.
///
/// Filters limit which files are visible in the dialog.
///
/// # Example
///
/// ```rust
/// use lumina::FileFilter;
///
/// // Use a predefined filter
/// let images = FileFilter::IMAGE;
///
/// // Create a custom filter
/// let rust_files = FileFilter::new("Rust Files", &["rs"]);
/// ```
#[derive(Debug, Clone)]
pub struct FileFilter {
    /// Human-readable name for the filter (e.g., "Images")
    pub name: &'static str,
    /// File extensions to match (e.g., ["png", "jpg"])
    pub extensions: &'static [&'static str],
}

impl FileFilter {
    /// Create a new file filter.
    ///
    /// # Arguments
    ///
    /// * `name` - Human-readable filter name shown in the dialog
    /// * `extensions` - File extensions to match (without the leading dot)
    pub const fn new(name: &'static str, extensions: &'static [&'static str]) -> Self {
        Self { name, extensions }
    }

    /// Filter for common image formats.
    pub const IMAGE: Self = Self::new(
        "Images",
        &["png", "jpg", "jpeg", "gif", "bmp", "webp", "svg", "ico"],
    );

    /// Filter for common audio formats.
    pub const AUDIO: Self = Self::new("Audio", &["mp3", "wav", "ogg", "flac", "aac", "m4a", "wma"]);

    /// Filter for common video formats.
    pub const VIDEO: Self = Self::new("Video", &["mp4", "mkv", "avi", "mov", "webm", "wmv", "flv"]);

    /// Filter for text and document files.
    pub const TEXT: Self = Self::new(
        "Text",
        &["txt", "md", "json", "toml", "yaml", "yml", "xml", "csv"],
    );

    /// Filter for PDF documents.
    pub const PDF: Self = Self::new("PDF Documents", &["pdf"]);

    /// Filter for Rust source files.
    pub const RUST: Self = Self::new("Rust Files", &["rs"]);

    /// Filter that shows all files.
    pub const ALL: Self = Self::new("All Files", &["*"]);
}

/// Configuration for a file dialog.
///
/// Use the builder pattern to configure the dialog.
///
/// # Example
///
/// ```rust
/// use lumina::{FileDialogConfig, FileFilter};
/// use std::path::PathBuf;
///
/// let config = FileDialogConfig::new()
///     .title("Open Project")
///     .directory(PathBuf::from("/home/user/projects"))
///     .filter(FileFilter::RUST)
///     .filter(FileFilter::ALL);
/// ```
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct FileDialogConfig {
    /// Dialog title
    pub title: Option<String>,
    /// Starting directory
    pub directory: Option<PathBuf>,
    /// Default filename (for save dialogs)
    pub default_name: Option<String>,
    /// File type filters
    pub filters: Vec<FileFilter>,
}

impl FileDialogConfig {
    /// Create a new empty configuration.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the dialog title.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Set the starting directory.
    pub fn directory(mut self, path: impl Into<PathBuf>) -> Self {
        self.directory = Some(path.into());
        self
    }

    /// Set the default filename (for save dialogs).
    pub fn default_name(mut self, name: impl Into<String>) -> Self {
        self.default_name = Some(name.into());
        self
    }

    /// Add a file filter.
    pub fn filter(mut self, filter: FileFilter) -> Self {
        self.filters.push(filter);
        self
    }

    /// Add multiple file filters.
    pub fn filters(mut self, filters: impl IntoIterator<Item = FileFilter>) -> Self {
        self.filters.extend(filters);
        self
    }
}

/// Native file dialog operations.
///
/// All methods are blocking and will wait for user interaction.
///
/// # Platform Behavior
///
/// - **Windows**: Uses the native Windows file picker
/// - **macOS**: Uses NSOpenPanel/NSSavePanel
/// - **Linux**: Uses XDG portal dialogs (GTK/Qt depending on desktop)
pub struct FileDialog;

impl FileDialog {
    /// Open a dialog to select a single file.
    ///
    /// Returns `None` if the user cancels the dialog.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::{FileDialog, FileDialogConfig, FileFilter};
    ///
    /// let config = FileDialogConfig::new()
    ///     .title("Open Image")
    ///     .filter(FileFilter::IMAGE);
    ///
    /// if let Some(path) = FileDialog::open_file(config) {
    ///     println!("Selected: {:?}", path);
    /// }
    /// ```
    pub fn open_file(config: FileDialogConfig) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new();

        if let Some(title) = &config.title {
            dialog = dialog.set_title(title);
        }
        if let Some(dir) = &config.directory {
            dialog = dialog.set_directory(dir);
        }
        for filter in &config.filters {
            dialog = dialog.add_filter(filter.name, filter.extensions);
        }

        dialog.pick_file()
    }

    /// Open a dialog to select multiple files.
    ///
    /// Returns an empty vector if the user cancels the dialog.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::{FileDialog, FileDialogConfig, FileFilter};
    ///
    /// let config = FileDialogConfig::new()
    ///     .title("Select Images")
    ///     .filter(FileFilter::IMAGE);
    ///
    /// let paths = FileDialog::open_files(config);
    /// for path in paths {
    ///     println!("Selected: {:?}", path);
    /// }
    /// ```
    pub fn open_files(config: FileDialogConfig) -> Vec<PathBuf> {
        let mut dialog = rfd::FileDialog::new();

        if let Some(title) = &config.title {
            dialog = dialog.set_title(title);
        }
        if let Some(dir) = &config.directory {
            dialog = dialog.set_directory(dir);
        }
        for filter in &config.filters {
            dialog = dialog.add_filter(filter.name, filter.extensions);
        }

        dialog.pick_files().unwrap_or_default()
    }

    /// Open a dialog to select a directory.
    ///
    /// Returns `None` if the user cancels the dialog.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::{FileDialog, FileDialogConfig};
    ///
    /// let config = FileDialogConfig::new()
    ///     .title("Select Project Directory");
    ///
    /// if let Some(path) = FileDialog::open_directory(config) {
    ///     println!("Selected: {:?}", path);
    /// }
    /// ```
    pub fn open_directory(config: FileDialogConfig) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new();

        if let Some(title) = &config.title {
            dialog = dialog.set_title(title);
        }
        if let Some(dir) = &config.directory {
            dialog = dialog.set_directory(dir);
        }

        dialog.pick_folder()
    }

    /// Open a dialog to save a file.
    ///
    /// Returns `None` if the user cancels the dialog.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::{FileDialog, FileDialogConfig, FileFilter};
    ///
    /// let config = FileDialogConfig::new()
    ///     .title("Save Document")
    ///     .default_name("document.txt")
    ///     .filter(FileFilter::TEXT);
    ///
    /// if let Some(path) = FileDialog::save_file(config) {
    ///     println!("Save to: {:?}", path);
    /// }
    /// ```
    pub fn save_file(config: FileDialogConfig) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new();

        if let Some(title) = &config.title {
            dialog = dialog.set_title(title);
        }
        if let Some(dir) = &config.directory {
            dialog = dialog.set_directory(dir);
        }
        if let Some(name) = &config.default_name {
            dialog = dialog.set_file_name(name);
        }
        for filter in &config.filters {
            dialog = dialog.add_filter(filter.name, filter.extensions);
        }

        dialog.save_file()
    }

    /// Show an informational message box.
    ///
    /// Blocks until the user dismisses the dialog.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::FileDialog;
    ///
    /// FileDialog::message("Success", "File saved successfully!");
    /// ```
    pub fn message(title: &str, message: &str) {
        rfd::MessageDialog::new()
            .set_title(title)
            .set_description(message)
            .set_level(rfd::MessageLevel::Info)
            .show();
    }

    /// Show an error message box.
    ///
    /// Blocks until the user dismisses the dialog.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::FileDialog;
    ///
    /// FileDialog::error("Error", "Failed to load file: corrupted data");
    /// ```
    pub fn error(title: &str, message: &str) {
        rfd::MessageDialog::new()
            .set_title(title)
            .set_description(message)
            .set_level(rfd::MessageLevel::Error)
            .show();
    }

    /// Show a warning message box.
    ///
    /// Blocks until the user dismisses the dialog.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::FileDialog;
    ///
    /// FileDialog::warning("Warning", "This action cannot be undone.");
    /// ```
    pub fn warning(title: &str, message: &str) {
        rfd::MessageDialog::new()
            .set_title(title)
            .set_description(message)
            .set_level(rfd::MessageLevel::Warning)
            .show();
    }

    /// Show a confirmation dialog.
    ///
    /// Returns `true` if the user clicked OK/Yes, `false` otherwise.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::FileDialog;
    ///
    /// if FileDialog::confirm("Delete", "Are you sure you want to delete this?") {
    ///     // User confirmed
    /// }
    /// ```
    pub fn confirm(title: &str, message: &str) -> bool {
        rfd::MessageDialog::new()
            .set_title(title)
            .set_description(message)
            .set_level(rfd::MessageLevel::Warning)
            .set_buttons(rfd::MessageButtons::OkCancel)
            .show()
            == rfd::MessageDialogResult::Ok
    }

    /// Show a yes/no confirmation dialog.
    ///
    /// Returns `true` if the user clicked Yes, `false` otherwise.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::FileDialog;
    ///
    /// if FileDialog::yes_no("Confirm", "Do you want to continue?") {
    ///     // User clicked Yes
    /// }
    /// ```
    pub fn yes_no(title: &str, message: &str) -> bool {
        rfd::MessageDialog::new()
            .set_title(title)
            .set_description(message)
            .set_level(rfd::MessageLevel::Warning)
            .set_buttons(rfd::MessageButtons::YesNo)
            .show()
            == rfd::MessageDialogResult::Yes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // FileFilter tests

    #[test]
    fn test_file_filter_new() {
        let filter = FileFilter::new("Rust", &["rs"]);
        assert_eq!(filter.name, "Rust");
        assert_eq!(filter.extensions, &["rs"]);
    }

    #[test]
    fn test_file_filter_image() {
        let filter = FileFilter::IMAGE;
        assert!(filter.extensions.contains(&"png"));
        assert!(filter.extensions.contains(&"jpg"));
        assert!(filter.extensions.contains(&"jpeg"));
    }

    #[test]
    fn test_file_filter_audio() {
        let filter = FileFilter::AUDIO;
        assert!(filter.extensions.contains(&"mp3"));
        assert!(filter.extensions.contains(&"wav"));
    }

    #[test]
    fn test_file_filter_video() {
        let filter = FileFilter::VIDEO;
        assert!(filter.extensions.contains(&"mp4"));
        assert!(filter.extensions.contains(&"mkv"));
    }

    #[test]
    fn test_file_filter_text() {
        let filter = FileFilter::TEXT;
        assert!(filter.extensions.contains(&"txt"));
        assert!(filter.extensions.contains(&"md"));
        assert!(filter.extensions.contains(&"json"));
    }

    #[test]
    fn test_file_filter_all() {
        let filter = FileFilter::ALL;
        assert!(filter.extensions.contains(&"*"));
    }

    // FileDialogConfig tests

    #[test]
    fn test_config_new() {
        let config = FileDialogConfig::new();
        assert!(config.title.is_none());
        assert!(config.directory.is_none());
        assert!(config.default_name.is_none());
        assert!(config.filters.is_empty());
    }

    #[test]
    fn test_config_default() {
        let config = FileDialogConfig::default();
        assert!(config.title.is_none());
    }

    #[test]
    fn test_config_title() {
        let config = FileDialogConfig::new().title("Open File");
        assert_eq!(config.title, Some("Open File".to_string()));
    }

    #[test]
    fn test_config_directory() {
        let config = FileDialogConfig::new().directory("/home/user");
        assert_eq!(config.directory, Some(PathBuf::from("/home/user")));
    }

    #[test]
    fn test_config_default_name() {
        let config = FileDialogConfig::new().default_name("untitled.txt");
        assert_eq!(config.default_name, Some("untitled.txt".to_string()));
    }

    #[test]
    fn test_config_filter() {
        let config = FileDialogConfig::new()
            .filter(FileFilter::IMAGE)
            .filter(FileFilter::ALL);
        assert_eq!(config.filters.len(), 2);
    }

    #[test]
    fn test_config_filters() {
        let config = FileDialogConfig::new().filters([
            FileFilter::IMAGE,
            FileFilter::VIDEO,
            FileFilter::ALL,
        ]);
        assert_eq!(config.filters.len(), 3);
    }

    #[test]
    fn test_config_builder_chaining() {
        let config = FileDialogConfig::new()
            .title("Save Image")
            .directory("/home/user/images")
            .default_name("screenshot.png")
            .filter(FileFilter::IMAGE);

        assert_eq!(config.title, Some("Save Image".to_string()));
        assert_eq!(config.directory, Some(PathBuf::from("/home/user/images")));
        assert_eq!(config.default_name, Some("screenshot.png".to_string()));
        assert_eq!(config.filters.len(), 1);
    }

    #[test]
    fn test_config_debug() {
        let config = FileDialogConfig::new().title("Test");
        let debug_str = format!("{:?}", config);
        assert!(debug_str.contains("FileDialogConfig"));
        assert!(debug_str.contains("Test"));
    }

    #[test]
    fn test_filter_debug() {
        let filter = FileFilter::IMAGE;
        let debug_str = format!("{:?}", filter);
        assert!(debug_str.contains("FileFilter"));
        assert!(debug_str.contains("Images"));
    }
}
