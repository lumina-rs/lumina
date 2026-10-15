//! Integration tests for TextureManager.
//!
//! These tests require GPU access and use the headless testing harness.

use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::{TextureError, TextureId, TextureManager, TextureOptions};

// ==================== Creation Tests ====================

#[test]
#[ignore = "requires GPU backend"]
fn create_texture_manager() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let textures = TextureManager::new(ctx.device());
    assert!(textures.is_empty());
    assert_eq!(textures.len(), 0);
}

#[test]
#[ignore = "requires GPU backend"]
fn load_rgba_returns_valid_id() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let pixels = vec![255u8; 64 * 64 * 4];
    let id = textures
        .load_rgba(ctx.device(), ctx.queue(), layout, 64, 64, &pixels, None)
        .expect("the texture fits the device");

    assert_ne!(id, TextureId::NONE);
    assert_eq!(textures.len(), 1);
}

#[test]
#[ignore = "requires GPU backend"]
fn load_rgba_increments_ids() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");
    let pixels = vec![255u8; 16 * 16 * 4];

    let id1 = textures
        .load_rgba(ctx.device(), ctx.queue(), layout, 16, 16, &pixels, None)
        .expect("the texture fits the device");
    let id2 = textures
        .load_rgba(ctx.device(), ctx.queue(), layout, 16, 16, &pixels, None)
        .expect("the texture fits the device");
    let id3 = textures
        .load_rgba(ctx.device(), ctx.queue(), layout, 16, 16, &pixels, None)
        .expect("the texture fits the device");

    assert!(id1.0 > 0);
    assert!(id2.0 > id1.0);
    assert!(id3.0 > id2.0);
}

#[test]
#[ignore = "requires GPU backend"]
fn load_png_invalid_data_returns_error() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let bad_data = b"not a png";
    let result = textures.load_png(ctx.device(), ctx.queue(), layout, bad_data, None);

    assert!(matches!(result, Err(TextureError::Decode(_))));
}

#[test]
#[ignore = "requires GPU backend"]
fn create_procedural_texture() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let id = textures
        .create_procedural(
            ctx.device(),
            ctx.queue(),
            layout,
            32,
            32,
            |x, y| [(x * 8) as u8, (y * 8) as u8, 128, 255],
            Some("Gradient"),
        )
        .expect("the texture fits the device");

    assert_ne!(id, TextureId::NONE);
    assert_eq!(textures.dimensions(id), Some((32, 32)));
}

// ==================== Query Tests ====================

#[test]
#[ignore = "requires GPU backend"]
fn dimensions_returns_correct_size() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");
    let pixels = vec![0u8; 128 * 64 * 4];

    let id = textures
        .load_rgba(ctx.device(), ctx.queue(), layout, 128, 64, &pixels, None)
        .expect("the texture fits the device");

    assert_eq!(textures.dimensions(id), Some((128, 64)));
}

#[test]
#[ignore = "requires GPU backend"]
fn dimensions_invalid_id_returns_none() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let textures = TextureManager::new(ctx.device());

    assert_eq!(textures.dimensions(TextureId(999)), None);
    assert_eq!(textures.dimensions(TextureId::NONE), None);
}

#[test]
#[ignore = "requires GPU backend"]
fn bind_group_returns_valid_group() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");
    let pixels = vec![0u8; 16 * 16 * 4];

    let id = textures
        .load_rgba(ctx.device(), ctx.queue(), layout, 16, 16, &pixels, None)
        .expect("the texture fits the device");

    assert!(textures.bind_group(id).is_some());
}

#[test]
#[ignore = "requires GPU backend"]
fn bind_group_invalid_id_returns_none() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let textures = TextureManager::new(ctx.device());

    assert!(textures.bind_group(TextureId(999)).is_none());
}

// ==================== Update Tests ====================

#[test]
#[ignore = "requires GPU backend"]
fn update_valid_texture() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let initial = vec![0u8; 32 * 32 * 4];
    let id = textures
        .load_rgba(ctx.device(), ctx.queue(), layout, 32, 32, &initial, None)
        .expect("the texture fits the device");

    let updated = vec![255u8; 32 * 32 * 4];
    let result = textures.update(ctx.queue(), id, &updated);

    assert!(result.is_ok());
}

#[test]
#[ignore = "requires GPU backend"]
fn update_invalid_id_returns_error() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let textures = TextureManager::new(ctx.device());

    let pixels = vec![0u8; 16 * 16 * 4];
    let result = textures.update(ctx.queue(), TextureId(999), &pixels);

    assert!(matches!(result, Err(TextureError::InvalidId(_))));
}

#[test]
#[ignore = "requires GPU backend"]
fn update_wrong_size_returns_error() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let initial = vec![0u8; 32 * 32 * 4];
    let id = textures
        .load_rgba(ctx.device(), ctx.queue(), layout, 32, 32, &initial, None)
        .expect("the texture fits the device");

    let wrong_size = vec![0u8; 64 * 64 * 4];
    let result = textures.update(ctx.queue(), id, &wrong_size);

    assert!(matches!(result, Err(TextureError::SizeMismatch { .. })));
}

// ==================== Remove Tests ====================

#[test]
#[ignore = "requires GPU backend"]
fn remove_valid_texture() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let pixels = vec![0u8; 16 * 16 * 4];
    let id = textures
        .load_rgba(ctx.device(), ctx.queue(), layout, 16, 16, &pixels, None)
        .expect("the texture fits the device");
    assert_eq!(textures.len(), 1);

    let result = textures.remove(id);
    assert!(result.is_ok());
    assert_eq!(textures.len(), 0);
    assert!(textures.bind_group(id).is_none());
}

#[test]
#[ignore = "requires GPU backend"]
fn remove_invalid_id_returns_error() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());

    let result = textures.remove(TextureId(999));
    assert!(matches!(result, Err(TextureError::InvalidId(_))));
}

// ==================== load_image Tests ====================

#[test]
#[ignore = "requires GPU backend"]
fn load_image_decodes_png() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    // Create a minimal 1x1 PNG in memory
    let png_bytes = create_test_png(4, 4);
    let result = textures.load_image(
        ctx.device(),
        ctx.queue(),
        layout,
        &png_bytes,
        Some("test png"),
    );

    assert!(result.is_ok());
    let id = result.unwrap();
    assert_ne!(id, TextureId::NONE);
    assert_eq!(textures.dimensions(id), Some((4, 4)));
}

#[test]
#[ignore = "requires GPU backend"]
fn load_image_invalid_data_returns_decode_error() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let result = textures.load_image(ctx.device(), ctx.queue(), layout, b"not an image", None);
    assert!(matches!(result, Err(TextureError::Decode(_))));
}

#[test]
#[ignore = "requires GPU backend"]
fn load_image_with_mipmaps() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let png_bytes = create_test_png(64, 64);
    let result = textures.load_image_with_options(
        ctx.device(),
        ctx.queue(),
        layout,
        &png_bytes,
        Some("mipmapped"),
        TextureOptions {
            mipmaps: lumina::Mipmaps::Trilinear,
        },
    );

    assert!(result.is_ok());
    let id = result.unwrap();
    assert_eq!(textures.dimensions(id), Some((64, 64)));
}

#[test]
#[ignore = "requires GPU backend"]
fn load_image_from_file_bytes() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    // Write a test PNG to a temp file, read it back, load via load_image
    let dir = std::env::temp_dir().join("lumina_test_images");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test_load_image_roundtrip.png");
    std::fs::write(&path, create_test_png(8, 8)).unwrap();

    let bytes = std::fs::read(&path).unwrap();
    let result = textures.load_image(ctx.device(), ctx.queue(), layout, &bytes, Some("from disk"));
    assert!(result.is_ok());
    let id = result.unwrap();
    assert_eq!(textures.dimensions(id), Some((8, 8)));

    // Cleanup
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir(&dir);
}

#[test]
#[ignore = "requires GPU backend"]
fn load_image_empty_data_returns_error() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let result = textures.load_image(ctx.device(), ctx.queue(), layout, &[], None);
    assert!(matches!(result, Err(TextureError::Decode(_))));
}

/// Helper: creates a valid PNG image of the given dimensions.
fn create_test_png(width: u32, height: u32) -> Vec<u8> {
    use std::io::Cursor;
    let mut buf = Cursor::new(Vec::new());
    let pixels: Vec<u8> = (0..width * height)
        .flat_map(|i| [(i % 256) as u8, 128, 64, 255])
        .collect();
    let encoder = image::codecs::png::PngEncoder::new(&mut buf);
    image::ImageEncoder::write_image(
        encoder,
        &pixels,
        width,
        height,
        image::ColorType::Rgba8.into(),
    )
    .expect("PNG encoding failed");
    buf.into_inner()
}

// ==================== Mipmapping Tests ====================

#[test]
#[ignore = "requires GPU backend"]
fn load_with_mipmaps() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let pixels = vec![255u8; 256 * 256 * 4];
    let id = textures
        .load_rgba_with_options(
            ctx.device(),
            ctx.queue(),
            layout,
            256,
            256,
            &pixels,
            None,
            TextureOptions {
                mipmaps: lumina::Mipmaps::Trilinear,
            },
        )
        .expect("the texture fits the device");

    assert_ne!(id, TextureId::NONE);
    assert_eq!(textures.dimensions(id), Some((256, 256)));
}
