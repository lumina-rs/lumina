//! Stable CI regression replay for `fuzz/corpus/<target>/`.
//!
//! Exercises the same CPU code paths as `fuzz_layout_tree`,
//! `fuzz_media_decode`, and `fuzz_text_shaping` against every checked-in seed
//! and minimized crash repro so fixed fuzz findings can never regress on
//! stable CI.

#![cfg(not(target_arch = "wasm32"))]

use std::path::Path;

use lumina::backend::fuzz_downsample_rgba8_half;
use lumina::layout::{InteractionContext, ViewTree};
use lumina::{Color, Dimension, Display, Overflow, Radius, Style, View};

fn replay_dir(target: &str, mut f: impl FnMut(&[u8])) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fuzz/corpus")
        .join(target);
    if !dir.exists() {
        // Excluded from published crates.io tarballs.
        return;
    }

    let mut count = 0usize;
    for entry in std::fs::read_dir(&dir).expect("read fuzz corpus dir") {
        let path = entry.expect("dir entry").path();
        if path.is_file() {
            let bytes = std::fs::read(&path).expect("read corpus file");
            f(&bytes);
            count += 1;
        }
    }
    assert!(count > 0, "expected at least one seed in {}", dir.display());
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn next_u8(&mut self) -> u8 {
        if self.pos >= self.data.len() {
            return 0;
        }
        let b = self.data[self.pos];
        self.pos += 1;
        b
    }

    fn next_f32(&mut self) -> f32 {
        let mut bytes = [0u8; 4];
        for slot in &mut bytes {
            *slot = self.next_u8();
        }
        f32::from_le_bytes(bytes)
    }

    fn next_dim(&mut self) -> Dimension {
        match self.next_u8() % 4 {
            0 => Dimension::Auto,
            1 => Dimension::Px(self.next_f32()),
            2 => Dimension::Percent(self.next_f32()),
            _ => Dimension::Px(f32::from(self.next_u8())),
        }
    }
}

fn build_fuzz_view(cur: &mut Cursor<'_>, depth: usize, remaining: &mut usize) -> View {
    if *remaining == 0 {
        return View::new();
    }
    *remaining -= 1;

    let mut style = Style::new();
    let flags = cur.next_u8();
    style.display = if (flags & 0x1) == 0 {
        Display::Flex
    } else {
        Display::Grid
    };
    style.width = cur.next_dim();
    style.height = cur.next_dim();
    style.overflow = match (flags >> 2) & 0x3 {
        0 => Overflow::Visible,
        1 => Overflow::Hidden,
        _ => Overflow::Scroll,
    };
    if (flags & 0x10) != 0 {
        style = style.background(Color::rgb(51, 102, 204));
    }
    if (flags & 0x20) != 0 {
        style = style.corner_radius(Radius::Px(cur.next_f32()));
    }
    if (flags & 0x40) != 0 {
        style = style.opacity(cur.next_f32());
    }

    let mut view = View::new().style(style);
    if (flags & 0x80) != 0 {
        view = view.key(format!("fuzz-{}", *remaining));
    }
    if depth < 8 && *remaining > 0 {
        let child_count = usize::from(cur.next_u8() % 4);
        for _ in 0..child_count {
            if *remaining == 0 {
                break;
            }
            view = view.child(build_fuzz_view(cur, depth + 1, remaining));
        }
    }
    view
}

#[test]
fn replay_layout_tree_corpus() {
    replay_dir("fuzz_layout_tree", |data| {
        if data.is_empty() {
            return;
        }
        let mut cur = Cursor { data, pos: 0 };
        let vp_w = cur.next_f32().abs().clamp(1.0, 4096.0);
        let vp_h = cur.next_f32().abs().clamp(1.0, 4096.0);
        let mut remaining = 64usize;
        let root = build_fuzz_view(&mut cur, 0, &mut remaining);
        if let Ok(mut tree) = ViewTree::new(root)
            && tree.compute_layout(vp_w, vp_h).is_ok()
        {
            for q in tree.generate_quads() {
                assert!(
                    q.position.iter().all(|v| v.is_finite())
                        && q.size.iter().all(|v| v.is_finite())
                );
            }
            let interaction = InteractionContext::new();
            let _ = tree.generate_clipped_scene(&interaction, 1.0);
        }
    });
}

#[test]
fn replay_media_decode_corpus() {
    replay_dir("fuzz_media_decode", |data| {
        if data.is_empty() {
            return;
        }
        #[cfg(feature = "svg")]
        {
            let arc: std::sync::Arc<[u8]> = std::sync::Arc::from(data);
            let _ = View::new().svg_image(arc, false);
            let _ = lumina::rasterize_svg_to_straight_alpha(data, 64, 64, 1.0);
        }
        #[cfg(feature = "raster-images")]
        {
            let arc: std::sync::Arc<[u8]> = std::sync::Arc::from(data);
            let _ = View::new().raster_image(arc);
        }
        if data.len() >= 2 {
            let w = u32::from(data[0]).clamp(1, 64);
            let h = u32::from(data[1]).clamp(1, 64);
            let (down, dw, dh) = fuzz_downsample_rgba8_half(&data[2..], w, h);
            assert_eq!(down.len(), (dw as usize) * (dh as usize) * 4);
        }
    });
}

#[cfg(feature = "text")]
#[test]
fn replay_text_shaping_corpus() {
    let mut renderer = lumina::text::TextRenderer::new_bundled();
    replay_dir("fuzz_text_shaping", |data| {
        if data.len() < 12 {
            return;
        }
        let raw_size = f32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        let raw_lh = f32::from_le_bytes([data[4], data[5], data[6], data[7]]);
        let raw_width = f32::from_le_bytes([data[8], data[9], data[10], data[11]]);
        let text = String::from_utf8_lossy(&data[12..]);

        let font_size = if raw_size.is_finite() {
            raw_size.clamp(1.0, 256.0)
        } else {
            16.0
        };
        let line_height = if raw_lh.is_finite() {
            raw_lh.clamp(1.0, 512.0)
        } else {
            24.0
        };
        let buffer = if raw_width.is_finite() && raw_width > 0.0 {
            renderer.create_buffer_with_width(
                text.as_ref(),
                font_size,
                line_height,
                raw_width.clamp(1.0, 4096.0),
            )
        } else {
            renderer.create_buffer(text.as_ref(), font_size, line_height)
        };
        let _ = renderer.get_cursor_pos(&buffer, 0);
        let _ = renderer.get_cursor_pos(&buffer, text.len());
        let _ = renderer.hit_test(&buffer, 10.0, 10.0);
    });
}
