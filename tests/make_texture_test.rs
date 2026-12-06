//! Turning images into textures.
//!
//! Unlike `texture_test`, none of this is opt-in: the point of `make_texture`
//! is that the crate can now produce the mipmapped, tiled files it previously
//! could only read from someone else's corpus.

mod common;

use common::ScratchDir;
use oiio::{
    algo, make_texture, make_texture_from_buffer, AttributeValue, Error, ImageBuf, ImageInput,
    ImageSpec, PixelFormat, TextureConfig, TextureMode, TextureSystem, WrapMode,
};
use std::path::Path;

/// A source image with enough structure that mip levels differ from each
/// other, and enough resolution to have several of them.
fn checkerboard(size: u32) -> ImageBuf {
    let spec = ImageSpec::new(size, size, 3, PixelFormat::F32).unwrap();
    let mut image = ImageBuf::new(&spec).unwrap();
    algo::fill(&mut image, &[0.0, 0.0, 0.0], None).unwrap();

    let square = i32::try_from(size / 8).unwrap().max(1);
    let size = i32::try_from(size).unwrap();
    for y in (0..size).step_by(square as usize) {
        for x in (0..size).step_by(square as usize) {
            if ((x / square) + (y / square)) % 2 == 0 {
                let roi = oiio::Roi::new(x..x + square, y..y + square, 0..1, 0..3).unwrap();
                algo::fill(&mut image, &[0.9, 0.5, 0.1], Some(roi)).unwrap();
            }
        }
    }
    image
}

/// How many mip levels a file has, counted by asking for each in turn.
fn mip_levels(path: &Path) -> u32 {
    let mut input = ImageInput::from_path(path).unwrap();
    let mut levels = 0;
    while input.image_spec_at(0, levels).is_ok() {
        levels += 1;
    }
    levels
}

#[test]
fn writes_a_mipmapped_tiled_texture() {
    let scratch = ScratchDir::new("maketx");
    let output = scratch.file("checker.tx");

    make_texture_from_buffer(
        TextureMode::Texture,
        &checkerboard(64),
        &output,
        &TextureConfig::new(),
    )
    .unwrap();

    assert!(output.is_file(), "make_texture should have written a file");

    let mut input = ImageInput::from_path(&output).unwrap();
    let spec = input.image_spec().unwrap();
    assert!(
        spec.is_tiled(),
        "a texture should be tiled, got tile dimensions {:?}",
        spec.tile_dimensions()
    );
    assert_eq!(spec.dimensions(), [64, 64, 1]);

    // 64x64 down to 1x1 is seven levels, and each is half the last.
    let levels = mip_levels(&output);
    println!("{} mip levels", levels);
    assert_eq!(levels, 7, "a 64x64 texture should mip all the way down");

    assert_eq!(input.image_spec_at(0, 1).unwrap().dimensions(), [32, 32, 1]);
}

#[test]
fn the_configuration_reaches_the_file() {
    let scratch = ScratchDir::new("maketxconfig");
    let output = scratch.file("configured.tx");

    let config = TextureConfig::new()
        .with_format(PixelFormat::U16)
        .with_tile_size([16, 16, 1])
        .with_wrap_modes(WrapMode::Periodic, WrapMode::Clamp);

    make_texture_from_buffer(TextureMode::Texture, &checkerboard(64), &output, &config).unwrap();

    let input = ImageInput::from_path(&output).unwrap();
    let spec = input.image_spec().unwrap();

    assert_eq!(
        spec.format(),
        PixelFormat::U16,
        "the configured data format should be what was written"
    );
    assert_eq!(spec.tile_dimensions(), [16, 16, 1]);

    let wrap = spec
        .attribute("wrapmodes")
        .expect("a texture should record its wrap modes");
    println!("wrapmodes: {wrap:?}");
    assert!(
        format!("{wrap:?}").contains("periodic,clamp"),
        "the configured wrap modes should reach the file, got {wrap:?}"
    );
}

/// The container has the last word on data format, and takes it silently.
///
/// A `.tx` is a TIFF, and OpenImageIO's TIFF writer "silently change[s]
/// requests for unsupported 'half' to 'float'" unless the `tiff:half`
/// attribute is set. OpenEXR does the reverse to integer formats. Neither
/// reports anything, so this is asserted rather than left to surprise someone.
#[test]
fn the_output_format_can_override_the_configured_one() {
    let scratch = ScratchDir::new("maketxformats");

    let written = |name: &str, format: PixelFormat| {
        let output = scratch.file(name);
        make_texture_from_buffer(
            TextureMode::Texture,
            &checkerboard(16),
            &output,
            &TextureConfig::new().with_format(format),
        )
        .unwrap();
        ImageInput::from_path(&output)
            .unwrap()
            .image_spec()
            .unwrap()
            .format()
    };

    // TIFF cannot store half, and promotes rather than refusing.
    assert_eq!(written("half.tx", PixelFormat::F16), PixelFormat::F32);
    // The same request to a container that can hold it is honoured.
    assert_eq!(written("half.exr", PixelFormat::F16), PixelFormat::F16);
    // OpenEXR has no integer pixel type, and demotes rather than refusing.
    assert_eq!(written("byte.exr", PixelFormat::U8), PixelFormat::F16);
    // TIFF holds every integer format asked of it.
    assert_eq!(written("byte.tx", PixelFormat::U8), PixelFormat::U8);
    assert_eq!(written("short.tx", PixelFormat::U16), PixelFormat::U16);
}

/// A chosen format sets the bit depth too. A source read from a 10-bit DPX
/// or Cineon file carries `oiio:BitsPerSample` = 10, make_texture copies it
/// to the texture, and the TIFF writer honours it for uint16.
#[test]
fn a_chosen_format_wins_over_an_inherited_bit_depth() {
    let scratch = ScratchDir::new("maketxbitdepth");
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32)
        .unwrap()
        .with_attribute("oiio:BitsPerSample", 10);
    let mut source = ImageBuf::new(&spec).unwrap();
    // 32769 is not on the 10-bit grid: a 10-bit file would return 32799.
    let value = 32769.0 / 65535.0;
    algo::fill(&mut source, &[value, value, value], None).unwrap();

    let bits_and_first_value = |name: &str, config: &TextureConfig| {
        let output = scratch.file(name);
        make_texture_from_buffer(TextureMode::Texture, &source, &output, config).unwrap();
        let mut back = ImageBuf::from_path(&output).unwrap();
        back.read().unwrap();
        let back_spec = back.spec().unwrap();
        let window = back_spec.data_window().unwrap();
        let mut pixels = vec![0_u16; window.element_count().unwrap()];
        back.get_pixels_into(window, &mut pixels).unwrap();
        (
            back_spec.attribute("oiio:BitsPerSample").cloned(),
            pixels[0],
        )
    };

    let u16_config = TextureConfig::new().with_format(PixelFormat::U16);
    assert_eq!(
        bits_and_first_value("u16.tx", &u16_config),
        (Some(AttributeValue::Int(16)), 32769),
        "with_format(U16) should write 16 bits per sample"
    );
    // A depth the caller names is still honoured.
    let ten_bit = u16_config.with_attribute("oiio:BitsPerSample", 10);
    assert_eq!(
        bits_and_first_value("u10.tx", &ten_bit),
        (Some(AttributeValue::Int(10)), 32799)
    );
}

/// Without a pyramid the file is still a texture, just a one-level one.
#[test]
fn mipmapping_can_be_turned_off() {
    let scratch = ScratchDir::new("maketxflat");
    let output = scratch.file("flat.tx");

    make_texture_from_buffer(
        TextureMode::Texture,
        &checkerboard(64),
        &output,
        &TextureConfig::new().with_mipmap(false),
    )
    .unwrap();

    assert_eq!(
        mip_levels(&output),
        1,
        "with mipmapping off there should be exactly one level"
    );
}

/// The whole point: a texture this crate wrote is one this crate can look up.
#[test]
fn a_written_texture_can_be_looked_up() {
    let scratch = ScratchDir::new("maketxlookup");
    let output = scratch.file("lookup.tx");

    make_texture_from_buffer(
        TextureMode::Texture,
        &checkerboard(64),
        &output,
        &TextureConfig::new().with_wrap_modes(WrapMode::Clamp, WrapMode::Clamp),
    )
    .unwrap();

    let textures = TextureSystem::new().unwrap();
    assert_eq!(textures.resolution(&output).unwrap(), [64, 64]);

    let mut rgb = [0.0_f32; 3];
    textures
        .texture(
            &output,
            &oiio::TextureOptions::default(),
            0.5,
            0.5,
            oiio::Derivatives::uniform(1.0 / 64.0),
            &mut rgb,
        )
        .unwrap();
    println!("centre of a texture we made: {rgb:?}");
    assert!(rgb.iter().all(|value| (0.0..=1.0).contains(value)));

    // A lookup with a wide footprint reads a coarse mip level. Asserting only
    // that the result is near the checkerboard's mean would prove nothing —
    // the point sampled above happens to sit on a bright square whose value is
    // already near it. What distinguishes the levels is that the coarse one
    // has averaged the squares away, so neighbouring lookups agree with each
    // other where fine ones do not.
    let sample = |footprint: f32, s: f32| {
        let mut rgb = [0.0_f32; 3];
        textures
            .texture(
                &output,
                &oiio::TextureOptions::default(),
                s,
                0.5,
                oiio::Derivatives::uniform(footprint),
                &mut rgb,
            )
            .unwrap();
        rgb[0]
    };

    let fine_spread = (0..8)
        .map(|i| sample(1.0 / 64.0, 0.1 + i as f32 * 0.1))
        .fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let coarse_spread = (0..8)
        .map(|i| sample(0.5, 0.1 + i as f32 * 0.1))
        .fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));

    let fine = fine_spread.1 - fine_spread.0;
    let coarse = coarse_spread.1 - coarse_spread.0;
    println!("spread across the texture: fine {fine:.4}, coarse {coarse:.4}");
    assert!(
        coarse < fine * 0.5,
        "a coarse mip level should have averaged the squares away, so its \
         samples vary less than the finest level's: fine {fine}, coarse \
         {coarse}"
    );
}

/// The file-reading form streams, so it is the one to use on a real asset.
#[test]
fn reads_its_input_from_a_file() {
    let scratch = ScratchDir::new("maketxfile");
    let source = scratch.file("source.exr");
    let output = scratch.file("fromfile.tx");

    checkerboard(32).write(&source).unwrap();
    make_texture(
        TextureMode::Texture,
        &source,
        &output,
        &TextureConfig::new(),
    )
    .unwrap();

    let input = ImageInput::from_path(&output).unwrap();
    assert!(input.image_spec().unwrap().is_tiled());
    assert_eq!(mip_levels(&output), 6);
}

#[test]
fn reports_a_missing_input() {
    let scratch = ScratchDir::new("maketxmissing");
    let error = make_texture(
        TextureMode::Texture,
        &scratch.file("no-such-image.exr"),
        &scratch.file("out.tx"),
        &TextureConfig::new(),
    )
    .unwrap_err();

    println!("missing input reported as: {error}");
    let Error::Operation { message, .. } = &error else {
        panic!("expected an operation error, got {error:?}");
    };
    assert!(
        !message.is_empty() && message != "OpenImageIO did not provide an error message",
        "make_texture has no destination image to record an error in, so the \
         message must come from the global channel or the operation's own \
         stream; got {message:?}"
    );
}

#[test]
fn an_unwritable_output_is_reported() {
    let error = make_texture_from_buffer(
        TextureMode::Texture,
        &checkerboard(16),
        Path::new("no-such-directory-here/out.tx"),
        &TextureConfig::new(),
    )
    .unwrap_err();
    println!("unwritable output reported as: {error}");
    assert!(matches!(error, Error::Operation { .. }));
}

/// A format with no concrete size cannot be a texture's data format; leaving
/// it unset is how you ask for the input's.
#[test]
fn an_unknown_output_format_is_refused() {
    let scratch = ScratchDir::new("maketxformat");
    let error = make_texture_from_buffer(
        TextureMode::Texture,
        &checkerboard(16),
        &scratch.file("unknown.tx"),
        &TextureConfig::new().with_format(PixelFormat::Other),
    )
    .unwrap_err();

    assert!(matches!(error, Error::InvalidImageSpec(_)), "{error:?}");
}

/// Setting a name twice keeps the last value, so a configuration can be built
/// up and then overridden.
#[test]
fn the_last_value_for_an_attribute_wins() {
    let config = TextureConfig::new()
        .with_compression("zip")
        .with_compression("none");
    let other = TextureConfig::new().with_compression("none");
    assert_eq!(config, other);
}

/// The texture's `Software` tag, found the way OpenImageIO finds attribute
/// names: ignoring ASCII case.
fn software_tag(path: &Path) -> Option<String> {
    let spec = ImageInput::from_path(path).unwrap().image_spec().unwrap();
    spec.attributes()
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("Software"))
        .map(|(_, value)| match value {
            oiio::AttributeValue::String(text) => text.clone(),
            other => panic!("Software is not a string: {other:?}"),
        })
}

/// A caller's own `Software` tag is kept whatever its case, and the cache
/// then applies its own rule to it: it trusts a texture's
/// `oiio:ConstantColor` only when `Software` starts with "OpenImageIO" or
/// "maketx". OpenImageIO names attributes case-insensitively, so the
/// default stamp used to overwrite a tag spelled `software` while keeping
/// one spelled `Software`.
#[test]
fn a_caller_software_tag_is_kept_in_any_case() {
    let scratch = ScratchDir::new("softwaretag");
    let spec = ImageSpec::new(64, 64, 4, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B", "A"])
        .unwrap();
    let mut flat = ImageBuf::new(&spec).unwrap();
    let color = [0.25_f32, 0.5, 0.75, 1.0];
    algo::fill(&mut flat, &color, None).unwrap();
    let make = |name: &str, config: TextureConfig| {
        let path = scratch.file(name);
        make_texture_from_buffer(
            TextureMode::Texture,
            &flat,
            &path,
            &config
                .with_format(PixelFormat::F32)
                .with_constant_color_detect(true),
        )
        .unwrap();
        path
    };
    let cache = oiio::ImageCache::new().unwrap();

    let stamped = make("stamped.tx", TextureConfig::new());
    assert_eq!(
        software_tag(&stamped).as_deref(),
        Some("OpenImageIO oiio-bind")
    );
    assert!(cache.constant_color(&stamped, 0).unwrap().is_some());

    for (file, name) in [("exact.tx", "Software"), ("lower.tx", "software")] {
        let path = make(
            file,
            TextureConfig::new().with_attribute(name, "MyStudio 1.0"),
        );
        assert_eq!(
            software_tag(&path).as_deref(),
            Some("MyStudio 1.0"),
            "{name} was overwritten"
        );
        assert_eq!(
            cache.constant_color(&path, 0).unwrap(),
            None,
            "the cache distrusts a foreign tag's metadata"
        );
    }

    let trusted = make(
        "trusted.tx",
        TextureConfig::new().with_attribute("SOFTWARE", "OpenImageIO MyStudio 1.0"),
    );
    assert_eq!(
        software_tag(&trusted).as_deref(),
        Some("OpenImageIO MyStudio 1.0")
    );
    let constant = cache
        .constant_color(&trusted, 0)
        .unwrap()
        .expect("a tag with the trusted prefix keeps the constant color");
    for (got, wanted) in constant.iter().zip(color) {
        assert!((got - wanted).abs() < 1e-3, "{constant:?}");
    }
}

/// Update mode decides whether to rebuild by comparing the existing
/// texture's `Software` tag with `maketx:full_command_line`, tokenising both
/// with `Strutil::parse_string` (maketexture.cpp:1184-1195 at v3.2.3.0).
/// That parse ends the process on OpenImageIO 3.2 when blanks outside a
/// quote end the text, so the crate refuses the comparison there. 3.1 parses
/// the same lines harmlessly and rebuilds.
#[test]
fn update_mode_refuses_a_command_line_ending_in_a_blank() {
    let scratch = ScratchDir::new("maketxupdateblank");
    let source = scratch.file("source.tif");
    let output = scratch.file("out.tx");
    checkerboard(16).write(&source).unwrap();
    let update = |command_line: &str| {
        TextureConfig::new()
            .with_attribute("maketx:updatemode", 1)
            .with_attribute("maketx:full_command_line", command_line)
    };
    let aborts = oiio_sys::imageio::openimageio_version() >= 30_200;

    // No texture yet, so nothing is compared and a trailing blank is fine.
    make_texture(
        TextureMode::Texture,
        &source,
        &output,
        &update("maketx source.tif -o out.tx "),
    )
    .unwrap();
    // The texture now carries the input's time, so every later update-mode
    // call compares. A blank inside an open quote belongs to the token.
    make_texture(
        TextureMode::Texture,
        &source,
        &output,
        &update("maketx \"source.tif "),
    )
    .unwrap();

    for line in ["maketx source.tif -o out.tx ", "   ", "maketx \"a b\" \t"] {
        let result = make_texture(TextureMode::Texture, &source, &output, &update(line));
        if aborts {
            let error = result.expect_err("the comparison should be refused");
            assert!(
                error.to_string().contains("maketx:full_command_line"),
                "{line:?}: {error}"
            );
        } else {
            result.unwrap_or_else(|error| panic!("{line:?} should rebuild: {error}"));
        }
    }

    // The other side of the comparison: a texture whose own Software tag
    // ends in a blank. Writing it compares the previous, clean tag.
    let stamped = update("maketx source.tif").with_attribute("Software", "OpenImageIO oiio-bind ");
    make_texture(TextureMode::Texture, &source, &output, &stamped).unwrap();
    let result = make_texture(
        TextureMode::Texture,
        &source,
        &output,
        &update("maketx source.tif"),
    );
    if aborts {
        let error = result.expect_err("the comparison should be refused");
        assert!(error.to_string().contains("Software"), "{error}");
    } else {
        result.unwrap();
    }

    // Outside update mode nothing is compared either. This comes last
    // because it stamps the texture with the current time rather than the
    // input's (maketexture.cpp:2030 at v3.2.3.0), and an update-mode call
    // after it would compare only if both writes fell in the same second.
    make_texture(
        TextureMode::Texture,
        &source,
        &output,
        &TextureConfig::new().with_attribute("maketx:full_command_line", "maketx "),
    )
    .unwrap();
}
