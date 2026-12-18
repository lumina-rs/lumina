//! Windowless headless PNG and video capture for [`AppLoop`](super::AppLoop).
//!
//! Runs any [`App`](super::App) against an offscreen [`Renderer::new_headless`]
//! on a deterministic virtual clock without creating a `winit` event loop or OS
//! window. Triggered either programmatically via
//! [`AppLoop::render_to_png`](super::AppLoop::render_to_png) /
//! [`AppLoop::render_to_png_bytes`](super::AppLoop::render_to_png_bytes) or
//! automatically from [`AppLoop::run`](super::AppLoop::run) when `--snap` /
//! `--video` or the `LUMINA_CAPTURE_*` environment variables are set.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::backend::Renderer;

use super::{App, AppLoop, AppLoopError, FrameCx};

/// Environment variable naming the output PNG path for headless capture.
pub const CAPTURE_PNG_ENV: &str = "LUMINA_CAPTURE_PNG";
/// Environment variable setting the virtual simulation time before capture, in milliseconds.
pub const CAPTURE_AFTER_MS_ENV: &str = "LUMINA_CAPTURE_AFTER_MS";
/// Environment variable setting the display scale factor for headless capture.
pub const CAPTURE_SCALE_ENV: &str = "LUMINA_CAPTURE_SCALE";
/// Environment variable setting the logical viewport size (`WxH`) for headless capture.
pub const CAPTURE_SIZE_ENV: &str = "LUMINA_CAPTURE_SIZE";
/// Environment variable naming an output directory for per-frame PNG video dumps.
pub const CAPTURE_VIDEO_ENV: &str = "LUMINA_CAPTURE_VIDEO";

const DEFAULT_FPS: u32 = 60;

/// Configuration for windowless headless rendering through [`AppLoop`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SnapConfig {
    /// Optional final output PNG path (`--snap` / `LUMINA_CAPTURE_PNG`).
    pub path: Option<PathBuf>,
    /// Optional logical viewport width override; `None` uses [`AppLoop`]'s size.
    pub width: Option<u32>,
    /// Optional logical viewport height override; `None` uses [`AppLoop`]'s size.
    pub height: Option<u32>,
    /// Display scale factor (default `1.0`). Output PNG dimensions are
    /// `round(logical_width * scale) × round(logical_height * scale)`.
    pub scale: f32,
    /// Virtual time to simulate before capturing the final frame (default `0ms`).
    pub after: Duration,
    /// Virtual frame rate used to step time (default `60`).
    pub fps: u32,
    /// Optional directory to write numbered PNG frames (`frame_0000.png`, …) (`--video`).
    pub video_dir: Option<PathBuf>,
}

impl Default for SnapConfig {
    fn default() -> Self {
        Self {
            path: None,
            width: None,
            height: None,
            scale: 1.0,
            after: Duration::ZERO,
            fps: DEFAULT_FPS,
            video_dir: None,
        }
    }
}

impl SnapConfig {
    /// Creates a snapshot configuration targeting `path` at 1× scale and `t = 0`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: Some(path.into()),
            ..Self::default()
        }
    }

    /// Sets the final output PNG path.
    pub fn snap_out(mut self, path: impl Into<PathBuf>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// Overrides the logical viewport size in logical pixels.
    pub fn size(mut self, width: u32, height: u32) -> Self {
        self.width = Some(width.max(1));
        self.height = Some(height.max(1));
        self
    }

    /// Sets the display scale factor (clamped above zero).
    pub fn scale(mut self, scale: f32) -> Self {
        self.scale = scale.max(0.001);
        self
    }

    /// Simulates `duration` of virtual time before capturing the final frame.
    pub fn after(mut self, duration: Duration) -> Self {
        self.after = duration;
        self
    }

    /// Convenience for [`after`](Self::after) in milliseconds.
    pub fn after_ms(self, ms: u64) -> Self {
        self.after(Duration::from_millis(ms))
    }

    /// Sets the virtual frame rate (frames per second, clamped to at least 1).
    pub fn fps(mut self, fps: u32) -> Self {
        self.fps = fps.max(1);
        self
    }

    /// Writes each simulated frame as `frame_0000.png`, `frame_0001.png`, … in `dir`.
    pub fn video_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.video_dir = Some(dir.into());
        self
    }

    /// Parses headless capture options from process CLI arguments with
    /// environment variable fallbacks.
    ///
    /// Returns `Ok(None)` when neither `--snap` / `--video` nor
    /// `LUMINA_CAPTURE_PNG` / `LUMINA_CAPTURE_VIDEO` is present, leaving all
    /// other flags untouched for the app.
    pub fn from_args_and_env() -> Result<Option<Self>, AppLoopError> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        Self::parse(&args, |name| std::env::var(name).ok())
    }

    /// Pure parser behind [`from_args_and_env`](Self::from_args_and_env).
    pub(crate) fn parse<F>(args: &[String], mut env_get: F) -> Result<Option<Self>, AppLoopError>
    where
        F: FnMut(&str) -> Option<String>,
    {
        // Scan only for trigger flags first so an app's own `--size`, `--scale`,
        // or `--fps` flags are untouched when headless mode is inactive.
        let mut cli_snap: Option<String> = None;
        let mut cli_video: Option<String> = None;

        let mut i = 0;
        while i < args.len() {
            let arg = args[i].as_str();
            if arg == "--" {
                break;
            }
            if let Some(val) = take_flag_value(args, &mut i, "--snap")? {
                cli_snap = Some(val);
            } else if let Some(val) = take_flag_value(args, &mut i, "--video")? {
                cli_video = Some(val);
            } else {
                i += 1;
            }
        }

        let snap = cli_snap.or_else(|| env_get(CAPTURE_PNG_ENV));
        let video = cli_video.or_else(|| env_get(CAPTURE_VIDEO_ENV));

        if snap.is_none() && video.is_none() {
            return Ok(None);
        }

        let mut config = Self::default();
        if let Some(p) = snap {
            config.path = Some(non_empty_path("--snap / LUMINA_CAPTURE_PNG", &p)?);
        }
        if let Some(p) = video {
            config.video_dir = Some(non_empty_path("--video / LUMINA_CAPTURE_VIDEO", &p)?);
        }

        let mut cli_scale: Option<String> = None;
        let mut cli_size: Option<String> = None;
        let mut cli_after_ms: Option<String> = None;
        let mut cli_fps: Option<String> = None;
        let mut i = 0;
        while i < args.len() {
            let arg = args[i].as_str();
            if arg == "--" {
                break;
            }
            if take_flag_value(args, &mut i, "--snap")?.is_some()
                || take_flag_value(args, &mut i, "--video")?.is_some()
            {
                continue;
            } else if let Some(val) = take_flag_value(args, &mut i, "--scale")? {
                cli_scale = Some(val);
            } else if let Some(val) = take_flag_value(args, &mut i, "--size")? {
                cli_size = Some(val);
            } else if let Some(val) = take_flag_value(args, &mut i, "--after-ms")? {
                cli_after_ms = Some(val);
            } else if let Some(val) = take_flag_value(args, &mut i, "--fps")? {
                cli_fps = Some(val);
            } else {
                i += 1;
            }
        }

        if let Some(scale_raw) = cli_scale.or_else(|| env_get(CAPTURE_SCALE_ENV)) {
            config.scale = parse_scale(&scale_raw)?;
        }
        if let Some(size_raw) = cli_size.or_else(|| env_get(CAPTURE_SIZE_ENV)) {
            let (w, h) = parse_size(&size_raw)?;
            config.width = Some(w);
            config.height = Some(h);
        }
        if let Some(after_raw) = cli_after_ms.or_else(|| env_get(CAPTURE_AFTER_MS_ENV)) {
            config.after = Duration::from_millis(parse_after_ms(&after_raw)?);
        }
        if let Some(fps_raw) = cli_fps {
            config.fps = parse_fps(&fps_raw)?;
        }

        Ok(Some(config))
    }
}

/// Runs `app` windowlessly against an offscreen [`Renderer`], stepping virtual
/// time up to `config.after`, optionally writing video frames and/or the final
/// PNG, and returning the final frame's encoded PNG bytes.
pub(super) fn render_headless<A: App>(
    app_loop: AppLoop,
    mut app: A,
    config: SnapConfig,
    write_outputs: bool,
) -> Result<Vec<u8>, AppLoopError> {
    let (default_w, default_h) = app_loop.logical_size();
    let logical_w = config.width.unwrap_or(default_w).max(1);
    let logical_h = config.height.unwrap_or(default_h).max(1);
    let scale = config.scale.max(0.001);
    let phys_w = ((logical_w as f32 * scale).round() as u32).max(1);
    let phys_h = ((logical_h as f32 * scale).round() as u32).max(1);

    let mut renderer = pollster::block_on(Renderer::new_headless(
        phys_w,
        phys_h,
        scale,
        app_loop.renderer_config,
    ))?;

    app.on_ready(&mut renderer)?;

    let video_dir = if write_outputs {
        config.video_dir.as_deref()
    } else {
        None
    };
    if let Some(dir) = video_dir {
        std::fs::create_dir_all(dir).map_err(|e| {
            AppLoopError::Capture(format!(
                "could not create video directory {}: {e}",
                dir.display()
            ))
        })?;
    }

    let fps = config.fps.max(1);
    let step = 1.0 / f64::from(fps);
    let target_secs = config.after.as_secs_f64();
    let total_steps: u64 = if config.after.is_zero() {
        0
    } else {
        ((target_secs * f64::from(fps)).ceil() as u64).max(1)
    };

    let mut prev_time = 0.0_f64;
    let mut final_png: Option<Vec<u8>> = None;

    for frame_idx in 0..=total_steps {
        let time = if frame_idx == 0 {
            0.0
        } else {
            (frame_idx as f64 * step).min(target_secs)
        };
        let dt = if frame_idx == 0 {
            0.0
        } else {
            (time - prev_time).max(0.0) as f32
        };
        prev_time = time;

        let want_capture = video_dir.is_some() || frame_idx == total_steps;
        if want_capture {
            renderer.request_screenshot();
        }

        let (width, height) = renderer.size();
        let mut frame = FrameCx {
            renderer: &mut renderer,
            time,
            dt,
            width,
            height,
        };
        app.render(&mut frame)?;

        if want_capture {
            let shot = renderer
                .take_screenshot()
                .ok_or_else(|| AppLoopError::Capture("App::render did not present a frame".into()))?
                .map_err(|e| AppLoopError::Capture(e.to_string()))?;
            let png = shot
                .to_png()
                .map_err(|e| AppLoopError::Capture(e.to_string()))?;

            if let Some(dir) = video_dir {
                let frame_path = dir.join(format!("frame_{frame_idx:04}.png"));
                write_png_atomic(&frame_path, &png)?;
            }
            if frame_idx == total_steps {
                final_png = Some(png);
            }
        }
    }

    let png = final_png
        .ok_or_else(|| AppLoopError::Capture("headless render produced no final frame".into()))?;

    if write_outputs && let Some(path) = &config.path {
        write_png_atomic(path, &png)?;
    }

    Ok(png)
}

/// Writes `png` through a sibling `.partial` file so a reader polling for
/// `path` never sees a truncated image.
pub(crate) fn write_png_atomic(path: &Path, png: &[u8]) -> Result<(), AppLoopError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && !parent.exists()
    {
        return Err(AppLoopError::Capture(format!(
            "parent directory does not exist for {}",
            path.display()
        )));
    }
    let mut partial_os = path.as_os_str().to_os_string();
    partial_os.push(".partial");
    let partial = PathBuf::from(partial_os);
    std::fs::write(&partial, png)
        .and_then(|()| std::fs::rename(&partial, path))
        .map_err(|e| AppLoopError::Capture(format!("could not write {}: {e}", path.display())))
}

fn non_empty_path(label: &str, raw: &str) -> Result<PathBuf, AppLoopError> {
    if raw.trim().is_empty() {
        return Err(AppLoopError::Capture(format!(
            "output path for {label} must not be empty"
        )));
    }
    Ok(PathBuf::from(raw))
}

fn take_flag_value(
    args: &[String],
    index: &mut usize,
    flag: &str,
) -> Result<Option<String>, AppLoopError> {
    let arg = args[*index].as_str();
    if arg == flag {
        let Some(next) = args.get(*index + 1) else {
            return Err(AppLoopError::Capture(format!("{flag} requires a value")));
        };
        *index += 2;
        return Ok(Some(next.clone()));
    }
    if let Some(rest) = arg.strip_prefix(flag).and_then(|s| s.strip_prefix('=')) {
        *index += 1;
        return Ok(Some(rest.to_string()));
    }
    Ok(None)
}

fn parse_scale(raw: &str) -> Result<f32, AppLoopError> {
    let trimmed = raw.trim();
    let scale: f32 = trimmed.parse().map_err(|_| {
        AppLoopError::Capture(format!(
            "--scale / {CAPTURE_SCALE_ENV}={raw:?} is not a valid number"
        ))
    })?;
    if !scale.is_finite() || scale <= 0.0 {
        return Err(AppLoopError::Capture(format!(
            "--scale / {CAPTURE_SCALE_ENV}={raw:?} must be finite and greater than 0"
        )));
    }
    Ok(scale)
}

fn parse_size(raw: &str) -> Result<(u32, u32), AppLoopError> {
    let trimmed = raw.trim();
    let Some((w_str, h_str)) = trimmed.split_once(['x', 'X']) else {
        return Err(AppLoopError::Capture(format!(
            "--size / {CAPTURE_SIZE_ENV}={raw:?} must be WxH (e.g. 1280x800)"
        )));
    };
    let w: u32 = w_str.trim().parse().map_err(|_| {
        AppLoopError::Capture(format!(
            "--size / {CAPTURE_SIZE_ENV}={raw:?} has invalid width"
        ))
    })?;
    let h: u32 = h_str.trim().parse().map_err(|_| {
        AppLoopError::Capture(format!(
            "--size / {CAPTURE_SIZE_ENV}={raw:?} has invalid height"
        ))
    })?;
    if w == 0 || h == 0 {
        return Err(AppLoopError::Capture(format!(
            "--size / {CAPTURE_SIZE_ENV}={raw:?} dimensions must be non-zero"
        )));
    }
    Ok((w, h))
}

fn parse_after_ms(raw: &str) -> Result<u64, AppLoopError> {
    raw.trim().parse().map_err(|_| {
        AppLoopError::Capture(format!(
            "--after-ms / {CAPTURE_AFTER_MS_ENV}={raw:?} is not a whole number of milliseconds"
        ))
    })
}

fn parse_fps(raw: &str) -> Result<u32, AppLoopError> {
    let fps: u32 = raw
        .trim()
        .parse()
        .map_err(|_| AppLoopError::Capture(format!("--fps={raw:?} is not a positive integer")))?;
    if fps == 0 {
        return Err(AppLoopError::Capture(
            "--fps must be at least 1".to_string(),
        ));
    }
    Ok(fps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_string()).collect()
    }

    #[test]
    fn inactive_without_snap_or_video_ignores_unrelated_flags() {
        let parsed = SnapConfig::parse(
            &s(&["--size", "bad", "--scale", "nope", "--fps", "0"]),
            |_| None,
        )
        .unwrap();
        assert_eq!(parsed, None);
    }

    #[test]
    fn parses_cli_flags_with_both_space_and_equals_syntax() {
        let parsed = SnapConfig::parse(
            &s(&[
                "--snap",
                "/tmp/out.png",
                "--scale=2.0",
                "--size",
                "960x540",
                "--after-ms=500",
                "--fps",
                "30",
                "--video=/tmp/frames",
            ]),
            |_| None,
        )
        .unwrap()
        .unwrap();

        assert_eq!(parsed.path, Some(PathBuf::from("/tmp/out.png")));
        assert_eq!(parsed.video_dir, Some(PathBuf::from("/tmp/frames")));
        assert_eq!(parsed.scale, 2.0);
        assert_eq!(parsed.width, Some(960));
        assert_eq!(parsed.height, Some(540));
        assert_eq!(parsed.after, Duration::from_millis(500));
        assert_eq!(parsed.fps, 30);
    }

    #[test]
    fn cli_overrides_env_fallbacks() {
        let env = |name: &str| match name {
            CAPTURE_PNG_ENV => Some("/tmp/env.png".to_string()),
            CAPTURE_AFTER_MS_ENV => Some("1000".to_string()),
            CAPTURE_SCALE_ENV => Some("1.5".to_string()),
            CAPTURE_SIZE_ENV => Some("640x480".to_string()),
            _ => None,
        };
        let parsed = SnapConfig::parse(&s(&["--snap", "/tmp/cli.png", "--scale", "2"]), env)
            .unwrap()
            .unwrap();
        assert_eq!(parsed.path, Some(PathBuf::from("/tmp/cli.png")));
        assert_eq!(parsed.scale, 2.0);
        assert_eq!(parsed.after, Duration::from_millis(1000));
        assert_eq!(parsed.width, Some(640));
        assert_eq!(parsed.height, Some(480));
    }

    #[test]
    fn env_alone_activates_headless_and_defaults_after_to_zero() {
        let parsed = SnapConfig::parse(&[], |name| match name {
            CAPTURE_PNG_ENV => Some("/tmp/env.png".to_string()),
            _ => None,
        })
        .unwrap()
        .unwrap();
        assert_eq!(parsed.path, Some(PathBuf::from("/tmp/env.png")));
        assert_eq!(parsed.after, Duration::ZERO);
        assert_eq!(parsed.scale, 1.0);
        assert_eq!(parsed.fps, 60);
    }

    #[test]
    fn rejects_malformed_delay_scale_size_and_fps() {
        let bad_after = SnapConfig::parse(&s(&["--snap", "a.png", "--after-ms", "soon"]), |_| None);
        assert!(matches!(bad_after, Err(AppLoopError::Capture(msg)) if msg.contains("soon")));

        let bad_scale = SnapConfig::parse(&s(&["--snap", "a.png", "--scale", "0"]), |_| None);
        assert!(matches!(bad_scale, Err(AppLoopError::Capture(_))));

        let bad_size = SnapConfig::parse(&s(&["--snap", "a.png", "--size", "800"]), |_| None);
        assert!(matches!(bad_size, Err(AppLoopError::Capture(_))));

        let bad_fps = SnapConfig::parse(&s(&["--snap", "a.png", "--fps", "0"]), |_| None);
        assert!(matches!(bad_fps, Err(AppLoopError::Capture(_))));
    }

    #[test]
    fn atomic_write_lands_cleanly_and_reports_unwritable_path() {
        let dir = std::env::temp_dir().join(format!("lumina_capture_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("frame.png");
        write_png_atomic(&target, b"png-bytes").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"png-bytes");
        assert!(!dir.join("frame.png.partial").exists());
        std::fs::remove_dir_all(&dir).unwrap();

        let bad = PathBuf::from("/nonexistent-dir-for-lumina/frame.png");
        assert!(matches!(
            write_png_atomic(&bad, b"x"),
            Err(AppLoopError::Capture(_))
        ));
    }
}
