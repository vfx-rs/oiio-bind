//! ImageBuf: allocation, lazy file attachment, pixel transfer, and writing.

mod common;

use common::{f16_ramp, f32_ramp, write_image, ScratchDir};
use oiio::{f16, AttributeValue, Error, ImageBuf, ImageOutput, ImageSpec, PixelFormat, Storage};

fn fixture(scratch: &ScratchDir, name: &str) -> (std::path::PathBuf, ImageSpec, Vec<f32>) {
    let path = scratch.file(name);
    let spec = ImageSpec::new(12, 8, 3, PixelFormat::F32).unwrap();
    let pixels = f32_ramp(spec.element_count().unwrap());
    write_image(&path, &spec, &pixels).unwrap();
    (path, spec, pixels)
}

#[test]
fn allocates_a_zeroed_image() {
    let spec = ImageSpec::new(6, 4, 3, PixelFormat::F32).unwrap();
    let image = ImageBuf::new(&spec).unwrap();

    assert!(image.is_initialized());
    assert_eq!(image.storage(), Storage::Local);
    assert_eq!(image.channel_count(), 3);
    assert_eq!(image.spec().unwrap().dimensions(), [6, 4, 1]);

    let roi = spec.data_window().unwrap();
    let mut pixels = vec![1.0_f32; roi.element_count().unwrap()];
    image.get_pixels_into(roi, &mut pixels).unwrap();
    assert!(pixels.iter().all(|&value| value == 0.0));
}

#[test]
fn attaching_to_a_file_does_not_read_pixels_until_asked() {
    let scratch = ScratchDir::new("buflazy");
    let (path, spec, written) = fixture(&scratch, "image.exr");

    let mut image = ImageBuf::from_path(&path).unwrap();
    // The specification is available without having read any pixels.
    assert!(image.is_initialized());
    assert_eq!(image.spec().unwrap().dimensions(), spec.dimensions());
    assert_eq!(image.file_format_name(), "openexr");
    assert!(image.name().contains("image.exr"));

    image.read().unwrap();
    assert_ne!(image.storage(), Storage::Uninitialized);

    let roi = spec.data_window().unwrap();
    let mut pixels = vec![0.0_f32; roi.element_count().unwrap()];
    image.get_pixels_into(roi, &mut pixels).unwrap();
    assert_eq!(pixels, written);
}

#[test]
fn round_trips_pixels_through_a_region() {
    let spec = ImageSpec::new(8, 8, 3, PixelFormat::F32).unwrap();
    let mut image = ImageBuf::new(&spec).unwrap();

    // Write a 4x4 block into the middle, then read back the whole image.
    let block = spec
        .data_window()
        .unwrap()
        .with_x(2..6)
        .unwrap()
        .with_y(2..6)
        .unwrap();
    let values: Vec<f32> = (0..block.element_count().unwrap())
        .map(|index| index as f32 + 1.0)
        .collect();
    image.set_pixels(block, &values).unwrap();

    let mut read_back = vec![0.0_f32; block.element_count().unwrap()];
    image.get_pixels_into(block, &mut read_back).unwrap();
    assert_eq!(read_back, values);

    // Everything outside the block is still zero.
    let whole = spec.data_window().unwrap();
    let mut all = vec![0.0_f32; whole.element_count().unwrap()];
    image.get_pixels_into(whole, &mut all).unwrap();
    let inside_count = block.element_count().unwrap();
    let nonzero = all.iter().filter(|&&value| value != 0.0).count();
    assert_eq!(nonzero, inside_count);
}

#[test]
fn converts_between_pixel_types_on_transfer() {
    let scratch = ScratchDir::new("bufconvert");
    let path = scratch.file("half.exr");

    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F16).unwrap();
    let written = f16_ramp(spec.element_count().unwrap());
    write_image(&path, &spec, &written).unwrap();

    let mut image = ImageBuf::from_path(&path).unwrap();
    image.read().unwrap();
    assert_eq!(image.spec().unwrap().format(), PixelFormat::F16);

    // Ask for float even though the image holds half; ImageBuf converts.
    let roi = spec.data_window().unwrap();
    let mut as_float = vec![0.0_f32; roi.element_count().unwrap()];
    image.get_pixels_into(roi, &mut as_float).unwrap();

    let expected: Vec<f32> = written.iter().map(|value| value.to_f32()).collect();
    assert_eq!(as_float, expected);
}

#[test]
fn reads_a_subimage_and_mip_level() {
    let scratch = ScratchDir::new("bufmip");
    let path = scratch.file("mipped.exr");

    let levels: Vec<ImageSpec> = [(16_u32, 16_u32), (8, 8), (4, 4), (2, 2), (1, 1)]
        .into_iter()
        .map(|(width, height)| {
            ImageSpec::new(width, height, 3, PixelFormat::F16)
                .unwrap()
                .with_tile_size([4, 4, 1])
                .unwrap()
                .with_attribute("textureformat", "Plain Texture")
        })
        .collect();

    let mut output = oiio::ImageOutput::create(&path, &levels[0]).unwrap();
    for (index, level) in levels.iter().enumerate() {
        if index > 0 {
            output.append_mip_level(level).unwrap();
        }
        output
            .write_image(&f16_ramp(level.element_count().unwrap()))
            .unwrap();
    }
    output.close().unwrap();

    // The 8x8 level, not the base image.
    let mut image = ImageBuf::from_path_at(&path, 0, 1).unwrap();
    image.read_at(0, 1, None).unwrap();
    assert_eq!(image.spec().unwrap().dimensions(), [8, 8, 1]);

    let expected = f16_ramp(levels[1].element_count().unwrap());
    let roi = image.spec().unwrap().data_window().unwrap();
    let mut pixels = vec![f16::ZERO; roi.element_count().unwrap()];
    image.get_pixels_into(roi, &mut pixels).unwrap();
    assert_eq!(pixels, expected);
}

/// A subimage or mip level past the last one is `Error::InvalidImageLevel`
/// from every buffer path that takes one, the variant
/// `ImageInput::image_spec_at` returns for the same request.
///
/// OpenImageIO tells a buffer about a missing level only in message text, so
/// `from_path_at` returned `OpenImage` for it, with the message repeated
/// twice, and `read_at` and `read_channels_at` returned `Operation`. A caller
/// probing for levels had to match three variants, two of which also mean a
/// file that cannot be read at all.
#[test]
fn a_level_past_the_last_is_invalid_image_level_on_every_path() {
    let scratch = ScratchDir::new("buflevelpast");
    let mipped = scratch.file("mipped.exr");
    // OpenEXR declares every level down to 1x1, so all five are written.
    let levels: Vec<ImageSpec> = [16_u32, 8, 4, 2, 1]
        .into_iter()
        .map(|size| {
            ImageSpec::new(size, size, 3, PixelFormat::F16)
                .unwrap()
                .with_tile_size([4, 4, 1])
                .unwrap()
                .with_attribute("textureformat", "Plain Texture")
        })
        .collect();
    let mut output = ImageOutput::create(&mipped, &levels[0]).unwrap();
    for (index, level) in levels.iter().enumerate() {
        if index > 0 {
            output.append_mip_level(level).unwrap();
        }
        output
            .write_image(&f16_ramp(level.element_count().unwrap()))
            .unwrap();
    }
    output.close().unwrap();
    // TIFF is a format whose buffers cannot count their subimages.
    let (flat, _, _) = fixture(&scratch, "flat.tif");

    let cases = [
        (&mipped, 0, 5),
        (&mipped, 0, 50),
        (&mipped, 1, 0),
        (&flat, 1, 0),
        (&flat, 0, 1),
    ];
    for (path, subimage, mip_level) in cases {
        let is_level_error = |error: &Error| {
            matches!(
                error,
                Error::InvalidImageLevel { subimage: s, mip_level: m }
                    if *s == subimage && *m == mip_level
            )
        };
        let name = path.file_name().unwrap().to_string_lossy();

        let error = ImageBuf::from_path_at(path, subimage, mip_level).unwrap_err();
        assert!(
            is_level_error(&error),
            "from_path_at({subimage}, {mip_level}) on {name}: {error:?}"
        );

        let mut image = ImageBuf::from_path(path).unwrap();
        let error = image.read_at(subimage, mip_level, None).unwrap_err();
        assert!(
            is_level_error(&error),
            "read_at({subimage}, {mip_level}) on {name}: {error:?}"
        );

        let mut image = ImageBuf::from_path(path).unwrap();
        let error = image
            .read_channels_at(subimage, mip_level, 0..1, None)
            .unwrap_err();
        assert!(
            is_level_error(&error),
            "read_channels_at({subimage}, {mip_level}) on {name}: {error:?}"
        );
    }

    // The last level that exists still attaches and reads.
    let mut image = ImageBuf::from_path_at(&mipped, 0, 4).unwrap();
    image.read().unwrap();
    assert_eq!(image.spec().unwrap().dimensions(), [1, 1, 1]);

    // A file that cannot be opened is still OpenImage, at any level, and
    // its message is said once.
    let missing = scratch.file("missing.exr");
    for (subimage, mip_level) in [(0, 0), (0, 1)] {
        match ImageBuf::from_path_at(&missing, subimage, mip_level).unwrap_err() {
            Error::OpenImage { message, .. } => {
                let first_line = message.lines().next().unwrap_or_default();
                assert!(!first_line.is_empty(), "no message");
                assert_eq!(
                    message.matches(first_line).count(),
                    1,
                    "the message is repeated: {message:?}"
                );
            }
            other => panic!("a missing file should be OpenImage, got {other:?}"),
        }
    }
}

/// `read` reads the level the buffer is attached to, not level zero.
///
/// The test above passes the indices twice, once to `from_path_at` and again
/// to `read_at`, and had to: `read` used to call `read_at(0, 0, None)`
/// whatever the buffer was opened on. So a buffer attached to mip level 1,
/// whose `spec` reported the 8 by 8 level and whose `mip_level` reported 1,
/// came back from `read` holding the 16 by 16 base image with `mip_level` at
/// 0. Nothing was returned to say so. OpenImageIO's `read` defaults both
/// indices to zero, which is visible in a C++ call signature and invisible
/// behind a Rust method that takes no arguments at all.
///
/// On a colour-coded pyramid, where every level is a different colour, the
/// consequence is a lookup that silently answers from the wrong level.
#[test]
fn read_uses_the_level_the_buffer_was_attached_to() {
    let scratch = ScratchDir::new("bufmiplevel");
    let path = scratch.file("mipped.exr");

    let sizes = [(16_u32, 16_u32), (8, 8), (4, 4), (2, 2), (1, 1)];
    let levels: Vec<ImageSpec> = sizes
        .into_iter()
        .map(|(width, height)| {
            ImageSpec::new(width, height, 3, PixelFormat::F16)
                .unwrap()
                .with_tile_size([4, 4, 1])
                .unwrap()
                .with_attribute("textureformat", "Plain Texture")
        })
        .collect();

    let mut output = oiio::ImageOutput::create(&path, &levels[0]).unwrap();
    for (index, level) in levels.iter().enumerate() {
        if index > 0 {
            output.append_mip_level(level).unwrap();
        }
        output
            .write_image(&f16_ramp(level.element_count().unwrap()))
            .unwrap();
    }
    output.close().unwrap();

    for (index, (width, height)) in sizes.iter().enumerate() {
        let level = index as u32;
        let mut image = ImageBuf::from_path_at(&path, 0, level).unwrap();

        // What the buffer says it is attached to, before any pixel is read.
        assert_eq!(image.mip_level(), level);
        assert_eq!(image.spec().unwrap().dimensions(), [*width, *height, 1]);

        // `read` with no arguments, which is the call that used to discard it.
        image.read().unwrap();
        assert_eq!(
            image.spec().unwrap().dimensions(),
            [*width, *height, 1],
            "read() should have kept mip level {level}"
        );
        assert_eq!(image.mip_level(), level);

        // And the pixels are that level's, not the base image's.
        let expected = f16_ramp(levels[index].element_count().unwrap());
        let roi = image.spec().unwrap().data_window().unwrap();
        let mut pixels = vec![f16::ZERO; roi.element_count().unwrap()];
        image.get_pixels_into(roi, &mut pixels).unwrap();
        assert_eq!(pixels, expected, "mip level {level} held the wrong pixels");
    }
}

#[test]
fn writes_an_image_to_a_file() {
    let scratch = ScratchDir::new("bufwrite");
    let path = scratch.file("written.exr");

    let spec = ImageSpec::new(5, 3, 3, PixelFormat::F32).unwrap();
    let mut image = ImageBuf::new(&spec).unwrap();
    let roi = spec.data_window().unwrap();
    let values = f32_ramp(roi.element_count().unwrap());
    image.set_pixels(roi, &values).unwrap();

    image.write(&path).unwrap();
    assert!(path.exists());

    // Read it back through a fresh buffer.
    let mut read_back = ImageBuf::from_path(&path).unwrap();
    read_back.read().unwrap();
    let mut pixels = vec![0.0_f32; roi.element_count().unwrap()];
    read_back.get_pixels_into(roi, &mut pixels).unwrap();
    assert_eq!(pixels, values);
}

#[test]
fn writes_in_a_chosen_pixel_format() {
    let scratch = ScratchDir::new("bufformat");
    let path = scratch.file("half.exr");

    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap();
    let mut image = ImageBuf::new(&spec).unwrap();
    image.write_as(&path, Some(PixelFormat::F16)).unwrap();

    let read_back = ImageBuf::from_path(&path).unwrap();
    assert_eq!(read_back.spec().unwrap().format(), PixelFormat::F16);
}

#[test]
fn write_as_writes_the_requested_bit_depth_over_an_inherited_one() {
    // A buffer read from a 10-bit DPX or Cineon file carries
    // oiio:BitsPerSample=10, and the TIFF writer honours that attribute for
    // uint16. An explicit format must win over it, the way oiiotool -d does.
    let scratch = ScratchDir::new("bufbitdepth");
    let spec = ImageSpec::new(2, 2, 3, PixelFormat::F32)
        .unwrap()
        .with_attribute("oiio:BitsPerSample", 10);
    let mut image = ImageBuf::new(&spec).unwrap();
    // 32769 is not on the 10-bit grid: a 10-bit file would return 32799.
    let value = 32769.0 / 65535.0;
    image.set_pixel_at(0, 0, &[value, value, value]).unwrap();

    let path = scratch.file("explicit_u16.tif");
    image.write_as(&path, Some(PixelFormat::U16)).unwrap();
    let mut back = ImageBuf::from_path(&path).unwrap();
    back.read().unwrap();
    let back_spec = back.spec().unwrap();
    assert_eq!(
        back_spec.attribute("oiio:BitsPerSample"),
        Some(&AttributeValue::Int(16)),
        "write_as(Some(U16)) should write 16 bits per sample"
    );
    let window = back_spec.data_window().unwrap();
    let mut pixels = vec![0_u16; window.element_count().unwrap()];
    back.get_pixels_into(window, &mut pixels).unwrap();
    assert_eq!(pixels[..3], [32769, 32769, 32769]);

    // The buffer's own metadata is left as it was.
    assert_eq!(
        image.spec().unwrap().attribute("oiio:BitsPerSample"),
        Some(&AttributeValue::Int(10))
    );

    // A write that names no format keeps the inherited depth.
    let spec = ImageSpec::new(2, 2, 3, PixelFormat::U16)
        .unwrap()
        .with_attribute("oiio:BitsPerSample", 10);
    let mut image = ImageBuf::new(&spec).unwrap();
    let path = scratch.file("inherited.tif");
    image.write(&path).unwrap();
    let back = ImageBuf::from_path(&path).unwrap();
    assert_eq!(
        back.spec().unwrap().attribute("oiio:BitsPerSample"),
        Some(&AttributeValue::Int(10))
    );
}

#[test]
fn write_to_round_trips_and_guards_every_mismatch() {
    let scratch = ScratchDir::new("bufwriteto");
    let spec = ImageSpec::new(8, 6, 3, PixelFormat::F32).unwrap();
    let mut buffer = ImageBuf::new(&spec).unwrap();
    let roi = spec.data_window().unwrap();
    let values = f32_ramp(roi.element_count().unwrap());
    buffer.set_pixels(roi, &values).unwrap();

    // The round trip, leaving the writer open for the caller to close.
    let path = scratch.file("roundtrip.exr");
    let mut output = ImageOutput::create(&path, &spec).unwrap();
    buffer.write_to(&mut output).unwrap();
    output.close().unwrap();
    let mut back = ImageBuf::from_path(&path).unwrap();
    back.read().unwrap();
    let mut pixels = vec![0.0_f32; roi.element_count().unwrap()];
    back.get_pixels_into(roi, &mut pixels).unwrap();
    assert_eq!(pixels, values);

    // A larger writer window would read past the buffer; refused before the
    // native call, and the writer still works afterwards.
    let big = ImageSpec::new(16, 16, 3, PixelFormat::F32).unwrap();
    let mut output = ImageOutput::create(&scratch.file("big.exr"), &big).unwrap();
    assert!(matches!(
        buffer.write_to(&mut output),
        Err(Error::InvalidImageSpec(_))
    ));
    output.write_image(&vec![0.0_f32; 16 * 16 * 3]).unwrap();
    output.close().unwrap();

    // A channel-count mismatch is the per-pixel overrun; refused.
    let wide = ImageSpec::new(8, 6, 4, PixelFormat::F32).unwrap();
    let mut output = ImageOutput::create(&scratch.file("wide.exr"), &wide).unwrap();
    assert!(matches!(
        buffer.write_to(&mut output),
        Err(Error::InvalidImageSpec(_))
    ));

    // A shifted data window would silently shift the pixels; refused, and
    // the message names the origin.
    let shifted_spec = ImageSpec::new(8, 6, 3, PixelFormat::F32)
        .unwrap()
        .with_origin([4, 4, 0]);
    let mut shifted = ImageBuf::new(&shifted_spec).unwrap();
    let mut output = ImageOutput::create(&scratch.file("shifted.exr"), &spec).unwrap();
    let error = shifted.write_to(&mut output).unwrap_err();
    assert!(error.to_string().contains("origin"), "{error}");

    // Deep and flat cannot be mixed in either direction.
    let deep_spec = ImageSpec::new(8, 6, 3, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "Z"])
        .unwrap()
        .as_deep();
    let mut deep_writer = ImageOutput::create(&scratch.file("deep.exr"), &deep_spec).unwrap();
    let error = buffer.write_to(&mut deep_writer).unwrap_err();
    assert!(error.to_string().contains("deep"), "{error}");
    let mut deep_buffer = ImageBuf::new(&deep_spec).unwrap();
    let mut flat_writer = ImageOutput::create(&scratch.file("flat.exr"), &spec).unwrap();
    let error = deep_buffer.write_to(&mut flat_writer).unwrap_err();
    assert!(error.to_string().contains("flat"), "{error}");

    // The writer's opened format governs the file: an F32 buffer through a
    // U8 writer converts, so formats are deliberately not compared.
    let as_u8 = ImageSpec::new(8, 6, 3, PixelFormat::U8).unwrap();
    let png = scratch.file("converted.png");
    let mut output = ImageOutput::create(&png, &as_u8).unwrap();
    let mut unit = ImageBuf::new(&spec).unwrap();
    unit.set_pixels(roi, &vec![1.0_f32; roi.element_count().unwrap()])
        .unwrap();
    unit.write_to(&mut output).unwrap();
    output.close().unwrap();
    assert_eq!(
        ImageBuf::from_path(&png).unwrap().spec().unwrap().format(),
        PixelFormat::U8
    );

    // A partially written subimage cannot take a whole-image write.
    let mut output = ImageOutput::create(&scratch.file("partial.exr"), &spec).unwrap();
    output.write_scanlines(0..2, &f32_ramp(8 * 2 * 3)).unwrap();
    let error = buffer.write_to(&mut output).unwrap_err();
    assert!(error.to_string().contains("already written"), "{error}");

    // An uninitialized buffer has nothing to write.
    let mut nothing = ImageBuf::empty().unwrap();
    let mut output = ImageOutput::create(&scratch.file("none.exr"), &spec).unwrap();
    let error = nothing.write_to(&mut output).unwrap_err();
    assert!(error.to_string().contains("no specification"), "{error}");
}

#[test]
fn write_to_reaches_every_subimage_of_a_multipart_file() {
    let scratch = ScratchDir::new("bufwritetomulti");
    let spec = ImageSpec::new(4, 4, 1, PixelFormat::U8).unwrap();
    let roi = spec.data_window().unwrap();

    let mut first = ImageBuf::new(&spec).unwrap();
    first.set_pixels(roi, &[10_u8; 16]).unwrap();
    let mut second = ImageBuf::new(&spec).unwrap();
    second.set_pixels(roi, &[200_u8; 16]).unwrap();

    let path = scratch.file("multi.tif");
    let mut output = ImageOutput::create(&path, &spec).unwrap();
    first.write_to(&mut output).unwrap();
    output.append_subimage(&spec).unwrap();
    second.write_to(&mut output).unwrap();
    output.close().unwrap();

    for (index, expected) in [(0, 10_u8), (1, 200_u8)] {
        let mut image = ImageBuf::from_path_at(&path, index, 0).unwrap();
        image.read_at(index, 0, None).unwrap();
        let mut pixels = vec![0_u8; 16];
        image.get_pixels_into(roi, &mut pixels).unwrap();
        assert!(pixels.iter().all(|&value| value == expected));
    }
}

#[test]
fn reads_a_channel_subset_of_a_written_file() {
    let scratch = ScratchDir::new("bufsubset");
    let (path, _spec, written) = fixture(&scratch, "image.exr");

    let mut image = ImageBuf::from_path(&path).unwrap();
    image.read_channels(1..3).unwrap();

    // The buffer is shaped to the subset, renumbered from zero...
    assert_eq!(image.channel_count(), 2);
    assert_eq!(image.spec().unwrap().channel_names(), ["G", "B"]);
    assert_eq!(image.storage(), Storage::Local);
    // ...while the native spec still describes the whole file.
    assert_eq!(image.native_spec().unwrap().channel_count(), 3);

    let roi = image.spec().unwrap().data_window().unwrap();
    let mut pixels = vec![0.0_f32; roi.element_count().unwrap()];
    image.get_pixels_into(roi, &mut pixels).unwrap();
    let expected: Vec<f32> = written
        .chunks(3)
        .flat_map(|pixel| [pixel[1], pixel[2]])
        .collect();
    assert_eq!(pixels, expected);
}

#[test]
fn refuses_an_empty_or_reversed_channel_range() {
    let scratch = ScratchDir::new("bufsubsetempty");
    let (path, _spec, _written) = fixture(&scratch, "image.exr");
    let mut image = ImageBuf::from_path(&path).unwrap();

    // Without the guard, an empty range is a heap overflow (the reader
    // clamps chend up to chbegin + 1 into a zero-channel allocation) and a
    // reversed one is a negative resize that terminates the process.
    assert!(matches!(
        image.read_channels(2..2),
        Err(Error::InvalidRoi(_))
    ));
    #[allow(clippy::reversed_empty_ranges)]
    let reversed = image.read_channels(3..1);
    assert!(matches!(reversed, Err(Error::InvalidRoi(_))));
    // The buffer still holds every channel, untouched by the refused calls.
    assert_eq!(image.channel_count(), 3);
}

#[test]
fn refuses_a_channel_range_past_the_native_count() {
    let scratch = ScratchDir::new("bufsubsetend");
    let (path, _spec, _written) = fixture(&scratch, "image.exr");
    let mut image = ImageBuf::from_path(&path).unwrap();

    // OpenImageIO would clamp past-the-end down to the native count and
    // report success with fewer channels than asked for.
    assert!(matches!(
        image.read_channels(1..4),
        Err(Error::InvalidRoi(_))
    ));
    assert!(matches!(
        image.read_channels(0..4),
        Err(Error::InvalidRoi(_))
    ));
    // The buffer still holds every channel, untouched by the refused calls.
    assert_eq!(image.channel_count(), 3);
}

#[test]
fn a_same_size_subset_swap_is_reported_not_silently_kept() {
    let scratch = ScratchDir::new("bufsubsetswap");
    let (path, _spec, _written) = fixture(&scratch, "image.exr");
    let mut image = ImageBuf::from_path(&path).unwrap();
    image.read_channels(1..3).unwrap();

    // OpenImageIO's re-read early-out compares only the channel count, so
    // it keeps G,B while reporting success for R,G. The wrapper must
    // either deliver R,G (should upstream fix the early-out) or say what
    // happened — never succeed holding the wrong channels.
    match image.read_channels(0..2) {
        Ok(()) => assert_eq!(image.spec().unwrap().channel_names(), ["R", "G"]),
        Err(Error::Operation { operation, .. }) => {
            assert_eq!(operation, "read image buffer channels")
        }
        Err(other) => panic!("unexpected error kind: {other:?}"),
    }
    // Whatever the outcome, the buffer's spec tells the truth.
    assert_eq!(image.channel_count(), 2);
}

/// NDC coordinates span the display window; the shims used to forward to
/// the pixel-space interpolators, so every NDC lookup sampled the corner.
#[test]
fn ndc_interpolation_addresses_the_display_window() {
    use oiio::Wrap;
    let spec = ImageSpec::new(64, 1, 1, PixelFormat::F32).unwrap();
    let mut buffer = ImageBuf::new(&spec).unwrap();
    let roi = spec.data_window().unwrap();
    let ramp: Vec<f32> = (0..64).map(|x| x as f32).collect();
    buffer.set_pixels(roi, &ramp).unwrap();

    let mut ndc = [0.0_f32];
    buffer
        .interpolated_pixel_ndc_into(0.5, 0.5, Wrap::Clamp, &mut ndc)
        .unwrap();
    let mut pixel_space = [0.0_f32];
    buffer
        .interpolated_pixel_into(32.0, 0.5, Wrap::Clamp, &mut pixel_space)
        .unwrap();
    assert_eq!(
        ndc[0], pixel_space[0],
        "NDC 0.5 is the display window's middle, not pixel coordinate 0.5"
    );
    assert!(
        (ndc[0] - 31.5).abs() < 1.0,
        "the middle of the ramp: {ndc:?}"
    );

    // An oversized slice's tail is zeroed by the crate, as documented.
    let mut wide = [9.0_f32; 4];
    buffer
        .pixel_at_into(1, 0, Wrap::Default, &mut wide)
        .unwrap();
    assert_eq!(&wide[1..], &[0.0; 3], "the tail is zeroed: {wide:?}");
}

#[test]
fn point_access_reads_writes_and_interpolates() {
    use oiio::Wrap;

    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap();
    let mut buffer = ImageBuf::new(&spec).unwrap();
    buffer.set_pixel_at(1, 1, &[0.25, 0.5, 0.75]).unwrap();

    // Point reads, inside and outside the window.
    assert_eq!(buffer.channel_at(1, 1, 1, Wrap::Default).unwrap(), 0.5);
    assert_eq!(
        buffer.channel_at(100, 100, 1, Wrap::Black).unwrap(),
        0.0,
        "outside with black wrap is zero"
    );

    let mut pixel = [0.0_f32; 3];
    buffer.pixel_at_into(1, 1, Wrap::Clamp, &mut pixel).unwrap();
    assert_eq!(pixel, [0.25, 0.5, 0.75]);

    // A write outside the window is an error, not a silent no-op.
    assert!(buffer.set_pixel_at(10, 10, &[1.0, 1.0, 1.0]).is_err());

    // Interpolation midway between the written pixel and its zero neighbour.
    let mut mid = [0.0_f32; 3];
    buffer
        .interpolated_pixel_into(2.0, 1.5, Wrap::Black, &mut mid)
        .unwrap();
    assert!(
        mid[1] > 0.0 && mid[1] < 0.5,
        "halfway out of the bright pixel: {mid:?}"
    );

    // The slice must measure the channel count exactly.
    let mut short = [0.0_f32; 2];
    assert!(buffer
        .interpolated_pixel_into(2.0, 1.5, Wrap::Black, &mut short)
        .is_err());

    // NDC addressing spans the display window.
    let mut centre = [0.0_f32; 3];
    buffer
        .interpolated_pixel_ndc_into(0.375, 0.375, Wrap::Black, &mut centre)
        .unwrap();

    // Periodic wrap needs a real display window; a deep buffer is refused
    // outright.
    let deep_spec = ImageSpec::new(2, 2, 1, PixelFormat::F32).unwrap().as_deep();
    let deep = ImageBuf::new(&deep_spec).unwrap();
    assert!(deep.channel_at(0, 0, 0, Wrap::Black).is_err());
}

#[test]
fn metadata_setters_move_windows_and_merge_attributes() {
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap();
    let mut buffer = ImageBuf::new(&spec).unwrap();

    // Move the data window; the display window follows the setter.
    buffer.set_origin([10, 20, 0]);
    assert_eq!(buffer.spec().unwrap().origin(), [10, 20, 0]);

    buffer.set_full_window([0, 0, 0], [64, 32, 1]).unwrap();
    assert_eq!(buffer.spec().unwrap().full_dimensions(), [64, 32, 1]);

    // A zero-sized display window is refused before OpenImageIO stores it.
    assert!(buffer.set_full_window([0, 0, 0], [0, 32, 1]).is_err());

    let display = oiio::Roi::new(0..128, 0..64, 0..1, 0..3).unwrap();
    buffer.set_display_window(display);
    assert_eq!(buffer.spec().unwrap().full_dimensions(), [128, 64, 1]);

    buffer.set_orientation(6).unwrap();
    assert!(buffer.set_orientation(9).is_err(), "EXIF stops at 8");

    // Metadata copies and merges between buffers.
    let mut tagged = ImageBuf::new(&spec).unwrap();
    let source = ImageBuf::new(
        &spec
            .clone()
            .with_attribute("Software", "oiio-bind")
            .with_attribute("Artist", "Kim"),
    )
    .unwrap();
    tagged.copy_metadata(&source);
    assert!(tagged.spec().unwrap().attribute("Software").is_some());

    let mut merged = ImageBuf::new(&spec).unwrap();
    merged.merge_metadata(&source, false, "^Artist$").unwrap();
    let spec_after = merged.spec().unwrap();
    assert!(spec_after.attribute("Artist").is_some());
    assert!(
        spec_after.attribute("Software").is_none(),
        "the pattern selected only Artist"
    );

    // An invalid pattern is an error, not a regex_error abort.
    assert!(merged.merge_metadata(&source, false, "[unclosed").is_err());
}

#[test]
fn buffer_state_reports_subimage_mip_and_threads() {
    let mut buffer = ImageBuf::new(&ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap()).unwrap();
    assert_eq!(buffer.subimage(), 0, "a spec-built buffer is subimage 0");
    assert_eq!(buffer.mip_level(), 0);

    assert_eq!(buffer.threads(), 0, "zero means the global default");
    buffer.set_threads(2).unwrap();
    assert_eq!(buffer.threads(), 2);
    buffer.set_threads(0).unwrap();
    assert_eq!(buffer.threads(), 0);
}

#[test]
fn cloning_copies_the_pixels() {
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap();
    let mut original = ImageBuf::new(&spec).unwrap();
    let roi = spec.data_window().unwrap();
    let values = f32_ramp(roi.element_count().unwrap());
    original.set_pixels(roi, &values).unwrap();

    let mut copy = original.clone();

    // Changing the copy must not change the original.
    let zeros = vec![0.0_f32; roi.element_count().unwrap()];
    copy.set_pixels(roi, &zeros).unwrap();

    let mut from_original = vec![0.0_f32; roi.element_count().unwrap()];
    original.get_pixels_into(roi, &mut from_original).unwrap();
    assert_eq!(from_original, values);

    let mut from_copy = vec![1.0_f32; roi.element_count().unwrap()];
    copy.get_pixels_into(roi, &mut from_copy).unwrap();
    assert!(from_copy.iter().all(|&value| value == 0.0));

    // try_clone is the same copy with the failure reportable: OpenImageIO's
    // copy constructor swallows its own allocation failure and hands back a
    // copy whose first read would crash, so the crate checks for it.
    let fallible = original.try_clone().unwrap();
    let mut from_fallible = vec![0.0_f32; roi.element_count().unwrap()];
    fallible.get_pixels_into(roi, &mut from_fallible).unwrap();
    assert_eq!(from_fallible, values);
}

#[test]
fn rejects_a_buffer_that_does_not_match_the_region() {
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap();
    let mut image = ImageBuf::new(&spec).unwrap();
    let roi = spec.data_window().unwrap();

    let mut short = vec![0.0_f32; roi.element_count().unwrap() - 1];
    assert!(matches!(
        image.get_pixels_into(roi, &mut short),
        Err(Error::BufferLength { .. })
    ));

    let long = vec![0.0_f32; roi.element_count().unwrap() + 1];
    assert!(matches!(
        image.set_pixels(roi, &long),
        Err(Error::BufferLength { .. })
    ));
}

#[test]
fn reports_a_missing_file() {
    let scratch = ScratchDir::new("bufmissing");
    let missing = scratch.file("does-not-exist.exr");
    assert!(matches!(
        ImageBuf::from_path(&missing),
        Err(Error::OpenImage { .. })
    ));
}

/// Regression test: `name()` and `file_format_name()` return a borrowed
/// string. Both once pointed into a destroyed temporary, so they returned
/// whatever happened to be in freed memory. Reading each repeatedly, with
/// unrelated allocation in between, would surface that again.
#[test]
fn borrowed_names_stay_valid() {
    let scratch = ScratchDir::new("bufnames");
    let (path, _, _) = fixture(&scratch, "named.exr");

    let image = ImageBuf::from_path(&path).unwrap();
    let expected_format = "openexr";

    for _ in 0..64 {
        assert_eq!(image.file_format_name(), expected_format);
        assert!(image.name().contains("named.exr"));

        // Churn the allocator; a dangling borrow would be overwritten.
        let noise: Vec<String> = (0..32).map(|i| format!("scratch value {i}")).collect();
        assert_eq!(noise.len(), 32);

        assert_eq!(image.file_format_name(), expected_format);
        assert!(image.name().contains("named.exr"));
    }
}

#[test]
fn make_writable_promotes_a_file_backed_image() {
    let scratch = ScratchDir::new("bufwritable");
    let (path, spec, written) = fixture(&scratch, "image.exr");

    let mut image = ImageBuf::from_path(&path).unwrap();
    image.make_writable().unwrap();
    assert_eq!(image.storage(), Storage::Local);

    // It is now editable in place.
    let roi = spec.data_window().unwrap();
    let zeros = vec![0.0_f32; roi.element_count().unwrap()];
    image.set_pixels(roi, &zeros).unwrap();

    let mut pixels = vec![1.0_f32; roi.element_count().unwrap()];
    image.get_pixels_into(roi, &mut pixels).unwrap();
    assert!(pixels.iter().all(|&value| value == 0.0));
    assert_ne!(pixels, written);
}

/// `set_pixel_at` addresses z = 0, and OpenImageIO skips a pixel that does not
/// exist (`setpixel_`, `imagebuf.cpp:2665` at v3.2.3.0). On a volume whose z
/// window excludes 0 every write was dropped and reported as done.
#[test]
fn a_pixel_write_outside_the_z_window_is_refused() {
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32)
        .unwrap()
        .with_origin([0, 0, 5]);
    let mut buffer = ImageBuf::new(&spec).unwrap();
    let error = buffer
        .set_pixel_at(1, 1, &[1.0, 1.0, 1.0])
        .expect_err("a write to a z plane the image does not have");
    assert!(error.to_string().contains("z window"), "{error}");
}
