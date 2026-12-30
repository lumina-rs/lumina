//! Native file dialog integration.
//!
//! This module provides cross-platform native file dialogs (open, save, folder)
//! and message boxes using the `rfd` crate across macOS, Linux/BSD, and
//! Windows.
//!
//! # Prefer Non-Blocking Dialogs Inside UI Event Loops
//!
//! Use the `present_*` callback helpers (for UI click/menu handlers) or the
//! `*_async` `Future` methods (for async runtimes) whenever opening a dialog
//! from a running window event loop:
//!
//! - **macOS:** Non-blocking dialogs present native window sheets via
//!   `beginSheetModalForWindow:completionHandler:` (and off-main-thread
//!   `CFUserNotification` for unparented alerts), avoiding the nested
//!   `runModal()` event loop that triggers upstream `winit` re-entrancy panics
//!   (`winit#3992`) when invoked inside `window_event` or `about_to_wait`.
//! - **Linux/BSD:** Runs the XDG Desktop Portal D-Bus request (or `zenity`
//!   fallback) off the UI thread so Wayland/X11 frame pacing stays responsive.
//! - **Windows:** Runs the COM `IFileDialog` / Win32 message box on a worker
//!   thread so the window keeps repainting while the dialog is open.
//!
//! # Example
//!
//! ```rust,ignore
//! use lumina::{FileDialog, FileDialogConfig, FileFilter};
//!
//! // Non-blocking open dialog (callback runs on the UI thread inside `batch()`):
//! let config = FileDialogConfig::new()
//!     .title("Open Image")
//!     .filter(FileFilter::IMAGE);
//!
//! FileDialog::present_open_file(config, |path| {
//!     if let Some(path) = path {
//!         println!("Selected: {:?}", path);
//!     }
//! });
//!
//! // Non-blocking confirmation dialog:
//! FileDialog::present_confirm("Delete File", "Are you sure you want to delete this file?", |ok| {
//!     if ok {
//!         println!("User confirmed deletion");
//!     }
//! });
//!
//! // Or await from an async task:
//! // let path = FileDialog::open_file_async(config).await;
//! ```

use std::future::Future;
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

/// Native desktop file and message dialog operations.
///
/// Provides three tiers of methods across macOS, Linux/BSD, and Windows:
///
/// 1. **`present_*` (recommended in UI handlers):** Non-blocking; presents the
///    dialog without blocking the event loop and invokes `on_complete` back on
///    the UI thread inside a reactive [`batch`](crate::batch) via
///    [`drain_async_tasks`](crate::drain_async_tasks) (wired automatically by
///    [`AppLoop`](crate::app_loop::AppLoop) and `lumina-ui`). Callbacks do not need to be
///    `Send`, so `Signal`, `Store`, and `Rc` state can be captured directly.
/// 2. **`*_async` (recommended in async tasks):** Non-blocking; constructs the
///    native dialog handle on the calling thread (safe for macOS AppKit sheet
///    attachment on the main thread) and returns a `Send + 'static` [`Future`].
/// 3. **Blocking methods (`open_file`, `save_file`, `confirm`, …):** Synchronous
///    helpers suited only for CLI / setup code outside a live `winit` event
///    loop. Inside a running UI event loop they freeze frame redraws on every
///    desktop OS and, on macOS, can abort with a `winit` event-handler
///    re-entrancy panic (`winit#3992`) while `NSSavePanel::runModal()` is open.
///
/// # Platform Behavior
///
/// - **Windows**: Uses the native Windows COM file picker / Win32 message box
/// - **macOS**: Uses `NSOpenPanel` / `NSSavePanel` sheets (`present_*` /
///   `*_async`) or modal panels (blocking), and `NSAlert` / `CFUserNotification`
/// - **Linux/BSD**: Uses XDG Desktop Portal dialogs (`ashpd`, with `zenity`
///   fallback)
pub struct FileDialog;

fn build_sync_file_dialog(
    config: &FileDialogConfig,
    include_default_name: bool,
    include_filters: bool,
) -> rfd::FileDialog {
    let mut dialog = rfd::FileDialog::new();

    if let Some(title) = &config.title {
        dialog = dialog.set_title(title);
    }
    if let Some(dir) = &config.directory {
        dialog = dialog.set_directory(dir);
    }
    if include_default_name && let Some(name) = &config.default_name {
        dialog = dialog.set_file_name(name);
    }
    if include_filters {
        for filter in &config.filters {
            dialog = dialog.add_filter(filter.name, filter.extensions);
        }
    }

    dialog
}

fn build_async_file_dialog(
    config: &FileDialogConfig,
    include_default_name: bool,
    include_filters: bool,
) -> rfd::AsyncFileDialog {
    let mut dialog = rfd::AsyncFileDialog::new();

    if let Some(title) = &config.title {
        dialog = dialog.set_title(title);
    }
    if let Some(dir) = &config.directory {
        dialog = dialog.set_directory(dir);
    }
    if include_default_name && let Some(name) = &config.default_name {
        dialog = dialog.set_file_name(name);
    }
    if include_filters {
        for filter in &config.filters {
            dialog = dialog.add_filter(filter.name, filter.extensions);
        }
    }

    dialog
}

fn build_sync_message_dialog(
    title: &str,
    message: &str,
    level: rfd::MessageLevel,
    buttons: Option<rfd::MessageButtons>,
) -> rfd::MessageDialog {
    let mut dialog = rfd::MessageDialog::new()
        .set_title(title)
        .set_description(message)
        .set_level(level);
    if let Some(buttons) = buttons {
        dialog = dialog.set_buttons(buttons);
    }
    dialog
}

fn build_async_message_dialog(
    title: &str,
    message: &str,
    level: rfd::MessageLevel,
    buttons: Option<rfd::MessageButtons>,
) -> rfd::AsyncMessageDialog {
    let mut dialog = rfd::AsyncMessageDialog::new()
        .set_title(title)
        .set_description(message)
        .set_level(level);
    if let Some(buttons) = buttons {
        dialog = dialog.set_buttons(buttons);
    }
    dialog
}

fn is_confirm_accepted(result: &rfd::MessageDialogResult) -> bool {
    *result == rfd::MessageDialogResult::Ok
}

fn is_yes_accepted(result: &rfd::MessageDialogResult) -> bool {
    *result == rfd::MessageDialogResult::Yes
}

impl FileDialog {
    // -------------------------------------------------------------------------
    // Non-blocking Future API (`*_async`)
    // -------------------------------------------------------------------------

    /// Asynchronously open a dialog to select a single file.
    ///
    /// Begins presenting the dialog immediately on the calling thread (so macOS
    /// attaches a non-blocking window sheet safely on the main thread) and
    /// resolves to `None` if the user cancels.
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
    /// if let Some(path) = FileDialog::open_file_async(config).await {
    ///     println!("Selected: {:?}", path);
    /// }
    /// ```
    pub fn open_file_async(
        config: FileDialogConfig,
    ) -> impl Future<Output = Option<PathBuf>> + Send + 'static {
        // Construct the rfd future eagerly on the caller's thread so macOS
        // attaches the sheet on the main thread rather than inside a worker.
        let fut = build_async_file_dialog(&config, false, true).pick_file();
        async move { fut.await.map(PathBuf::from) }
    }

    /// Asynchronously open a dialog to select multiple files.
    ///
    /// Resolves to an empty vector if the user cancels the dialog.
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
    /// let paths = FileDialog::open_files_async(config).await;
    /// ```
    pub fn open_files_async(
        config: FileDialogConfig,
    ) -> impl Future<Output = Vec<PathBuf>> + Send + 'static {
        let fut = build_async_file_dialog(&config, false, true).pick_files();
        async move {
            fut.await
                .map(|handles| handles.into_iter().map(PathBuf::from).collect())
                .unwrap_or_default()
        }
    }

    /// Asynchronously open a dialog to select a directory.
    ///
    /// Resolves to `None` if the user cancels the dialog.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::{FileDialog, FileDialogConfig};
    ///
    /// let config = FileDialogConfig::new().title("Select Project Directory");
    /// if let Some(dir) = FileDialog::open_directory_async(config).await {
    ///     println!("Selected: {:?}", dir);
    /// }
    /// ```
    pub fn open_directory_async(
        config: FileDialogConfig,
    ) -> impl Future<Output = Option<PathBuf>> + Send + 'static {
        let fut = build_async_file_dialog(&config, false, false).pick_folder();
        async move { fut.await.map(PathBuf::from) }
    }

    /// Asynchronously open a dialog to choose a save destination.
    ///
    /// Resolves to `None` if the user cancels the dialog.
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
    /// if let Some(path) = FileDialog::save_file_async(config).await {
    ///     println!("Save to: {:?}", path);
    /// }
    /// ```
    pub fn save_file_async(
        config: FileDialogConfig,
    ) -> impl Future<Output = Option<PathBuf>> + Send + 'static {
        let fut = build_async_file_dialog(&config, true, true).save_file();
        async move { fut.await.map(PathBuf::from) }
    }

    /// Asynchronously show an informational message box.
    ///
    /// Resolves when the user dismisses the dialog.
    pub fn message_async(
        title: &str,
        message: &str,
    ) -> impl Future<Output = ()> + Send + 'static + use<> {
        let fut = build_async_message_dialog(title, message, rfd::MessageLevel::Info, None).show();
        async move {
            let _ = fut.await;
        }
    }

    /// Asynchronously show an error message box.
    ///
    /// Resolves when the user dismisses the dialog.
    pub fn error_async(
        title: &str,
        message: &str,
    ) -> impl Future<Output = ()> + Send + 'static + use<> {
        let fut = build_async_message_dialog(title, message, rfd::MessageLevel::Error, None).show();
        async move {
            let _ = fut.await;
        }
    }

    /// Asynchronously show a warning message box.
    ///
    /// Resolves when the user dismisses the dialog.
    pub fn warning_async(
        title: &str,
        message: &str,
    ) -> impl Future<Output = ()> + Send + 'static + use<> {
        let fut =
            build_async_message_dialog(title, message, rfd::MessageLevel::Warning, None).show();
        async move {
            let _ = fut.await;
        }
    }

    /// Asynchronously show an OK/Cancel confirmation dialog.
    ///
    /// Resolves to `true` if the user clicked OK, `false` otherwise.
    pub fn confirm_async(
        title: &str,
        message: &str,
    ) -> impl Future<Output = bool> + Send + 'static + use<> {
        let fut = build_async_message_dialog(
            title,
            message,
            rfd::MessageLevel::Warning,
            Some(rfd::MessageButtons::OkCancel),
        )
        .show();
        async move { is_confirm_accepted(&fut.await) }
    }

    /// Asynchronously show a Yes/No confirmation dialog.
    ///
    /// Resolves to `true` if the user clicked Yes, `false` otherwise.
    pub fn yes_no_async(
        title: &str,
        message: &str,
    ) -> impl Future<Output = bool> + Send + 'static + use<> {
        let fut = build_async_message_dialog(
            title,
            message,
            rfd::MessageLevel::Warning,
            Some(rfd::MessageButtons::YesNo),
        )
        .show();
        async move { is_yes_accepted(&fut.await) }
    }

    // -------------------------------------------------------------------------
    // Non-blocking UI-thread presentation API (`present_*`)
    // -------------------------------------------------------------------------

    /// Present a non-blocking single-file open dialog and run `on_complete` on
    /// the UI thread once the user picks a file or cancels.
    ///
    /// Safe to call directly inside `winit` event handlers, `AppLoop`, and
    /// `lumina-ui` button/menu callbacks on every desktop OS (including macOS).
    /// Results are delivered via [`drain_async_tasks`](crate::drain_async_tasks)
    /// inside a reactive [`batch`](crate::batch), so `on_complete` may capture
    /// `!Send` reactive state (`Signal`, `Store`, `Rc`).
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
    /// FileDialog::present_open_file(config, |path| {
    ///     if let Some(path) = path {
    ///         println!("Selected: {:?}", path);
    ///     }
    /// });
    /// ```
    pub fn present_open_file(
        config: FileDialogConfig,
        on_complete: impl FnOnce(Option<PathBuf>) + 'static,
    ) {
        crate::api::spawn_ui_task(Self::open_file_async(config), on_complete);
    }

    /// Present a non-blocking multi-file open dialog and run `on_complete` on
    /// the UI thread with the selected paths (empty on cancel).
    pub fn present_open_files(
        config: FileDialogConfig,
        on_complete: impl FnOnce(Vec<PathBuf>) + 'static,
    ) {
        crate::api::spawn_ui_task(Self::open_files_async(config), on_complete);
    }

    /// Present a non-blocking directory picker and run `on_complete` on the UI
    /// thread with the selected directory (`None` on cancel).
    pub fn present_open_directory(
        config: FileDialogConfig,
        on_complete: impl FnOnce(Option<PathBuf>) + 'static,
    ) {
        crate::api::spawn_ui_task(Self::open_directory_async(config), on_complete);
    }

    /// Present a non-blocking save-file dialog and run `on_complete` on the UI
    /// thread with the chosen destination (`None` on cancel).
    pub fn present_save_file(
        config: FileDialogConfig,
        on_complete: impl FnOnce(Option<PathBuf>) + 'static,
    ) {
        crate::api::spawn_ui_task(Self::save_file_async(config), on_complete);
    }

    /// Present a non-blocking informational message box (fire-and-forget).
    ///
    /// Use [`message_async`](Self::message_async) if you need to run follow-up
    /// work after dismissal.
    pub fn present_message(title: &str, message: &str) {
        crate::api::spawn_ui_task(Self::message_async(title, message), |()| {});
    }

    /// Present a non-blocking error message box (fire-and-forget).
    ///
    /// Use [`error_async`](Self::error_async) if you need to run follow-up work
    /// after dismissal.
    pub fn present_error(title: &str, message: &str) {
        crate::api::spawn_ui_task(Self::error_async(title, message), |()| {});
    }

    /// Present a non-blocking warning message box (fire-and-forget).
    ///
    /// Use [`warning_async`](Self::warning_async) if you need to run follow-up
    /// work after dismissal.
    pub fn present_warning(title: &str, message: &str) {
        crate::api::spawn_ui_task(Self::warning_async(title, message), |()| {});
    }

    /// Present a non-blocking OK/Cancel confirmation dialog and run
    /// `on_complete` on the UI thread with `true` if OK was clicked.
    pub fn present_confirm(title: &str, message: &str, on_complete: impl FnOnce(bool) + 'static) {
        crate::api::spawn_ui_task(Self::confirm_async(title, message), on_complete);
    }

    /// Present a non-blocking Yes/No confirmation dialog and run `on_complete`
    /// on the UI thread with `true` if Yes was clicked.
    pub fn present_yes_no(title: &str, message: &str, on_complete: impl FnOnce(bool) + 'static) {
        crate::api::spawn_ui_task(Self::yes_no_async(title, message), on_complete);
    }

    // -------------------------------------------------------------------------
    // Blocking API (outside UI event loops only)
    // -------------------------------------------------------------------------

    /// Open a blocking dialog to select a single file.
    ///
    /// Returns `None` if the user cancels the dialog.
    ///
    /// # Caveats
    ///
    /// Blocks the calling thread until dismissed. Inside a live `winit` event
    /// loop (`AppLoop` / `lumina-ui`), this freezes rendering on all desktop
    /// platforms and can trigger a macOS `winit` re-entrancy abort
    /// (`winit#3992`) while `NSOpenPanel::runModal()` is active. Prefer
    /// [`present_open_file`](Self::present_open_file) or
    /// [`open_file_async`](Self::open_file_async) from UI callbacks.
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
        build_sync_file_dialog(&config, false, true).pick_file()
    }

    /// Open a blocking dialog to select multiple files.
    ///
    /// Returns an empty vector if the user cancels the dialog.
    ///
    /// Prefer [`present_open_files`](Self::present_open_files) or
    /// [`open_files_async`](Self::open_files_async) from UI callbacks; see
    /// [`open_file`](Self::open_file) for blocking and macOS re-entrancy
    /// caveats.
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
        build_sync_file_dialog(&config, false, true)
            .pick_files()
            .unwrap_or_default()
    }

    /// Open a blocking dialog to select a directory.
    ///
    /// Returns `None` if the user cancels the dialog.
    ///
    /// Prefer [`present_open_directory`](Self::present_open_directory) or
    /// [`open_directory_async`](Self::open_directory_async) from UI callbacks;
    /// see [`open_file`](Self::open_file) for blocking and macOS re-entrancy
    /// caveats.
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
        build_sync_file_dialog(&config, false, false).pick_folder()
    }

    /// Open a blocking dialog to save a file.
    ///
    /// Returns `None` if the user cancels the dialog.
    ///
    /// Prefer [`present_save_file`](Self::present_save_file) or
    /// [`save_file_async`](Self::save_file_async) from UI callbacks; see
    /// [`open_file`](Self::open_file) for blocking and macOS re-entrancy
    /// caveats.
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
        build_sync_file_dialog(&config, true, true).save_file()
    }

    /// Show a blocking informational message box.
    ///
    /// Blocks until the user dismisses the dialog. Prefer
    /// [`present_message`](Self::present_message) or
    /// [`message_async`](Self::message_async) from UI callbacks.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::FileDialog;
    ///
    /// FileDialog::message("Success", "File saved successfully!");
    /// ```
    pub fn message(title: &str, message: &str) {
        build_sync_message_dialog(title, message, rfd::MessageLevel::Info, None).show();
    }

    /// Show a blocking error message box.
    ///
    /// Blocks until the user dismisses the dialog. Prefer
    /// [`present_error`](Self::present_error) or
    /// [`error_async`](Self::error_async) from UI callbacks.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::FileDialog;
    ///
    /// FileDialog::error("Error", "Failed to load file: corrupted data");
    /// ```
    pub fn error(title: &str, message: &str) {
        build_sync_message_dialog(title, message, rfd::MessageLevel::Error, None).show();
    }

    /// Show a blocking warning message box.
    ///
    /// Blocks until the user dismisses the dialog. Prefer
    /// [`present_warning`](Self::present_warning) or
    /// [`warning_async`](Self::warning_async) from UI callbacks.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::FileDialog;
    ///
    /// FileDialog::warning("Warning", "This action cannot be undone.");
    /// ```
    pub fn warning(title: &str, message: &str) {
        build_sync_message_dialog(title, message, rfd::MessageLevel::Warning, None).show();
    }

    /// Show a blocking OK/Cancel confirmation dialog.
    ///
    /// Returns `true` if the user clicked OK, `false` otherwise. Prefer
    /// [`present_confirm`](Self::present_confirm) or
    /// [`confirm_async`](Self::confirm_async) from UI callbacks.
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
        let result = build_sync_message_dialog(
            title,
            message,
            rfd::MessageLevel::Warning,
            Some(rfd::MessageButtons::OkCancel),
        )
        .show();
        is_confirm_accepted(&result)
    }

    /// Show a blocking Yes/No confirmation dialog.
    ///
    /// Returns `true` if the user clicked Yes, `false` otherwise. Prefer
    /// [`present_yes_no`](Self::present_yes_no) or
    /// [`yes_no_async`](Self::yes_no_async) from UI callbacks.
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
        let result = build_sync_message_dialog(
            title,
            message,
            rfd::MessageLevel::Warning,
            Some(rfd::MessageButtons::YesNo),
        )
        .show();
        is_yes_accepted(&result)
    }
}

#[cfg(test)]
#[path = "dialogs_tests.rs"]
mod tests;
