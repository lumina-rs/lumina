//! Unit tests for `TextureManager` and texture types.

use super::*;

// ==================== TextureId Tests ====================

#[test]
fn texture_id_none_is_zero() {
    assert_eq!(TextureId::NONE, TextureId(0));
}

#[test]
fn texture_id_equality() {
    assert_eq!(TextureId(1), TextureId(1));
    assert_ne!(TextureId(1), TextureId(2));
}

#[test]
fn texture_id_debug_format() {
    let id = TextureId(42);
    assert_eq!(format!("{:?}", id), "TextureId(42)");
}

// ==================== TextureError Tests ====================

#[test]
fn error_decode_display() {
    let err = TextureError::Decode("bad header".into());
    assert!(err.to_string().contains("bad header"));
}

#[test]
fn error_size_mismatch_display() {
    let err = TextureError::SizeMismatch {
        expected: 1024,
        actual: 512,
    };
    let msg = err.to_string();
    assert!(msg.contains("1024"));
    assert!(msg.contains("512"));
}

#[test]
fn error_region_out_of_bounds_display() {
    let err = TextureError::RegionOutOfBounds {
        x: 100,
        y: 100,
        width: 200,
        height: 200,
        tex_width: 256,
        tex_height: 256,
    };
    let msg = err.to_string();
    assert!(msg.contains("100"));
    assert!(msg.contains("256"));
}

#[test]
fn downsample_rgba8_half_averages_2x2_blocks_and_handles_1px_axis() {
    // 2x2: red, green, blue, white -> average is (128, 128, 128, 255)
    let src = [
        255, 0, 0, 255, 0, 255, 0, 255, // row 0
        0, 0, 255, 255, 255, 255, 255, 255, // row 1
    ];
    let (dst, w, h) = downsample_rgba8_half(&src, 2, 2);
    assert_eq!((w, h), (1, 1));
    assert_eq!(dst, [128, 128, 128, 255]);

    // 4x1 strip halves width to 2x1 and keeps height at 1.
    let strip = [
        10, 20, 30, 40, 30, 40, 50, 60, // pair 0 -> (20, 30, 40, 50)
        100, 110, 120, 130, 140, 150, 160, 170, // pair 1 -> (120, 130, 140, 150)
    ];
    let (dst, w, h) = downsample_rgba8_half(&strip, 4, 1);
    assert_eq!((w, h), (2, 1));
    assert_eq!(dst, [20, 30, 40, 50, 120, 130, 140, 150]);
}

#[test]
fn error_invalid_id_display() {
    let err = TextureError::InvalidId(TextureId(99));
    assert!(err.to_string().contains("99"));
}

#[test]
fn error_unsupported_format_display() {
    let err = TextureError::UnsupportedFormat;
    assert!(err.to_string().contains("Unsupported"));
}

// ==================== TextureInfo Tests ====================

#[test]
fn texture_info_equality() {
    let a = TextureInfo {
        width: 64,
        height: 64,
    };
    let b = TextureInfo {
        width: 64,
        height: 64,
    };
    let c = TextureInfo {
        width: 128,
        height: 64,
    };
    assert_eq!(a, b);
    assert_ne!(a, c);
}

// ==================== TextureOptions Tests ====================

#[test]
fn texture_options_default() {
    let opts = TextureOptions::default();
    assert_eq!(opts.mipmaps, Mipmaps::None);
    assert!(!opts.mipmaps.generates_chain());
}

/// `TopLevelOnly` still builds the chain — the same upload is reused while
/// the box shrinks toward the next rung, and only the sampler differs.
#[test]
fn only_the_absent_chain_skips_generation() {
    assert!(!Mipmaps::None.generates_chain());
    assert!(Mipmaps::Trilinear.generates_chain());
    assert!(Mipmaps::TopLevelOnly.generates_chain());
}

// ==================== Mipmap Calculation Tests ====================

#[test]
fn mip_levels_power_of_two() {
    assert_eq!(calculate_mip_levels(256, 256), 9); // 256 → 1
    assert_eq!(calculate_mip_levels(1024, 1024), 11);
    assert_eq!(calculate_mip_levels(1, 1), 1);
}

#[test]
fn mip_levels_non_power_of_two() {
    // max(300,200) = 300, log2(300) ≈ 8.2, floor = 8, +1 = 9
    assert_eq!(calculate_mip_levels(300, 200), 9);
    // max(1920,1080) = 1920, log2(1920) ≈ 10.9, floor = 10, +1 = 11
    assert_eq!(calculate_mip_levels(1920, 1080), 11);
}

#[test]
fn mip_levels_asymmetric() {
    // max(512, 64) = 512, log2(512) = 9, +1 = 10
    assert_eq!(calculate_mip_levels(512, 64), 10);
    assert_eq!(calculate_mip_levels(64, 512), 10);
}

#[test]
fn mip_chain_texels_sums_every_level() {
    assert_eq!(mip_chain_texels(4, 4, 1), 16);
    // 4×4 + 2×2 + 1×1.
    assert_eq!(mip_chain_texels(4, 4, 3), 16 + 4 + 1);
    // A narrow level clamps to one texel wide, not zero.
    assert_eq!(mip_chain_texels(8, 2, 4), 16 + 4 + 2 + 1);
}

#[cfg(any(feature = "svg", feature = "raster-images"))]
#[test]
fn mip_chain_bytes_are_four_per_texel() {
    assert_eq!(mip_chain_bytes(4, 4, 3), (16 + 4 + 1) * 4);
}

// ==================== New Error Variant Tests ====================

#[test]
fn error_array_full_display() {
    let err = TextureError::ArrayFull { max_layers: 256 };
    let msg = err.to_string();
    assert!(msg.contains("256"));
    assert!(msg.contains("full"));
}

#[test]
fn error_invalid_layer_display() {
    let err = TextureError::InvalidLayer {
        layer: 10,
        count: 5,
    };
    let msg = err.to_string();
    assert!(msg.contains("10"));
    assert!(msg.contains("5"));
}

#[test]
fn error_compressed_format_not_supported_display() {
    let err = TextureError::CompressedFormatNotSupported;
    assert!(err.to_string().contains("not supported"));
}

#[test]
fn error_buffer_map_failed_display() {
    let err = TextureError::BufferMapFailed("timeout".into());
    assert!(err.to_string().contains("timeout"));
}

// ==================== CompressedFormat Tests ====================

#[test]
fn compressed_format_block_size() {
    // All formats use 4x4 blocks
    assert_eq!(CompressedFormat::Bc1.block_size(), (4, 4));
    assert_eq!(CompressedFormat::Bc3.block_size(), (4, 4));
    assert_eq!(CompressedFormat::Bc7.block_size(), (4, 4));
    assert_eq!(CompressedFormat::Astc4x4.block_size(), (4, 4));
    assert_eq!(CompressedFormat::Etc2.block_size(), (4, 4));
}

#[test]
fn compressed_format_bytes_per_block() {
    // BC1 and ETC2 are 8 bytes per block
    assert_eq!(CompressedFormat::Bc1.bytes_per_block(), 8);
    assert_eq!(CompressedFormat::Etc2.bytes_per_block(), 8);
    // BC3, BC7, ASTC are 16 bytes per block
    assert_eq!(CompressedFormat::Bc3.bytes_per_block(), 16);
    assert_eq!(CompressedFormat::Bc7.bytes_per_block(), 16);
    assert_eq!(CompressedFormat::Astc4x4.bytes_per_block(), 16);
}

#[test]
fn compressed_format_data_size() {
    // 256x256 with 4x4 blocks = 64x64 blocks = 4096 blocks
    // BC1: 4096 * 8 = 32768 bytes
    assert_eq!(CompressedFormat::Bc1.data_size(256, 256), 32768);
    // BC7: 4096 * 16 = 65536 bytes
    assert_eq!(CompressedFormat::Bc7.data_size(256, 256), 65536);

    // Non-power-of-two: 100x100 with 4x4 blocks
    // ceil(100/4) = 25 blocks each dimension = 625 blocks
    // BC3: 625 * 16 = 10000 bytes
    assert_eq!(CompressedFormat::Bc3.data_size(100, 100), 10000);
}

#[test]
fn compressed_format_wgpu_format() {
    assert_eq!(
        CompressedFormat::Bc1.wgpu_format(),
        wgpu::TextureFormat::Bc1RgbaUnormSrgb
    );
    assert_eq!(
        CompressedFormat::Bc7.wgpu_format(),
        wgpu::TextureFormat::Bc7RgbaUnormSrgb
    );
    assert_eq!(
        CompressedFormat::Etc2.wgpu_format(),
        wgpu::TextureFormat::Etc2Rgb8UnormSrgb
    );
}

#[test]
fn compressed_format_equality() {
    assert_eq!(CompressedFormat::Bc7, CompressedFormat::Bc7);
    assert_ne!(CompressedFormat::Bc7, CompressedFormat::Bc3);
}

#[test]
fn compressed_format_debug() {
    assert_eq!(format!("{:?}", CompressedFormat::Bc7), "Bc7");
    assert_eq!(format!("{:?}", CompressedFormat::Astc4x4), "Astc4x4");
}

// ==================== SVG Rasterization Tests ====================

#[cfg(feature = "svg")]
mod svg_tests {
    use super::*;

    /// Minimal valid SVG: a 100×100 red circle.
    const CIRCLE_SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 100 100\"><circle cx=\"50\" cy=\"50\" r=\"50\" fill=\"red\"/></svg>";

    /// Minimal valid SVG: a 200×100 blue rectangle.
    const RECT_SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 200 100\"><rect width=\"200\" height=\"100\" fill=\"blue\"/></svg>";

    #[test]
    fn rasterize_svg_basic() {
        let pixels = rasterize_svg(CIRCLE_SVG, 48, 48, 1.0).unwrap();
        // 48×48 at 1x = 48×48 pixels = 9216 bytes
        assert_eq!(pixels.len(), 48 * 48 * 4);
    }

    #[test]
    fn rasterize_svg_retina_scale() {
        let pixels = rasterize_svg(CIRCLE_SVG, 24, 24, 2.0).unwrap();
        // 24×24 at 2x = 48×48 pixels = 9216 bytes
        assert_eq!(pixels.len(), 48 * 48 * 4);
    }

    #[test]
    fn rasterize_svg_fractional_scale() {
        let pixels = rasterize_svg(CIRCLE_SVG, 24, 24, 1.5).unwrap();
        // 24×24 at 1.5x = ceil(36)×ceil(36) = 36×36
        assert_eq!(pixels.len(), 36 * 36 * 4);
    }

    #[test]
    fn rasterize_svg_non_square() {
        let pixels = rasterize_svg(RECT_SVG, 200, 100, 1.0).unwrap();
        assert_eq!(pixels.len(), 200 * 100 * 4);
    }

    #[test]
    fn rasterize_svg_invalid_data() {
        let result = rasterize_svg(b"not valid svg", 48, 48, 1.0);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, TextureError::Decode(_)));
    }

    #[test]
    fn rasterize_svg_zero_size() {
        let result = rasterize_svg(CIRCLE_SVG, 0, 48, 1.0);
        assert!(result.is_err());
    }

    #[test]
    fn rasterize_svg_has_opaque_pixels() {
        let pixels = rasterize_svg(CIRCLE_SVG, 100, 100, 1.0).unwrap();
        // Center pixel of a red circle should be opaque (alpha > 0)
        let center_idx = (50 * 100 + 50) * 4;
        let alpha = pixels[center_idx + 3];
        assert!(alpha > 0, "Center pixel of circle should be opaque");
    }

    #[test]
    fn rasterize_svg_corner_transparent() {
        let pixels = rasterize_svg(CIRCLE_SVG, 100, 100, 1.0).unwrap();
        // Top-left corner (0,0) of a circle should be transparent
        let alpha = pixels[3]; // first pixel's alpha
        assert_eq!(alpha, 0, "Corner of circle should be transparent");
    }

    #[test]
    fn rasterize_svg_to_straight_alpha_basic() {
        let pixels = rasterize_svg_to_straight_alpha(CIRCLE_SVG, 48, 48, 1.0).unwrap();
        assert_eq!(pixels.len(), 48 * 48 * 4);
    }

    #[test]
    fn rasterize_svg_to_straight_alpha_unpremultiplies() {
        // Create SVG with semi-transparent fill
        let semi_svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\" fill=\"red\" fill-opacity=\"0.5\"/></svg>";
        let pixels = rasterize_svg_to_straight_alpha(semi_svg, 10, 10, 1.0).unwrap();
        // Center pixel: after un-premultiply, red channel should be near 255
        let center = (5 * 10 + 5) * 4;
        let r = pixels[center];
        let a = pixels[center + 3];
        assert!(
            a > 0 && a < 255,
            "Should have semi-transparent alpha, got {a}"
        );
        // After un-premultiply, red should be closer to 255 than the premultiplied value
        assert!(r > 200, "Un-premultiplied red should be near 255, got {r}");
    }
}

// ==================== Format Bytes Per Pixel Tests ====================

#[test]
fn format_bpp_rgba8() {
    assert_eq!(
        format_bytes_per_pixel(wgpu::TextureFormat::Rgba8UnormSrgb),
        4
    );
    assert_eq!(format_bytes_per_pixel(wgpu::TextureFormat::Rgba8Unorm), 4);
}

#[test]
fn format_bpp_rgba16float() {
    assert_eq!(format_bytes_per_pixel(wgpu::TextureFormat::Rgba16Float), 8);
}

// ==================== HDR Image Loading Tests ====================

#[cfg(feature = "hdr")]
mod hdr_tests {
    use super::super::hdr::f32_to_f16_bytes;

    #[test]
    fn f32_to_f16_round_trip_zero() {
        let input = [0.0f32; 4];
        let bytes = f32_to_f16_bytes(&input);
        assert_eq!(bytes.len(), 8); // 4 values × 2 bytes
        // All bytes should be zero for 0.0
        assert!(bytes.iter().all(|&b| b == 0));
    }

    #[test]
    fn f32_to_f16_round_trip_one() {
        let input = [1.0f32; 4];
        let bytes = f32_to_f16_bytes(&input);
        assert_eq!(bytes.len(), 8);
        // f16 representation of 1.0 is 0x3C00 (little-endian: [0x00, 0x3C])
        for chunk in bytes.as_chunks::<2>().0 {
            assert_eq!(*chunk, [0x00, 0x3C]);
        }
    }

    #[test]
    fn f32_to_f16_preserves_hdr_values() {
        // Values > 1.0 should be preserved (not clamped)
        let input = [2.0f32, 5.0, 10.0, 1.0];
        let bytes = f32_to_f16_bytes(&input);
        assert_eq!(bytes.len(), 8);
        // Convert back to f32 to verify
        let r = half::f16::from_le_bytes([bytes[0], bytes[1]]).to_f32();
        let g = half::f16::from_le_bytes([bytes[2], bytes[3]]).to_f32();
        let b = half::f16::from_le_bytes([bytes[4], bytes[5]]).to_f32();
        let a = half::f16::from_le_bytes([bytes[6], bytes[7]]).to_f32();
        assert!((r - 2.0).abs() < 0.01, "r={r}");
        assert!((g - 5.0).abs() < 0.01, "g={g}");
        assert!((b - 10.0).abs() < 0.1, "b={b}");
        assert!((a - 1.0).abs() < 0.001, "a={a}");
    }

    #[test]
    fn f32_to_f16_negative_values() {
        // Negative values can occur in extended color spaces
        let input = [-0.5f32, 0.0, 0.5, 1.0];
        let bytes = f32_to_f16_bytes(&input);
        let r = half::f16::from_le_bytes([bytes[0], bytes[1]]).to_f32();
        assert!((r - (-0.5)).abs() < 0.001, "r={r}");
    }

    #[test]
    fn f32_to_f16_output_size() {
        // 2×2 RGBA image = 16 f32 values = 32 bytes of f16
        let input = vec![0.5f32; 16];
        let bytes = f32_to_f16_bytes(&input);
        assert_eq!(bytes.len(), 32);
    }

    #[test]
    fn f32_to_f16_precision_small_values() {
        // Small values matter for dark gradients — verify precision
        let input = [0.001f32, 0.01, 0.1, 1.0];
        let bytes = f32_to_f16_bytes(&input);
        let r = half::f16::from_le_bytes([bytes[0], bytes[1]]).to_f32();
        let g = half::f16::from_le_bytes([bytes[2], bytes[3]]).to_f32();
        // f16 has ~3 decimal digits of precision
        assert!((r - 0.001).abs() < 0.0005, "r={r}");
        assert!((g - 0.01).abs() < 0.001, "g={g}");
    }

    #[test]
    fn f32_to_f16_very_large_values() {
        // f16 max is ~65504. Values above clamp to infinity.
        let input = [100.0f32, 1000.0, 65504.0, 1.0];
        let bytes = f32_to_f16_bytes(&input);
        let r = half::f16::from_le_bytes([bytes[0], bytes[1]]).to_f32();
        let g = half::f16::from_le_bytes([bytes[2], bytes[3]]).to_f32();
        let b = half::f16::from_le_bytes([bytes[4], bytes[5]]).to_f32();
        assert!((r - 100.0).abs() < 1.0, "r={r}");
        assert!((g - 1000.0).abs() < 2.0, "g={g}");
        assert!((b - 65504.0).abs() < 1.0, "b={b}");
    }

    #[test]
    fn load_hdr_invalid_data() {
        // Attempting to load non-HDR data should return a Decode error
        let result =
            image::load_from_memory_with_format(b"not valid hdr data", image::ImageFormat::Hdr);
        assert!(result.is_err());
    }

    #[test]
    fn load_exr_invalid_data() {
        // Attempting to load non-EXR data should return a Decode error
        let result =
            image::load_from_memory_with_format(b"not valid exr data", image::ImageFormat::OpenExr);
        assert!(result.is_err());
    }
}

#[cfg(feature = "svg")]
#[test]
fn svg_atlas_packs_shelves_and_returns_none_when_full() {
    let mut atlas = SvgIconAtlas {
        texture_id: TextureId(1),
        width: 72,
        height: 72,
        cursor_x: 0,
        cursor_y: 0,
        shelf_height: 0,
        entries: HashMap::new(),
    };
    // Each 32x32 icon needs 34x34 with 1px gutters -> 2x2 = 4 icons fit in 72x72.
    for _ in 0..4 {
        let slot = atlas.allocate_slot(32, 32);
        assert!(slot.is_some());
    }
    assert!(atlas.allocate_slot(32, 32).is_none());
}

#[cfg(feature = "svg")]
#[test]
fn svg_atlas_rejects_slot_larger_than_atlas() {
    let mut atlas = SvgIconAtlas {
        texture_id: TextureId(1),
        width: 64,
        height: 64,
        cursor_x: 0,
        cursor_y: 0,
        shelf_height: 0,
        entries: HashMap::new(),
    };
    assert!(
        atlas
            .allocate_slot(SVG_ATLAS_MAX_ICON_SIDE + 1, 32)
            .is_none()
    );
}
