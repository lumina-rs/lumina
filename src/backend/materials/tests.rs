//! Unit tests for materials, WGSL layout, presets, and `MaterialCache`.

use super::*;

#[test]
fn test_default_material_is_empty() {
    let mat = QuadMaterial::DEFAULT;
    assert!(mat.is_empty());
}

// Helper colors for tests
const RED: Color = Color::linear(1.0, 0.0, 0.0, 1.0);
const BLUE: Color = Color::linear(0.0, 0.0, 1.0, 1.0);

/// Every variant × scheme's fitted constants survive the trip through
/// `QuadMaterial` and back into a `BackdropConfig`.
#[test]
fn glass_fits_round_trip_through_quad_material() {
    use crate::compositor::BackdropConfig;
    for variant in [
        GlassVariant::Regular,
        GlassVariant::Clear,
        GlassVariant::Menu,
        GlassVariant::Tooltip,
    ] {
        for scheme in [ColorScheme::Light, ColorScheme::Dark] {
            let fit = GlassFit::of(variant, scheme);
            let material = Material::glass(variant, scheme);
            let quad = *material.quad();
            let cfg = BackdropConfig::from_material(&quad);
            let label = format!("{variant:?}/{scheme:?}");
            assert_eq!(cfg.blur_radius, fit.blur_radius, "{label}");
            assert_eq!(cfg.vibrancy, fit.vibrancy, "{label}");
            assert_eq!(cfg.brightness, fit.brightness, "{label}");
            assert_eq!(cfg.effect_strength, fit.effect_strength, "{label}");
            assert_eq!(cfg.glass_fill_color.alpha(), fit.fill_alpha, "{label}");
            assert_eq!(
                cfg.filter_space,
                crate::backend::BlendSpace::Srgb,
                "{label}"
            );
            assert_eq!(quad.corner_smoothing, 0.0, "{label}");
            let rim = fit.rim.map_or(0.0, |r| r.width);
            assert_eq!(cfg.rim_width, rim, "{label}");
            assert_eq!(
                cfg.rim_brightness,
                fit.rim.map_or(0.0, |r| r.brightness),
                "{label}"
            );
            assert_eq!(
                quad.border_widths, [0.0; 4],
                "{label} draws its rim in the colour stage"
            );
            assert_eq!(
                cfg.displacement_edge_pull,
                fit.edge_band.map_or(0.0, |b| b.0),
                "{label}"
            );
            assert_eq!(
                material.shadows().len(),
                usize::from(fit.halo.is_some()),
                "{label}: a halo is its only shadow"
            );
        }
    }
}

#[test]
fn test_material_builder_border() {
    let mat = Material::new().border(2.0, RED).build().unwrap();

    assert_eq!(mat.border_widths, [2.0; 4]);
    let expected: [f32; 4] = RED.into();
    assert_eq!(mat.border_color_top, expected);
    assert_eq!(mat.border_color_right, expected);
    assert_eq!(mat.border_color_bottom, expected);
    assert_eq!(mat.border_color_left, expected);
    assert!(!mat.is_empty());
}

#[test]
fn test_material_builder_shadow() {
    let mat = Material::new().shadow(10.0, Color::BLACK.with_alpha(0.5), [4.0, 4.0]);

    assert_eq!(mat.shadows().len(), 1);
    assert_eq!(mat.shadows()[0].blur, 10.0);
    assert_eq!(mat.shadows()[0].offset, [4.0, 4.0]);
    assert!(!mat.shadows()[0].inset);
}

/// A shadowed material's quad fields are readable in place, so a value
/// read off a material round-trips without stripping its shadows.
#[test]
fn quad_reads_a_shadowed_material_without_building() {
    let shadowed =
        Material::new()
            .border(2.0, RED)
            .shadow(10.0, Color::BLACK.with_alpha(0.5), [4.0, 4.0]);
    let unshadowed = Material::new().border(2.0, RED).build().expect("builds");
    assert_eq!(shadowed.quad().border_widths, unshadowed.border_widths);
    assert_eq!(
        shadowed.quad().border_color_top,
        unshadowed.border_color_top
    );
    assert_eq!(shadowed.shadows().len(), 1);
}

#[test]
fn build_rejects_shadowed_material_instead_of_dropping_it() {
    // A shadowless material builds fine.
    assert!(Material::new().border(2.0, RED).build().is_ok());

    // A material carrying box-shadows cannot be built directly —
    // QuadMaterial has no shadow representation, so build() must surface the
    // error rather than silently returning a shadowless QuadMaterial (the
    // release-mode data-loss footgun this guards against).
    let shadowed = Material::new().shadow(10.0, Color::BLACK.with_alpha(0.5), [4.0, 4.0]);
    assert!(matches!(
        shadowed.build(),
        Err(MaterialError::ShadowsRequireCache)
    ));

    // box_shadow (multi-shadow) is rejected the same way.
    let boxed = Material::new().box_shadow(vec![Shadow {
        offset: [0.0, 4.0],
        blur: 8.0,
        spread: 0.0,
        color: Color::BLACK.with_alpha(0.3),
        inset: false,
    }]);
    assert!(boxed.build().is_err());
}

#[test]
fn shadow_to_instance_maps_blur_to_sigma() {
    let s = Shadow {
        offset: [1.0, 2.0],
        blur: 8.0,
        spread: 3.0,
        color: Color::BLACK,
        inset: true,
    };
    let inst = s.to_instance();
    assert_eq!(inst.sigma, 4.0); // σ = blur / 2 (browser convention)
    assert_eq!(inst.spread, 3.0);
    assert_eq!(inst.offset_x, 1.0);
    assert_eq!(inst.offset_y, 2.0);
    assert_eq!(inst.inset, 1);
    // Padding is zeroed so a shadow list hashes deterministically.
    assert_eq!([inst._pad0, inst._pad1, inst._pad2], [0, 0, 0]);
}

#[test]
fn test_material_builder_gradient() {
    let mat = Material::new().gradient(RED, BLUE, 90.0).build().unwrap();

    let expected_start: [f32; 4] = RED.into();
    let expected_end: [f32; 4] = BLUE.into();
    assert_eq!(mat.gradient_start, expected_start);
    assert_eq!(mat.gradient_end, expected_end);
    assert!((mat.gradient_angle - std::f32::consts::FRAC_PI_2).abs() < 0.001);
    assert!(!mat.is_empty());
}

#[test]
fn test_material_builder_backdrop_blur() {
    let mat = Material::new()
        .backdrop_blur(
            crate::compositor::BackdropConfig::default()
                .blur_radius(24.0)
                .vibrancy(1.2)
                .effect_strength(0.8),
        )
        .build()
        .unwrap();

    assert_eq!(mat.backdrop_blur_enabled, 1);
    assert_eq!(mat.backdrop_vibrancy, 1.2);
    assert_eq!(mat.backdrop_blur_radius, 24.0);
    assert_eq!(mat.backdrop_effect[0], 0.8);
    assert_ne!(mat.backdrop_flags & backdrop_flags::EFFECT_STRENGTH_SET, 0);
    assert!(!mat.is_empty());
}

#[test]
fn test_material_builder_composable() {
    // QuadMaterial-backed effects compose into one built material.
    let mat = Material::new()
        .border(1.0, Color::WHITE)
        .gradient(RED, BLUE, 45.0)
        .backdrop_blur(crate::compositor::BackdropConfig::default().effect_strength(0.5))
        .skew(0.1, 0.0)
        .distortion(0.05)
        .build()
        .unwrap();

    assert_eq!(mat.border_widths, [1.0; 4]);
    assert_eq!(mat.backdrop_blur_enabled, 1);
    assert_eq!(mat.skew, [0.1, 0.0]);
    assert_eq!(mat.distortion, 0.05);

    // Shadows compose on the builder too (interned separately by the cache).
    let shadowed = Material::new()
        .border(1.0, Color::WHITE)
        .shadow(10.0, Color::BLACK, [0.0, 4.0]);
    assert_eq!(shadowed.shadows().len(), 1);
    assert_eq!(shadowed.shadows()[0].blur, 10.0);
}

#[test]
fn test_material_content_hash_same() {
    let mat1 = Material::new().border(2.0, RED).build().unwrap();
    let mat2 = Material::new().border(2.0, RED).build().unwrap();

    assert_eq!(mat1.content_hash(), mat2.content_hash());
}

#[test]
fn content_hash_sees_the_rim() {
    use crate::compositor::BackdropConfig;
    let rim = |width: f32, alpha: f32, brightness: f32| {
        Material::new()
            .backdrop_blur(BackdropConfig::default().rim(
                width,
                Color::WHITE.with_alpha(alpha),
                brightness,
            ))
            .build()
            .expect("builds")
            .content_hash()
    };
    assert_ne!(rim(1.0, 0.5, 0.1), rim(0.5, 0.5, 0.1));
    assert_ne!(rim(1.0, 0.5, 0.1), rim(1.0, 0.6, 0.1));
    assert_ne!(rim(1.0, 0.5, 0.1), rim(1.0, 0.5, 0.2));
}

#[test]
fn content_hash_sees_the_edge_band() {
    use crate::compositor::BackdropConfig;
    let a = Material::new()
        .backdrop_blur(BackdropConfig::default().edge_band(40.0, 8.0))
        .build()
        .expect("builds");
    let b = Material::new()
        .backdrop_blur(BackdropConfig::default().edge_band(32.0, 4.0))
        .build()
        .expect("builds");
    assert_ne!(a.content_hash(), b.content_hash());
}

#[test]
fn test_material_content_hash_different() {
    let mat1 = Material::new().border(2.0, RED).build().unwrap();
    let mat2 = Material::new().border(3.0, RED).build().unwrap();

    assert_ne!(mat1.content_hash(), mat2.content_hash());
}

#[test]
fn test_quad_material_size_alignment() {
    // Ensure proper GPU alignment (should be multiple of 16 bytes)
    let size = std::mem::size_of::<QuadMaterial>();
    // Print size for verification (visible in test output with --nocapture)
    println!("QuadMaterial size: {size} bytes");
    assert_eq!(
        size % 16,
        0,
        "QuadMaterial size {size} is not 16-byte aligned"
    );
    // Field-by-field breakdown: QUAD_MATERIAL_WGSL_SIZE.
    assert_eq!(size, 688, "QuadMaterial size changed unexpectedly");
    // Also verify compile-time constant matches
    assert_eq!(size, super::QUAD_MATERIAL_WGSL_SIZE);
}

/// Verifies field offsets match the WGSL struct layout in sdf.wgsl.
///
/// These offsets are computed from the WGSL struct definition:
/// - Each row is 16 bytes (aligned to vec4)
/// - Fields are packed to fill each row
///
/// If any of these assertions fail, the shader will read incorrect data.
#[test]
fn test_quad_material_field_offsets() {
    use std::mem::offset_of;

    // Row 0: border_widths [top, right, bottom, left] (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, border_widths), 0);

    // Row 1: border_gradient_id + _pad0 (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, border_gradient_id), 16);
    assert_eq!(offset_of!(QuadMaterial, _pad0), 20);

    // Rows 2-5: per-edge border colors (64 bytes)
    assert_eq!(offset_of!(QuadMaterial, border_color_top), 32);
    assert_eq!(offset_of!(QuadMaterial, border_color_right), 48);
    assert_eq!(offset_of!(QuadMaterial, border_color_bottom), 64);
    assert_eq!(offset_of!(QuadMaterial, border_color_left), 80);

    // Row 6: shadow range — shadow_offset + shadow_count + _pad1 (16 bytes).
    assert_eq!(offset_of!(QuadMaterial, shadow_offset), 96);
    assert_eq!(offset_of!(QuadMaterial, shadow_count), 100);
    assert_eq!(offset_of!(QuadMaterial, _pad1), 104);

    // Row 7: caustic shadow mode + boosts + pad (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, shadow_mode), 112);
    assert_eq!(offset_of!(QuadMaterial, shadow_saturation_boost), 116);
    assert_eq!(offset_of!(QuadMaterial, shadow_brightness_boost), 120);
    assert_eq!(offset_of!(QuadMaterial, _pad_shadow_mode), 124);

    // Row 8: gradient_start (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, gradient_start), 128);

    // Row 9: gradient_end (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, gradient_end), 144);

    // Row 10: gradient_angle + gradient_id + gradient_type + _pad3 (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, gradient_angle), 160);
    assert_eq!(offset_of!(QuadMaterial, gradient_id), 164);
    assert_eq!(offset_of!(QuadMaterial, gradient_type), 168);
    assert_eq!(offset_of!(QuadMaterial, _pad3), 172);

    // Row 11: skew + distortion + _pad4 (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, skew), 176);
    assert_eq!(offset_of!(QuadMaterial, distortion), 184);
    assert_eq!(offset_of!(QuadMaterial, _pad4), 188);

    // Row 12: texture_id + texture_is_template + image_fit + texture_is_render_target (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, texture_id), 192);
    assert_eq!(offset_of!(QuadMaterial, texture_is_template), 196);
    assert_eq!(offset_of!(QuadMaterial, image_fit), 200);
    assert_eq!(offset_of!(QuadMaterial, texture_is_render_target), 204);

    // Row 13: texture_blend + texture_scale + _pad6 (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, texture_blend), 208);
    assert_eq!(offset_of!(QuadMaterial, texture_scale), 212);
    assert_eq!(offset_of!(QuadMaterial, _pad6), 220);

    // Row 14: backdrop_blur_enabled/radius/vibrancy/brightness (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, backdrop_blur_enabled), 224);
    assert_eq!(offset_of!(QuadMaterial, backdrop_blur_radius), 228);
    assert_eq!(offset_of!(QuadMaterial, backdrop_vibrancy), 232);
    assert_eq!(offset_of!(QuadMaterial, backdrop_brightness), 236);

    // Row 15: backdrop_noise + _pad7 (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, backdrop_noise), 240);
    assert_eq!(offset_of!(QuadMaterial, _pad7), 244);

    // Row 16: backdrop_tint (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, backdrop_tint), 256);

    // Row 17: specular_intensity/power + light_position_x/y (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, specular_intensity), 272);
    assert_eq!(offset_of!(QuadMaterial, specular_power), 276);
    assert_eq!(offset_of!(QuadMaterial, light_position_x), 280);
    assert_eq!(offset_of!(QuadMaterial, light_position_y), 284);

    // Row 18: surface_effect fields (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, surface_effect_intensity), 288);
    assert_eq!(offset_of!(QuadMaterial, surface_effect_chromatic), 292);
    assert_eq!(offset_of!(QuadMaterial, surface_effect), 296);
    assert_eq!(offset_of!(QuadMaterial, surface_effect_speed), 300);

    // Row 19: bevel_intensity/spread + fresnel_intensity + pad (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, bevel_intensity), 304);
    assert_eq!(offset_of!(QuadMaterial, bevel_spread), 308);
    assert_eq!(offset_of!(QuadMaterial, fresnel_intensity), 312);
    assert_eq!(offset_of!(QuadMaterial, _pad_bevel_b), 316);

    // Row 20: bevel_color (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, bevel_color), 320);

    // Row 21: lighting_mode/strength + _pad_lighting (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, lighting_mode), 336);
    assert_eq!(offset_of!(QuadMaterial, lighting_strength), 340);
    assert_eq!(offset_of!(QuadMaterial, _pad_lighting), 344);

    // Row 22: corner_smoothing + _pad_corner (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, corner_smoothing), 352);
    assert_eq!(offset_of!(QuadMaterial, _pad_corner), 356);

    // Row 23: displacement fields (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, displacement_shape), 368);
    assert_eq!(offset_of!(QuadMaterial, displacement_strength), 372);
    assert_eq!(offset_of!(QuadMaterial, displacement_ior), 376);
    assert_eq!(offset_of!(QuadMaterial, displacement_edge_strength), 380);

    // Row 25: glass fill color (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, backdrop_glass_fill_color), 400);

    // Row 26: backdrop effect strength (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, backdrop_effect), 416);

    // Row 27: ripple_count + _pad (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, ripple_count), 432);
    assert_eq!(offset_of!(QuadMaterial, _pad_ripple_count), 436);

    // Row 28: ripple_color (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, ripple_color), 448);

    // Row 29: ripple_0 (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, ripple_0), 464);

    // Row 30: ripple_1 (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, ripple_1), 480);

    // Row 31: ripple_2 (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, ripple_2), 496);

    // Row 32: reveal (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, reveal), 512);

    // Row 33: reveal_color (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, reveal_color), 528);

    // Row 34: backdrop_algorithm + backdrop_capture_scale + flags + layer (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, backdrop_algorithm), 544);
    assert_eq!(offset_of!(QuadMaterial, backdrop_capture_scale), 548);
    assert_eq!(offset_of!(QuadMaterial, backdrop_flags), 552);
    assert_eq!(offset_of!(QuadMaterial, backdrop_layer), 556);

    // Row 35: backdrop_solid_fallback (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, backdrop_solid_fallback), 560);

    // Row 36: adaptive vibrancy scalars (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, adaptive_sample_radius), 576);
    assert_eq!(offset_of!(QuadMaterial, adaptive_vibrancy_boost), 580);
    assert_eq!(offset_of!(QuadMaterial, adaptive_border_blend), 584);
    assert_eq!(offset_of!(QuadMaterial, adaptive_temporal_blend), 588);

    // Row 37: adaptive_blend_mode + _pad_backdrop_ext (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, adaptive_blend_mode), 592);
    assert_eq!(offset_of!(QuadMaterial, _pad_backdrop_ext), 596);

    // Row 38: backdrop_ramp (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, backdrop_ramp), 608);

    // Rows 39-40: colour-stage rim (32 bytes)
    assert_eq!(offset_of!(QuadMaterial, backdrop_rim), 624);
    assert_eq!(offset_of!(QuadMaterial, backdrop_rim_fill_color), 640);

    // Row 41: magnifier / offset sampling transform (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, backdrop_sample), 656);

    // Row 42: atlas sub-rectangle UV bounds (16 bytes)
    assert_eq!(offset_of!(QuadMaterial, texture_uv_rect), 672);

    // Final size check (43 rows × 16 bytes = 688 bytes)
    assert_eq!(std::mem::size_of::<QuadMaterial>(), 688);
}

#[test]
fn material_magnifier_round_trips_through_backdrop_config() {
    use crate::compositor::BackdropConfig;

    let mat = Material::magnifier(1.75, [12.0, 48.0]).build().unwrap();
    assert_eq!(mat.backdrop_blur_enabled, 1);
    assert_eq!(mat.backdrop_blur_radius, 0.0);
    assert_eq!(mat.backdrop_capture_scale, 1.0);
    assert_eq!(mat.backdrop_sample, [12.0, 48.0, 1.75, 0.0]);

    let decoded = BackdropConfig::from_material(&mat);
    assert_eq!(decoded.blur_radius, 0.0);
    assert_eq!(decoded.capture_scale, 1.0);
    assert_eq!(decoded.sample_offset, [12.0, 48.0]);
    assert_eq!(decoded.sample_scale, 1.75);
    assert!(decoded.is_magnifier());
    assert!(decoded.has_material_effects());
    assert!(
        !decoded.uses_solid_fallback(crate::TransparencyPreference::Reduce),
        "magnifier must stay live under OS reduced transparency"
    );
    assert!(
        decoded
            .with_reduced_transparency(None)
            .uses_solid_fallback(crate::TransparencyPreference::default())
    );
}

fn cache_on(
    config: crate::backend::headless::HeadlessConfig,
) -> (crate::HeadlessContext, MaterialCache) {
    let ctx = pollster::block_on(crate::HeadlessContext::new(config.software()))
        .expect("software GPU for material cache tests");
    let cache = MaterialCache::new(ctx.device()).expect("material tables");
    (ctx, cache)
}

fn cache() -> (crate::HeadlessContext, MaterialCache) {
    cache_on(crate::HeadlessConfig::new(16, 16))
}

/// A distinct material per `n`: a border `n` hundredths of a pixel wide.
fn bordered(n: u32) -> Material {
    Material::new().border(1.0 + n as f32 / 100.0, Color::BLACK)
}

fn shadowed(n: u32) -> Material {
    Material::new().shadow(1.0 + n as f32, Color::BLACK, [0.0, 2.0])
}

/// Particles with a material each, new every frame, as an animated
/// shadow makes: each render call frees the last call's rows, so the
/// table holds one call's materials however long the animation runs.
#[test]
fn animated_materials_keep_the_table_at_one_calls_rows() {
    let (ctx, mut cache) = cache();
    for call in 0..20u32 {
        for particle in 0..50 {
            cache.intern(bordered(call * 50 + particle));
        }
        cache.sync(ctx.device(), ctx.queue()).expect("sync");
        cache.end_render_call([]);
        assert_eq!(
            cache.len(),
            51,
            "call {call}: the default and its particles"
        );
        assert!(cache.rows.rows().len() <= 101, "call {call}");
    }
}

#[test]
fn a_drawn_material_keeps_its_row_and_a_pinned_one_outlives_frames_without_it() {
    let (_ctx, mut cache) = cache();
    let drawn = cache.intern(bordered(1));
    let pinned = cache.get_or_insert(bordered(2));
    for _ in 0..5 {
        cache.end_render_call([drawn]);
    }
    assert!(cache.get(drawn).is_some() && cache.get(pinned).is_some());
    assert_eq!(
        cache.intern(bordered(2)),
        pinned,
        "interning finds the pinned row"
    );

    cache.unpin_all();
    cache.end_render_call([drawn]);
    cache.end_render_call([drawn]);
    assert!(
        cache.get(pinned).is_none(),
        "unpinned, it lives only while drawn"
    );
    assert!(cache.get(drawn).is_some());
}

/// Materials with identical shadow lists share one run; the table is laid
/// out again when a new list arrives, without the lists no live material
/// uses.
#[test]
fn shadow_lists_are_shared_and_laid_out_from_live_materials() {
    let (ctx, mut cache) = cache();
    let a = cache.intern(shadowed(1));
    let b = cache.intern(shadowed(1).border(2.0, Color::WHITE));
    assert_ne!(a, b);
    cache.sync(ctx.device(), ctx.queue()).expect("sync");
    assert_eq!((cache.shadows.laid_out(), cache.shadows.total()), (1, 1));

    cache.end_render_call([]);
    cache.end_render_call([]);
    assert_eq!(cache.shadows.total(), 0, "no live material uses the list");

    let c = cache.intern(shadowed(2));
    let d = cache.intern(shadowed(3));
    cache.sync(ctx.device(), ctx.queue()).expect("sync");
    assert_eq!(
        cache.shadows.laid_out(),
        2,
        "only the live lists are laid out"
    );
    assert_eq!(cache.get(c).map(|m| m.shadow_count), Some(1));
    assert_ne!(
        c, d,
        "materials apart only in their shadows have rows of their own"
    );
}

/// On a device whose buffers stop at 64 KiB the material table holds
/// `64 KiB / QUAD_MATERIAL_WGSL_SIZE` rows (minus reserved slot 0) and the
/// shadow table 1365 shadows; a material past either, or reading a gradient
/// that had no row, gets no row.
#[test]
fn materials_past_what_the_device_binds_have_no_row() {
    let (ctx, mut cache) = cache_on(crate::HeadlessConfig::new(16, 16).max_buffer_size(64 * 1024));
    let slots = (64 * 1024 / std::mem::size_of::<QuadMaterial>() - 1) as u32;
    assert_eq!(
        slots,
        (64 * 1024 / super::QUAD_MATERIAL_WGSL_SIZE - 1) as u32
    );
    let held: Vec<u32> = (0..slots).map(|n| cache.intern(bordered(n))).collect();
    assert!(held.iter().all(|&id| id != crate::backend::NO_ROW));
    assert_eq!(cache.intern(bordered(slots)), crate::backend::NO_ROW);
    assert_eq!(
        cache.intern(bordered(5)),
        held[5],
        "a material it holds is found"
    );

    cache.end_render_call([]);
    cache.end_render_call([]);
    let shadow = |blur: f32| Shadow {
        offset: [0.0, 1.0],
        blur,
        spread: 0.0,
        color: Color::BLACK,
        inset: false,
    };
    let many = Material::new().box_shadow(vec![shadow(2.0); 1000]);
    assert_ne!(cache.intern(many), crate::backend::NO_ROW);
    cache
        .sync(ctx.device(), ctx.queue())
        .expect("1000 shadows fit");
    let more = Material::new().box_shadow(vec![shadow(3.0); 400]);
    assert_eq!(cache.intern(more), crate::backend::NO_ROW, "1400 shadows");

    let no_gradient = Material::new().advanced_gradient(crate::backend::NO_ROW);
    assert_eq!(cache.intern(no_gradient), crate::backend::NO_ROW);
}

#[test]
fn a_unique_material_is_updated_in_place_and_keeps_its_id() {
    let (ctx, mut cache) = cache();
    let id = cache.add_unique(bordered(1).build().expect("no shadows"));
    assert_ne!(
        cache.intern(bordered(1)),
        id,
        "a unique row is not interned"
    );
    assert!(cache.update(id, bordered(7).build().expect("no shadows")));
    assert_eq!(cache.get(id).map(|m| m.border_widths[0]), Some(1.07));
    cache.end_render_call([]);
    assert!(cache.get(id).is_some(), "pinned");
    assert!(!cache.update(9999, QuadMaterial::DEFAULT));
    cache.sync(ctx.device(), ctx.queue()).expect("sync");
}

#[test]
fn test_material_builder_specular() {
    let mat = Material::new()
        .specular(0.7, 24.0)
        .light_position(0.3, 0.1)
        .build()
        .unwrap();

    assert_eq!(mat.specular_intensity, 0.7);
    assert_eq!(mat.specular_power, 24.0);
    assert_eq!(mat.light_position_x, 0.3);
    assert_eq!(mat.light_position_y, 0.1);
    assert!(!mat.is_empty());
}

#[test]
fn test_material_builder_bevel() {
    let mat = Material::new()
        .bevel(0.4, 16.0)
        .bevel_color(RED)
        .build()
        .unwrap();

    assert_eq!(mat.bevel_intensity, 0.4);
    assert_eq!(mat.bevel_spread, 16.0);
    let expected_color: [f32; 4] = RED.into();
    assert_eq!(mat.bevel_color, expected_color);
    assert!(!mat.is_empty());
}

#[test]
fn test_material_builder_surface_effect() {
    let mat = Material::new()
        .surface_effect(SurfaceEffect::Shimmer, 0.15)
        .surface_effect_chromatic(1.8)
        .build()
        .unwrap();

    assert_eq!(mat.surface_effect_intensity, 0.15);
    assert_eq!(mat.surface_effect_chromatic, 1.8);
    assert_eq!(mat.surface_effect, SurfaceEffect::Shimmer as u32);
    assert!(!mat.is_empty());
}

#[test]
fn test_material_builder_dynamic_lighting() {
    let mat = Material::new()
        .specular(0.5, 12.0)
        .dynamic_lighting(LightingMode::Cursor, 0.5)
        .build()
        .unwrap();

    assert_eq!(mat.lighting_mode, LightingMode::Cursor as u32);
    assert_eq!(mat.lighting_strength, 0.5);
}

#[test]
fn test_material_builder_optical_composable() {
    // All optical effects should be composable with existing effects
    let mat = Material::new()
        .backdrop_blur(crate::compositor::BackdropConfig::default().vibrancy(1.1))
        .specular(0.6, 12.0)
        .light_position(0.5, 0.0)
        .surface_effect(SurfaceEffect::Static, 0.08)
        .surface_effect_chromatic(1.45)
        .bevel(0.25, 24.0)
        .dynamic_lighting(LightingMode::Cursor, 0.3)
        .border(1.0, Color::WHITE.with_alpha(0.15))
        .build()
        .unwrap();

    // Verify all effects are set
    assert_eq!(mat.backdrop_blur_enabled, 1);
    assert_eq!(mat.specular_intensity, 0.6);
    assert_eq!(mat.surface_effect_intensity, 0.08);
    assert_eq!(mat.bevel_intensity, 0.25);
    assert_eq!(mat.lighting_mode, LightingMode::Cursor as u32);
    assert_eq!(mat.border_widths, [1.0; 4]);
}

#[test]
fn test_lighting_mode_values() {
    assert_eq!(LightingMode::Static as u32, 0);
    assert_eq!(LightingMode::Cursor as u32, 1);
    assert_eq!(LightingMode::Animated as u32, 2);
}

#[test]
fn test_surface_effect_values() {
    assert_eq!(SurfaceEffect::Static as u32, 0);
    assert_eq!(SurfaceEffect::Shimmer as u32, 1);
    assert_eq!(SurfaceEffect::Pulse as u32, 2);
    assert_eq!(SurfaceEffect::Ripple as u32, 3);
}

#[test]
fn test_material_builder_surface_effect_with_speed() {
    let mat = Material::new()
        .surface_effect(SurfaceEffect::Pulse, 0.2)
        .surface_effect_chromatic(1.8)
        .surface_effect_speed(2.5)
        .build()
        .unwrap();

    assert_eq!(mat.surface_effect_intensity, 0.2);
    assert_eq!(mat.surface_effect_chromatic, 1.8);
    assert_eq!(mat.surface_effect, SurfaceEffect::Pulse as u32);
    assert_eq!(mat.surface_effect_speed, 2.5);
    assert!(!mat.is_empty());
}

#[test]
fn test_surface_effect_defaults() {
    // Default should be Static with speed 1.0
    let mat = Material::new()
        .surface_effect(SurfaceEffect::Static, 0.1)
        .build()
        .unwrap();

    assert_eq!(mat.surface_effect, SurfaceEffect::Static as u32);
    assert_eq!(mat.surface_effect_speed, 1.0);
}

#[test]
fn test_material_builder_corner_smoothing() {
    // Test standard corners (default)
    let mat = Material::new().build().unwrap();
    assert_eq!(mat.corner_smoothing, 0.0);

    // Test squircle
    let mat = Material::new().corner_smoothing(0.6).build().unwrap();
    assert_eq!(mat.corner_smoothing, 0.6);
    assert!(!mat.is_empty());

    // Test full superellipse
    let mat = Material::new().corner_smoothing(1.0).build().unwrap();
    assert_eq!(mat.corner_smoothing, 1.0);

    // Test clamping
    let mat = Material::new().corner_smoothing(1.5).build().unwrap();
    assert_eq!(mat.corner_smoothing, 1.0);

    let mat = Material::new().corner_smoothing(-0.5).build().unwrap();
    assert_eq!(mat.corner_smoothing, 0.0);
}

#[test]
fn test_displacement_shape_values() {
    assert_eq!(DisplacementShape::None as u32, 0);
    assert_eq!(DisplacementShape::ConvexLens as u32, 1);
    assert_eq!(DisplacementShape::ConcaveLens as u32, 2);
    assert_eq!(DisplacementShape::Ripple as u32, 3);
    assert_eq!(DisplacementShape::HeatHaze as u32, 4);
    assert_eq!(DisplacementShape::Swirl as u32, 5);
}

#[test]
fn test_material_builder_displacement() {
    // Test basic displacement with center and edge strength
    let mat = Material::new()
        .displacement(DisplacementShape::ConvexLens, 0.15, 0.08, 1.5)
        .build()
        .unwrap();

    assert_eq!(mat.displacement_shape, DisplacementShape::ConvexLens as u32);
    assert_eq!(mat.displacement_strength, 0.15);
    assert_eq!(mat.displacement_edge_strength, 0.08);
    assert_eq!(mat.displacement_ior, 1.5);
    assert!(!mat.is_empty());

    // Test edge_strength = 0.0 (use center strength for both)
    let mat = Material::new()
        .displacement(DisplacementShape::ConvexLens, 0.15, 0.0, 1.5)
        .build()
        .unwrap();
    assert_eq!(mat.displacement_strength, 0.15);
    assert_eq!(mat.displacement_edge_strength, 0.0);

    // Test disabled displacement
    let mat = Material::new()
        .displacement(DisplacementShape::None, 0.0, 0.0, 1.0)
        .build()
        .unwrap();
    assert_eq!(mat.displacement_shape, DisplacementShape::None as u32);

    // Test clamping
    let mat = Material::new()
        .displacement(DisplacementShape::ConvexLens, 2.0, 2.0, 5.0)
        .build()
        .unwrap();
    assert_eq!(mat.displacement_strength, 1.0); // clamped to max
    assert_eq!(mat.displacement_edge_strength, 1.0); // clamped to max
    assert_eq!(mat.displacement_ior, 3.0); // clamped to max

    let mat = Material::new()
        .displacement(DisplacementShape::ConvexLens, -0.5, -0.5, 0.5)
        .build()
        .unwrap();
    assert_eq!(mat.displacement_strength, 0.0); // clamped to min
    assert_eq!(mat.displacement_edge_strength, 0.0); // clamped to min
    assert_eq!(mat.displacement_ior, 1.0); // clamped to min
}

#[test]
fn test_material_builder_fresnel() {
    // Test default (0.0 = use hardcoded 0.3 weight)
    let mat = Material::new().build().unwrap();
    assert_eq!(mat.fresnel_intensity, 0.0);

    // Test explicit fresnel
    let mat = Material::new().fresnel(0.5).build().unwrap();
    assert_eq!(mat.fresnel_intensity, 0.5);

    // Test clamping
    let mat = Material::new().fresnel(3.0).build().unwrap();
    assert_eq!(mat.fresnel_intensity, 2.0);

    let mat = Material::new().fresnel(-1.0).build().unwrap();
    assert_eq!(mat.fresnel_intensity, 0.0);
}

#[test]
fn test_material_displacement_composable() {
    // Displacement should work with all other effects
    let mat = Material::new()
        .backdrop_blur(crate::compositor::BackdropConfig::default().vibrancy(1.1))
        .displacement(DisplacementShape::ConvexLens, 0.12, 0.06, 1.45)
        .corner_smoothing(0.6)
        .specular(0.3, 12.0)
        .fresnel(0.4)
        .border(1.0, Color::WHITE.with_alpha(0.1))
        .build()
        .unwrap();

    assert_eq!(mat.backdrop_blur_enabled, 1);
    assert_eq!(mat.displacement_shape, DisplacementShape::ConvexLens as u32);
    assert_eq!(mat.displacement_strength, 0.12);
    assert_eq!(mat.displacement_edge_strength, 0.06);
    assert_eq!(mat.displacement_ior, 1.45);
    assert_eq!(mat.corner_smoothing, 0.6);
    assert_eq!(mat.specular_intensity, 0.3);
    assert_eq!(mat.fresnel_intensity, 0.4);
    assert_eq!(mat.border_widths, [1.0; 4]);
}

#[test]
fn test_material_builder_interaction_ripples() {
    use crate::ripple::RippleInstance;

    let color = Color::WHITE.with_alpha(0.12);
    let ripples = vec![
        RippleInstance::new([0.3, 0.4], color),
        RippleInstance::new([0.7, 0.8], color),
    ];

    let mat = Material::new()
        .interaction_ripples(&ripples, color)
        .build()
        .unwrap();

    assert_eq!(mat.ripple_count, 2);
    assert_eq!(mat.ripple_0[0], 0.3); // origin_x
    assert_eq!(mat.ripple_0[1], 0.4); // origin_y
    assert_eq!(mat.ripple_0[2], 0.0); // progress (new ripple)
    assert_eq!(mat.ripple_0[3], 1.0); // opacity (new ripple, no fade)

    assert_eq!(mat.ripple_1[0], 0.7);
    assert_eq!(mat.ripple_1[1], 0.8);

    // ripple_2 should be zeroed (only 2 ripples)
    assert_eq!(mat.ripple_2, [0.0, 0.0, 0.0, 0.0]);

    assert!(!mat.is_empty());
}

#[test]
fn test_material_builder_interaction_ripples_max() {
    use crate::ripple::RippleInstance;

    let color = Color::WHITE.with_alpha(0.12);
    let ripples = vec![
        RippleInstance::new([0.1, 0.2], color),
        RippleInstance::new([0.3, 0.4], color),
        RippleInstance::new([0.5, 0.6], color),
    ];

    let mat = Material::new()
        .interaction_ripples(&ripples, color)
        .build()
        .unwrap();

    assert_eq!(mat.ripple_count, 3);
    assert_eq!(mat.ripple_0[0], 0.1);
    assert_eq!(mat.ripple_1[0], 0.3);
    assert_eq!(mat.ripple_2[0], 0.5);
}

#[test]
fn test_material_builder_interaction_ripples_empty() {
    let color = Color::WHITE.with_alpha(0.12);
    let ripples: Vec<crate::ripple::RippleInstance> = vec![];

    let mat = Material::new()
        .interaction_ripples(&ripples, color)
        .build()
        .unwrap();

    assert_eq!(mat.ripple_count, 0);
    assert!(mat.is_empty()); // No other effects, so should be empty
}

#[test]
fn test_material_builder_interaction_reveal() {
    use crate::ripple::RevealState;

    let color = Color::WHITE.with_alpha(0.08);
    let mut reveal = RevealState::new(color);
    reveal.position = [0.4, 0.6];
    reveal.opacity = 0.75;

    let mat = Material::new().interaction_reveal(&reveal).build().unwrap();

    assert_eq!(mat.reveal[0], 0.4); // position_x
    assert_eq!(mat.reveal[1], 0.6); // position_y
    assert_eq!(mat.reveal[2], 0.75); // opacity
    assert_eq!(mat.reveal[3], 0.35); // fixed radius

    let expected_color: [f32; 4] = color.into();
    assert_eq!(mat.reveal_color, expected_color);
    assert!(!mat.is_empty());
}

#[test]
fn test_material_ripple_and_reveal_composable() {
    use crate::ripple::{RevealState, RippleInstance};

    let ripple_color = Color::WHITE.with_alpha(0.12);
    let reveal_color = Color::WHITE.with_alpha(0.08);

    let ripples = vec![RippleInstance::new([0.5, 0.5], ripple_color)];
    let mut reveal = RevealState::new(reveal_color);
    reveal.opacity = 0.5;

    let builder = Material::new()
        .border(1.0, RED)
        .shadow(8.0, Color::BLACK.with_alpha(0.3), [0.0, 4.0])
        .interaction_ripples(&ripples, ripple_color)
        .interaction_reveal(&reveal);

    // The shadow lives on the builder (interned by the cache).
    assert_eq!(builder.shadows().len(), 1);
    assert_eq!(builder.shadows()[0].blur, 8.0);

    let mat = builder.box_shadow(Vec::new()).build().unwrap();

    // The QuadMaterial-backed effects coexist.
    assert_eq!(mat.border_widths, [1.0; 4]);
    assert_eq!(mat.ripple_count, 1);
    assert_eq!(mat.reveal[2], 0.5);
}

#[test]
fn shadow_mode_caustic_sets_material_fields() {
    let mat = Material::new()
        .shadow(10.0, Color::BLACK.with_alpha(0.5), [0.0, 4.0])
        .shadow_mode(ShadowMode::Caustic {
            saturation_boost: 1.2,
            brightness_boost: 0.1,
        });
    assert_eq!(mat.inner.shadow_mode, 1);
    assert_eq!(mat.inner.shadow_saturation_boost, 1.2);
    assert_eq!(mat.inner.shadow_brightness_boost, 0.1);

    // Solid resets to neutral values.
    let solid = Material::new()
        .shadow_mode(ShadowMode::Caustic {
            saturation_boost: 1.2,
            brightness_boost: 0.1,
        })
        .shadow_mode(ShadowMode::Solid)
        .build()
        .unwrap();
    assert_eq!(solid.shadow_mode, 0);
    assert_eq!(solid.shadow_saturation_boost, 1.0);
    assert_eq!(solid.shadow_brightness_boost, 0.0);
}

#[test]
fn shadow_mode_participates_in_content_hash() {
    // Same shadow list, different mode — the cache must not dedupe them.
    let solid = Material::new().shadow(10.0, Color::BLACK.with_alpha(0.5), [0.0, 4.0]);
    let caustic = solid.clone().shadow_mode(ShadowMode::Caustic {
        saturation_boost: 1.2,
        brightness_boost: 0.1,
    });
    assert_ne!(solid.inner.content_hash(), caustic.inner.content_hash());
}

#[test]
fn refractive_glass_composes_all_optical_features() {
    let mat = Material::refractive_glass();
    // One caustic outer shadow…
    assert_eq!(mat.shadows().len(), 1);
    assert!(!mat.shadows()[0].inset);
    let built = &mat.inner;
    assert_eq!(built.shadow_mode, 1, "caustic shadows");
    // …over squircle geometry with convex-lens refraction,
    assert_eq!(built.corner_smoothing, 0.6);
    assert_eq!(
        built.displacement_shape,
        DisplacementShape::ConvexLens as u32
    );
    assert!(built.displacement_strength > 0.0);
    assert_eq!(built.backdrop_blur_enabled, 1);
    // …cursor-driven wet highlights,
    assert_eq!(built.lighting_mode, LightingMode::Cursor as u32);
    assert!(built.specular_intensity > 0.0);
    // …and a thin light edge.
    assert_eq!(built.border_widths, [1.0; 4]);
}

#[test]
fn test_material_ripple_content_hash_differs() {
    use crate::ripple::RippleInstance;

    let color = Color::WHITE.with_alpha(0.12);

    let ripples_a = vec![RippleInstance::new([0.3, 0.3], color)];
    let ripples_b = vec![RippleInstance::new([0.7, 0.7], color)];

    let mat_a = Material::new()
        .interaction_ripples(&ripples_a, color)
        .build()
        .unwrap();
    let mat_b = Material::new()
        .interaction_ripples(&ripples_b, color)
        .build()
        .unwrap();

    assert_ne!(mat_a.content_hash(), mat_b.content_hash());
}

/// The SDF shader picks a surface effect and a lighting mode by comparing
/// the material's number with constants of its own. A constant out of
/// step with the builder draws one effect as another, which no render
/// assertion short of the effect's exact pattern would notice.
#[test]
fn surface_effects_and_lighting_modes_match_the_shader_constants() {
    let shader = include_str!("../shaders/sdf.wgsl");
    let effect = |effect| {
        Material::new()
            .surface_effect(effect, 0.1)
            .build()
            .unwrap()
            .surface_effect
    };
    let lighting = |mode| {
        Material::new()
            .dynamic_lighting(mode, 0.1)
            .build()
            .unwrap()
            .lighting_mode
    };
    for (constant, value) in [
        ("SURFACE_EFFECT_STATIC", effect(SurfaceEffect::Static)),
        ("SURFACE_EFFECT_SHIMMER", effect(SurfaceEffect::Shimmer)),
        ("SURFACE_EFFECT_PULSE", effect(SurfaceEffect::Pulse)),
        ("SURFACE_EFFECT_RIPPLE", effect(SurfaceEffect::Ripple)),
        ("LIGHTING_STATIC", lighting(LightingMode::Static)),
        ("LIGHTING_CURSOR", lighting(LightingMode::Cursor)),
        ("LIGHTING_ANIMATED", lighting(LightingMode::Animated)),
    ] {
        let declaration = format!("const {constant}: u32 = {value}u;");
        assert!(
            shader.contains(&declaration),
            "sdf.wgsl should declare `{declaration}`"
        );
    }
}
