//! Integration tests for TextureManager.
//!
//! These tests require GPU access and use the headless testing harness.

use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::{TextureError, TextureId, TextureManager, TextureOptions};

/// All TextureManager GPU operations (creation, queries, updates, removal,
/// image decoding, and mipmapping) share one software `HeadlessContext`.
#[test]
#[ignore = "requires GPU backend"]
fn texture_manager_gpu_operations() {
    let config = HeadlessConfig::new(100, 100).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    // 1. create_texture_manager
    {
        let textures = TextureManager::new(ctx.device());
        assert!(textures.is_empty());
        assert_eq!(textures.len(), 0);
    }

    // 2. load_rgba_returns_valid_id
    {
        let mut textures = TextureManager::new(ctx.device());
        let pixels = vec![255u8; 64 * 64 * 4];
        let id = textures
            .load_rgba(ctx.device(), ctx.queue(), layout, 64, 64, &pixels, None)
            .expect("the texture fits the device");
        assert_ne!(id, TextureId::NONE);
        assert_eq!(textures.len(), 1);
    }

    // 3. load_rgba_increments_ids
    {
        let mut textures = TextureManager::new(ctx.device());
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

    // 4. load_png_invalid_data_returns_error
    {
        let mut textures = TextureManager::new(ctx.device());
        let bad_data = b"not a png";
        let result = textures.load_png(ctx.device(), ctx.queue(), layout, bad_data, None);
        assert!(matches!(result, Err(TextureError::Decode(_))));
    }

    // 5. create_procedural_texture
    {
        let mut textures = TextureManager::new(ctx.device());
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

    // 6. dimensions_returns_correct_size
    {
        let mut textures = TextureManager::new(ctx.device());
        let pixels = vec![0u8; 128 * 64 * 4];
        let id = textures
            .load_rgba(ctx.device(), ctx.queue(), layout, 128, 64, &pixels, None)
            .expect("the texture fits the device");
        assert_eq!(textures.dimensions(id), Some((128, 64)));
    }

    // 7. dimensions_invalid_id_returns_none
    {
        let textures = TextureManager::new(ctx.device());
        assert_eq!(textures.dimensions(TextureId(999)), None);
        assert_eq!(textures.dimensions(TextureId::NONE), None);
    }

    // 8. bind_group_returns_valid_group
    {
        let mut textures = TextureManager::new(ctx.device());
        let pixels = vec![0u8; 16 * 16 * 4];
        let id = textures
            .load_rgba(ctx.device(), ctx.queue(), layout, 16, 16, &pixels, None)
            .expect("the texture fits the device");
        assert!(textures.bind_group(id).is_some());
    }

    // 9. bind_group_invalid_id_returns_none
    {
        let textures = TextureManager::new(ctx.device());
        assert!(textures.bind_group(TextureId(999)).is_none());
    }

    // 10. update_valid_texture
    {
        let mut textures = TextureManager::new(ctx.device());
        let initial = vec![0u8; 32 * 32 * 4];
        let id = textures
            .load_rgba(ctx.device(), ctx.queue(), layout, 32, 32, &initial, None)
            .expect("the texture fits the device");
        let updated = vec![255u8; 32 * 32 * 4];
        let result = textures.update(ctx.queue(), id, &updated);
        assert!(result.is_ok());
    }

    // 11. update_invalid_id_returns_error
    {
        let textures = TextureManager::new(ctx.device());
        let pixels = vec![0u8; 16 * 16 * 4];
        let result = textures.update(ctx.queue(), TextureId(999), &pixels);
        assert!(matches!(result, Err(TextureError::InvalidId(_))));
    }

    // 12. update_wrong_size_returns_error
    {
        let mut textures = TextureManager::new(ctx.device());
        let initial = vec![0u8; 32 * 32 * 4];
        let id = textures
            .load_rgba(ctx.device(), ctx.queue(), layout, 32, 32, &initial, None)
            .expect("the texture fits the device");
        let wrong_size = vec![0u8; 64 * 64 * 4];
        let result = textures.update(ctx.queue(), id, &wrong_size);
        assert!(matches!(result, Err(TextureError::SizeMismatch { .. })));
    }

    // 13. remove_valid_texture
    {
        let mut textures = TextureManager::new(ctx.device());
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

    // 14. remove_invalid_id_returns_error
    {
        let mut textures = TextureManager::new(ctx.device());
        let result = textures.remove(TextureId(999));
        assert!(matches!(result, Err(TextureError::InvalidId(_))));
    }

    // 15. load_image_decodes_png
    {
        let mut textures = TextureManager::new(ctx.device());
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

    // 16. load_image_invalid_data_returns_decode_error
    {
        let mut textures = TextureManager::new(ctx.device());
        let result = textures.load_image(ctx.device(), ctx.queue(), layout, b"not an image", None);
        assert!(matches!(result, Err(TextureError::Decode(_))));
    }

    // 17. load_image_with_mipmaps
    {
        let mut textures = TextureManager::new(ctx.device());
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

    // 18. load_image_from_file_bytes
    {
        let mut textures = TextureManager::new(ctx.device());
        let dir = std::env::temp_dir().join("lumina_test_images");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test_load_image_roundtrip.png");
        std::fs::write(&path, create_test_png(8, 8)).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let result =
            textures.load_image(ctx.device(), ctx.queue(), layout, &bytes, Some("from disk"));
        assert!(result.is_ok());
        let id = result.unwrap();
        assert_eq!(textures.dimensions(id), Some((8, 8)));

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    // 19. load_image_empty_data_returns_error
    {
        let mut textures = TextureManager::new(ctx.device());
        let result = textures.load_image(ctx.device(), ctx.queue(), layout, &[], None);
        assert!(matches!(result, Err(TextureError::Decode(_))));
    }

    // 20. load_with_mipmaps
    {
        let mut textures = TextureManager::new(ctx.device());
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
