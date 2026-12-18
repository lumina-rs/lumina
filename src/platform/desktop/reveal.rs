//! Reveal files and directories in the operating system's native file manager.
//!
//! Each desktop OS uses its native mechanism so the target item is highlighted
//! inside its containing folder when the platform supports selection:
//!
//! - **macOS**: `open -R <path>` (reveals in Finder)
//! - **Linux**: D-Bus `org.freedesktop.FileManager1.ShowItems`, falling back
//!   to `xdg-open` on the containing directory when no D-Bus file manager
//!   service responds
//! - **Windows**: `explorer.exe /select,"<path>"`
//! - **Other desktop OSes**: `xdg-open` on the containing directory
//!
//! # Example
//!
//! ```rust,ignore
//! use std::path::Path;
//! use lumina::reveal_in_file_manager;
//!
//! reveal_in_file_manager(Path::new("/path/to/exported.png"))?;
//! ```

#[cfg(any(target_os = "windows", test))]
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Errors returned by [`reveal_in_file_manager`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RevealError {
    /// The target path does not exist on disk.
    #[error("path does not exist: {}", .0.display())]
    NotFound(PathBuf),

    /// The path could not be represented safely for the platform's file manager.
    #[error("invalid path for file manager: {0}")]
    InvalidPath(String),

    /// Spawning the platform file manager command failed.
    #[error("failed to launch `{command}`: {source}")]
    LaunchFailed {
        /// The executable that could not be spawned.
        command: &'static str,
        /// The underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// The platform file manager command exited with a non-zero status.
    #[error("{}", format_command_failed(command, *status, stderr))]
    CommandFailed {
        /// The executable that failed.
        command: &'static str,
        /// Exit code, or `None` if the process was terminated by a signal.
        status: Option<i32>,
        /// Trimmed standard error output, if any.
        stderr: String,
    },
}

fn format_command_failed(command: &str, status: Option<i32>, stderr: &str) -> String {
    match (status, stderr.is_empty()) {
        (Some(code), true) => format!("`{command}` exited with status {code}"),
        (Some(code), false) => format!("`{command}` exited with status {code}: {stderr}"),
        (None, true) => format!("`{command}` terminated by signal"),
        (None, false) => format!("`{command}` terminated by signal: {stderr}"),
    }
}

/// Reveal `path` in the operating system's native file manager.
///
/// Opens the containing folder and highlights `path` on platforms whose file
/// manager supports item selection (macOS Finder, Linux file managers
/// implementing `org.freedesktop.FileManager1`, and Windows Explorer). When
/// D-Bus selection is unavailable on Linux, or on other Unix desktops, opens
/// the containing directory with `xdg-open` instead.
///
/// # Errors
///
/// - [`RevealError::NotFound`] if `path` does not exist.
/// - [`RevealError::InvalidPath`] if `path` cannot be safely encoded for the
///   platform's file manager (for example, embedded quotes or control
///   characters on Windows).
/// - [`RevealError::LaunchFailed`] if the platform command could not be
///   spawned.
/// - [`RevealError::CommandFailed`] if a synchronous launcher (such as macOS
///   `open`) exits with a non-zero status.
pub fn reveal_in_file_manager(path: &Path) -> Result<(), RevealError> {
    if !path.exists() {
        return Err(RevealError::NotFound(path.to_path_buf()));
    }
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    });
    reveal_resolved(&resolved)
}

#[cfg(target_os = "macos")]
fn reveal_resolved(path: &Path) -> Result<(), RevealError> {
    // `open -R` hands the selection request off to Finder and exits right away,
    // so waiting on it does not block on the Finder window and lets us surface
    // launch or path errors. Spawn + wait_with_output preserves `Stdio::null()`
    // on stdout (`Command::output()` would override it to piped).
    let child = Command::new("open")
        .arg("-R")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| RevealError::LaunchFailed {
            command: "open",
            source,
        })?;
    let output = child
        .wait_with_output()
        .map_err(|source| RevealError::LaunchFailed {
            command: "open",
            source,
        })?;
    if !output.status.success() {
        return Err(RevealError::CommandFailed {
            command: "open",
            status: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[zbus::proxy(
    interface = "org.freedesktop.FileManager1",
    default_service = "org.freedesktop.FileManager1",
    default_path = "/org/freedesktop/FileManager1",
    gen_blocking = false
)]
trait FileManager1 {
    fn show_items(&self, uris: &[&str], startup_id: &str) -> zbus::Result<()>;
}

#[cfg(target_os = "linux")]
async fn show_items_over(
    connect: impl std::future::Future<Output = zbus::Result<zbus::Connection>>,
    uri: &str,
) -> zbus::Result<()> {
    let connection = connect.await?;
    let proxy = FileManager1Proxy::new(&connection).await?;
    proxy.show_items(&[uri], "").await
}

#[cfg(target_os = "linux")]
fn reveal_resolved(path: &Path) -> Result<(), RevealError> {
    use std::os::unix::ffi::OsStrExt;

    let uri = path_bytes_to_file_uri(path.as_os_str().as_bytes());
    match futures_lite::future::block_on(show_items_over(zbus::Connection::session(), &uri)) {
        Ok(()) => Ok(()),
        Err(error) => {
            tracing::debug!(
                %error,
                "org.freedesktop.FileManager1 unavailable, falling back to xdg-open"
            );
            spawn_xdg_open(fallback_open_dir(path))
        }
    }
}

#[cfg(target_os = "windows")]
fn reveal_resolved(path: &Path) -> Result<(), RevealError> {
    use std::os::windows::process::CommandExt;

    // `explorer.exe` parses `/select,"<path>"` directly and does not follow
    // MSVC's argument-quoting rules, so `raw_arg` passes it verbatim. We also
    // do not wait on the child because `explorer.exe` commonly exits with
    // status 1 even after opening the folder.
    let arg = format_windows_select_arg(path)?;
    Command::new("explorer.exe")
        .raw_arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|source| RevealError::LaunchFailed {
            command: "explorer.exe",
            source,
        })?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn reveal_resolved(path: &Path) -> Result<(), RevealError> {
    spawn_xdg_open(fallback_open_dir(path))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn spawn_xdg_open(dir: &Path) -> Result<(), RevealError> {
    // Spawn without waiting: some `xdg-open` backends stay attached until the
    // launched file manager closes.
    Command::new("xdg-open")
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|source| RevealError::LaunchFailed {
            command: "xdg-open",
            source,
        })?;
    Ok(())
}

/// Encode raw Unix path bytes as an RFC 8089 / RFC 3986 `file://` URI.
#[cfg(any(target_os = "linux", test))]
fn path_bytes_to_file_uri(bytes: &[u8]) -> String {
    const SCHEME: &str = "file://";
    const HEX: &[u8; 16] = b"0123456789ABCDEF";

    let mut uri = String::with_capacity(SCHEME.len() + bytes.len());
    uri.push_str(SCHEME);
    if !bytes.starts_with(b"/") {
        uri.push('/');
    }
    for &byte in bytes {
        // Keep RFC 3986 unreserved characters and `/` literal; percent-encode
        // everything else (including spaces, `%`, `#`, `?`, and non-ASCII bytes).
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            uri.push(byte as char);
        } else {
            uri.push('%');
            uri.push(HEX[(byte >> 4) as usize] as char);
            uri.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    uri
}

/// Resolve the directory to pass to `xdg-open`: the parent directory for files,
/// or `path` itself for directories.
#[cfg(any(not(any(target_os = "macos", target_os = "windows")), test))]
fn fallback_open_dir(path: &Path) -> &Path {
    if path.is_file() {
        match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        }
    } else {
        path
    }
}

/// Strip the Windows verbatim prefix (`\\?\` or `\\?\UNC\`) that
/// `std::fs::canonicalize` adds, because `explorer.exe` rejects verbatim paths.
#[cfg(any(target_os = "windows", test))]
fn strip_windows_verbatim_prefix(path: &str) -> Cow<'_, str> {
    let Some(rest) = path.strip_prefix(r"\\?\") else {
        return Cow::Borrowed(path);
    };
    if let (Some(prefix), Some(tail)) = (rest.get(..4), rest.get(4..))
        && prefix.eq_ignore_ascii_case(r"UNC\")
    {
        return Cow::Owned(format!(r"\\{tail}"));
    }
    Cow::Borrowed(rest)
}

/// Format `/select,"<path>"` for `explorer.exe`, rejecting characters that
/// would break command-line quoting.
#[cfg(any(target_os = "windows", test))]
fn format_windows_select_arg(path: &Path) -> Result<String, RevealError> {
    let raw = path
        .to_str()
        .ok_or_else(|| RevealError::InvalidPath("path is not valid UTF-8".to_owned()))?;
    let clean = strip_windows_verbatim_prefix(raw);
    if clean.contains(['"', '\0', '\r', '\n']) {
        return Err(RevealError::InvalidPath(
            "path contains characters that cannot be passed to explorer.exe".to_owned(),
        ));
    }
    Ok(format!("/select,\"{clean}\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_bytes_to_file_uri_preserves_unreserved_and_slashes() {
        assert_eq!(
            path_bytes_to_file_uri(b"/home/user/Alpha-01_beta.gamma~delta/file.txt"),
            "file:///home/user/Alpha-01_beta.gamma~delta/file.txt"
        );
        assert_eq!(path_bytes_to_file_uri(b"/"), "file:///");
    }

    #[test]
    fn path_bytes_to_file_uri_encodes_spaces_reserved_and_utf8() {
        assert_eq!(
            path_bytes_to_file_uri(b"/home/user/my file.txt"),
            "file:///home/user/my%20file.txt"
        );
        assert_eq!(
            path_bytes_to_file_uri(b"/tmp/100%#?what"),
            "file:///tmp/100%25%23%3Fwhat"
        );
        assert_eq!(
            path_bytes_to_file_uri("/tmp/café/日本語.png".as_bytes()),
            "file:///tmp/caf%C3%A9/%E6%97%A5%E6%9C%AC%E8%AA%9E.png"
        );
    }

    #[test]
    fn path_bytes_to_file_uri_encodes_non_utf8_bytes_and_relative_fallback() {
        assert_eq!(
            path_bytes_to_file_uri(b"/tmp/\xff\x00\xfe"),
            "file:///tmp/%FF%00%FE"
        );
        assert_eq!(
            path_bytes_to_file_uri(b"relative/path.txt"),
            "file:///relative/path.txt"
        );
    }

    #[test]
    fn strip_windows_verbatim_prefix_handles_drive_unc_and_plain_paths() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\Users\user\file.txt"),
            r"C:\Users\user\file.txt"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\server\share\file.txt"),
            r"\\server\share\file.txt"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\unc\server\share\dir"),
            r"\\server\share\dir"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"C:\Users\user\file.txt"),
            r"C:\Users\user\file.txt"
        );
        // Non-ASCII right after `\\?\` must not panic when checking for `UNC\`.
        assert_eq!(strip_windows_verbatim_prefix(r"\\?\é"), "é");
    }

    #[test]
    fn format_windows_select_arg_strips_prefix_and_quotes_path() {
        let arg = format_windows_select_arg(Path::new(r"\\?\C:\My Files\report, final.pdf"))
            .expect("valid path");
        assert_eq!(arg, r#"/select,"C:\My Files\report, final.pdf""#);

        let unc = format_windows_select_arg(Path::new(r"\\?\UNC\nas\media\clip.mp4"))
            .expect("valid UNC path");
        assert_eq!(unc, r#"/select,"\\nas\media\clip.mp4""#);
    }

    #[test]
    fn format_windows_select_arg_rejects_quotes_and_control_chars() {
        for bad in [
            r#"C:\dir\bad"name.txt"#,
            "C:\\dir\\nul\0byte.txt",
            "C:\\dir\\cr\rname.txt",
            "C:\\dir\\lf\nname.txt",
        ] {
            let err = format_windows_select_arg(Path::new(bad))
                .expect_err("unsafe path must be rejected");
            assert!(
                matches!(err, RevealError::InvalidPath(_)),
                "expected InvalidPath for {bad:?}, got {err:?}"
            );
        }
    }

    #[test]
    fn fallback_open_dir_returns_parent_for_file_and_self_for_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("sample.txt");
        std::fs::write(&file, b"hello").expect("write temp file");

        assert_eq!(fallback_open_dir(&file), dir.path());
        assert_eq!(fallback_open_dir(dir.path()), dir.path());
    }

    #[test]
    fn reveal_nonexistent_path_returns_not_found() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("does-not-exist.txt");

        let err = reveal_in_file_manager(&missing).expect_err("missing path must fail");
        match err {
            RevealError::NotFound(p) => assert_eq!(p, missing),
            other => panic!("expected RevealError::NotFound, got {other:?}"),
        }
    }

    #[test]
    fn command_failed_display_formats_status_and_stderr() {
        let with_stderr = RevealError::CommandFailed {
            command: "open",
            status: Some(1),
            stderr: "The file does not exist.".to_owned(),
        };
        assert_eq!(
            with_stderr.to_string(),
            "`open` exited with status 1: The file does not exist."
        );

        let empty_stderr = RevealError::CommandFailed {
            command: "open",
            status: Some(2),
            stderr: String::new(),
        };
        assert_eq!(empty_stderr.to_string(), "`open` exited with status 2");

        let signaled = RevealError::CommandFailed {
            command: "open",
            status: None,
            stderr: String::new(),
        };
        assert_eq!(signaled.to_string(), "`open` terminated by signal");
    }

    #[cfg(target_os = "linux")]
    mod linux_dbus_tests {
        use super::*;

        use std::os::unix::net::UnixStream;
        use std::sync::{Mutex, mpsc};
        use std::time::Duration;

        use futures_lite::future::{block_on, zip};
        use zbus::connection::Builder;

        const FILE_MANAGER_PATH: &str = "/org/freedesktop/FileManager1";

        struct FakeFileManager {
            received: Mutex<mpsc::Sender<(Vec<String>, String)>>,
        }

        #[zbus::interface(name = "org.freedesktop.FileManager1")]
        impl FakeFileManager {
            fn show_items(&self, uris: Vec<String>, startup_id: String) {
                if let Ok(tx) = self.received.lock() {
                    let _ = tx.send((uris, startup_id));
                }
            }
        }

        #[test]
        fn dbus_show_items_sends_encoded_uri_over_p2p_socket() {
            let (theirs, ours) = UnixStream::pair().unwrap();
            let (tx, rx) = mpsc::channel();
            let server = Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at(
                    FILE_MANAGER_PATH,
                    FakeFileManager {
                        received: Mutex::new(tx),
                    },
                )
                .unwrap();
            let client = Builder::async_io_unix_stream(ours).p2p();

            let uri = path_bytes_to_file_uri(b"/tmp/my file #1.png");
            let (server_res, call_res) =
                block_on(zip(server.build(), show_items_over(client.build(), &uri)));
            let _server = server_res.unwrap();
            call_res.unwrap();

            let (uris, startup_id) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(uris, vec!["file:///tmp/my%20file%20%231.png"]);
            assert_eq!(startup_id, "");
        }

        #[test]
        fn dbus_show_items_errors_when_interface_is_absent() {
            let (theirs, ours) = UnixStream::pair().unwrap();
            let (tx, _rx) = mpsc::channel();
            let server = Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at(
                    "/elsewhere",
                    FakeFileManager {
                        received: Mutex::new(tx),
                    },
                )
                .unwrap();
            let client = Builder::async_io_unix_stream(ours).p2p();

            let (server_res, call_res) = block_on(zip(
                server.build(),
                show_items_over(client.build(), "file:///tmp/example.txt"),
            ));
            let _server = server_res.unwrap();
            assert!(call_res.is_err());
        }
    }
}
