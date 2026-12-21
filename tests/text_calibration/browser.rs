//! A browser's own text: a page draws the sheet on canvases and posts the
//! pixels back.
//!
//! Canvas text, not a screenshot of DOM text, so the answer is exact bytes
//! with no window to size. Checked against DOM text on Linux Chromium, macOS
//! Firefox, and macOS WebKit/Safari; the same page runs in every engine.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::common_browser::{self, File, Site};
use crate::manifest;
use crate::specimen::{Cell, DrawError, Renderer, Sheet};

/// A browser starts, loads the fonts and draws a few hundred short lines in
/// about a second; the rest is for a loaded machine.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

const PAGE: &str = r#"<!doctype html>
<meta charset="utf-8">
<title>Lumina text calibration</title>
<script type="module">
const post = (path, body) => fetch(path, { method: "POST", body });
const rgb = c => `rgb(${c[0]} ${c[1]} ${c[2]})`;

async function draw() {
  const sheet = await (await fetch("/manifest.json")).json();
  await post("/agent", navigator.userAgent);
  // A browser chooses how it places glyphs by the page's pixel density, so
  // a canvas scaled on a page of another density is not that density's text.
  if (window.devicePixelRatio !== sheet.scale) {
    await post(
      "/unavailable",
      `the page runs at ${window.devicePixelRatio}x, the sheet is ${sheet.scale}x`,
    );
    return null;
  }

  const fontVariations = new Map();
  let needsCanvasStyleVariations = false;
  for (const font of sheet.fonts) {
    // A browser sets a variable font's `wght` from the weight and its optical
    // size from the font size; the sheet states every axis but `wght`.
    const pinned = Object.entries(font.variations)
      .map(([axis, value]) => `"${axis}" ${value}`)
      .join(", ");
    fontVariations.set(`${font.family}\0${font.weight}`, pinned);
    const face = new FontFace(font.family, `url(${font.url})`, {
      weight: String(font.weight),
      variationSettings: pinned || "normal",
    });
    if (pinned && !("variationSettings" in face)) {
      needsCanvasStyleVariations = true;
    }
    document.fonts.add(await face.load());
  }

  const cells = [];
  for (const cell of sheet.cells) {
    const canvas = document.createElement("canvas");
    canvas.width = cell.width * sheet.scale;
    canvas.height = cell.height * sheet.scale;
    const pinned = fontVariations.get(`${cell.family}\0${cell.weight}`) || "";
    // WebKit does not implement `FontFaceDescriptors.variationSettings`, so it
    // reads variable-font axes for canvas text from the connected `<canvas>`
    // element's CSS `font-variation-settings` and `font-optical-sizing`.
    if (needsCanvasStyleVariations && pinned) {
      canvas.style.fontVariationSettings = pinned;
      canvas.style.fontOpticalSizing = "none";
      document.body.appendChild(canvas);
    }
    // Opaque, as a page's own text is drawn: a browser that antialiases
    // text by LCD subpixels only does so where nothing shows through.
    const g = canvas.getContext("2d", { alpha: false });
    g.fillStyle = rgb(cell.paper);
    g.fillRect(0, 0, canvas.width, canvas.height);
    g.scale(sheet.scale, sheet.scale);
    g.font = `${cell.weight} ${cell.size}px "${cell.family}"`;
    if (!document.fonts.check(g.font, cell.text)) {
      throw new Error(`${g.font} would draw in a fallback font`);
    }
    g.fillStyle = rgb(cell.ink);
    g.fillText(cell.text, cell.x, cell.y);
    cells.push(g.getImageData(0, 0, canvas.width, canvas.height).data);
    if (canvas.parentNode) {
      canvas.remove();
    }
  }
  return new Blob(cells);
}

draw().then(
  pixels => pixels && post("/pixels", pixels),
  error => post("/error", String(error)),
);
</script>
"#;

/// Which browser engine draws the calibration page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Engine {
    Chrome,
    Firefox,
    #[cfg(target_os = "macos")]
    WebKit,
    #[cfg(target_os = "macos")]
    IosSafari,
}

/// A running browser process killed when dropped.
enum Running {
    // Held for its Drop impl, which kills the headless Chrome process and
    // removes its temporary profile directory.
    #[allow(dead_code)]
    Chrome(common_browser::Headless),
    Firefox {
        child: Child,
        _profile: tempfile::TempDir,
    },
    #[cfg(target_os = "macos")]
    WebKit(Child),
    #[cfg(target_os = "macos")]
    IosSafari,
}

impl Drop for Running {
    fn drop(&mut self) {
        match self {
            Self::Chrome(_) => {}
            Self::Firefox { child, .. } => {
                let _ = child.kill();
                let _ = child.wait();
            }
            #[cfg(target_os = "macos")]
            Self::WebKit(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            #[cfg(target_os = "macos")]
            Self::IosSafari => {}
        }
    }
}

/// A browser engine drawing the calibration sheet on 2D canvases.
pub struct Browser {
    engine: Engine,
    /// The browser's own name for itself, known once it has drawn.
    agent: Option<String>,
}

impl Browser {
    /// Headless Chrome or Chromium (`LUMINA_CHROME` names a binary).
    pub fn chrome() -> Self {
        Self {
            engine: Engine::Chrome,
            agent: None,
        }
    }

    /// Headless Firefox (`LUMINA_FIREFOX` names a binary).
    pub fn firefox() -> Self {
        Self {
            engine: Engine::Firefox,
            agent: None,
        }
    }

    /// System WebKit (Safari's engine) in an offscreen `WKWebView`.
    #[cfg(target_os = "macos")]
    pub fn webkit() -> Self {
        Self {
            engine: Engine::WebKit,
            agent: None,
        }
    }

    /// Mobile Safari inside a booted iOS/iPadOS Simulator (`iPad` at 2x,
    /// `iPhone` at 3x).
    #[cfg(target_os = "macos")]
    pub fn ios_safari() -> Self {
        Self {
            engine: Engine::IosSafari,
            agent: None,
        }
    }

    fn fallback_title(&self) -> &'static str {
        match self.engine {
            Engine::Chrome => "Chrome canvas",
            Engine::Firefox => "Firefox canvas",
            #[cfg(target_os = "macos")]
            Engine::WebKit => "Safari/WebKit canvas",
            #[cfg(target_os = "macos")]
            Engine::IosSafari => "iOS/iPadOS Safari canvas",
        }
    }

    fn launch(&self, url: &str, scale: u32) -> Result<Running, DrawError> {
        match self.engine {
            Engine::Chrome => {
                let chrome = common_browser::find_chrome().ok_or_else(|| {
                    DrawError::Unavailable(
                        "no Chrome or Chromium is installed (LUMINA_CHROME names one)".to_string(),
                    )
                })?;
                let density = format!("--force-device-scale-factor={scale}");
                // Software raster: the pixels read back are the ones the rasterizer
                // made, whatever GPU the machine has.
                let running = common_browser::launch(&chrome, url, &["--disable-gpu", &density])
                    .map_err(|error| {
                        DrawError::Unavailable(format!(
                            "{} does not start: {error}",
                            chrome.display()
                        ))
                    })?;
                Ok(Running::Chrome(running))
            }
            Engine::Firefox => {
                let firefox = find_firefox().ok_or_else(|| {
                    DrawError::Unavailable(
                        "no Firefox is installed (LUMINA_FIREFOX names one)".to_string(),
                    )
                })?;
                let running = launch_firefox(&firefox, url, scale).map_err(|error| {
                    DrawError::Unavailable(format!("{} does not start: {error}", firefox.display()))
                })?;
                Ok(running)
            }
            #[cfg(target_os = "macos")]
            Engine::WebKit => {
                let script = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("scripts/text_reference_webkit.swift");
                let child = Command::new("swift")
                    .arg(&script)
                    .arg(url)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|error| {
                        DrawError::Unavailable(format!("swift does not start: {error}"))
                    })?;
                Ok(Running::WebKit(child))
            }
            #[cfg(target_os = "macos")]
            Engine::IosSafari => {
                let udid = find_ios_simulator(scale).ok_or_else(|| {
                    DrawError::Unavailable(format!(
                        "no booted iOS Simulator for {scale}x (boot an iPad for 2x or iPhone for 3x)"
                    ))
                })?;
                let _ = Command::new("xcrun")
                    .args(["simctl", "launch", &udid, "com.apple.mobilesafari"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                let status = Command::new("xcrun")
                    .args(["simctl", "openurl", &udid, url])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map_err(|error| {
                        DrawError::Unavailable(format!("xcrun simctl openurl failed: {error}"))
                    })?;
                if !status.success() {
                    return Err(DrawError::Unavailable(format!(
                        "xcrun simctl openurl exited with {status}"
                    )));
                }
                Ok(Running::IosSafari)
            }
        }
    }
}

impl Renderer for Browser {
    fn name(&self) -> String {
        match &self.agent {
            Some(agent) => format!("browser canvas, {agent}"),
            None => self.fallback_title().to_string(),
        }
    }

    fn draw(&mut self, sheet: &Sheet) -> Result<Vec<Cell>, DrawError> {
        let mut files = HashMap::new();
        files.insert(
            "/manifest.json".to_string(),
            File {
                content_type: "application/json",
                body: manifest::json(sheet).to_string().into_bytes(),
            },
        );
        for (index, face) in manifest::faces(sheet).into_iter().enumerate() {
            let body = std::fs::read(&face.file).map_err(|error| {
                DrawError::Failed(format!("font {}: {error}", face.file.display()))
            })?;
            let file = File {
                content_type: "font/ttf",
                body,
            };
            files.insert(manifest::font_url(index), file);
        }
        let site = Site {
            page: PAGE.to_string(),
            files,
        };
        let (port, posts) = common_browser::serve(site);

        let _running = self.launch(&format!("http://127.0.0.1:{port}/"), sheet.scale)?;

        loop {
            let post = posts.recv_timeout(ANSWER_TIMEOUT).map_err(|_| {
                DrawError::Failed(format!(
                    "{} answered nothing within {} s",
                    self.fallback_title(),
                    ANSWER_TIMEOUT.as_secs()
                ))
            })?;
            match post.path.as_str() {
                "/agent" => self.agent = Some(product(&String::from_utf8_lossy(&post.body))),
                "/pixels" => return manifest::cells(sheet, &post.body),
                "/unavailable" => {
                    let why = String::from_utf8_lossy(&post.body).into_owned();
                    return Err(match self.engine {
                        #[cfg(target_os = "macos")]
                        Engine::WebKit | Engine::IosSafari => DrawError::Unavailable(why),
                        _ => DrawError::Failed(why),
                    });
                }
                _ => {
                    return Err(DrawError::Failed(
                        String::from_utf8_lossy(&post.body).into_owned(),
                    ));
                }
            }
        }
    }
}

fn find_firefox() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("LUMINA_FIREFOX") {
        return Some(PathBuf::from(explicit));
    }
    const MAC_PATHS: [&str; 1] = ["/Applications/Firefox.app/Contents/MacOS/firefox"];
    const COMMANDS: [&str; 2] = ["firefox", "firefox-esr"];
    MAC_PATHS
        .iter()
        .map(PathBuf::from)
        .find(|path| path.exists())
        .or_else(|| {
            let paths = std::env::var_os("PATH")?;
            COMMANDS.iter().find_map(|cmd| {
                std::env::split_paths(&paths)
                    .map(|dir| dir.join(cmd))
                    .find(|path| path.is_file())
            })
        })
}

fn launch_firefox(firefox: &Path, url: &str, scale: u32) -> std::io::Result<Running> {
    let profile = tempfile::tempdir()?;
    // Force Firefox's CSS-pixel-to-device-pixel ratio so 1x and 2x sheets both
    // run at the requested density regardless of the host monitor.
    std::fs::write(
        profile.path().join("user.js"),
        format!("user_pref(\"layout.css.devPixelsPerPx\", \"{scale}.0\");\n"),
    )?;
    let child = Command::new(firefox)
        .args(["--headless", "--no-remote", "--profile"])
        .arg(profile.path())
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(Running::Firefox {
        child,
        _profile: profile,
    })
}

/// Picks a booted iOS Simulator whose display density matches `scale`
/// (`iPad` at 2x, `iPhone` at 3x), honouring `LUMINA_IPAD_SIM_UDID` /
/// `LUMINA_IPHONE_SIM_UDID` overrides.
#[cfg(target_os = "macos")]
fn find_ios_simulator(scale: u32) -> Option<String> {
    let (env_var, family_hint) = match scale {
        2 => ("LUMINA_IPAD_SIM_UDID", "iPad"),
        3 => ("LUMINA_IPHONE_SIM_UDID", "iPhone"),
        _ => return None,
    };
    if let Ok(udid) = std::env::var(env_var)
        && !udid.is_empty()
    {
        return Some(udid);
    }
    let output = Command::new("xcrun")
        .args(["simctl", "list", "devices", "booted", "-j"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let devices = json.get("devices")?.as_object()?;
    for (runtime, list) in devices {
        if !runtime.contains("iOS") {
            continue;
        }
        let Some(entries) = list.as_array() else {
            continue;
        };
        for entry in entries {
            let state = entry.get("state").and_then(serde_json::Value::as_str);
            let name = entry.get("name").and_then(serde_json::Value::as_str);
            let udid = entry.get("udid").and_then(serde_json::Value::as_str);
            if state == Some("Booted")
                && let (Some(name), Some(udid)) = (name, udid)
                && name.contains(family_hint)
            {
                return Some(udid.to_string());
            }
        }
    }
    None
}

/// The token of a user agent string that names the browser itself, as
/// `HeadlessChrome/156.0.0.0` or `Firefox/162.0`: every browser also claims
/// its ancestors.
fn product(agent: &str) -> String {
    let token = |name: &str| agent.split_whitespace().find(|token| token.contains(name));
    if let Some(version) = token("Version/") {
        if let Some(wk) = token("AppleWebKit/") {
            return format!("Safari {version} ({wk})");
        }
        return format!("Safari {version}");
    }
    ["Chrome/", "Firefox/", "AppleWebKit/"]
        .into_iter()
        .find_map(token)
        .unwrap_or(agent)
        .to_string()
}
