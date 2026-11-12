//! Compiles every WGSL shader with a real browser's WGSL implementation.
//!
//! Native wgpu compiles our shaders with naga, which hard-codes
//! `DISABLE_UNIFORMITY_REQ_FOR_FRAGMENT_STAGE = true` — the constant zeroes the
//! `DERIVATIVE` and `IMPLICIT_LEVEL` bits of `UniformityRequirements`, so the
//! whole uniformity analysis is compiled out and cannot be switched back on
//! from outside the crate. Browsers use Tint, which enforces it. The gap is
//! silent and total: a `textureSample` or `fwidth` reached through
//! fragment-dependent control flow passes every native test and every golden,
//! then fails WGSL validation on *every* WebGPU browser at shader-module
//! creation. Only the browser's own validator closes it.
//!
//! Each `.wgsl` file under `src/backend/shaders/` is compiled by exactly one
//! pipeline, through `backend::shaders::compose` — which prepends the shared
//! prelude. This harness composes them the same way, so it validates the text
//! that ships rather than a body missing its declarations.
//!
//! Ignored by default (they shell out to a browser, like the golden tests do to
//! a GPU). Run them with:
//!
//! ```sh
//! cargo test --test wgsl_web_validation -- --ignored
//! ```
//!
//! Set `LUMINA_CHROME` to point at a specific Chrome/Chromium binary.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

#[path = "common/browser.rs"]
mod browser;

use browser::{File, Post, Site};

/// Chrome has to spin up a WebGPU device (SwiftShader in CI, which is slow to
/// initialize) and compile every module.
const REPORT_TIMEOUT: Duration = Duration::from_secs(120);

/// The page creates a module per shader and reports its compilation
/// diagnostics. `getCompilationInfo` is enough — WGSL validation, uniformity
/// included, happens at `createShaderModule`, so no pipeline or bind-group
/// layout has to be reconstructed here.
const PAGE: &str = r#"<!doctype html>
<meta charset="utf-8">
<title>Lumina WGSL validation</title>
<script type="module">
const names = __NAMES__;
const lines = [];

async function run() {
  if (!navigator.gpu) throw new Error("navigator.gpu is undefined (WebGPU unavailable)");
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) throw new Error("requestAdapter() returned null (no WebGPU adapter)");
  const device = await adapter.requestDevice();
  lines.push("ADAPTER " + (adapter.info?.description || adapter.info?.vendor || "unknown"));

  let failed = 0;
  for (const name of names) {
    const response = await fetch("/shaders/" + name);
    if (!response.ok) throw new Error("could not fetch " + name);
    const module = device.createShaderModule({ code: await response.text(), label: name });
    const messages = (await module.getCompilationInfo()).messages;
    const bad = messages.some(m => m.type === "error");
    if (bad) { failed++; }
    lines.push((bad ? "FAIL " : "OK ") + name);
    // Tint attaches the offending call chain as `info` messages; they are the
    // useful half of a uniformity diagnostic, so keep them all once failing.
    if (bad) {
      for (const m of messages) {
        lines.push("    " + m.type + " " + m.lineNum + ":" + m.linePos + " " + m.message.trim());
      }
    }
  }
  return failed;
}

run().then(
  failed => lines.push("FAILED " + failed),
  error => lines.push("FATAL " + error, "FAILED 1"),
).finally(() => fetch("/report", { method: "POST", body: lines.join("\n") }));
</script>
"#;

#[test]
#[ignore = "requires Chrome/Chromium; run explicitly with --ignored"]
fn shaders_pass_browser_wgsl_validation() {
    let shader_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/backend/shaders");
    let shaders = read_shaders(&shader_dir);
    assert!(
        !shaders.is_empty(),
        "no .wgsl files under {}",
        shader_dir.display()
    );

    let report = validate(shaders);
    assert_eq!(
        failure_count(&report),
        0,
        "shader(s) rejected by the browser's WGSL validator:\n{report}"
    );
}

/// Proves the gate can fail. A browser that stopped enforcing uniformity — or a
/// harness that stopped reading diagnostics — would otherwise make the test
/// above pass vacuously, which is the exact failure it exists to prevent.
#[test]
#[ignore = "requires Chrome/Chromium; run explicitly with --ignored"]
fn harness_rejects_non_uniform_control_flow() {
    const NON_UNIFORM: &str = r#"
@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var atlas_sampler: sampler;

@fragment
fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    if uv.x > 0.5 { return vec4<f32>(1.0); }
    return textureSample(atlas, atlas_sampler, uv);
}
"#;

    let report = validate(vec![("canary.wgsl".to_string(), NON_UNIFORM.to_string())]);
    assert_eq!(
        failure_count(&report),
        1,
        "the browser accepted a sample in non-uniform control flow, so \
         shaders_pass_browser_wgsl_validation proves nothing:\n{report}"
    );
    assert!(
        report.contains("uniform control flow"),
        "expected a uniformity diagnostic:\n{report}"
    );
}

/// Runs the shaders through a browser and returns its report. The last line is
/// always `FAILED <n>`; everything above it is `ADAPTER`/`OK`/`FAIL`/`FATAL`
/// lines plus the indented diagnostics of any failure.
fn validate(shaders: Vec<(String, String)>) -> String {
    let chrome = browser::find_chrome().unwrap_or_else(|| {
        panic!(
            "no Chrome/Chromium binary found. Install one, or point LUMINA_CHROME at it.\n\
             This test exists because native naga cannot check WGSL uniformity; skipping it \
             would leave web-breaking shaders undetected."
        )
    });

    let (port, posts) = serve(shaders);

    let running = browser::launch(
        &chrome,
        &format!("http://127.0.0.1:{port}/"),
        &[
            // CI runners are rootful containers without a GPU; SwiftShader is
            // still Tint, so WGSL validation is identical to a real adapter.
            "--no-sandbox",
            "--disable-gpu-sandbox",
            "--enable-unsafe-swiftshader",
            "--enable-unsafe-webgpu",
            "--enable-features=Vulkan",
            "--disable-dev-shm-usage",
        ],
    )
    .unwrap_or_else(|e| panic!("could not launch {}: {e}", chrome.display()));

    let report = posts.recv_timeout(REPORT_TIMEOUT);
    drop(running);

    let report = report.unwrap_or_else(|_| {
        panic!(
            "{} reported nothing within {}s",
            chrome.display(),
            REPORT_TIMEOUT.as_secs()
        )
    });
    assert_eq!(report.path, "/report", "the page posts only its report");
    String::from_utf8_lossy(&report.body).into_owned()
}

fn failure_count(report: &str) -> usize {
    report
        .lines()
        .last()
        .and_then(|line| line.strip_prefix("FAILED "))
        .and_then(|count| count.parse().ok())
        .unwrap_or_else(|| panic!("malformed report from the browser:\n{report}"))
}

/// Shader sources as the pipelines compile them — prelude included — sorted by
/// name so a failure list reads the same every run. The prelude itself is not
/// validated on its own: it is not a module, and it reaches the browser inside
/// every shader that follows.
fn read_shaders(dir: &Path) -> Vec<(String, String)> {
    let prelude_name = "common.wgsl";
    let mut shaders: Vec<(String, String)> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("could not read {}: {e}", dir.display()))
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.ends_with(".wgsl") && name != prelude_name)
        .map(|name| {
            let body = std::fs::read_to_string(dir.join(&name))
                .unwrap_or_else(|e| panic!("could not read {name}: {e}"));
            (name, lumina::backend::shaders::compose(&body))
        })
        .collect();
    shaders.sort();
    shaders
}

/// Serves the page and the shader sources, and hands back the port and the
/// receiver the page's report arrives on.
fn serve(shaders: Vec<(String, String)>) -> (u16, mpsc::Receiver<Post>) {
    let names: Vec<&str> = shaders.iter().map(|(name, _)| name.as_str()).collect();
    // Names go into a URL path and a JS array literal, neither of which this
    // harness escapes.
    let plain = |name: &&str| {
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    };
    assert!(
        names.iter().all(plain),
        "shader names must be plain identifiers: {names:?}"
    );
    let page = PAGE.replace(
        "__NAMES__",
        &format!(
            "[{}]",
            names
                .iter()
                .map(|name| format!("\"{name}\""))
                .collect::<Vec<_>>()
                .join(",")
        ),
    );
    let files: HashMap<String, File> = shaders
        .into_iter()
        .map(|(name, source)| {
            let file = File {
                content_type: "text/plain",
                body: source.into_bytes(),
            };
            (format!("/shaders/{name}"), file)
        })
        .collect();
    browser::serve(Site { page, files })
}
