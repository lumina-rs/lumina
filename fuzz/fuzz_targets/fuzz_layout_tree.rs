#![no_main]

use libfuzzer_sys::fuzz_target;
use lumina::layout::{InteractionContext, ViewTree};
use lumina::{Color, Dimension, Display, Overflow, Radius, Style, View};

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

fn build_view(cur: &mut Cursor<'_>, depth: usize, remaining: &mut usize) -> View {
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
            view = view.child(build_view(cur, depth + 1, remaining));
        }
    }
    view
}

fuzz_target!(|data: &[u8]| {
    if data.is_empty() || data.len() > 8192 {
        return;
    }
    let mut cur = Cursor { data, pos: 0 };
    let vp_w = cur.next_f32().abs().clamp(1.0, 4096.0);
    let vp_h = cur.next_f32().abs().clamp(1.0, 4096.0);
    let mut remaining = 64usize;
    let root = build_view(&mut cur, 0, &mut remaining);

    if let Ok(mut tree) = ViewTree::new(root) {
        if tree.compute_layout(vp_w, vp_h).is_ok() {
            let quads = tree.generate_quads();
            for q in &quads {
                assert!(
                    q.position.iter().all(|v| v.is_finite())
                        && q.size.iter().all(|v| v.is_finite()),
                    "non-finite quad geometry: pos={:?} size={:?}",
                    q.position,
                    q.size
                );
            }
            let interaction = InteractionContext::new();
            let _ = tree.generate_clipped_scene(&interaction, 1.0);
        }
    }
});
