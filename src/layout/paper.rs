//! The paper under a view's text: the solid colour its ancestors leave
//! behind it.
//!
//! Text blended in linear light needs the colour it is drawn over to weigh
//! what it would in a blend of encoded values (`math::text_blend`). The walk
//! knows that colour wherever text sits on solid fills, which is most of an
//! interface, and carries it down the tree as it goes.

use crate::api::Style;

/// The paper `style`'s fill leaves for whatever is drawn over it, given the
/// paper `beneath` the view. `style` is the view's effective style, its
/// `opacity` already holding everything that fades the view's own box.
///
/// A fill that is one opaque colour is the paper, whatever lay beneath. One
/// that is see-through tints the paper beneath, in linear light, as the
/// blend that draws it does; over an unknown paper the result is unknown
/// too. A view with no fill passes on what it was given. A gradient, an
/// image, a material or a backdrop filter is no one colour, and the paper
/// over it is not known.
pub(super) fn paper_over(style: &Style, beneath: Option<[f32; 3]>) -> Option<[f32; 3]> {
    let varies = style.backdrop
        || style.material_id > 0
        || style.inline_material.is_some()
        || style.gradient_enabled_val()
        || style.advanced_gradient_id_val() > 0
        || style.inline_gradient_ref().is_some()
        || style.shows_texture();
    if varies {
        return None;
    }
    let [r, g, b, a] = style.background.to_linear_rgba();
    let fill = [r, g, b];
    let alpha = (a * style.opacity).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        beneath
    } else if alpha >= 1.0 {
        Some(fill)
    } else {
        beneath.map(|paper| [0, 1, 2].map(|i| paper[i] + alpha * (fill[i] - paper[i])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Color, TextureId};

    const WHITE: [f32; 3] = [1.0; 3];

    fn rgb(color: Color) -> [f32; 3] {
        [color.linear_r(), color.linear_g(), color.linear_b()]
    }

    #[test]
    fn an_opaque_fill_is_the_paper_whatever_lay_beneath() {
        let blue = Color::rgb(0, 65, 184);
        let style = Style::new().background(blue);
        assert_eq!(paper_over(&style, None), Some(rgb(blue)));
        assert_eq!(paper_over(&style, Some(WHITE)), Some(rgb(blue)));
    }

    #[test]
    fn a_view_with_no_fill_passes_its_paper_on() {
        assert_eq!(paper_over(&Style::new(), Some(WHITE)), Some(WHITE));
        assert_eq!(paper_over(&Style::new(), None), None);
        // A border paints, but not behind the view's text.
        let bordered = Style::new().border(1.0, Color::BLACK);
        assert_eq!(paper_over(&bordered, Some(WHITE)), Some(WHITE));
    }

    #[test]
    fn a_see_through_fill_tints_the_paper_in_linear_light() {
        let style = Style::new().background(Color::linear(0.0, 0.0, 0.0, 0.25));
        assert_eq!(paper_over(&style, Some(WHITE)), Some([0.75; 3]));
        assert_eq!(paper_over(&style, None), None, "nothing known to tint");
    }

    #[test]
    fn a_faded_view_is_a_see_through_fill() {
        let style = Style::new().background(Color::BLACK).opacity(0.5);
        assert_eq!(paper_over(&style, Some(WHITE)), Some([0.5; 3]));
        let gone = Style::new().background(Color::BLACK).opacity(0.0);
        assert_eq!(paper_over(&gone, Some(WHITE)), Some(WHITE));
    }

    #[test]
    fn a_fill_that_is_no_one_colour_leaves_the_paper_unknown() {
        let base = || Style::new().background(Color::WHITE);
        let varying = [
            base().gradient(Color::RED, Color::BLUE),
            base().backdrop(12.0),
            base().material(2),
            base().texture(TextureId(3), 1.0),
        ];
        for style in varying {
            assert_eq!(paper_over(&style, Some(WHITE)), None);
        }
    }
}
