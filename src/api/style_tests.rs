//! Tests for the Style API.
//!
//! Separated from style.rs to keep the main module under 1500 lines.

use crate::api::design::{Radius, Space};
use crate::api::style::{
    AlignItems, BlendMode, Dimension, Direction, FlexDirection, FlexWrap, JustifyContent, Overflow,
    Position, ResolvedDirection, Style, StyleOverride, TextureId,
};
use crate::api::{Color, Shape};

// === TextureId Tests ===

#[test]
fn texture_id_none_is_zero() {
    assert_eq!(TextureId::NONE, TextureId(0));
}

#[test]
fn texture_id_construction() {
    let tex = TextureId(42);
    assert_eq!(tex.0, 42);
}

#[test]
fn texture_id_default_is_zero() {
    assert_eq!(TextureId::default(), TextureId(0));
}

#[test]
fn texture_id_equality() {
    assert_eq!(TextureId(1), TextureId(1));
    assert_ne!(TextureId(1), TextureId(2));
}

#[test]
fn texture_id_debug() {
    let tex = TextureId(123);
    let debug = format!("{:?}", tex);
    assert!(debug.contains("123"));
}

// === BlendMode Tests ===

#[test]
fn blend_mode_default_is_normal() {
    assert_eq!(BlendMode::default(), BlendMode::Normal);
}

#[test]
fn blend_mode_variants() {
    assert_eq!(BlendMode::ALL.len(), 17);
    let _normal = BlendMode::Normal;
    let _additive = BlendMode::Additive;
    let _multiply = BlendMode::Multiply;
    let _screen = BlendMode::Screen;
    let _darken = BlendMode::Darken;
    let _lighten = BlendMode::Lighten;
    let _color_dodge = BlendMode::ColorDodge;
    let _color_burn = BlendMode::ColorBurn;
    let _hard_light = BlendMode::HardLight;
    let _overlay = BlendMode::Overlay;
    let _soft_light = BlendMode::SoftLight;
    let _difference = BlendMode::Difference;
    let _exclusion = BlendMode::Exclusion;
    let _hue = BlendMode::Hue;
    let _saturation = BlendMode::Saturation;
    let _color = BlendMode::Color;
    let _luminosity = BlendMode::Luminosity;
}

#[test]
fn blend_mode_hardware_and_shader_classification() {
    for &mode in BlendMode::ALL {
        assert_eq!(mode.is_hardware_blend(), !mode.requires_backdrop_read());
        assert_eq!(
            mode.is_hardware_blend(),
            mode.try_to_wgpu_blend_state().is_some()
        );
        if mode == BlendMode::Additive {
            assert_eq!(mode.css_name(), None);
        } else {
            assert!(mode.css_name().is_some());
        }
    }
    assert!(BlendMode::Hue.is_non_separable());
    assert!(BlendMode::Saturation.is_non_separable());
    assert!(BlendMode::Color.is_non_separable());
    assert!(BlendMode::Luminosity.is_non_separable());
    assert!(!BlendMode::Overlay.is_non_separable());
}

#[test]
fn blend_mode_to_wgpu_normal() {
    let state = BlendMode::Normal.to_wgpu_blend_state();
    assert_eq!(state, wgpu::BlendState::ALPHA_BLENDING);
}

#[test]
fn blend_mode_to_wgpu_additive() {
    let state = BlendMode::Additive.to_wgpu_blend_state();
    assert_eq!(state.color.dst_factor, wgpu::BlendFactor::One);
}

#[test]
fn blend_mode_to_wgpu_multiply() {
    let state = BlendMode::Multiply.to_wgpu_blend_state();
    assert_eq!(state.color.src_factor, wgpu::BlendFactor::Dst);
    assert_eq!(state.color.dst_factor, wgpu::BlendFactor::OneMinusSrcAlpha);
}

#[test]
fn blend_mode_to_wgpu_screen() {
    let state = BlendMode::Screen.to_wgpu_blend_state();
    assert_eq!(state.color.dst_factor, wgpu::BlendFactor::OneMinusSrc);
}

#[test]
fn blend_mode_to_wgpu_shader_modes_replace() {
    for &mode in BlendMode::ALL {
        if mode.requires_backdrop_read() {
            assert_eq!(mode.to_wgpu_blend_state(), wgpu::BlendState::REPLACE);
        }
    }
}

#[test]
fn style_and_quad_blend_mode_affects_opacity_and_visual_hash() {
    let normal = Style::new().background(Color::WHITE);
    let overlay = Style::new()
        .background(Color::WHITE)
        .blend_mode(BlendMode::Overlay);
    assert!(normal.is_opaque());
    assert!(!overlay.is_opaque());
    assert_eq!(normal.get_blend_mode(), BlendMode::Normal);
    assert_eq!(overlay.get_blend_mode(), BlendMode::Overlay);
    assert_ne!(normal.visual_hash(), overlay.visual_hash());
    assert_eq!(normal.layout_hash(), overlay.layout_hash());

    let ov = StyleOverride::new().blend_mode(BlendMode::Difference);
    assert_eq!(
        normal.apply_override(&ov, 0.25).get_blend_mode(),
        BlendMode::Normal
    );
    assert_eq!(
        normal.apply_override(&ov, 0.75).get_blend_mode(),
        BlendMode::Difference
    );

    let qi_normal = crate::backend::buffers::QuadInstance::new().color(Color::WHITE);
    let qi_mul = crate::backend::buffers::QuadInstance::new()
        .color(Color::WHITE)
        .blend_mode(BlendMode::Multiply);
    assert!(qi_normal.is_opaque_for_occlusion());
    assert!(!qi_mul.is_opaque_for_occlusion());
    for &mode in BlendMode::ALL {
        let qi = crate::backend::buffers::QuadInstance::new().blend_mode(mode);
        assert_eq!(qi.get_blend_mode(), mode);
    }
}

// === Overflow Tests ===

#[test]
fn overflow_default_is_visible() {
    assert_eq!(Overflow::default(), Overflow::Visible);
}

#[test]
fn overflow_variants() {
    assert_ne!(Overflow::Visible, Overflow::Hidden);
    assert_ne!(Overflow::Hidden, Overflow::Scroll);
    assert_ne!(Overflow::Visible, Overflow::Scroll);
}

#[test]
fn overflow_clips() {
    assert!(!Overflow::Visible.clips());
    assert!(Overflow::Hidden.clips());
    assert!(Overflow::Scroll.clips());
}

// === FlexDirection Tests ===

#[test]
fn flex_direction_default_is_row() {
    assert_eq!(FlexDirection::default(), FlexDirection::Row);
}

#[test]
fn flex_direction_variants() {
    let dirs = [
        FlexDirection::Row,
        FlexDirection::Column,
        FlexDirection::RowReverse,
        FlexDirection::ColumnReverse,
    ];
    // All should be different
    for (i, d1) in dirs.iter().enumerate() {
        for (j, d2) in dirs.iter().enumerate() {
            if i != j {
                assert_ne!(d1, d2);
            }
        }
    }
}

// === JustifyContent Tests ===

#[test]
fn justify_content_default_is_start() {
    assert_eq!(JustifyContent::default(), JustifyContent::Start);
}

#[test]
fn justify_content_variants() {
    let variants = [
        JustifyContent::Start,
        JustifyContent::End,
        JustifyContent::Center,
        JustifyContent::SpaceBetween,
        JustifyContent::SpaceAround,
        JustifyContent::SpaceEvenly,
    ];
    assert_eq!(variants.len(), 6);
}

// === AlignItems Tests ===

#[test]
fn align_items_default_is_stretch() {
    assert_eq!(AlignItems::default(), AlignItems::Stretch);
}

#[test]
fn align_items_variants() {
    let variants = [
        AlignItems::Stretch,
        AlignItems::Start,
        AlignItems::End,
        AlignItems::Center,
    ];
    assert_eq!(variants.len(), 4);
}

// === Dimension Tests ===

#[test]
fn dimension_default_is_auto() {
    assert_eq!(Dimension::default(), Dimension::Auto);
}

#[test]
fn dimension_px() {
    let dim = Dimension::Px(100.0);
    assert_eq!(dim, Dimension::Px(100.0));
}

#[test]
fn dimension_percent() {
    let dim = Dimension::Percent(50.0);
    assert_eq!(dim, Dimension::Percent(50.0));
}

#[test]
fn dimension_from_f32() {
    let dim: Dimension = 16.0.into();
    assert_eq!(dim, Dimension::Px(16.0));
}

#[test]
fn flex_wrap_builders_and_layout_hash() {
    let base = Style::new();
    let wrapped = Style::new().wrap();
    let balanced = Style::new().flex_wrap(FlexWrap::Balance);
    assert_eq!(base.flex_wrap, FlexWrap::NoWrap);
    assert_eq!(wrapped.flex_wrap, FlexWrap::Wrap);
    assert_eq!(balanced.flex_wrap, FlexWrap::Balance);
    assert_ne!(base.layout_hash(), wrapped.layout_hash());
    assert_ne!(wrapped.layout_hash(), balanced.layout_hash());

    let view = crate::api::View::new().fit_width().fit_height();
    assert_eq!(view.get_style().width, Dimension::FitContent);
    assert_eq!(view.get_style().height, Dimension::FitContent);
}

#[test]
fn dimension_intrinsic_builders_and_layout_hash() {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::Hasher;

    let s = Style::new().width_fit_content().height_min_content();
    assert_eq!(s.width, Dimension::FitContent);
    assert_eq!(s.height, Dimension::MinContent);

    let s2 = Style::new().width_max_content().height_fit_content();
    assert_eq!(s2.width, Dimension::MaxContent);
    assert_eq!(s2.height, Dimension::FitContent);

    let s3 = Style::new().width_min_content().height_max_content();
    assert_eq!(s3.width, Dimension::MinContent);
    assert_eq!(s3.height, Dimension::MaxContent);

    let hash_of = |d: Dimension| {
        let mut h = DefaultHasher::new();
        d.layout_hash(&mut h);
        h.finish()
    };
    let hashes = [
        hash_of(Dimension::Auto),
        hash_of(Dimension::Px(0.0)),
        hash_of(Dimension::Percent(0.0)),
        hash_of(Dimension::MinContent),
        hash_of(Dimension::MaxContent),
        hash_of(Dimension::FitContent),
    ];
    for i in 0..hashes.len() {
        for j in (i + 1)..hashes.len() {
            assert_ne!(
                hashes[i], hashes[j],
                "variants {i} and {j} must hash distinctly"
            );
        }
    }
}

// === Position Tests ===

#[test]
fn position_default_is_relative() {
    assert_eq!(Position::default(), Position::Relative);
}

#[test]
fn position_variants() {
    assert_ne!(Position::Relative, Position::Absolute);
}

// === Style Construction Tests ===

#[test]
fn style_new_defaults() {
    let style = Style::new();

    assert_eq!(style.width, Dimension::Auto);
    assert_eq!(style.height, Dimension::Auto);
    assert_eq!(style.background, Color::TRANSPARENT);
    assert_eq!(style.corner_radii_px(), [0.0; 4]);
    assert_eq!(style.flex_direction, FlexDirection::Row);
    assert_eq!(style.flex_wrap, FlexWrap::NoWrap);
    assert_eq!(style.justify_content, JustifyContent::Start);
    assert_eq!(style.align_items, AlignItems::Stretch);
    assert_eq!(style.flex_grow, 0.0);
    assert_eq!(style.flex_shrink, 1.0);
    assert_eq!(style.position, Position::Relative);
    assert_eq!(style.insets(), [Dimension::Auto; 4]);
    assert!(!style.gradient_enabled_val());
    assert!(!style.backdrop);
}

#[test]
fn style_default_and_new_layout_match() {
    let s1 = Style::new();
    let s2 = Style::default();
    // Layout properties should match (dimensions use Auto default)
    assert_eq!(s1.width, s2.width);
    assert_eq!(s1.height, s2.height);
    assert_eq!(s1.flex_direction, s2.flex_direction);
    // Note: Visual properties differ - new() uses TRANSPARENT, default() uses Color::default()
    // This is by design: new() provides explicit compositor-friendly defaults
    assert_eq!(s1.background, Color::TRANSPARENT);
}

// === Layout Builder Tests ===

#[test]
fn style_width() {
    let style = Style::new().width(100.0);
    assert_eq!(style.width, Dimension::Px(100.0));
}

#[test]
fn style_height() {
    let style = Style::new().height(200.0);
    assert_eq!(style.height, Dimension::Px(200.0));
}

#[test]
fn style_size() {
    let style = Style::new().size(100.0, 200.0);
    assert_eq!(style.width, Dimension::Px(100.0));
    assert_eq!(style.height, Dimension::Px(200.0));
}

#[test]
fn style_width_percent() {
    let style = Style::new().width_percent(50.0);
    assert_eq!(style.width, Dimension::Percent(50.0));
}

#[test]
fn style_height_percent() {
    let style = Style::new().height_percent(75.0);
    assert_eq!(style.height, Dimension::Percent(75.0));
}

#[test]
fn style_width_fraction() {
    let style = Style::new().width_fraction(0.5);
    // 0.5 fraction = 50%
    assert_eq!(style.width, Dimension::Percent(50.0));
}

#[test]
fn style_height_fraction() {
    let style = Style::new().height_fraction(0.75);
    // 0.75 fraction = 75%
    assert_eq!(style.height, Dimension::Percent(75.0));
}

#[test]
fn style_size_fraction() {
    let style = Style::new().size_fraction(1.0, 0.5);
    // 1.0 = 100%, 0.5 = 50%
    assert_eq!(style.width, Dimension::Percent(100.0));
    assert_eq!(style.height, Dimension::Percent(50.0));
}

#[test]
fn style_fraction_full_coverage() {
    // Full parent coverage with fraction
    let style = Style::new().size_fraction(1.0, 1.0);
    assert_eq!(style.width, Dimension::Percent(100.0));
    assert_eq!(style.height, Dimension::Percent(100.0));
}

#[test]
fn style_fill() {
    // fill() is equivalent to size_fraction(1.0, 1.0)
    let style = Style::new().fill();
    assert_eq!(style.width, Dimension::Percent(100.0));
    assert_eq!(style.height, Dimension::Percent(100.0));
}

#[test]
fn style_width_fill() {
    let style = Style::new().width_fill();
    assert_eq!(style.flex_grow, 1.0);
}

#[test]
fn style_min_width() {
    let style = Style::new().min_width(50.0);
    assert_eq!(style.min_width, Dimension::Px(50.0));
}

#[test]
fn style_min_height() {
    let style = Style::new().min_height(30.0);
    assert_eq!(style.min_height, Dimension::Px(30.0));
}

#[test]
fn style_max_width() {
    let style = Style::new().max_width(400.0);
    assert_eq!(style.max_width, Dimension::Px(400.0));
}

#[test]
fn style_max_height() {
    let style = Style::new().max_height(300.0);
    assert_eq!(style.max_height, Dimension::Px(300.0));
}

#[test]
fn style_max_width_default_is_auto() {
    let style = Style::new();
    assert_eq!(style.max_width, Dimension::Auto);
}

#[test]
fn style_max_height_default_is_auto() {
    let style = Style::new();
    assert_eq!(style.max_height, Dimension::Auto);
}

#[test]
fn style_flex_direction() {
    let style = Style::new().flex_direction(FlexDirection::Column);
    assert_eq!(style.flex_direction, FlexDirection::Column);
}

#[test]
fn style_row() {
    let style = Style::new().column().row(); // Override column with row
    assert_eq!(style.flex_direction, FlexDirection::Row);
}

#[test]
fn style_column() {
    let style = Style::new().column();
    assert_eq!(style.flex_direction, FlexDirection::Column);
}

#[test]
fn style_justify() {
    let style = Style::new().justify(JustifyContent::Center);
    assert_eq!(style.justify_content, JustifyContent::Center);
}

#[test]
fn style_align() {
    let style = Style::new().align(AlignItems::Center);
    assert_eq!(style.align_items, AlignItems::Center);
}

#[test]
fn style_center() {
    let style = Style::new().center();
    assert_eq!(style.justify_content, JustifyContent::Center);
    assert_eq!(style.align_items, AlignItems::Center);
}

#[test]
fn style_flex_grow() {
    let style = Style::new().flex_grow(2.0);
    assert_eq!(style.flex_grow, 2.0);
}

#[test]
fn style_flex_shrink() {
    let style = Style::new().flex_shrink(0.5);
    assert_eq!(style.flex_shrink, 0.5);
}

#[test]
fn style_flex_basis() {
    let style = Style::new().flex_basis(120.0);
    assert_eq!(style.flex_basis, Dimension::Px(120.0));

    let style = Style::new().flex_basis_percent(25.0);
    assert_eq!(style.flex_basis, Dimension::Percent(25.0));

    assert_eq!(Style::new().flex_basis, Dimension::Auto);
}

#[test]
fn style_flex_shorthand_sets_grow_shrink_and_zero_basis() {
    let style = Style::new().flex(3.0);
    assert_eq!(style.flex_grow, 3.0);
    assert_eq!(style.flex_shrink, 1.0);
    assert_eq!(style.flex_basis, Dimension::Px(0.0));
}

#[test]
fn style_default_gap_and_padding_are_none() {
    let style = Style::new();
    assert_eq!(style.gap_step(), Space::None);
    assert_eq!(style.gap_px(), 0.0);
    assert_eq!(style.padding_steps(), [Space::None; 4]);
    assert_eq!(style.padding_px(), [0.0; 4]);
}

#[test]
fn style_gap() {
    let style = Style::new().gap(Space::Px(8.0));
    assert_eq!(style.gap_px(), 8.0);
}

#[test]
fn style_margin_uniform() {
    let style = Style::new().margin(16.0);
    assert_eq!(style.margin_px(), [16.0; 4]);
}

#[test]
fn style_margin_edges() {
    let style = Style::new().margin_edges(1.0, 2.0, 3.0, 4.0);
    assert_eq!(style.margin_px(), [1.0, 2.0, 3.0, 4.0]);
}

#[test]
fn style_margin_vh() {
    let style = Style::new().margin_vh(8.0, 16.0);
    assert_eq!(style.margin_px(), [8.0, 16.0, 8.0, 16.0]);
}

// === Position Builder Tests ===

#[test]
fn style_position() {
    let style = Style::new().position(Position::Absolute);
    assert_eq!(style.position, Position::Absolute);
}

#[test]
fn style_absolute() {
    let style = Style::new().absolute();
    assert_eq!(style.position, Position::Absolute);
}

#[test]
fn style_top() {
    let style = Style::new().top(10.0);
    assert_eq!(style.insets()[0], Dimension::Px(10.0));
}

#[test]
fn style_top_percent() {
    let style = Style::new().top_percent(50.0);
    assert_eq!(style.insets()[0], Dimension::Percent(50.0));
}

#[test]
fn style_right() {
    let style = Style::new().right(20.0);
    assert_eq!(style.insets()[1], Dimension::Px(20.0));
}

#[test]
fn style_bottom() {
    let style = Style::new().bottom(30.0);
    assert_eq!(style.insets()[2], Dimension::Px(30.0));
}

#[test]
fn style_left() {
    let style = Style::new().left(40.0);
    assert_eq!(style.insets()[3], Dimension::Px(40.0));
}

#[test]
fn style_left_percent() {
    let style = Style::new().left_percent(25.0);
    assert_eq!(style.insets()[3], Dimension::Percent(25.0));
}

#[test]
fn style_inset() {
    let style = Style::new().inset(1.0, 2.0, 3.0, 4.0);
    assert_eq!(
        style.insets(),
        [
            Dimension::Px(1.0),
            Dimension::Px(2.0),
            Dimension::Px(3.0),
            Dimension::Px(4.0),
        ]
    );
}

// === Visual Builder Tests ===

#[test]
fn style_background() {
    let style = Style::new().background(Color::WHITE);
    assert_eq!(style.background, Color::WHITE);
}

#[test]
fn style_corner_radius_uniform() {
    let style = Style::new().corner_radius(Radius::Px(8.0));
    assert_eq!(style.corner_radii_px(), [8.0; 4]);
}

#[test]
fn style_corner_radii_individual() {
    let style = Style::new().corner_radii([
        Radius::Px(1.0),
        Radius::Px(2.0),
        Radius::Px(3.0),
        Radius::Px(4.0),
    ]);
    assert_eq!(style.corner_radii_px(), [1.0, 2.0, 3.0, 4.0]);
}

#[test]
fn style_border() {
    let style = Style::new().border(2.0, Color::BLACK);
    assert_eq!(style.uniform_border(), Some((2.0, Color::BLACK)));
    assert!(style.has_visible_border());
}

#[test]
fn style_border_per_edge() {
    let style = Style::new().border_bottom(1.0, Color::BLACK);
    assert_eq!(
        style.border_edges(),
        [None, None, Some((1.0, Color::BLACK)), None]
    );
    assert!(style.has_visible_border());
    assert!(style.uniform_border().is_none());
}

#[test]
fn style_border_top_only() {
    let style = Style::new().border_top(2.0, Color::RED);
    assert_eq!(style.border_edges()[0], Some((2.0, Color::RED)));
    assert!(style.has_visible_border());
    assert!(style.uniform_border().is_none());
}

#[test]
fn style_border_uniform_from_per_edge() {
    let style = Style::new()
        .border_top(1.0, Color::BLACK)
        .border_right(1.0, Color::BLACK)
        .border_bottom(1.0, Color::BLACK)
        .border_left(1.0, Color::BLACK);
    assert_eq!(style.uniform_border(), Some((1.0, Color::BLACK)));
}

#[test]
fn style_border_no_border() {
    let style = Style::new();
    assert!(!style.has_visible_border());
    assert!(style.uniform_border().is_none());
}

#[test]
fn style_shadow() {
    let color = Color::linear(0.0, 0.0, 0.0, 0.5);
    let style = Style::new().shadow(10.0, color, [4.0, 4.0]);
    assert_eq!(style.box_shadows().len(), 1);
    assert_eq!(style.box_shadows()[0].blur, 10.0);
    assert_eq!(style.box_shadows()[0].color, color);
    assert_eq!(style.box_shadows()[0].offset, [4.0, 4.0]);
}

#[test]
fn style_padding_uniform() {
    let style = Style::new().padding(Space::Px(12.0));
    assert_eq!(style.padding_px(), [12.0; 4]);
}

#[test]
fn style_padding_edges() {
    let style = Style::new().padding_edges(
        Space::Px(1.0),
        Space::Px(2.0),
        Space::Px(3.0),
        Space::Px(4.0),
    );
    assert_eq!(style.padding_px(), [1.0, 2.0, 3.0, 4.0]);
}

#[test]
fn style_padding_vh() {
    let style = Style::new().padding_vh(Space::Px(8.0), Space::Px(16.0));
    assert_eq!(style.padding_px(), [8.0, 16.0, 8.0, 16.0]);
}

#[test]
fn style_overflow() {
    let style = Style::new().overflow(Overflow::Hidden);
    assert_eq!(style.overflow, Overflow::Hidden);

    let style = Style::new().overflow(Overflow::Scroll);
    assert_eq!(style.overflow, Overflow::Scroll);
}

#[test]
fn style_backdrop() {
    let style = Style::new().backdrop(20.0);
    assert!(style.backdrop);
    assert_eq!(style.backdrop_blur, 20.0);
}

// === Transform Builder Tests ===

#[test]
fn style_z_index() {
    let style = Style::new().z_index(10.0);
    assert_eq!(style.z_index, 10.0);
}

#[test]
fn style_skew() {
    let style = Style::new().skew(0.3);
    assert!((style.skew_x - 0.3).abs() < 0.001);
}

#[test]
fn style_rotate() {
    let style = Style::new().rotate(1.57);
    assert!((style.rotation - 1.57).abs() < 0.001);
}

#[test]
fn style_rotate_degrees() {
    let style = Style::new().rotate_degrees(90.0);
    assert!((style.rotation - std::f32::consts::FRAC_PI_2).abs() < 0.001);
}

#[test]
fn style_transform() {
    let style = Style::new().transform(0.2, 0.5);
    assert!((style.skew_x - 0.2).abs() < 0.001);
    assert!((style.rotation - 0.5).abs() < 0.001);
}

#[test]
fn style_transform_origin() {
    let style = Style::new().transform_origin(0.0, 1.0);
    assert_eq!(style.transform_origin, [0.0, 1.0]);
}

// === Gradient Builder Tests ===

#[test]
fn style_gradient() {
    let start = Color::linear_rgb(1.0, 0.0, 0.0);
    let end = Color::linear_rgb(0.0, 0.0, 1.0);
    let style = Style::new().gradient(start, end);

    assert!(style.gradient_enabled_val());
    assert_eq!(style.gradient_start_val(), start);
    assert_eq!(style.gradient_end_val(), end);
}

#[test]
fn style_gradient_angle() {
    let style = Style::new().gradient_angle(std::f32::consts::FRAC_PI_2);
    assert!((style.gradient_angle_val() - std::f32::consts::FRAC_PI_2).abs() < 0.001);
}

#[test]
fn style_gradient_angle_degrees() {
    let style = Style::new().gradient_angle_degrees(90.0);
    assert!((style.gradient_angle_val() - std::f32::consts::FRAC_PI_2).abs() < 0.001);
}

#[test]
fn style_no_gradient() {
    let style = Style::new()
        .gradient(Color::WHITE, Color::BLACK)
        .no_gradient();
    assert!(!style.gradient_enabled_val());
}

// === Material Builder Tests ===

#[test]
fn style_texture() {
    let style = Style::new().texture(TextureId(5), 0.7);
    assert_eq!(style.texture_id(), TextureId(5));
    assert!((style.texture_mix_val() - 0.7).abs() < 0.001);
}

#[test]
fn style_grunge_texture() {
    let style = Style::new().grunge_texture(TextureId(3), 0.4);
    assert_eq!(style.texture_id(), TextureId(3));
    assert!((style.texture_mix_val() - 0.4).abs() < 0.001);
}

#[test]
fn style_texture_scale() {
    let style = Style::new().texture_scale(2.0, 3.0);
    assert_eq!(style.texture_scale_val(), [2.0, 3.0]);
}

#[test]
fn style_texture_tile() {
    let style = Style::new().texture_tile(4.0);
    assert_eq!(style.texture_scale_val(), [4.0, 4.0]);
}

// === Texture Layer Builder Tests (TextureArray support) ===

#[test]
fn style_texture_layer() {
    let style = Style::new().texture_layer(3);
    assert_eq!(style.texture_layer_val(), 3);
}

#[test]
fn style_texture_layer_zero() {
    // Layer 0 is the first layer in an array
    let style = Style::new().texture_layer(0);
    assert_eq!(style.texture_layer_val(), 0);
}

#[test]
fn style_texture_layer_high_index() {
    // High indices for large texture arrays
    let style = Style::new().texture_layer(255);
    assert_eq!(style.texture_layer_val(), 255);
}

#[test]
fn style_texture_layer_default_zero() {
    // Default should be 0 (first layer or no layer)
    let style = Style::new();
    assert_eq!(style.texture_layer_val(), 0);
}

#[test]
fn style_texture_layer_with_texture() {
    // texture_layer can be used alongside texture()
    let style = Style::new().texture(TextureId(10), 0.8).texture_layer(5);

    assert_eq!(style.texture_id(), TextureId(10));
    assert_eq!(style.texture_layer_val(), 5);
    assert!((style.texture_mix_val() - 0.8).abs() < 0.001);
}

#[test]
fn style_texture_layer_with_scale() {
    // texture_layer works with texture_scale
    let style = Style::new().texture_layer(7).texture_scale(2.0, 2.0);

    assert_eq!(style.texture_layer_val(), 7);
    assert_eq!(style.texture_scale_val(), [2.0, 2.0]);
}

// === Texture Template Builder Tests ===

#[test]
fn style_texture_template_sets_field() {
    let style = Style::new().texture_template(true);
    assert!(style.texture_is_template_val());
}

#[test]
fn style_texture_template_defaults_false() {
    let style = Style::new();
    assert!(!style.texture_is_template_val());
}

#[test]
fn style_texture_template_does_not_affect_normal_texture() {
    // Normal texture rendering is unchanged when texture_is_template is false
    let style = Style::new().texture(TextureId(5), 0.8);
    assert!(!style.texture_is_template_val());
    assert_eq!(style.texture_id(), TextureId(5));
    assert!((style.texture_mix_val() - 0.8).abs() < 0.001);
}

// === Distortion Builder Tests ===

#[test]
fn style_distortion() {
    let style = Style::new().distortion(1.5);
    assert!((style.distortion_val() - 1.5).abs() < 0.001);
}

#[test]
fn style_wobbly_edges() {
    let style = Style::new().wobbly_edges(2.0);
    assert!((style.distortion_val() - 2.0).abs() < 0.001);
}

// === Builder Chain Tests ===

#[test]
fn style_full_builder_chain() {
    let style = Style::new()
        .width(200.0)
        .height(100.0)
        .background(Color::WHITE)
        .corner_radius(Radius::Px(8.0))
        .padding(Space::Px(16.0))
        .column()
        .center()
        .gap(Space::Px(8.0))
        .shadow(10.0, Color::BLACK, [2.0, 2.0])
        .skew(0.1)
        .backdrop(15.0);

    assert_eq!(style.width, Dimension::Px(200.0));
    assert_eq!(style.height, Dimension::Px(100.0));
    assert_eq!(style.background, Color::WHITE);
    assert_eq!(style.corner_radii_px(), [8.0; 4]);
    assert_eq!(style.padding_px(), [16.0; 4]);
    assert_eq!(style.flex_direction, FlexDirection::Column);
    assert_eq!(style.justify_content, JustifyContent::Center);
    assert_eq!(style.align_items, AlignItems::Center);
    assert_eq!(style.gap_px(), 8.0);
    assert!(style.backdrop);
}

#[test]
fn style_absolute_positioning_chain() {
    let style = Style::new()
        .absolute()
        .top(10.0)
        .right(20.0)
        .size(50.0, 50.0);

    assert_eq!(style.position, Position::Absolute);
    let [top, right, _, _] = style.insets();
    assert_eq!(top, Dimension::Px(10.0));
    assert_eq!(right, Dimension::Px(20.0));
    assert_eq!(style.width, Dimension::Px(50.0));
}

// === StyleOverride Tests ===

#[test]
fn style_override_new_is_empty() {
    let so = StyleOverride::new();
    assert!(so.is_empty());
}

#[test]
fn style_override_builder_methods() {
    let so = StyleOverride::new()
        .background(Color::RED)
        .border(2.0, Color::BLACK)
        .shadow(5.0, Color::BLACK, [2.0, 2.0])
        .corner_radius(Radius::Px(8.0))
        .scale(0.95)
        .rotation_degrees(5.0)
        .opacity(0.8)
        .outline(2.0, Color::BLUE);

    assert!(!so.is_empty());
    assert!(so.background.is_some());
    assert!(so.border_width.is_some());
    assert!(so.box_shadows.is_some());
    assert!(so.scale_3d.is_some());
    assert!(so.rotation.is_some());
    assert!(so.opacity.is_some());
    assert!(so.outline_width.is_some());
}

#[test]
fn style_override_skew() {
    let so = StyleOverride::new().skew(0.2);
    assert_eq!(so.skew_x, Some(0.2));
    assert!(!so.is_empty());
}

#[test]
fn style_override_translation() {
    let so = StyleOverride::new().translation(0.0, -4.0);
    assert_eq!(so.translation, Some([0.0, -4.0]));
    assert!(!so.is_empty());
}

#[test]
fn style_override_text_color() {
    let so = StyleOverride::new().text_color(Color::WHITE);
    assert_eq!(so.text_color, Some(Color::WHITE));
    assert!(!so.is_empty());
}

#[test]
fn style_override_brightness() {
    let so = StyleOverride::new().brightness(0.2);
    assert_eq!(so.brightness, Some(0.2));
    assert!(!so.is_empty());
}

#[test]
fn style_override_saturation() {
    let so = StyleOverride::new().saturation(0.5);
    assert_eq!(so.saturation, Some(0.5));
    assert!(!so.is_empty());
}

#[test]
fn style_apply_override_gradient_blends_stopwise() {
    use crate::backend::gradients::Gradient;

    let grey = Gradient::linear(90.0)
        .stop(Color::srgba(0.0, 0.0, 0.0, 1.0), 0.0)
        .stop(Color::srgba(0.0, 0.0, 0.0, 1.0), 1.0)
        .build();
    let blue = Gradient::linear(90.0)
        .stop(Color::srgba(0.0, 0.0, 1.0, 1.0), 0.0)
        .stop(Color::srgba(0.0, 0.0, 1.0, 1.0), 1.0)
        .build();

    let base = Style::new().inline_gradient(grey);
    let hover = StyleOverride::new().inline_gradient(blue);

    let mid = base.apply_override(&hover, 0.5);
    let stops = mid
        .inline_gradient_ref()
        .expect("gradient survives the override");
    assert!((stops.stops[0].color.linear_b() - 0.5).abs() < 1e-6);
    assert!((stops.stops[1].color.linear_b() - 0.5).abs() < 1e-6);

    let done = base.apply_override(&hover, 1.0);
    let stops = done
        .inline_gradient_ref()
        .expect("gradient survives the override");
    assert!((stops.stops[0].color.linear_b() - 1.0).abs() < 1e-6);
}

#[test]
fn style_apply_override_gradient_blends_from_flat_background() {
    use crate::backend::gradients::Gradient;

    let target = Gradient::linear(90.0)
        .stop(Color::srgba(1.0, 0.0, 0.0, 1.0), 0.0)
        .stop(Color::srgba(1.0, 0.0, 0.0, 1.0), 1.0)
        .build();

    // No base gradient: the flat background is what the blend starts from.
    let base = Style::new().background(Color::srgba(0.0, 0.0, 0.0, 1.0));
    let so = StyleOverride::new().inline_gradient(target);

    let mid = base.apply_override(&so, 0.5);
    let stops = mid
        .inline_gradient_ref()
        .expect("override installs a gradient");
    assert!((stops.stops[0].color.linear_r() - 0.5).abs() < 1e-6);
    assert_eq!(stops.stops.len(), 2);
}

#[test]
fn style_apply_override_gradient_leaves_base_untouched_at_zero() {
    use crate::backend::gradients::Gradient;

    let base_gradient = Gradient::linear(90.0)
        .stop(Color::WHITE, 0.0)
        .stop(Color::BLACK, 1.0)
        .build();
    let other = Gradient::linear(90.0)
        .stop(Color::RED, 0.0)
        .stop(Color::BLUE, 1.0)
        .build();

    let base = Style::new().inline_gradient(base_gradient.clone());
    let result = base.apply_override(&StyleOverride::new().inline_gradient(other), 0.0);
    let stops = result.inline_gradient_ref().expect("gradient survives");
    assert_eq!(*stops, base_gradient);
}

#[test]
fn style_apply_override_skew() {
    let base = Style::new().skew(0.0);
    let so = StyleOverride::new().skew(0.4);

    let result = base.apply_override(&so, 0.5);
    assert!((result.skew_x - 0.2).abs() < 0.001);
}

#[test]
fn style_apply_override_translation() {
    let base = Style::new();
    let so = StyleOverride::new().translation(0.0, -8.0);

    let result = base.apply_override(&so, 0.5);
    assert!((result.translation[0] - 0.0).abs() < 0.001);
    assert!((result.translation[1] - (-4.0)).abs() < 0.001);
}

#[test]
fn style_apply_override_text_color() {
    let base = Style::new();
    let so = StyleOverride::new().text_color(Color::WHITE);

    // With no base text_color, override should be applied
    let result = base.apply_override(&so, 1.0);
    assert!(result.text_color.is_some());
    assert_eq!(result.text_color.unwrap(), Color::WHITE);
}

#[test]
fn style_apply_override_brightness_lighten() {
    let base = Style::new().background(Color::linear_rgb(0.5, 0.5, 0.5));
    let so = StyleOverride::new().brightness(0.5);

    let result = base.apply_override(&so, 1.0);
    // Should be lightened toward white
    assert!(result.background.linear_r() > 0.5);
    assert!(result.background.linear_g() > 0.5);
    assert!(result.background.linear_b() > 0.5);
}

#[test]
fn style_apply_override_brightness_darken() {
    let base = Style::new().background(Color::linear_rgb(0.5, 0.5, 0.5));
    let so = StyleOverride::new().brightness(-0.5);

    let result = base.apply_override(&so, 1.0);
    // Should be darkened toward black
    assert!(result.background.linear_r() < 0.5);
    assert!(result.background.linear_g() < 0.5);
    assert!(result.background.linear_b() < 0.5);
}

#[test]
fn style_apply_override_brightness_darkens_simple_gradient() {
    let base = Style::new().gradient(
        Color::linear_rgb(0.5, 0.5, 0.5),
        Color::linear_rgb(0.8, 0.8, 0.8),
    );
    let so = StyleOverride::new().brightness(-0.5);

    let result = base.apply_override(&so, 1.0);
    assert!(result.gradient_start_val().linear_r() < 0.5);
    assert!(result.gradient_end_val().linear_r() < 0.8);
}

#[test]
fn style_apply_override_brightness_darkens_inline_gradient_stops() {
    let base = Style::new().inline_gradient(
        crate::Gradient::linear(90.0)
            .stop(Color::linear_rgb(0.5, 0.5, 0.5), 0.0)
            .stop(Color::linear_rgb(0.8, 0.8, 0.8), 1.0)
            .build(),
    );
    let so = StyleOverride::new().brightness(-0.5);

    let result = base.apply_override(&so, 1.0);
    let gradient = result
        .inline_gradient_ref()
        .expect("inline gradient preserved");
    assert!(gradient.stops[0].color.linear_r() < 0.5);
    assert!(gradient.stops[1].color.linear_r() < 0.8);
    // Alpha untouched.
    assert_eq!(gradient.stops[0].color.alpha(), 1.0);
}

/// Gradient stops hold straight alpha, so a translucent stop lightens toward
/// white exactly as a translucent background does, its alpha untouched.
#[test]
fn style_apply_override_brightness_lightens_translucent_stops_like_a_flat_fill() {
    let grey = Color::linear_rgb(0.5, 0.5, 0.5).with_alpha(0.5);
    let so = StyleOverride::new().brightness(0.5);

    let flat = Style::new()
        .background(grey)
        .apply_override(&so, 1.0)
        .background;
    assert_eq!(flat, Color::linear_rgb(0.75, 0.75, 0.75).with_alpha(0.5));

    let gradient = crate::Gradient::linear(90.0)
        .stop(grey, 0.0)
        .stop(grey, 1.0)
        .build();
    let result = Style::new()
        .inline_gradient(gradient.clone())
        .border_gradient(1.0, gradient)
        .apply_override(&so, 1.0);
    for stops in [result.inline_gradient_ref(), result.border_gradient_def()] {
        let stops = stops.expect("gradient preserved");
        for stop in &stops.stops {
            assert_eq!(stop.color, flat);
        }
    }
}

#[test]
fn style_apply_override_background_overlay_on_transparent_reproduces_overlay() {
    let overlay = Color::WHITE.with_alpha(0.05);
    let so = StyleOverride::new().background_overlay(overlay);
    let base = Style::new().background(Color::TRANSPARENT);

    let at_zero = base.apply_override(&so, 0.0).background;
    assert_eq!(at_zero, Color::TRANSPARENT);

    let at_half = base.apply_override(&so, 0.5).background;
    assert!((at_half.alpha() - 0.025).abs() < 1e-6);
    assert!((at_half.linear_r() - 1.0).abs() < 1e-6);
    assert!((at_half.linear_g() - 1.0).abs() < 1e-6);
    assert!((at_half.linear_b() - 1.0).abs() < 1e-6);

    let at_one = base.apply_override(&so, 1.0).background;
    assert_eq!(at_one, overlay);
}

#[test]
fn style_apply_override_background_overlay_is_monotonic_on_opaque_and_translucent_panels() {
    // Reproduces the exact Obsidian (#222225 @ 0.88 over #121214) and Frosted
    // (#FFFFFF @ 0.76 over #E4E4E7) panel hover cases plus opaque surfaces.
    let srgb_luma_over = |fg: Color, backdrop: Color| -> f32 {
        let [fr, fg_c, fb, fa] = fg.to_srgba();
        let [br, bg_c, bb, _] = backdrop.to_srgba();
        let r = fr * fa + br * (1.0 - fa);
        let g = fg_c * fa + bg_c * (1.0 - fa);
        let b = fb * fa + bb * (1.0 - fa);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };

    let cases = [
        (
            "obsidian opaque surface",
            Color::hex(0x1C1C1E),
            Color::hex(0x121214),
            Color::WHITE.with_alpha(0.05),
            true,
        ),
        (
            "obsidian translucent panel",
            Color::hex(0x222225).with_alpha(0.88),
            Color::hex(0x121214),
            Color::WHITE.with_alpha(0.05),
            true,
        ),
        (
            "frosted opaque surface",
            Color::hex(0xF2F2F7),
            Color::hex(0xE4E4E7),
            Color::BLACK.with_alpha(0.04),
            false,
        ),
        (
            "frosted translucent panel",
            Color::WHITE.with_alpha(0.76),
            Color::hex(0xE4E4E7),
            Color::BLACK.with_alpha(0.04),
            false,
        ),
    ];

    for (name, base_bg, backdrop, overlay, expect_lighter) in cases {
        let base = Style::new().background(base_bg);
        let hover = StyleOverride::new().background_overlay(overlay);

        let mut prev_luma: Option<f32> = None;
        let mut prev_alpha = base_bg.alpha();
        let mut first_luma = 0.0;
        let mut last_luma = 0.0;

        for step in 0..=20 {
            let t = step as f32 / 20.0;
            let bg = base.apply_override(&hover, t).background;
            assert!(
                bg.alpha() + 1e-6 >= prev_alpha,
                "{name}: alpha dropped at t={t:.2} ({prev_alpha} -> {})",
                bg.alpha()
            );
            prev_alpha = bg.alpha();

            let luma = srgb_luma_over(bg, backdrop);
            if step == 0 {
                first_luma = luma;
            }
            if step == 20 {
                last_luma = luma;
            }
            if let Some(prev) = prev_luma {
                if expect_lighter {
                    assert!(
                        luma + 1e-5 >= prev,
                        "{name}: darkened mid-transition at t={t:.2} ({prev:.5} -> {luma:.5})"
                    );
                } else {
                    assert!(
                        luma - 1e-5 <= prev,
                        "{name}: lightened mid-transition at t={t:.2} ({prev:.5} -> {luma:.5})"
                    );
                }
            }
            prev_luma = Some(luma);
        }

        if expect_lighter {
            assert!(
                last_luma > first_luma + 1e-3,
                "{name}: expected lightening ({first_luma:.5} -> {last_luma:.5})"
            );
        } else {
            assert!(
                last_luma < first_luma - 1e-3,
                "{name}: expected darkening ({first_luma:.5} -> {last_luma:.5})"
            );
        }
    }
}

#[test]
fn style_apply_override_background_overlay_tints_gradients_and_chains_hover_to_press() {
    let base_bg = Color::hex(0x222225).with_alpha(0.88);
    let hover = StyleOverride::new().background_overlay(Color::WHITE.with_alpha(0.05));
    let press = StyleOverride::new().background_overlay(Color::WHITE.with_alpha(0.10));

    // Chained hover + press must replace the hover overlay (10% total), not stack (14.5%).
    let mut chained = Style::new().background(base_bg);
    crate::api::style::Adjustments::NONE
        .then(&hover, 1.0)
        .then(&press, 1.0)
        .apply(&mut chained);
    let press_only = Style::new().background(base_bg).apply_override(&press, 1.0);
    assert_eq!(chained.background, press_only.background);

    // Inline gradient stops receive the same source-over overlay.
    let grad = crate::Gradient::linear(90.0)
        .stop(base_bg, 0.0)
        .stop(base_bg, 1.0)
        .build();
    let grad_result = Style::new()
        .inline_gradient(grad)
        .apply_override(&hover, 1.0);
    let flat_result = Style::new().background(base_bg).apply_override(&hover, 1.0);
    for stop in &grad_result
        .inline_gradient_ref()
        .expect("gradient preserved")
        .stops
    {
        assert_eq!(stop.color, flat_result.background);
    }
}

#[test]
fn style_apply_override_saturation_desaturate() {
    let base = Style::new().background(Color::linear_rgb(1.0, 0.0, 0.0)); // Pure red
    let so = StyleOverride::new().saturation(0.0); // Grayscale

    let result = base.apply_override(&so, 1.0);
    // Should be grayscale (r ≈ g ≈ b)
    let diff = (result.background.linear_r() - result.background.linear_g()).abs()
        + (result.background.linear_g() - result.background.linear_b()).abs();
    assert!(diff < 0.01);
}

#[test]
fn style_apply_override_interactive_button() {
    // Comprehensive test: typical button hover effect
    let base = Style::new()
        .background(Color::hex(0x3B82F6))
        .corner_radius(Radius::Px(8.0));

    let hover = StyleOverride::new()
        .background(Color::hex(0x60A5FA))
        .translation(0.0, -2.0)
        .text_color(Color::WHITE);

    // At t=0, should equal base
    let result_0 = base.apply_override(&hover, 0.0);
    assert_eq!(result_0.background, base.background);
    assert_eq!(result_0.translation, [0.0, 0.0]);

    // At t=1, should be fully overridden
    // Note: lerp(other, 1.0) may differ from `other` by 1 ULP due to float arithmetic
    let result_1 = base.apply_override(&hover, 1.0);
    let expected = Color::hex(0x60A5FA);
    assert!((result_1.background.linear_r() - expected.linear_r()).abs() < 1e-6);
    assert!((result_1.background.linear_g() - expected.linear_g()).abs() < 1e-6);
    assert!((result_1.background.linear_b() - expected.linear_b()).abs() < 1e-6);
    assert!((result_1.background.alpha() - expected.alpha()).abs() < 1e-6);
    assert_eq!(result_1.translation, [0.0, -2.0]);
    assert_eq!(result_1.text_color, Some(Color::WHITE));
}

// === Ripple / Reveal Builder Tests ===

#[test]
fn ripple_builder_sets_color() {
    let color = Color::WHITE.with_alpha(0.12);
    let style = Style::new().ripple(color);
    assert_eq!(style.ripple_color_val(), Some(color));
}

#[test]
fn reveal_highlight_builder_sets_color() {
    let color = Color::WHITE.with_alpha(0.08);
    let style = Style::new().reveal_highlight(color);
    assert_eq!(style.reveal_color_val(), Some(color));
}

#[test]
fn ripple_and_reveal_composable_with_other_styles() {
    let style = Style::new()
        .background(Color::BLUE)
        .corner_radius(Radius::Px(8.0))
        .ripple(Color::WHITE.with_alpha(0.12))
        .reveal_highlight(Color::WHITE.with_alpha(0.08))
        .padding(Space::Px(16.0));

    assert!(style.ripple_color_val().is_some());
    assert!(style.reveal_color_val().is_some());
    assert_eq!(style.corner_radii_px(), [8.0; 4]);
}

#[test]
fn ripple_default_is_none() {
    let style = Style::new();
    assert!(style.ripple_color_val().is_none());
    assert!(style.reveal_color_val().is_none());
}

// === Alpha Mask Builder Tests ===

#[test]
fn alpha_mask_default_is_none() {
    let style = Style::new();
    assert!(style.alpha_mask_ref().is_none());
}

#[test]
fn alpha_mask_feather_default_is_one() {
    let style = Style::new();
    assert!((style.alpha_mask_feather_val() - 1.0).abs() < f32::EPSILON);
}

#[test]
fn alpha_mask_sets_shape() {
    let style = Style::new().alpha_mask(Shape::Ellipse);
    assert_eq!(style.alpha_mask_ref(), Some(&Shape::Ellipse));
}

#[test]
fn alpha_mask_hexagon() {
    let style = Style::new().alpha_mask(Shape::hexagon());
    assert!(style.alpha_mask_ref().is_some());
    if let Some(Shape::Polygon(poly)) = style.alpha_mask_ref() {
        assert_eq!(poly.len(), 6);
    } else {
        panic!("Expected polygon shape");
    }
}

#[test]
fn alpha_mask_feather_sets_value() {
    let style = Style::new().alpha_mask_feather(8.0);
    assert!((style.alpha_mask_feather_val() - 8.0).abs() < f32::EPSILON);
}

#[test]
fn alpha_mask_composable_with_other_styles() {
    let style = Style::new()
        .width(200.0)
        .height(200.0)
        .background(Color::WHITE)
        .corner_radius(Radius::Px(16.0))
        .alpha_mask(Shape::Ellipse)
        .alpha_mask_feather(4.0);

    assert_eq!(style.alpha_mask_ref(), Some(&Shape::Ellipse));
    assert!((style.alpha_mask_feather_val() - 4.0).abs() < f32::EPSILON);
    assert_eq!(style.width, Dimension::Px(200.0));
    assert_eq!(style.background, Color::WHITE);
    assert_eq!(style.corner_radii_px(), [16.0; 4]);
}

#[test]
fn alpha_mask_independent_of_clip_shape() {
    let style = Style::new()
        .clip_shape(Shape::Ellipse)
        .alpha_mask(Shape::hexagon());

    assert_eq!(style.clip_shape_ref(), Some(&Shape::Ellipse));
    assert!(style.alpha_mask_ref().is_some());
    assert_ne!(style.clip_shape_ref(), style.alpha_mask_ref());
}

// ==========================================================================
// HDR Style Tests
// ==========================================================================

#[test]
fn style_hdr_content_default_false() {
    let style = Style::new();
    assert!(!style.is_hdr_content());
}

#[test]
fn style_hdr_content_builder() {
    let style = Style::new().hdr_content(true);
    assert!(style.is_hdr_content());
}

#[test]
fn style_exposure_default_zero() {
    let style = Style::new();
    assert_eq!(style.exposure_val(), 0.0);
}

#[test]
fn style_exposure_builder() {
    let style = Style::new().exposure(1.5);
    assert_eq!(style.exposure_val(), 1.5);
}

#[test]
fn style_exposure_negative() {
    let style = Style::new().exposure(-2.0);
    assert_eq!(style.exposure_val(), -2.0);
}

#[test]
fn style_hdr_content_with_exposure() {
    let style = Style::new().hdr_content(true).exposure(1.0);
    assert!(style.is_hdr_content());
    assert_eq!(style.exposure_val(), 1.0);
}

// =============================================================================
// layout_hash tests
// =============================================================================

#[test]
fn layout_hash_identical_styles_produce_same_hash() {
    let a = Style::new()
        .width(100.0)
        .height(50.0)
        .padding(Space::Px(8.0));
    let b = Style::new()
        .width(100.0)
        .height(50.0)
        .padding(Space::Px(8.0));
    assert_eq!(a.layout_hash(), b.layout_hash());
}

#[test]
fn layout_hash_default_is_stable() {
    let a = Style::new();
    let b = Style::new();
    assert_eq!(a.layout_hash(), b.layout_hash());
}

// --- Layout fields MUST change the hash ---

#[test]
fn layout_hash_width_changes_hash() {
    let base = Style::new().width(100.0);
    let modified = Style::new().width(200.0);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_height_changes_hash() {
    let base = Style::new().height(100.0);
    let modified = Style::new().height(200.0);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_min_width_changes_hash() {
    let base = Style::new().min_width(50.0);
    let modified = Style::new().min_width(60.0);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_min_height_changes_hash() {
    let base = Style::new().min_height(50.0);
    let modified = Style::new().min_height(60.0);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_max_width_changes_hash() {
    let base = Style::new().max_width(500.0);
    let modified = Style::new().max_width(600.0);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_max_height_changes_hash() {
    let base = Style::new().max_height(500.0);
    let modified = Style::new().max_height(600.0);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_flex_direction_changes_hash() {
    let base = Style::new().flex_direction(crate::api::FlexDirection::Row);
    let modified = Style::new().flex_direction(crate::api::FlexDirection::Column);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_justify_content_changes_hash() {
    let base = Style::new().justify(crate::api::JustifyContent::Start);
    let modified = Style::new().justify(crate::api::JustifyContent::Center);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_align_items_changes_hash() {
    let base = Style::new().align(crate::api::AlignItems::Stretch);
    let modified = Style::new().align(crate::api::AlignItems::Center);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_align_self_changes_hash() {
    use crate::api::AlignItems;
    let auto = Style::new();
    let stretch = Style::new().align_self(AlignItems::Stretch);
    let center = Style::new().align_self(AlignItems::Center);
    assert_ne!(auto.layout_hash(), stretch.layout_hash());
    assert_ne!(stretch.layout_hash(), center.layout_hash());
}

#[test]
fn layout_hash_flex_grow_changes_hash() {
    let mut base = Style::new();
    base.flex_grow = 0.0;
    let mut modified = Style::new();
    modified.flex_grow = 1.0;
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_flex_shrink_changes_hash() {
    let mut base = Style::new();
    base.flex_shrink = 1.0;
    let mut modified = Style::new();
    modified.flex_shrink = 0.0;
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_flex_basis_changes_hash() {
    let base = Style::new();
    let modified = Style::new().flex_basis(0.0);
    assert_ne!(base.layout_hash(), modified.layout_hash());
    assert_ne!(base.visual_hash(), modified.visual_hash());
}

#[test]
fn layout_hash_gap_changes_hash() {
    let base = Style::new().gap(Space::Px(0.0));
    let modified = Style::new().gap(Space::Px(8.0));
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_margin_changes_hash() {
    let base = Style::new().margin(0.0);
    let modified = Style::new().margin(10.0);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_padding_changes_hash() {
    let base = Style::new().padding(Space::Px(0.0));
    let modified = Style::new().padding(Space::Px(10.0));
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_position_changes_hash() {
    let base = Style::new().position(crate::api::Position::Relative);
    let modified = Style::new().position(crate::api::Position::Absolute);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_inset_top_changes_hash() {
    let base = Style::new().top(0.0);
    let modified = Style::new().top(10.0);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_inset_left_changes_hash() {
    let base = Style::new().left(0.0);
    let modified = Style::new().left(10.0);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_overflow_changes_hash() {
    let base = Style::new().overflow(crate::api::Overflow::Visible);
    let modified = Style::new().overflow(crate::api::Overflow::Hidden);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_callout_deferred_shape_changes_hash() {
    use crate::api::{CalloutConfig, Edge};
    let base = Style::new();
    let modified = Style::new().callout(CalloutConfig::new(Edge::Bottom).pointer_size(12.0, 8.0));
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_callout_edge_changes_hash() {
    use crate::api::{CalloutConfig, Edge};
    let a = Style::new().callout(CalloutConfig::new(Edge::Bottom).pointer_size(12.0, 8.0));
    let b = Style::new().callout(CalloutConfig::new(Edge::Top).pointer_size(12.0, 8.0));
    assert_ne!(a.layout_hash(), b.layout_hash());
}

#[test]
fn layout_hash_callout_pointer_height_changes_hash() {
    use crate::api::{CalloutConfig, Edge};
    let a = Style::new().callout(CalloutConfig::new(Edge::Bottom).pointer_size(12.0, 8.0));
    let b = Style::new().callout(CalloutConfig::new(Edge::Bottom).pointer_size(12.0, 16.0));
    assert_ne!(a.layout_hash(), b.layout_hash());
}

#[test]
fn layout_hash_dimension_percent_changes_hash() {
    let base = Style::new().width_percent(50.0);
    let modified = Style::new().width_percent(75.0);
    assert_ne!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_dimension_type_changes_hash() {
    let px = Style::new().width(100.0);
    let pct = Style::new().width_percent(100.0);
    assert_ne!(px.layout_hash(), pct.layout_hash());
}

// --- Visual-only fields MUST NOT change the hash ---

#[test]
fn layout_hash_background_does_not_change_hash() {
    let base = Style::new();
    let modified = Style::new().background(crate::api::Color::RED);
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_corner_radii_does_not_change_hash() {
    let base = Style::new();
    let modified = Style::new().corner_radius(Radius::Px(16.0));
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_border_color_does_not_change_hash() {
    let base = Style::new().border(1.0, crate::api::Color::RED);
    let modified = Style::new().border(1.0, crate::api::Color::BLUE);
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_border_width_changes_hash() {
    let none = Style::new();
    let uniform = Style::new().border(1.0, crate::api::Color::RED);
    let thicker = Style::new().border(2.0, crate::api::Color::RED);
    let left_only = Style::new().border_left(2.0, crate::api::Color::RED);
    assert_ne!(none.layout_hash(), uniform.layout_hash());
    assert_ne!(uniform.layout_hash(), thicker.layout_hash());
    assert_ne!(none.layout_hash(), left_only.layout_hash());
}

#[test]
fn layout_hash_box_sizing_changes_hash() {
    let border_box = Style::new().box_sizing(crate::api::BoxSizing::BorderBox);
    let content_box = Style::new().box_sizing(crate::api::BoxSizing::ContentBox);
    assert_ne!(border_box.layout_hash(), content_box.layout_hash());
}

#[test]
fn layout_hash_inline_material_border_width_changes_hash() {
    let a = Style::new().with_material(crate::Material::new().border(1.0, crate::api::Color::RED));
    let b = Style::new().with_material(crate::Material::new().border(2.0, crate::api::Color::RED));
    assert_ne!(a.layout_hash(), b.layout_hash());
}

#[test]
fn layout_hash_shadow_does_not_change_hash() {
    let base = Style::new();
    let modified = Style::new().shadow(8.0, crate::api::Color::BLACK, [2.0, 2.0]);
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_opacity_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.opacity = 0.5;
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_z_index_does_not_change_hash() {
    let base = Style::new();
    let modified = Style::new().z_index(10.0);
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_rotation_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.rotation = std::f32::consts::PI;
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_skew_does_not_change_hash() {
    let base = Style::new();
    let modified = Style::new().skew(0.3);
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_translation_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.translation = [10.0, 20.0];
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_text_color_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.text_color = Some(crate::api::Color::WHITE);
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_gradient_does_not_change_hash() {
    let base = Style::new();
    let modified = Style::new().gradient(crate::api::Color::RED, crate::api::Color::BLUE);
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_texture_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.effects_mut().texture = crate::api::TextureId(5);
    modified.effects_mut().texture_mix = 1.0;
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_cursor_does_not_change_hash() {
    let base = Style::new();
    let modified = Style::new().cursor(crate::api::CursorStyle::Pointer);
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_pointer_events_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.pointer_events = false;
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn hit_slop_builders_sanitize_and_preserve_hashes() {
    let base = Style::new();
    assert_eq!(base.hit_slop_insets(), [0.0; 4]);

    let uniform = Style::new().hit_slop(4.0);
    assert_eq!(uniform.hit_slop_insets(), [4.0, 4.0, 4.0, 4.0]);

    let vh = Style::new().hit_slop_vh(2.0, 3.5);
    assert_eq!(vh.hit_slop_insets(), [2.0, 3.5, 2.0, 3.5]);

    let edges = Style::new().hit_slop_edges(-1.0, f32::NAN, f32::INFINITY, 5.0);
    assert_eq!(edges.hit_slop_insets(), [0.0, 0.0, 0.0, 5.0]);

    // Hit slop is behavior-only: neither layout nor painted quads change.
    assert_eq!(base.layout_hash(), vh.layout_hash());
    assert_eq!(base.visual_hash(), vh.visual_hash());
}

#[test]
fn layout_hash_backdrop_blur_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.backdrop = true;
    modified.backdrop_blur = 20.0;
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_subtree_scale_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.subtree_scale = 2.0;
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_distortion_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.effects_mut().distortion = 0.5;
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_hdr_exposure_does_not_change_hash() {
    let base = Style::new();
    let modified = Style::new().hdr_content(true).exposure(2.0);
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_clip_shape_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.effects_mut().clip_shape = Some(crate::api::Shape::Ellipse);
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_outline_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.effects_mut().outline_width = 3.0;
    modified.effects_mut().outline_color = crate::api::Color::BLUE;
    modified.effects_mut().outline_offset = 2.0;
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_ripple_reveal_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.effects_mut().ripple_color = Some(crate::api::Color::WHITE);
    modified.effects_mut().reveal_color = Some(crate::api::Color::WHITE);
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_shape_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.effects_mut().shape = crate::api::Shape::Ellipse;
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

#[test]
fn layout_hash_inert_does_not_change_hash() {
    let base = Style::new();
    let mut modified = Style::new();
    modified.inert = true;
    assert_eq!(base.layout_hash(), modified.layout_hash());
}

// ==========================================================================
// Perspective camera (Style::perspective / perspective_origin)
// ==========================================================================

#[test]
fn perspective_defaults_off_with_centered_origin() {
    let style = Style::new();
    assert_eq!(style.perspective_val(), None);
    assert_eq!(style.perspective_origin_val(), [0.5, 0.5]);
}

#[test]
fn perspective_builder_clamps_degenerate_distance() {
    // A camera on (or behind) the picture plane has no meaningful
    // projection; the builder clamps to the 1px floor.
    assert_eq!(
        Style::new().perspective(800.0).perspective_val(),
        Some(800.0)
    );
    assert_eq!(Style::new().perspective(0.0).perspective_val(), Some(1.0));
    assert_eq!(Style::new().perspective(-5.0).perspective_val(), Some(1.0));
}

#[test]
fn perspective_changes_visual_hash_not_layout_hash() {
    let base = Style::new();
    let with_camera = Style::new().perspective(800.0);
    assert_ne!(base.visual_hash(), with_camera.visual_hash());
    assert_eq!(base.layout_hash(), with_camera.layout_hash());
}

#[test]
fn perspective_origin_changes_visual_hash_not_layout_hash() {
    let base = Style::new().perspective(800.0);
    let moved = Style::new().perspective(800.0).perspective_origin(0.5, 0.0);
    assert_ne!(base.visual_hash(), moved.visual_hash());
    assert_eq!(base.layout_hash(), moved.layout_hash());
}

#[test]
fn transform_origin_z_defaults_to_the_view_plane() {
    // Origin z is a length in px (CSS transform-origin z); the pivot sits
    // on the view's plane unless lifted explicitly.
    assert_eq!(Style::new().transform_origin_z_val(), 0.0);
}

#[test]
fn style_apply_override_rotation_3d_slerps() {
    use crate::api::Rotation3D;

    let base = Style::new();
    let so = StyleOverride::new().rotation_3d(Rotation3D::rotate_x(90.0));

    // t = 1: the override wins outright.
    let full = base.clone().apply_override(&so, 1.0);
    let full_q = full.rotation_3d_val().to_quaternion();
    let target_q = Rotation3D::rotate_x(90.0).to_quaternion();
    for (a, b) in full_q.iter().zip(target_q) {
        assert!((a - b).abs() < 1e-5, "t=1 should reach the target");
    }

    // t = 0.5: slerp from identity to rotate_x(90°) is rotate_x(45°).
    let half = base.apply_override(&so, 0.5);
    let half_q = half.rotation_3d_val().to_quaternion();
    let expect_q = Rotation3D::rotate_x(45.0).to_quaternion();
    for (a, b) in half_q.iter().zip(expect_q) {
        assert!(
            (a - b).abs() < 1e-5,
            "t=0.5 should be halfway: got {half_q:?}, expected {expect_q:?}"
        );
    }
}

// === Gradient Color Space Promotion Tests ===

#[test]
fn gradient_color_space_defaults_to_linear_and_never_promotes() {
    use crate::backend::gradients::ColorSpace;

    let style = Style::new().gradient(Color::BLACK, Color::WHITE);
    assert_eq!(style.gradient_color_space_val(), ColorSpace::LinearSrgb);
    assert!(
        style
            .promoted_simple_gradient(crate::backend::BlendSpace::Linear)
            .is_none()
    );

    // Explicitly selecting the default space is also a no-op.
    let explicit = style.gradient_color_space(ColorSpace::LinearSrgb);
    assert!(
        explicit
            .promoted_simple_gradient(crate::backend::BlendSpace::Linear)
            .is_none()
    );
}

#[test]
fn srgb_gradient_promotes_to_equivalent_two_stop_definition() {
    use crate::backend::gradients::{ColorSpace, GradientType};

    let style = Style::new()
        .gradient(Color::BLACK, Color::WHITE)
        .gradient_angle(std::f32::consts::FRAC_PI_2)
        .gradient_color_space(ColorSpace::Srgb);

    let def = style
        .promoted_simple_gradient(crate::backend::BlendSpace::Linear)
        .expect("non-default space must promote");

    assert_eq!(def.gradient_type, GradientType::Linear);
    assert_eq!(def.color_space, ColorSpace::Srgb);
    // Angle survives the degrees round-trip.
    assert!((def.params0[0] - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    // Stops carry the style colors at t = 0 and t = 1.
    let stops: Vec<_> = def.stops.iter().map(|s| (s.color, s.position)).collect();
    assert_eq!(stops, [(Color::BLACK, 0.0), (Color::WHITE, 1.0)]);
}

#[test]
fn conic_promotion_shifts_start_angle_a_quarter_turn() {
    use crate::backend::gradients::{ColorSpace, GradientType};

    // The simple conic path measures clockwise from 12 o'clock (-y); the
    // multi-stop sampler measures clockwise from +x. Equal rendering requires
    // start - PI/2.
    let style = Style::new()
        .conic_gradient(Color::RED, Color::BLUE)
        .gradient_angle(0.0)
        .gradient_color_space(ColorSpace::Oklab);

    let def = style
        .promoted_simple_gradient(crate::backend::BlendSpace::Linear)
        .expect("non-default space must promote");

    assert_eq!(def.gradient_type, GradientType::Conic);
    assert_eq!(def.color_space, ColorSpace::Oklab);
    // params0 = [center_x, center_y, start_angle, 0]
    assert_eq!(def.params0[0], 0.5);
    assert_eq!(def.params0[1], 0.5);
    assert!((def.params0[2] - (-std::f32::consts::FRAC_PI_2)).abs() < 1e-5);
}

#[test]
fn promotion_defers_to_advanced_and_inline_gradients() {
    use crate::backend::gradients::{ColorSpace, Gradient};

    // An advanced gradient id carries its own color space; never override it.
    let advanced = Style::new()
        .gradient(Color::BLACK, Color::WHITE)
        .gradient_color_space(ColorSpace::Srgb)
        .advanced_gradient(7);
    assert!(
        advanced
            .promoted_simple_gradient(crate::backend::BlendSpace::Linear)
            .is_none()
    );

    // Same for an inline definition.
    let inline = Style::new()
        .gradient(Color::BLACK, Color::WHITE)
        .gradient_color_space(ColorSpace::Srgb)
        .inline_gradient(
            Gradient::linear(0.0)
                .stop(Color::RED, 0.0)
                .stop(Color::BLUE, 1.0)
                .build(),
        );
    assert!(
        inline
            .promoted_simple_gradient(crate::backend::BlendSpace::Linear)
            .is_none()
    );

    // And a disabled gradient promotes nothing.
    let disabled = Style::new().gradient_color_space(ColorSpace::Srgb);
    assert!(
        disabled
            .promoted_simple_gradient(crate::backend::BlendSpace::Linear)
            .is_none()
    );
}

#[test]
fn gradient_color_space_changes_visual_hash() {
    use crate::backend::gradients::ColorSpace;

    let base = Style::new().gradient(Color::BLACK, Color::WHITE);
    let srgb = base.clone().gradient_color_space(ColorSpace::Srgb);
    assert_ne!(base.visual_hash(), srgb.visual_hash());
}

/// What places a view changes its visual hash and leaves its paint hash;
/// what it looks like changes both.
#[test]
fn paint_hash_leaves_out_what_only_places_a_view() {
    let base = Style::new()
        .background(Color::WHITE)
        .corner_radius(Radius::Px(4.0));
    for placed in [
        base.clone().left(120.0),
        base.clone().width(80.0).margin_top(6.0),
        base.clone().padding_left(Space::Px(12.0)),
        base.clone().translation(3.0, 5.0),
    ] {
        assert_ne!(base.visual_hash(), placed.visual_hash());
        assert_eq!(base.paint_hash(), placed.paint_hash());
    }
    for painted in [
        base.clone().background(Color::BLACK),
        base.clone().rotate(0.5),
        base.clone().opacity(0.5),
    ] {
        assert_ne!(base.paint_hash(), painted.paint_hash());
    }
}

#[test]
fn default_gradient_space_follows_gamma_compositing() {
    use crate::backend::BlendSpace;
    use crate::backend::gradients::ColorSpace;

    // Browsers interpolate default gradients on encoded values: under gamma
    // compositing an unset gradient space promotes as Srgb.
    let style = Style::new().gradient(Color::BLACK, Color::WHITE);
    let def = style
        .promoted_simple_gradient(BlendSpace::Srgb)
        .expect("default space must follow gamma compositing");
    assert_eq!(def.color_space, ColorSpace::Srgb);

    // Explicit spaces are authored decisions and stay put.
    let oklab = Style::new()
        .gradient(Color::BLACK, Color::WHITE)
        .gradient_color_space(ColorSpace::Oklab);
    let def = oklab
        .promoted_simple_gradient(BlendSpace::Srgb)
        .expect("explicit space still promotes");
    assert_eq!(def.color_space, ColorSpace::Oklab);
}

// === Grid Tests ===

mod grid {
    use super::*;
    use crate::api::design::Space;
    use crate::api::style::{
        Display, GridAutoFlow, GridPlacement, GridTrack, RepeatCount, TrackBound,
    };

    #[test]
    fn default_display_is_flex() {
        assert_eq!(Style::new().display, Display::Flex);
        assert_eq!(Style::default().display, Display::Flex);
    }

    #[test]
    fn new_and_default_agree_on_grid_fields() {
        let new = Style::new();
        let default = Style::default();
        assert_eq!(new.display, default.display);
        assert_eq!(new.row_gap_step(), default.row_gap_step());
        assert_eq!(new.column_gap_step(), default.column_gap_step());
        assert_eq!(new.grid_template_columns(), default.grid_template_columns());
        assert_eq!(new.grid_template_rows(), default.grid_template_rows());
        assert_eq!(new.grid_auto_rows_tracks(), default.grid_auto_rows_tracks());
        assert_eq!(
            new.grid_auto_columns_tracks(),
            default.grid_auto_columns_tracks()
        );
        assert_eq!(new.grid_auto_flow_value(), default.grid_auto_flow_value());
        assert_eq!(new.grid_column_placement(), default.grid_column_placement());
        assert_eq!(new.grid_row_placement(), default.grid_row_placement());
    }

    #[test]
    fn container_builders_promote_display_to_grid() {
        assert_eq!(Style::new().grid().display, Display::Grid);
        assert_eq!(
            Style::new().grid_columns([GridTrack::Fr(1.0)]).display,
            Display::Grid
        );
        assert_eq!(
            Style::new().grid_rows([GridTrack::Px(40.0)]).display,
            Display::Grid
        );
        assert_eq!(
            Style::new().grid_auto_rows([GridTrack::Px(40.0)]).display,
            Display::Grid
        );
        assert_eq!(
            Style::new().grid_auto_columns([GridTrack::Auto]).display,
            Display::Grid
        );
        assert_eq!(
            Style::new().grid_auto_flow(GridAutoFlow::Column).display,
            Display::Grid
        );
    }

    #[test]
    fn placement_builders_do_not_promote_display() {
        // The parent decides the layout algorithm; a child declaring its
        // placement must not turn itself into a grid container.
        assert_eq!(
            Style::new().grid_column(GridPlacement::Span(2)).display,
            Display::Flex
        );
        assert_eq!(Style::new().grid_row_span(2).display, Display::Flex);
        assert_eq!(Style::new().grid_column_span(3).display, Display::Flex);
    }

    #[test]
    fn span_builders_set_placement() {
        let style = Style::new().grid_column_span(2).grid_row_span(3);
        assert_eq!(style.grid_column_placement(), GridPlacement::Span(2));
        assert_eq!(style.grid_row_placement(), GridPlacement::Span(3));
    }

    #[test]
    fn gap_builders_set_overrides() {
        let style = Style::new().gap(Space::Px(16.0)).row_gap(Space::Px(24.0));
        assert_eq!(style.gap_px(), 16.0);
        assert_eq!(style.row_gap_px(), 24.0);
        assert_eq!(style.column_gap_step(), None);
    }

    #[test]
    fn layout_hash_covers_display() {
        assert_ne!(
            Style::new().layout_hash(),
            Style::new().grid().layout_hash()
        );
    }

    #[test]
    fn layout_hash_covers_template_tracks() {
        let base = Style::new().grid_columns([GridTrack::Px(280.0)]);
        let changed = Style::new().grid_columns([GridTrack::Px(320.0)]);
        assert_ne!(base.layout_hash(), changed.layout_hash());
    }

    #[test]
    fn layout_hash_covers_repeat_count() {
        let fill = Style::new().grid_columns([GridTrack::repeat(
            RepeatCount::AutoFill,
            vec![GridTrack::minmax(
                TrackBound::Px(280.0),
                TrackBound::Fr(1.0),
            )],
        )]);
        let fit = Style::new().grid_columns([GridTrack::repeat(
            RepeatCount::AutoFit,
            vec![GridTrack::minmax(
                TrackBound::Px(280.0),
                TrackBound::Fr(1.0),
            )],
        )]);
        assert_ne!(fill.layout_hash(), fit.layout_hash());
    }

    #[test]
    fn layout_hash_covers_placement_and_flow_and_gaps() {
        let base = Style::new();
        assert_ne!(
            base.layout_hash(),
            Style::new().grid_column_span(2).layout_hash()
        );
        assert_ne!(
            base.layout_hash(),
            Style::new().grid_row(GridPlacement::Line(2)).layout_hash()
        );
        assert_ne!(
            base.layout_hash(),
            Style::new()
                .grid_auto_flow(GridAutoFlow::Column)
                .layout_hash()
        );
        assert_ne!(
            base.layout_hash(),
            Style::new().row_gap(Space::Px(12.0)).layout_hash()
        );
        assert_ne!(
            base.layout_hash(),
            Style::new().column_gap(Space::Px(12.0)).layout_hash()
        );
    }

    #[test]
    fn layout_hash_identical_grid_styles_agree() {
        let make = || {
            Style::new()
                .grid_columns([GridTrack::repeat(
                    RepeatCount::AutoFill,
                    vec![GridTrack::minmax(
                        TrackBound::Px(280.0),
                        TrackBound::Fr(1.0),
                    )],
                )])
                .grid_auto_rows([GridTrack::Px(180.0)])
                .gap(Space::Px(16.0))
        };
        assert_eq!(make().layout_hash(), make().layout_hash());
        assert_eq!(make().visual_hash(), make().visual_hash());
    }

    #[test]
    fn visual_hash_covers_grid_fields() {
        // visual_hash is a superset of layout_hash; a template change must
        // invalidate cached scene fragments.
        let base = Style::new();
        assert_ne!(
            base.visual_hash(),
            Style::new()
                .grid_columns([GridTrack::Fr(1.0)])
                .visual_hash()
        );
        assert_ne!(
            base.visual_hash(),
            Style::new().row_gap(Space::Px(12.0)).visual_hash()
        );
        assert_ne!(
            base.visual_hash(),
            Style::new().grid_column_span(2).visual_hash()
        );
    }
}

mod lerp_shadows {
    use crate::api::Color;
    use crate::api::style::style::lerp_shadows;
    use crate::backend::materials::Shadow;

    fn shadow(blur: f32, alpha: f32) -> Shadow {
        Shadow {
            offset: [0.0, 4.0],
            blur,
            spread: 0.0,
            color: Color::BLACK.with_alpha(alpha),
            inset: false,
        }
    }

    /// A shadow present on one side only fades by alpha instead of popping
    /// in at the midpoint: the pairing is positional, and the missing entry
    /// is a transparent copy of its counterpart.
    #[test]
    fn differing_counts_fade_the_extra_shadow() {
        let resting = [shadow(4.0, 0.3)];
        let focused = [shadow(4.0, 0.3), shadow(12.0, 0.8)];

        let mid = lerp_shadows(&resting, &focused, 0.5);
        assert_eq!(mid.len(), 2);
        assert_eq!(mid[0], resting[0]);
        assert_eq!(mid[1].blur, 12.0, "geometry comes from the only real entry");
        assert!(
            (mid[1].color.alpha() - 0.4).abs() < 1e-6,
            "alpha halfway to 0.8"
        );

        let quarter = lerp_shadows(&focused, &resting, 0.25);
        assert!(
            (quarter[1].color.alpha() - 0.6).abs() < 1e-6,
            "fades out the other way"
        );
    }

    #[test]
    fn endpoints_reproduce_the_inputs() {
        let from = [shadow(4.0, 0.3)];
        let to = [shadow(4.0, 0.3), shadow(12.0, 0.8)];
        let at_start = lerp_shadows(&from, &to, 0.0);
        assert_eq!(at_start[0], from[0]);
        assert_eq!(
            at_start[1].color.alpha(),
            0.0,
            "the extra shadow starts invisible"
        );
        assert_eq!(lerp_shadows(&from, &to, 1.0), to.to_vec());
        assert_eq!(lerp_shadows(&to, &from, 1.0)[0], from[0]);
        assert_eq!(lerp_shadows(&to, &from, 1.0)[1].color.alpha(), 0.0);
    }
}

// === Paint Predicate Tests ===

#[test]
fn empty_style_paints_nothing() {
    assert!(!Style::new().paints());
    assert!(!Style::new().width(100.0).height(100.0).paints());
}

#[test]
fn backdrop_alone_paints() {
    assert!(Style::new().backdrop(8.0).paints());
    assert!(
        Style::new()
            .backdrop(8.0)
            .backdrop_ramp(crate::api::BlurRamp::vertical())
            .paints()
    );
}

#[test]
fn image_texture_alone_paints() {
    let style = Style::new().texture(TextureId(3), 1.0);
    assert!(style.shows_texture());
    assert!(style.paints(), "an image view with no background must draw");

    let muted = Style::new().texture(TextureId(3), 0.0);
    assert!(!muted.shows_texture());
    assert!(!muted.paints());
    assert!(!Style::new().texture(TextureId::NONE, 1.0).paints());
}

#[test]
fn background_border_and_gradient_paint() {
    assert!(Style::new().background(Color::RED).paints());
    assert!(!Style::new().background(Color::TRANSPARENT).paints());
    assert!(Style::new().border(1.0, Color::RED).paints());
    assert!(Style::new().gradient(Color::RED, Color::BLUE).paints());
}

#[test]
fn default_style_boxed_substructs_stay_none_and_hash_canonically() {
    // A fresh Style must not allocate any cold boxed sub-structs.
    let fresh = Style::new();
    assert!(fresh.grid_style().is_none());
    assert!(fresh.borders().is_none());
    assert!(fresh.effects().is_none());

    // Allocating cold sub-structs and leaving them at their defaults must
    // produce identical layout_hash, visual_hash, and paint_hash so canonical
    // caching never spuriously invalidates on default-valued boxes.
    let mut touched = Style::new();
    let _ = touched.grid_style_mut();
    let _ = touched.borders_mut();
    let _ = touched.effects_mut();
    assert_eq!(fresh.layout_hash(), touched.layout_hash());
    assert_eq!(fresh.visual_hash(), touched.visual_hash());
    assert_eq!(fresh.paint_hash(), touched.paint_hash());
}

// ==================== RTL & Logical Properties Tests ====================

#[test]
fn logical_margin_resolution_ltr_and_rtl() {
    let s = Style::new()
        .margin_block_start(4.0)
        .margin_block_end(8.0)
        .margin_inline_start(12.0)
        .margin_inline_end(20.0);
    assert_eq!(
        s.margin_px_for(ResolvedDirection::Ltr),
        [4.0, 20.0, 8.0, 12.0]
    );
    assert_eq!(
        s.margin_px_for(ResolvedDirection::Rtl),
        [4.0, 12.0, 8.0, 20.0]
    );

    // Symmetric shorthand + single logical override keeps the untouched side on
    // the opposite logical edge.
    let base_plus_start = Style::new().margin(6.0).margin_inline_start(18.0);
    assert_eq!(
        base_plus_start.margin_px_for(ResolvedDirection::Ltr),
        [6.0, 6.0, 6.0, 18.0]
    );
    assert_eq!(
        base_plus_start.margin_px_for(ResolvedDirection::Rtl),
        [6.0, 18.0, 6.0, 6.0]
    );

    // Physical setters stay invariant in RTL.
    let phys = Style::new().margin(6.0).margin_left(18.0);
    assert_eq!(
        phys.margin_px_for(ResolvedDirection::Ltr),
        [6.0, 6.0, 6.0, 18.0]
    );
    assert_eq!(
        phys.margin_px_for(ResolvedDirection::Rtl),
        [6.0, 6.0, 6.0, 18.0]
    );

    // Mixed physical + logical collapsing to the same physical edge in RTL:
    // the later setter wins.
    let mixed = Style::new().margin_left(5.0).margin_inline_end(15.0);
    assert_eq!(
        mixed.margin_px_for(ResolvedDirection::Ltr),
        [0.0, 15.0, 0.0, 5.0]
    );
    assert_eq!(
        mixed.margin_px_for(ResolvedDirection::Rtl),
        [0.0, 0.0, 0.0, 15.0]
    );

    // `margin_inline` and `margin_block` are symmetric across directions.
    let sym = Style::new().margin_inline(10.0).margin_block(3.0);
    assert_eq!(
        sym.margin_px_for(ResolvedDirection::Ltr),
        [3.0, 10.0, 3.0, 10.0]
    );
    assert_eq!(
        sym.margin_px_for(ResolvedDirection::Rtl),
        [3.0, 10.0, 3.0, 10.0]
    );
}

#[test]
fn logical_padding_resolution_ltr_and_rtl() {
    let s = Style::new()
        .padding_block_start(Space::Px(2.0))
        .padding_block_end(Space::Px(4.0))
        .padding_inline_start(Space::Px(10.0))
        .padding_inline_end(Space::Px(24.0));
    assert_eq!(
        s.padding_px_for(ResolvedDirection::Ltr),
        [2.0, 24.0, 4.0, 10.0]
    );
    assert_eq!(
        s.padding_px_for(ResolvedDirection::Rtl),
        [2.0, 10.0, 4.0, 24.0]
    );

    // Design tokens still resolve through logical slots.
    let mut tokenized = Style::new()
        .padding(Space::Sm)
        .padding_inline_start(Space::Lg);
    let compact = crate::api::design::DesignTokens {
        density: crate::api::design::Density {
            scale: 0.5,
            ..crate::api::design::Density::default()
        },
        ..crate::api::design::DesignTokens::default()
    };
    tokenized.resolve_design_tokens(&compact);
    let sm = compact.space(Space::Sm);
    let lg = compact.space(Space::Lg);
    assert_eq!(
        tokenized.padding_px_for(ResolvedDirection::Ltr),
        [sm, sm, sm, lg]
    );
    assert_eq!(
        tokenized.padding_px_for(ResolvedDirection::Rtl),
        [sm, lg, sm, sm]
    );

    // Physical padding stays invariant in RTL.
    let phys = Style::new().padding_left(Space::Px(14.0));
    assert_eq!(
        phys.padding_px_for(ResolvedDirection::Rtl),
        [0.0, 0.0, 0.0, 14.0]
    );
}

#[test]
fn logical_insets_resolution_and_cascade_precedence() {
    let s = Style::new()
        .inset_block_start(4.0)
        .inset_block_end_percent(10.0)
        .inset_inline_start(12.0)
        .inset_inline_end_percent(25.0);
    assert_eq!(
        s.insets_for(ResolvedDirection::Ltr),
        [
            Dimension::Px(4.0),
            Dimension::Percent(25.0),
            Dimension::Percent(10.0),
            Dimension::Px(12.0),
        ]
    );
    assert_eq!(
        s.insets_for(ResolvedDirection::Rtl),
        [
            Dimension::Px(4.0),
            Dimension::Px(12.0),
            Dimension::Percent(10.0),
            Dimension::Percent(25.0),
        ]
    );

    // Mixing physical `left` and logical `inline_start`:
    // In LTR both target physical left (later wins); in RTL they target
    // opposite physical sides so both apply simultaneously.
    let mixed = Style::new().inset_inline_start(12.0).left(30.0);
    assert_eq!(
        mixed.insets_for(ResolvedDirection::Ltr),
        [
            Dimension::Auto,
            Dimension::Auto,
            Dimension::Auto,
            Dimension::Px(30.0)
        ]
    );
    assert_eq!(
        mixed.insets_for(ResolvedDirection::Rtl),
        [
            Dimension::Auto,
            Dimension::Px(12.0),
            Dimension::Auto,
            Dimension::Px(30.0)
        ]
    );

    // Physical `left` stays physical left under RTL.
    let phys = Style::new().left(8.0);
    assert_eq!(
        phys.insets_for(ResolvedDirection::Rtl),
        [
            Dimension::Auto,
            Dimension::Auto,
            Dimension::Auto,
            Dimension::Px(8.0)
        ]
    );
}

#[test]
fn logical_borders_resolution_paints_and_cascade_precedence() {
    let s = Style::new().border_inline_start(3.0, Color::RED);
    assert!(s.has_visible_border());
    assert!(s.paints(), "a view with only a logical border must paint");
    assert_eq!(
        s.border_edges_for(ResolvedDirection::Ltr),
        [None, None, None, Some((3.0, Color::RED))]
    );
    assert_eq!(
        s.border_edges_for(ResolvedDirection::Rtl),
        [None, Some((3.0, Color::RED)), None, None]
    );
    assert_eq!(
        s.border_widths_for(ResolvedDirection::Ltr),
        [0.0, 0.0, 0.0, 3.0]
    );
    assert_eq!(
        s.border_widths_for(ResolvedDirection::Rtl),
        [0.0, 3.0, 0.0, 0.0]
    );

    // Uniform border followed by logical accent overrides inline-start only.
    let accented = Style::new()
        .border(1.0, Color::BLUE)
        .border_inline_start(4.0, Color::RED);
    assert_eq!(
        accented.border_widths_for(ResolvedDirection::Ltr),
        [1.0, 1.0, 1.0, 4.0]
    );
    assert_eq!(
        accented.border_widths_for(ResolvedDirection::Rtl),
        [1.0, 4.0, 1.0, 1.0]
    );

    // Logical border followed by uniform border lets uniform border win.
    let reset = Style::new()
        .border_inline_start(4.0, Color::RED)
        .border(1.0, Color::BLUE);
    assert_eq!(
        reset.border_edges_for(ResolvedDirection::Rtl),
        [Some((1.0, Color::BLUE)); 4]
    );
}

#[test]
fn logical_corner_radii_resolution_and_override() {
    let s = Style::new().corner_radii_logical(
        Radius::Px(2.0),
        Radius::Px(6.0),
        Radius::Px(10.0),
        Radius::Px(14.0),
    );
    assert_eq!(
        s.corner_radii_px_for(ResolvedDirection::Ltr),
        [2.0, 6.0, 10.0, 14.0]
    );
    assert_eq!(
        s.corner_radii_px_for(ResolvedDirection::Rtl),
        [6.0, 2.0, 14.0, 10.0]
    );

    // Physical corner_radii stays invariant in RTL.
    let phys = Style::new().corner_radii([
        Radius::Px(2.0),
        Radius::Px(6.0),
        Radius::Px(10.0),
        Radius::Px(14.0),
    ]);
    assert_eq!(
        phys.corner_radii_px_for(ResolvedDirection::Rtl),
        [2.0, 6.0, 10.0, 14.0]
    );

    // StyleOverride logical corner radii interpolate against resolved RTL corners.
    let over = StyleOverride::new().corner_radii_logical(
        Radius::Px(10.0),
        Radius::Px(20.0),
        Radius::Px(30.0),
        Radius::Px(40.0),
    );
    let applied = s.apply_override_for(&over, 1.0, ResolvedDirection::Rtl);
    assert_eq!(applied.corner_radii_px(), [20.0, 10.0, 40.0, 30.0]);
}

#[test]
fn direction_auto_first_strong_character_detection() {
    // Strong RTL scripts (Arabic, Hebrew)
    assert_eq!(
        Direction::Auto.resolve(ResolvedDirection::Ltr, Some("مرحبا بالعالم")),
        ResolvedDirection::Rtl
    );
    assert_eq!(
        Direction::Auto.resolve(ResolvedDirection::Ltr, Some("שלום עולם")),
        ResolvedDirection::Rtl
    );
    // Leading digits/punctuation skipped until first strong character
    assert_eq!(
        Direction::Auto.resolve(ResolvedDirection::Ltr, Some("123 - مرحبا")),
        ResolvedDirection::Rtl
    );
    assert_eq!(
        Direction::Auto.resolve(ResolvedDirection::Rtl, Some("42 items")),
        ResolvedDirection::Ltr
    );
    // Pure neutrals/digits/empty fall back to inherited direction
    assert_eq!(
        Direction::Auto.resolve(ResolvedDirection::Rtl, Some("12345 !?")),
        ResolvedDirection::Rtl
    );
    assert_eq!(
        Direction::Auto.resolve(ResolvedDirection::Ltr, Some("")),
        ResolvedDirection::Ltr
    );
    assert_eq!(
        Direction::Auto.resolve(ResolvedDirection::Rtl, None),
        ResolvedDirection::Rtl
    );
    // Directional isolates (LRI..PDI) are skipped per UAX #9 P2
    assert_eq!(
        Direction::Auto.resolve(ResolvedDirection::Ltr, Some("\u{2066}Hello\u{2069} مرحبا")),
        ResolvedDirection::Rtl
    );
    assert_eq!(
        Direction::Auto.resolve(ResolvedDirection::Rtl, Some("\u{2067}مرحبا\u{2069} Hello")),
        ResolvedDirection::Ltr
    );
}

#[test]
fn logical_edge_hashes_separate_layout_and_paint() {
    let base = Style::new();
    let rtl = Style::new().direction(Direction::Rtl);
    assert_ne!(base.layout_hash(), rtl.layout_hash());
    assert_ne!(base.visual_hash(), rtl.visual_hash());

    // Logical vs physical padding with identical LTR values must hash distinctly
    // so switching between them invalidates layout.
    let pad_phys = Style::new().padding_left(Space::Px(12.0));
    let pad_log = Style::new().padding_inline_start(Space::Px(12.0));
    assert_ne!(pad_phys.layout_hash(), pad_log.layout_hash());

    // Logical corner radii affect paint/visual hash only, not layout hash.
    let cr_phys = Style::new().corner_radii([
        Radius::Px(8.0),
        Radius::Px(0.0),
        Radius::Px(0.0),
        Radius::Px(0.0),
    ]);
    let cr_log = Style::new().corner_radii_logical(
        Radius::Px(8.0),
        Radius::Px(0.0),
        Radius::Px(0.0),
        Radius::Px(0.0),
    );
    assert_eq!(cr_phys.layout_hash(), cr_log.layout_hash());
    assert_ne!(cr_phys.paint_hash(), cr_log.paint_hash());
    assert_ne!(cr_phys.visual_hash(), cr_log.visual_hash());
}

#[test]
fn standalone_quad_resolves_logical_borders_and_corners() {
    let quad = crate::api::Quad::new()
        .at(0.0, 0.0)
        .size(100.0, 40.0)
        .with_style(
            Style::new()
                .direction(Direction::Rtl)
                .border_inline_start(4.0, Color::RED)
                .corner_radii_logical(
                    Radius::Px(2.0),
                    Radius::Px(6.0),
                    Radius::Px(10.0),
                    Radius::Px(14.0),
                ),
        );
    let mat = quad.to_material().build().expect("valid material");
    assert_eq!(mat.border_widths, [0.0, 4.0, 0.0, 0.0]);
    let inst = quad.to_instance_for_test();
    assert_eq!(inst.radii, [6.0, 2.0, 14.0, 10.0]);
}
