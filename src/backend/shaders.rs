//! Shader source composition.
//!
//! wgpu compiles every `.wgsl` file as a standalone module, so a helper two
//! shaders both need would otherwise have to be written twice. [`compose`]
//! prepends a shared prelude ([`PRELUDE`], `shaders/common.wgsl`) to a shader's
//! own source, giving one definition of anything the paths must agree on.
//!
//! Every pipeline builds its module through [`compose`]. Anything that compiles
//! shaders outside the pipelines — the browser WGSL validation harness — has to
//! compose them the same way, or it validates text that never ships.

/// Declarations available to every shader.
pub const PRELUDE: &str = include_str!("shaders/common.wgsl");

/// A shader's full source: the shared prelude followed by its own body.
pub fn compose(body: &str) -> String {
    format!("{PRELUDE}\n{body}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composed_source_keeps_the_body_intact() {
        let composed = compose("fn main_body() {}\n");
        assert!(composed.starts_with(PRELUDE));
        assert!(composed.ends_with("fn main_body() {}\n"));
    }

    /// The prelude is prepended verbatim, so a shader's first line must not be
    /// glued onto the prelude's last one.
    #[test]
    fn prelude_and_body_stay_on_separate_lines() {
        assert!(compose("// body").contains("\n// body"));
    }

    /// Passing a `texture_*` or `sampler` handle as a WGSL function parameter
    /// emits `OpFunctionParameter` image pointers in SPIR-V, which crashes
    /// Arm Mali's Vulkan shader compiler (`libGLES_mali.so`
    /// `spir2lir::image_addr_is_yuv` null dereference on Pixel 9 Pro). Keep
    /// every texture/sampler access on its module-scope binding.
    #[test]
    fn shaders_do_not_pass_texture_or_sampler_handles_as_fn_params() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/backend/shaders");
        let mut checked = 0usize;
        for entry in std::fs::read_dir(&dir).expect("read shaders directory") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("wgsl") {
                continue;
            }
            checked += 1;
            let src = std::fs::read_to_string(&path).expect("read wgsl file");
            for (idx, line) in src.lines().enumerate() {
                let trimmed = line.trim_start();
                if let Some(rest) = trimmed.strip_prefix("fn ") {
                    let sig = rest.split('{').next().unwrap_or(rest);
                    assert!(
                        !sig.contains("texture_") && !sig.contains(": sampler"),
                        "{}:{} passes a texture/sampler handle as a function parameter \
                         (crashes Mali Vulkan compiler): {trimmed}",
                        path.display(),
                        idx + 1
                    );
                }
            }
        }
        assert!(
            checked >= 10,
            "expected to scan shader files, found {checked}"
        );
    }
}
