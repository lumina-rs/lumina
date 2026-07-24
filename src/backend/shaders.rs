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
}
