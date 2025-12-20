//! Integration tests for TextureManager.
//!
//! These tests require GPU access and use the headless testing harness.
//! Run with: `cargo test --features testing -- --ignored texture_`

use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::{TextureError, TextureId, TextureManager, TextureOptions};

// ==================== Creation Tests ====================

#[test]
#[ignore = "requires GPU backend"]
fn create_texture_manager() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let textures = TextureManager::new(ctx.device());
    assert!(textures.is_empty());
    assert_eq!(textures.len(), 0);
}

#[test]
#[ignore = "requires GPU backend"]
fn load_rgba_returns_valid_id() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    let pixels = vec![255u8; 64 * 64 * 4];
    let id = textures.load_rgba(ctx.device(), ctx.queue(), layout, 64, 64, &pixels, None);

    assert_ne!(id, TextureId::NONE);
    assert_eq!(textures.len(), 1);
}

#[test]
#[ignore = "requires GPU backend"]
fn load_rgba_increments_ids() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();
    let pixels = vec![255u8; 16 * 16 * 4];

    let id1 = textures.load_rgba(ctx.device(), ctx.queue(), layout, 16, 16, &pixels, None);
    let id2 = textures.load_rgba(ctx.device(), ctx.queue(), layout, 16, 16, &pixels, None);
    let id3 = textures.load_rgba(ctx.device(), ctx.queue(), layout, 16, 16, &pixels, None);

    // IDs should be sequential starting from 1 (0 is NONE)
    assert!(id1.0 > 0);
    assert!(id2.0 > id1.0);
    assert!(id3.0 > id2.0);
}

#[test]
#[ignore = "requires GPU backend"]
fn load_png_invalid_data_returns_error() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    let bad_data = b"not a png";
    let result = textures.load_png(ctx.device(), ctx.queue(), layout, bad_data, None);

    assert!(matches!(result, Err(TextureError::Decode(_))));
}

#[test]
#[ignore = "requires GPU backend"]
fn create_procedural_texture() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    let id = textures.create_procedural(
        ctx.device(),
        ctx.queue(),
        layout,
        32,
        32,
        |x, y| [(x * 8) as u8, (y * 8) as u8, 128, 255],
        Some("Gradient"),
    );

    assert_ne!(id, TextureId::NONE);
    assert_eq!(textures.dimensions(id), Some((32, 32)));
}

// ==================== Query Tests ====================

#[test]
#[ignore = "requires GPU backend"]
fn dimensions_returns_correct_size() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();
    let pixels = vec![0u8; 128 * 64 * 4];

    let id = textures.load_rgba(ctx.device(), ctx.queue(), layout, 128, 64, &pixels, None);

    assert_eq!(textures.dimensions(id), Some((128, 64)));
}

#[test]
#[ignore = "requires GPU backend"]
fn dimensions_invalid_id_returns_none() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let textures = TextureManager::new(ctx.device());

    assert_eq!(textures.dimensions(TextureId(999)), None);
    assert_eq!(textures.dimensions(TextureId::NONE), None);
}

#[test]
#[ignore = "requires GPU backend"]
fn bind_group_returns_valid_group() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();
    let pixels = vec![0u8; 16 * 16 * 4];

    let id = textures.load_rgba(ctx.device(), ctx.queue(), layout, 16, 16, &pixels, None);

    assert!(textures.bind_group(id).is_some());
}

#[test]
#[ignore = "requires GPU backend"]
fn bind_group_invalid_id_returns_none() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let textures = TextureManager::new(ctx.device());

    assert!(textures.bind_group(TextureId(999)).is_none());
}

#[test]
#[ignore = "requires GPU backend"]
fn get_info_returns_texture_info() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();
    let pixels = vec![0u8; 256 * 128 * 4];

    let id = textures.load_rgba(ctx.device(), ctx.queue(), layout, 256, 128, &pixels, None);
    let info = textures.get_info(id);

    assert!(info.is_some());
    let info = info.unwrap();
    assert_eq!(info.width, 256);
    assert_eq!(info.height, 128);
}

// ==================== Update Tests ====================

#[test]
#[ignore = "requires GPU backend"]
fn update_valid_texture() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    let initial = vec![0u8; 32 * 32 * 4];
    let id = textures.load_rgba(ctx.device(), ctx.queue(), layout, 32, 32, &initial, None);

    let updated = vec![255u8; 32 * 32 * 4];
    let result = textures.update(ctx.queue(), id, &updated);

    assert!(result.is_ok());
}

#[test]
#[ignore = "requires GPU backend"]
fn update_invalid_id_returns_error() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let textures = TextureManager::new(ctx.device());

    let pixels = vec![0u8; 16 * 16 * 4];
    let result = textures.update(ctx.queue(), TextureId(999), &pixels);

    assert!(matches!(result, Err(TextureError::InvalidId(_))));
}

#[test]
#[ignore = "requires GPU backend"]
fn update_wrong_size_returns_error() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    let initial = vec![0u8; 32 * 32 * 4];
    let id = textures.load_rgba(ctx.device(), ctx.queue(), layout, 32, 32, &initial, None);

    let wrong_size = vec![0u8; 64 * 64 * 4]; // Too big
    let result = textures.update(ctx.queue(), id, &wrong_size);

    assert!(matches!(result, Err(TextureError::SizeMismatch { .. })));
}

#[test]
#[ignore = "requires GPU backend"]
fn update_region_valid() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    let initial = vec![0u8; 64 * 64 * 4];
    let id = textures.load_rgba(ctx.device(), ctx.queue(), layout, 64, 64, &initial, None);

    let region = vec![255u8; 16 * 16 * 4];
    let result = textures.update_region(ctx.queue(), id, 10, 10, 16, 16, &region);

    assert!(result.is_ok());
}

#[test]
#[ignore = "requires GPU backend"]
fn update_region_out_of_bounds() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    let initial = vec![0u8; 64 * 64 * 4];
    let id = textures.load_rgba(ctx.device(), ctx.queue(), layout, 64, 64, &initial, None);

    let region = vec![255u8; 32 * 32 * 4];
    let result = textures.update_region(ctx.queue(), id, 50, 50, 32, 32, &region); // Exceeds bounds

    assert!(matches!(result, Err(TextureError::RegionOutOfBounds { .. })));
}

#[test]
#[ignore = "requires GPU backend"]
fn update_procedural_valid() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    let initial = vec![0u8; 32 * 32 * 4];
    let id = textures.load_rgba(ctx.device(), ctx.queue(), layout, 32, 32, &initial, None);

    let result = textures.update_procedural(ctx.queue(), id, |x, y| {
        [x as u8 * 8, y as u8 * 8, 128, 255]
    });

    assert!(result.is_ok());
}

// ==================== Resize Tests ====================

#[test]
#[ignore = "requires GPU backend"]
fn resize_valid_texture() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    let initial = vec![0u8; 32 * 32 * 4];
    let id = textures.load_rgba(ctx.device(), ctx.queue(), layout, 32, 32, &initial, None);
    assert_eq!(textures.dimensions(id), Some((32, 32)));

    let result = textures.resize(ctx.device(), layout, id, 64, 128);
    assert!(result.is_ok());
    assert_eq!(textures.dimensions(id), Some((64, 128)));
}

#[test]
#[ignore = "requires GPU backend"]
fn resize_invalid_id_returns_error() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    let result = textures.resize(ctx.device(), layout, TextureId(999), 64, 64);
    assert!(matches!(result, Err(TextureError::InvalidId(_))));
}

// ==================== Remove Tests ====================

#[test]
#[ignore = "requires GPU backend"]
fn remove_valid_texture() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    let pixels = vec![0u8; 16 * 16 * 4];
    let id = textures.load_rgba(ctx.device(), ctx.queue(), layout, 16, 16, &pixels, None);
    assert_eq!(textures.len(), 1);

    let result = textures.remove(id);
    assert!(result.is_ok());
    assert_eq!(textures.len(), 0);
    assert!(textures.bind_group(id).is_none());
}

#[test]
#[ignore = "requires GPU backend"]
fn remove_invalid_id_returns_error() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());

    let result = textures.remove(TextureId(999));
    assert!(matches!(result, Err(TextureError::InvalidId(_))));
}

// ==================== Mipmapping Tests ====================

#[test]
#[ignore = "requires GPU backend"]
fn load_with_mipmaps() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    let pixels = vec![255u8; 256 * 256 * 4];
    let id = textures.load_rgba_with_options(
        ctx.device(),
        ctx.queue(),
        layout,
        256,
        256,
        &pixels,
        None,
        TextureOptions { mipmaps: true },
    );

    assert_ne!(id, TextureId::NONE);
    // Mipmap generation should succeed without error
    assert_eq!(textures.dimensions(id), Some((256, 256)));
}

#[test]
#[ignore = "requires GPU backend"]
fn load_png_with_mipmaps() {
    let config = HeadlessConfig::new(100, 100).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx.texture_bind_group_layout();

    // Create a simple 4x4 PNG in memory
    let mut png_data = Vec::new();
    {
        use image::{ImageBuffer, Rgba};
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_fn(4, 4, |x, y| {
            Rgba([(x * 64) as u8, (y * 64) as u8, 128, 255])
        });
        let mut cursor = std::io::Cursor::new(&mut png_data);
        img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
    }

    let result = textures.load_png_with_options(
        ctx.device(),
        ctx.queue(),
        layout,
        &png_data,
        Some("Test PNG"),
        TextureOptions { mipmaps: true },
    );

    assert!(result.is_ok());
    let id = result.unwrap();
    assert_eq!(textures.dimensions(id), Some((4, 4)));
}
