//! A headless browser and a loopback site for it to load: what a test needs
//! to ask a real browser something and hear the answer.
//!
//! Included by path from the test targets that use it, not through
//! `common/mod.rs`, whose other helpers need a GPU harness.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread;

/// What the browser is served: the page at `/`, and the files the page
/// fetches, each under its path (`/shaders/sdf.wgsl`).
pub struct Site {
    pub page: String,
    pub files: HashMap<String, File>,
}

/// One file of a [`Site`].
pub struct File {
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

/// Something the page sent back with `fetch(path, { method: "POST" })`.
pub struct Post {
    pub path: String,
    pub body: Vec<u8>,
}

/// Serves `site` on an ephemeral loopback port, and hands back the port and
/// the receiver the page's posts arrive on.
///
/// Loopback HTTP, not `file://`: WebGPU needs a secure context, and a page
/// loaded from a file cannot `fetch` its siblings anyway.
pub fn serve(site: Site) -> (u16, mpsc::Receiver<Post>) {
    let site = Arc::new(site);
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback port");
    let port = listener.local_addr().expect("read bound port").port();
    let (tx, rx) = mpsc::channel();

    thread::spawn(move || {
        // Chrome opens several connections (and may preconnect without ever
        // sending a request), so each is served on its own thread.
        for stream in listener.incoming().flatten() {
            let (site, tx) = (Arc::clone(&site), tx.clone());
            thread::spawn(move || {
                let _ = handle(stream, &site, &tx);
            });
        }
    });

    (port, rx)
}

fn handle(mut stream: TcpStream, site: &Site, posts: &Sender<Post>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;

    let mut content_length = 0usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }

    let mut request = request_line.split_whitespace();
    let (method, path) = (request.next().unwrap_or(""), request.next().unwrap_or(""));

    match (method, path) {
        ("GET", "/") => respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            site.page.as_bytes(),
        ),
        ("GET", path) => match site.files.get(path) {
            Some(file) => respond(&mut stream, "200 OK", file.content_type, &file.body),
            None => respond(&mut stream, "404 Not Found", "text/plain", b""),
        },
        ("POST", path) => {
            let mut body = vec![0u8; content_length];
            reader.read_exact(&mut body)?;
            let _ = posts.send(Post {
                path: path.to_string(),
                body,
            });
            respond(&mut stream, "200 OK", "text/plain", b"")
        }
        _ => respond(&mut stream, "404 Not Found", "text/plain", b""),
    }
}

fn respond(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()
}

/// The Chrome or Chromium to run: `LUMINA_CHROME` when set, else the first
/// found installed.
pub fn find_chrome() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("LUMINA_CHROME") {
        return Some(PathBuf::from(explicit));
    }
    const MAC_PATHS: [&str; 2] = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
    ];
    const COMMANDS: [&str; 6] = [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "chrome.exe",
        "chromium.exe",
    ];
    let windows_paths = || {
        let mut paths = Vec::new();
        for env in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(root) = std::env::var_os(env) {
                paths.push(
                    PathBuf::from(root)
                        .join("Google")
                        .join("Chrome")
                        .join("Application")
                        .join("chrome.exe"),
                );
            }
        }
        paths
    };
    MAC_PATHS
        .iter()
        .map(PathBuf::from)
        .find(|path| path.exists())
        .or_else(|| windows_paths().into_iter().find(|path| path.exists()))
        .or_else(|| COMMANDS.iter().find_map(|cmd| which(cmd)))
}

fn which(command: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(command))
        .find(|path| path.is_file())
}

/// A running headless Chrome, killed when dropped.
pub struct Headless {
    chrome: Child,
    // Held for the profile directory's lifetime: dropping it deletes it.
    _profile: tempfile::TempDir,
}

impl Drop for Headless {
    fn drop(&mut self) {
        let _ = self.chrome.kill();
        let _ = self.chrome.wait();
    }
}

/// Starts `chrome` headless on `url`, with `args` after the flags every
/// headless run takes.
pub fn launch(chrome: &Path, url: &str, args: &[&str]) -> std::io::Result<Headless> {
    let profile = tempfile::tempdir()?;
    let chrome = Command::new(chrome)
        .args([
            "--headless=new",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
        ])
        .args(args)
        // A private profile forces a fresh process; without it an already-running
        // Chrome adopts the URL and this one exits before loading anything.
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(Headless {
        chrome,
        _profile: profile,
    })
}
