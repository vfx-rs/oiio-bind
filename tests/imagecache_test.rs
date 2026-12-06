use std::{path::PathBuf, sync::Arc};

use anyhow::Result;
use oiio::{f16, Error, ImageCache, Roi};

fn fixture_path() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/images/test16.png")
}

/// The OIIO 3.x bridge must keep the cache alive through ImageBuf's
/// std::shared_ptr even after Rust drops its original cache handle.
#[test]
fn imagebuf_retains_its_imagecache() {
    let cache = oiio_sys::imagecache::imagecache_create(false);
    assert!(!cache.is_null());

    let image_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/images/test16.png");
    let imagebuf = unsafe {
        oiio_sys::imagebuf::imagebuf_new_from_file(
            image_path.to_str().expect("test path must be UTF-8"),
            0,
            0,
            cache.clone(),
            std::ptr::null(),
            std::ptr::null_mut(),
        )
    };
    assert!(!imagebuf.is_null());

    drop(cache);

    let retained_cache = oiio_sys::imagebuf::imagebuf_imagecache(
        imagebuf.as_ref().expect("ImageBuf must remain alive"),
    );
    assert!(!retained_cache.is_null());
}

#[test]
fn safe_imagecache_reads_full_image_and_regions() -> Result<()> {
    let mut cache = ImageCache::builder()
        .max_memory_mb(64.0)
        .max_open_files(8)
        .autotile(8)
        .unassociated_alpha(true)
        .build()?;
    let path = fixture_path();
    let spec = cache.image_spec(&path)?;
    assert_eq!(spec.dimensions(), [16, 16, 1]);
    assert_eq!(spec.channel_count(), 4);
    let cached_spec = cache.image_spec_at(&path, 0, 0)?;
    assert_eq!(cached_spec.tile_dimensions()[0], 8);
    assert_eq!(cached_spec.tile_dimensions()[1], 8);

    let full_roi = spec.data_window()?;
    let mut pixels = vec![0_u16; full_roi.element_count()?];
    cache.get_pixels_into(&path, full_roi, &mut pixels)?;
    assert_pixel(&pixels, 0, 0, [65_535, 0, 0, 65_535]);
    assert_pixel(&pixels, 15, 15, [65_535, 65_535, 65_535, 65_535]);

    let first_two = Roi::new(0..2, 0..1, 0..1, 0..4)?;
    let mut subset = vec![0_u16; first_two.element_count()?];
    cache.get_pixels_into(&path, first_two, &mut subset)?;
    assert_eq!(subset, [65_535, 0, 0, 65_535, 61_166, 4_369, 0, 65_535]);

    let green_blue = Roi::new(0..2, 0..1, 0..1, 1..3)?;
    let mut channels = vec![0_u16; green_blue.element_count()?];
    cache.get_pixels_into(&path, green_blue, &mut channels)?;
    assert_eq!(channels, [0, 0, 4_369, 0]);

    cache.invalidate(&path, true)?;
    assert!(!cache.stats().is_empty());
    cache.reset_stats();
    Ok(())
}

#[test]
fn cache_settings_read_back_typed_and_stats_stay_exclusive() -> Result<()> {
    let cache = ImageCache::builder()
        .max_memory_mb(64.0)
        .max_open_files(32)
        .build()?;

    assert_eq!(cache.setting_int("max_open_files")?, Some(32));
    assert_eq!(cache.setting_float("max_memory_MB")?, Some(64.0));
    assert!(cache.setting_string("plugin_searchpath")?.is_some());
    assert_eq!(cache.setting_int("no-such-setting")?, None);

    // The stat: names are the issue-12 race and stay on the exclusive path.
    assert!(cache.setting_int("stat:cache_memory_used").is_err());
    Ok(())
}

#[test]
fn safe_imagecache_zero_fills_outside_data_window() -> Result<()> {
    let cache = ImageCache::new()?;
    let path = fixture_path();
    let roi = Roi::new(-1..1, -1..1, 0..1, 0..4)?;
    let mut pixels = vec![u16::MAX; roi.element_count()?];

    cache.get_pixels_into(&path, roi, &mut pixels)?;

    assert_eq!(&pixels[..12], &[0; 12]);
    assert_eq!(&pixels[12..], &[65_535, 0, 0, 65_535]);
    Ok(())
}

#[test]
fn safe_imagecache_supports_all_sealed_pixel_types() -> Result<()> {
    let cache = ImageCache::new()?;
    let path = fixture_path();
    let corner = Roi::new(0..1, 0..1, 0..1, 0..4)?;

    let mut u8_pixels = [0_u8; 4];
    cache.get_pixels_into(&path, corner, &mut u8_pixels)?;
    assert_eq!(u8_pixels, [255, 0, 0, 255]);

    let mut half_pixels = [f16::ZERO; 4];
    cache.get_pixels_into(&path, corner, &mut half_pixels)?;
    assert_eq!(half_pixels, [f16::ONE, f16::ZERO, f16::ZERO, f16::ONE]);

    let mut float_pixels = [0.0_f32; 4];
    cache.get_pixels_into(&path, corner, &mut float_pixels)?;
    assert_eq!(float_pixels, [1.0, 0.0, 0.0, 1.0]);
    Ok(())
}

#[test]
fn safe_imagecache_rejects_buffers_channels_and_indices_before_reading() -> Result<()> {
    let cache = ImageCache::new()?;
    let path = fixture_path();
    let roi = Roi::new(0..16, 0..16, 0..1, 0..4)?;
    let sentinel = 0xA55A_u16;
    let mut storage = vec![sentinel; 1_040];

    let error = cache
        .get_pixels_into(&path, roi, &mut storage[..1_023])
        .expect_err("short cache buffer must fail");
    assert!(matches!(
        error,
        Error::BufferLength {
            expected: 1_024,
            actual: 1_023
        }
    ));
    assert!(storage.iter().all(|&value| value == sentinel));

    let invalid_channels = Roi::new(0..1, 0..1, 0..1, 3..5)?;
    let error = cache
        .get_pixels_into(&path, invalid_channels, &mut [0_u16; 2])
        .expect_err("out-of-range channels must fail");
    assert!(matches!(error, Error::InvalidRoi(_)));

    let error = cache
        .image_spec_at(&path, u32::MAX, 0)
        .expect_err("indices larger than i32 must fail");
    assert!(matches!(error, Error::InvalidImageSpec(_)));
    Ok(())
}

/// A subimage or mip level past the last one is `Error::InvalidImageLevel`
/// from the cache's spec query, the by-name and handle reads, and the
/// queries built on them, as it is from `ImageInput::image_spec_at`. The
/// cache reports it only in message text, so these returned `Operation`,
/// the variant a file the cache cannot read also gets.
#[test]
fn imagecache_reports_a_level_past_the_last_as_invalid_image_level() -> Result<()> {
    let cache = ImageCache::new()?;
    let path = fixture_path();
    let handle = cache.handle(&path)?;
    let roi = Roi::new(0..1, 0..1, 0..1, 0..1)?;

    for (subimage, mip_level) in [(1, 0), (0, 1), (0, 50), (7, 3)] {
        let is_level_error = |error: &Error| {
            matches!(
                error,
                Error::InvalidImageLevel { subimage: s, mip_level: m }
                    if *s == subimage && *m == mip_level
            )
        };

        let error = cache
            .image_spec_at(&path, subimage, mip_level)
            .expect_err("a missing level must fail");
        assert!(
            is_level_error(&error),
            "image_spec_at({subimage}, {mip_level}): {error:?}"
        );

        let error = cache
            .get_pixels_into_at(&path, subimage, mip_level, roi, &mut [0_u16; 1])
            .expect_err("a missing level must fail");
        assert!(
            is_level_error(&error),
            "get_pixels_into_at({subimage}, {mip_level}): {error:?}"
        );

        let error = handle
            .get_pixels_into_at(subimage, mip_level, roi, &mut [0_u16; 1])
            .expect_err("a missing level must fail");
        assert!(
            is_level_error(&error),
            "handle get_pixels_into_at({subimage}, {mip_level}): {error:?}"
        );
    }

    let error = cache
        .average_color(&path, 1)
        .expect_err("a missing subimage must fail");
    assert!(
        matches!(
            error,
            Error::InvalidImageLevel {
                subimage: 1,
                mip_level: 0
            }
        ),
        "average_color(1): {error:?}"
    );

    // The level that exists still answers.
    assert_eq!(cache.image_spec_at(&path, 0, 0)?.dimensions(), [16, 16, 1]);
    Ok(())
}

#[test]
fn sys_bounded_cache_read_defensively_rejects_short_byte_slice() -> Result<()> {
    let path = fixture_path();
    let mut cache = oiio_sys::imagecache::imagecache_create(false);
    let roi = oiio_sys::imageio::ROI {
        xbegin: 0,
        xend: 16,
        ybegin: 0,
        yend: 16,
        zbegin: 0,
        zend: 1,
        chbegin: 0,
        chend: 4,
    };
    let format = oiio_sys::typedesc::typedesc_from_basetype_arraylen(
        oiio_sys::typedesc::BaseType::Uint16,
        0,
    );
    let sentinel = 0xA5A5_u16;
    let mut storage = vec![sentinel; 1_024];
    let bytes = unsafe { std::slice::from_raw_parts_mut(storage.as_mut_ptr().cast::<u8>(), 2_048) };
    let mut error = String::from("stale error");

    let succeeded = unsafe {
        oiio_sys::imagecache::imagecache_get_pixels_span_with_error(
            cache.pin_mut_unchecked(),
            path.to_str().expect("test path must be UTF-8"),
            0,
            0,
            &roi,
            format,
            &mut bytes[..2_046],
            &mut error,
        )
    };

    assert!(!succeeded);
    assert!(error.contains("destination buffer"));
    assert!(storage.iter().all(|&value| value == sentinel));
    Ok(())
}

#[test]
fn sys_cache_dimensions_copy_retains_a_valid_format() {
    let path = fixture_path();
    let mut cache = oiio_sys::imagecache::imagecache_create(false);
    let spec = unsafe {
        oiio_sys::imagecache::imagecache_get_cache_dimensions_copy(
            cache.pin_mut_unchecked(),
            path.to_str().expect("test path must be UTF-8"),
            0,
            0,
        )
    };

    assert!(!spec.is_null());
    assert!(oiio_sys::imageio::imagespec_valid(
        spec.as_ref().expect("cache dimension spec must exist")
    ));
}

#[test]
fn safe_imagecache_reports_missing_files_and_invalid_settings() {
    assert!(matches!(
        ImageCache::builder().max_memory_mb(f32::NAN).build(),
        Err(Error::InvalidCacheSetting { .. })
    ));
    assert!(matches!(
        ImageCache::builder().max_open_files(0).build(),
        Err(Error::InvalidCacheSetting { .. })
    ));

    let cache = ImageCache::new().expect("cache creation must succeed");
    let path = fixture_path().with_file_name("does-not-exist.png");
    let error = cache
        .image_spec(&path)
        .expect_err("missing image must return an error");
    match error {
        Error::Operation { message, .. } => assert!(!message.is_empty()),
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn imagecache_can_be_shared_across_threads() -> Result<()> {
    let cache = Arc::new(ImageCache::new()?);
    let barrier = Arc::new(std::sync::Barrier::new(4));
    let path = fixture_path();
    let roi = Roi::new(0..16, 0..16, 0..1, 0..4)?;
    let mut threads = Vec::new();

    for _ in 0..4 {
        let cache = Arc::clone(&cache);
        let barrier = Arc::clone(&barrier);
        let path = path.clone();
        threads.push(std::thread::spawn(move || {
            barrier.wait();
            for _ in 0..32 {
                let mut pixels = vec![0_u16; 1_024];
                cache.get_pixels_into(&path, roi, &mut pixels).unwrap();
                assert_pixel(&pixels, 15, 15, [65_535, 65_535, 65_535, 65_535]);
            }
        }));
    }

    for thread in threads {
        thread.join().expect("cache worker must not panic");
    }
    Ok(())
}

fn assert_pixel(pixels: &[u16], x: usize, y: usize, expected: [u16; 4]) {
    let offset = (y * 16 + x) * 4;
    assert_eq!(pixels[offset..offset + 4], expected);
}

/// Pixels right of the data window read as zero through both cache paths,
/// even inside a tile that reaches past the window.
///
/// The fixture is 100x100, one float channel, with 64x64 tiles whose
/// padding columns hold 9.0; the safe ImageOutput cannot write padding, so
/// it is a file. OpenImageIO copies a contiguous read tile by tile and
/// clips each span to the tile, not to the window, so columns 100..120 used
/// to come back as the tile's padding: the file's 9.0 here, and the cache's
/// uninitialised allocation for an OpenEXR or autotiled scanline file.
#[test]
fn cached_reads_zero_the_columns_right_of_the_data_window() -> Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/images/tiled_pad9.tif");
    let cache = ImageCache::new()?;
    let spec = cache.image_spec_at(&path, 0, 0)?;
    assert_eq!(spec.dimensions(), [100, 100, 1]);
    let roi = Roi::new(0..120, 50..52, 0..1, 0..1)?;

    let mut by_name = vec![-1.0_f32; roi.element_count()?];
    cache.get_pixels_into(&path, roi, &mut by_name)?;
    for row in by_name.chunks(120) {
        assert!(row[..100].iter().all(|&value| value == 1.0), "{row:?}");
        assert_eq!(&row[100..], &[0.0_f32; 20][..], "padding leaked");
    }

    let handle = cache.handle(&path)?;
    let mut by_handle = vec![-1.0_f32; roi.element_count()?];
    handle.get_pixels_into(roi, &mut by_handle)?;
    assert_eq!(by_handle, by_name);

    // Converted reads and reads starting past the window agree.
    let past = Roi::new(100..110, 0..1, 0..1, 0..1)?;
    let mut halves = vec![f16::from_f32(-1.0); past.element_count()?];
    cache.get_pixels_into(&path, past, &mut halves)?;
    assert!(
        halves.iter().all(|value| value.to_f32() == 0.0),
        "{halves:?}"
    );
    Ok(())
}
