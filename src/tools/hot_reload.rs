//! Hot-reload infrastructure for development.
//!
//! This module provides file watching and automatic reloading of theme files
//! during development. When theme files are modified, the changes are
//! automatically picked up without requiring application restart.
//!
//! # Example
//!
//! ```ignore
//! use lumina::tools::{HotReloader, StyleCache};
//!
//! // Watch a directory of theme files
//! let mut reloader = HotReloader::new("assets/themes")?;
//!
//! // In your render loop
//! loop {
//!     // Check for theme updates
//!     if let Some(themes) = reloader.poll() {
//!         println!("Themes reloaded: {} files", themes.len());
//!         // Rebuild UI with new styles
//!     }
//!
//!     // Get a specific theme
//!     if let Some(theme) = reloader.get_theme("dark") {
//!         let card_style = theme.get_style("card");
//!         // Apply style...
//!     }
//! }
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::style_format::ThemeFile;

/// Hot-reload manager for theme files.
///
/// Watches a directory for `.toml` theme files and automatically reloads
/// them when modified. Multiple theme files can be loaded simultaneously,
/// each identified by its filename (without extension).
pub struct HotReloader {
    /// File system watcher
    _watcher: RecommendedWatcher,
    /// Channel for receiving file change events
    receiver: Receiver<Result<Event, notify::Error>>,
    /// Directory being watched
    watch_dir: PathBuf,
    /// Currently loaded themes, keyed by filename (without extension)
    themes: HashMap<String, ThemeFile>,
    /// Track which themes were modified since last poll
    modified: Vec<String>,
}

impl HotReloader {
    /// Creates a new hot-reloader watching the given directory.
    ///
    /// Loads all `.toml` files in the directory as themes. Each file's name
    /// (without extension) becomes the theme identifier.
    ///
    /// # Security
    ///
    /// The watcher observes filesystem events on the given path. Only pass
    /// user-controlled directories (e.g., `assets/themes/`); avoid watching
    /// system paths or directories outside the application's data scope.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The directory doesn't exist
    /// - The watcher cannot be created
    /// - Theme files cannot be read or parsed
    ///
    /// # Example
    ///
    /// ```ignore
    /// let reloader = HotReloader::new("assets/themes")?;
    /// ```
    pub fn new<P: AsRef<Path>>(watch_dir: P) -> Result<Self, HotReloadError> {
        let watch_dir = watch_dir.as_ref().to_path_buf();

        // Verify directory exists
        if !watch_dir.exists() {
            return Err(HotReloadError::DirectoryNotFound(watch_dir));
        }
        if !watch_dir.is_dir() {
            return Err(HotReloadError::NotADirectory(watch_dir));
        }

        // Set up file watcher
        let (tx, rx) = channel();
        let mut watcher = notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
        })?;

        watcher.watch(&watch_dir, RecursiveMode::NonRecursive)?;

        let mut reloader = Self {
            _watcher: watcher,
            receiver: rx,
            watch_dir: watch_dir.clone(),
            themes: HashMap::new(),
            modified: Vec::new(),
        };

        // Load initial themes
        reloader.load_all_themes()?;

        Ok(reloader)
    }

    /// Loads all `.toml` files from the watch directory.
    fn load_all_themes(&mut self) -> Result<(), HotReloadError> {
        let entries = std::fs::read_dir(&self.watch_dir)?;

        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "toml")
                && let Err(e) = self.load_theme(&path) {
                    tracing::warn!(path = ?path, error = %e, "Failed to load theme");
                }
        }

        Ok(())
    }

    /// Loads a single theme file.
    fn load_theme(&mut self, path: &Path) -> Result<(), HotReloadError> {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| HotReloadError::InvalidFileName(path.to_path_buf()))?
            .to_string();

        let content = std::fs::read_to_string(path)?;
        let theme = ThemeFile::from_toml(&content).map_err(|e| {
            HotReloadError::ParseError {
                path: path.to_path_buf(),
                message: e.to_string(),
            }
        })?;

        tracing::debug!(name = %name, path = ?path, "Loaded theme");
        self.themes.insert(name, theme);

        Ok(())
    }

    /// Checks for file changes and reloads modified themes.
    ///
    /// Returns `Some` with a slice of modified theme names if any themes
    /// were reloaded, or `None` if there were no changes.
    ///
    /// # Example
    ///
    /// ```ignore
    /// if let Some(modified) = reloader.poll() {
    ///     for name in modified {
    ///         println!("Theme '{}' was reloaded", name);
    ///     }
    ///     cache.invalidate();
    /// }
    /// ```
    pub fn poll(&mut self) -> Option<&[String]> {
        self.modified.clear();

        // Process all pending events
        loop {
            match self.receiver.try_recv() {
                Ok(Ok(event)) => {
                    self.handle_event(event);
                }
                Ok(Err(e)) => {
                    tracing::warn!(error = %e, "File watcher error");
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    tracing::error!("File watcher disconnected");
                    break;
                }
            }
        }

        if self.modified.is_empty() {
            None
        } else {
            Some(&self.modified)
        }
    }

    /// Handles a file system event.
    fn handle_event(&mut self, event: Event) {
        // We care about modifications and creations
        let dominated = matches!(
            event.kind,
            EventKind::Modify(_) | EventKind::Create(_)
        );

        if !dominated {
            return;
        }

        for path in event.paths {
            if path.extension().is_some_and(|ext| ext == "toml") {
                if let Err(e) = self.load_theme(&path) {
                    tracing::warn!(path = ?path, error = %e, "Failed to reload theme");
                } else if let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
                    if !self.modified.contains(&name.to_string()) {
                        self.modified.push(name.to_string());
                    }
                    tracing::info!(name = %name, "Hot-reloaded theme");
                }
            }
        }
    }

    /// Gets a theme by name.
    ///
    /// The name is the filename without the `.toml` extension.
    /// For example, `themes/dark.toml` would be accessed as `"dark"`.
    pub fn get_theme(&self, name: &str) -> Option<&ThemeFile> {
        self.themes.get(name)
    }

    /// Gets all loaded themes.
    pub fn themes(&self) -> &HashMap<String, ThemeFile> {
        &self.themes
    }

    /// Returns the names of all loaded themes.
    pub fn theme_names(&self) -> impl Iterator<Item = &str> {
        self.themes.keys().map(|s| s.as_str())
    }

    /// Returns the number of loaded themes.
    pub fn theme_count(&self) -> usize {
        self.themes.len()
    }

    /// Returns the directory being watched.
    pub fn watch_dir(&self) -> &Path {
        &self.watch_dir
    }

    /// Manually reloads all theme files.
    ///
    /// This is useful if you want to force a reload without waiting for
    /// file system events.
    ///
    /// # Errors
    ///
    /// Returns an error if any theme file cannot be read.
    pub fn reload_all(&mut self) -> Result<(), HotReloadError> {
        self.themes.clear();
        self.load_all_themes()
    }
}

/// Errors that can occur during hot-reload operations.
#[derive(Debug, thiserror::Error)]
pub enum HotReloadError {
    /// The specified directory does not exist.
    #[error("Directory not found: {0}")]
    DirectoryNotFound(PathBuf),

    /// The specified path is not a directory.
    #[error("Path is not a directory: {0}")]
    NotADirectory(PathBuf),

    /// The filename is invalid (no stem or not valid UTF-8).
    #[error("Invalid filename: {0}")]
    InvalidFileName(PathBuf),

    /// Failed to set up file watcher.
    #[error("File watcher error: {0}")]
    Watcher(#[from] notify::Error),

    /// Failed to read file.
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    /// Failed to parse theme file.
    #[error("Parse error in {path}: {message}")]
    ParseError {
        /// Path to the file that failed to parse
        path: PathBuf,
        /// Error message from the parser
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use tempfile::TempDir;

    fn create_test_theme_file(dir: &Path, name: &str, content: &str) -> PathBuf {
        let path = dir.join(format!("{}.toml", name));
        let mut file = fs::File::create(&path).unwrap();
        file.write_all(content.as_bytes()).unwrap();
        file.sync_all().unwrap();
        path
    }

    const VALID_THEME: &str = r##"
        [colors]
        primary = "#ff0000"

        [styles.card]
        corner_radius = 12.0
    "##;

    #[test]
    fn test_hot_reloader_new_valid_dir() {
        let dir = TempDir::new().unwrap();
        create_test_theme_file(dir.path(), "test", VALID_THEME);

        let reloader = HotReloader::new(dir.path());
        assert!(reloader.is_ok());

        let reloader = reloader.unwrap();
        assert_eq!(reloader.theme_count(), 1);
        assert!(reloader.get_theme("test").is_some());
    }

    #[test]
    fn test_hot_reloader_nonexistent_dir() {
        let result = HotReloader::new("/nonexistent/path/that/does/not/exist");
        assert!(matches!(result, Err(HotReloadError::DirectoryNotFound(_))));
    }

    #[test]
    fn test_hot_reloader_not_a_directory() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("file.txt");
        fs::write(&file_path, "not a directory").unwrap();

        let result = HotReloader::new(&file_path);
        assert!(matches!(result, Err(HotReloadError::NotADirectory(_))));
    }

    #[test]
    fn test_hot_reloader_empty_dir() {
        let dir = TempDir::new().unwrap();
        let reloader = HotReloader::new(dir.path()).unwrap();
        assert_eq!(reloader.theme_count(), 0);
    }

    #[test]
    fn test_hot_reloader_multiple_themes() {
        let dir = TempDir::new().unwrap();
        create_test_theme_file(dir.path(), "dark", VALID_THEME);
        create_test_theme_file(dir.path(), "light", VALID_THEME);

        let reloader = HotReloader::new(dir.path()).unwrap();
        assert_eq!(reloader.theme_count(), 2);
        assert!(reloader.get_theme("dark").is_some());
        assert!(reloader.get_theme("light").is_some());
    }

    #[test]
    fn test_hot_reloader_ignores_non_toml_files() {
        let dir = TempDir::new().unwrap();
        create_test_theme_file(dir.path(), "valid", VALID_THEME);
        fs::write(dir.path().join("readme.md"), "# Not a theme").unwrap();
        fs::write(dir.path().join("config.json"), "{}").unwrap();

        let reloader = HotReloader::new(dir.path()).unwrap();
        assert_eq!(reloader.theme_count(), 1);
    }

    #[test]
    fn test_hot_reloader_theme_names() {
        let dir = TempDir::new().unwrap();
        create_test_theme_file(dir.path(), "alpha", VALID_THEME);
        create_test_theme_file(dir.path(), "beta", VALID_THEME);

        let reloader = HotReloader::new(dir.path()).unwrap();
        let names: Vec<_> = reloader.theme_names().collect();
        assert_eq!(names.len(), 2);
        assert!(names.contains(&"alpha"));
        assert!(names.contains(&"beta"));
    }

    #[test]
    fn test_hot_reloader_get_theme_nonexistent() {
        let dir = TempDir::new().unwrap();
        let reloader = HotReloader::new(dir.path()).unwrap();
        assert!(reloader.get_theme("nonexistent").is_none());
    }

    #[test]
    fn test_hot_reloader_watch_dir() {
        let dir = TempDir::new().unwrap();
        let reloader = HotReloader::new(dir.path()).unwrap();
        assert_eq!(reloader.watch_dir(), dir.path());
    }

    #[test]
    fn test_hot_reloader_poll_no_changes() {
        let dir = TempDir::new().unwrap();
        create_test_theme_file(dir.path(), "test", VALID_THEME);

        let mut reloader = HotReloader::new(dir.path()).unwrap();

        // No changes yet
        let result = reloader.poll();
        assert!(result.is_none());
    }

    #[test]
    fn test_hot_reloader_reload_all() {
        let dir = TempDir::new().unwrap();
        create_test_theme_file(dir.path(), "test", VALID_THEME);

        let mut reloader = HotReloader::new(dir.path()).unwrap();
        assert_eq!(reloader.theme_count(), 1);

        // Add another file
        create_test_theme_file(dir.path(), "new_theme", VALID_THEME);

        // Manual reload should pick it up
        reloader.reload_all().unwrap();
        assert_eq!(reloader.theme_count(), 2);
    }

    #[test]
    fn test_hot_reloader_invalid_toml_skipped() {
        let dir = TempDir::new().unwrap();
        create_test_theme_file(dir.path(), "valid", VALID_THEME);
        create_test_theme_file(dir.path(), "invalid", "this is not valid toml {{{");

        // Should still load successfully, just skip the invalid file
        let reloader = HotReloader::new(dir.path()).unwrap();
        assert_eq!(reloader.theme_count(), 1);
        assert!(reloader.get_theme("valid").is_some());
        assert!(reloader.get_theme("invalid").is_none());
    }

    #[test]
    fn test_hot_reloader_themes_map() {
        let dir = TempDir::new().unwrap();
        create_test_theme_file(dir.path(), "test", VALID_THEME);

        let reloader = HotReloader::new(dir.path()).unwrap();
        let themes = reloader.themes();
        assert_eq!(themes.len(), 1);
        assert!(themes.contains_key("test"));
    }

    #[test]
    fn test_hot_reload_error_display() {
        let err = HotReloadError::DirectoryNotFound(PathBuf::from("/test"));
        let msg = format!("{}", err);
        assert!(msg.contains("Directory not found"));

        let err = HotReloadError::ParseError {
            path: PathBuf::from("/test.toml"),
            message: "expected value".to_string(),
        };
        let msg = format!("{}", err);
        assert!(msg.contains("Parse error"));
        assert!(msg.contains("expected value"));
    }
}
