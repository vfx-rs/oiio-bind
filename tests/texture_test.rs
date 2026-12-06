//! Filtered texture lookups.
//!
//! The interesting cases need a real mipmapped texture. `OIIO_BIND_TEST_IMAGES`
//! supplies one from a corpus, as in `corpus_test`, and without it the fixture
//! makes its own, so nothing here is opt-in any more.

mod common;

use std::path::PathBuf;

use common::{f32_ramp, write_image, ScratchDir};
use oiio::{
    algo, make_texture_from_buffer, Derivatives, Error, ImageBuf, ImageSpec, InterpolationMode,
    MipMode, PixelFormat, TextureConfig, TextureMode, TextureOptions, TextureSystem, WrapMode,
};

/// A tiled, mipmapped `.tx` to look up, with whatever owns the file.
///
/// A corpus texture is preferred, because maketx wrote it rather than this
/// crate, and the reference tool's output is better evidence than the code
/// under test grading its own work.
///
/// Without a corpus it makes one, so the lookups run rather than report
/// success without running. CI sets no `OIIO_BIND_TEST_IMAGES`, so every test
/// that needed a texture skipped there, printing one line to a stderr nobody
/// reads while `test result` said ok for all of them. Among the five was the
/// only test of `unsafe impl Sync for TextureSystem`, which is the claim that
/// lets a renderer share one across its workers.
struct Texture {
    path: PathBuf,
    /// The directory holding a texture made here. `None` for a corpus file,
    /// which is not ours to delete.
    _scratch: Option<ScratchDir>,
}

fn a_texture() -> Texture {
    if let Some(root) = std::env::var_os("OIIO_BIND_TEST_IMAGES") {
        let root = PathBuf::from(root);
        for name in ["grid.tx", "checker.tx", "miplevels.tx"] {
            let path = root.join(name);
            if path.is_file() {
                return Texture {
                    path,
                    _scratch: None,
                };
            }
        }
    }

    // A fine checker rather than a flat colour, because the lookups have to
    // see a difference: blur and mip level both do nothing measurable to a
    // constant, so those tests would pass on a texture that proved nothing.
    // 64 is a power of two, so the pyramid halves cleanly all the way down,
    // and 0 and 1 keep every filtered sample inside the range the mip test
    // asserts. Three channels, because the fill test asks for eight and
    // expects the ones past the texture to come from the fill value.
    let scratch = ScratchDir::new("madetexture");
    let path = scratch.file("checker.tx");
    let spec = ImageSpec::new(64, 64, 3, PixelFormat::F32).unwrap();
    let mut checker = ImageBuf::new(&spec).unwrap();
    algo::checker(
        &mut checker,
        [4, 4, 1],
        &[0.0, 0.0, 0.0],
        &[1.0, 1.0, 1.0],
        [0, 0, 0],
        None,
    )
    .unwrap();
    make_texture_from_buffer(TextureMode::Texture, &checker, &path, &TextureConfig::new()).unwrap();
    Texture {
        path,
        _scratch: Some(scratch),
    }
}

/// Environment lookups need no corpus: the crate makes its own lat-long map.
#[test]
fn environment_looks_up_a_latlong_map() {
    let scratch = ScratchDir::new("envmap");
    let spec = ImageSpec::new(64, 32, 3, PixelFormat::F32).unwrap();
    let mut sky = oiio::ImageBuf::new(&spec).unwrap();
    oiio::algo::fill(&mut sky, &[0.25, 0.5, 0.75], None).unwrap();
    let map = scratch.file("sky.tx");
    oiio::make_texture_from_buffer(
        oiio::TextureMode::LatLongEnvironment,
        &sky,
        &map,
        &oiio::TextureConfig::new(),
    )
    .unwrap();

    let textures = TextureSystem::new().unwrap();
    let options = TextureOptions::default();

    // A flat map answers every direction with the same colour.
    let mut colour = [0.0_f32; 3];
    textures
        .environment(
            &map,
            &options,
            [0.0, 0.0, 1.0],
            [0.0; 3],
            [0.0; 3],
            &mut colour,
        )
        .unwrap();
    // make_texture quantized the map to uint8, so half a code value of slack.
    assert!(
        (colour[0] - 0.25).abs() < 2.5e-3
            && (colour[1] - 0.5).abs() < 2.5e-3
            && (colour[2] - 0.75).abs() < 2.5e-3,
        "a flat environment reads back flat: {colour:?}"
    );

    // Channels past the file's take the fill value, supplied by the crate
    // because OpenImageIO zero-fills environment lookups instead.
    let mut wide = [9.0_f32; 5];
    textures
        .environment(
            &map,
            &options,
            [0.0, 1.0, 0.0],
            [0.0; 3],
            [0.0; 3],
            &mut wide,
        )
        .unwrap();
    assert_eq!(wide[3], 0.0, "past the file is the fill value: {wide:?}");

    // A file that is not there is an error, not a crash.
    let mut nothing = [0.0_f32; 3];
    assert!(textures
        .environment(
            &scratch.file("missing.tx"),
            &options,
            [0.0, 0.0, 1.0],
            [0.0; 3],
            [0.0; 3],
            &mut nothing
        )
        .is_err());
}

#[test]
fn creates_a_texture_system() {
    let mut textures = TextureSystem::new().unwrap();
    textures.set_max_memory_mb(64.0).unwrap();
    textures.set_max_open_files(32).unwrap();

    // Nonsense settings are refused rather than silently ignored.
    assert!(matches!(
        textures.set_max_memory_mb(0.0),
        Err(Error::InvalidCacheSetting { .. })
    ));
    assert!(matches!(
        textures.set_max_memory_mb(f32::NAN),
        Err(Error::InvalidCacheSetting { .. })
    ));

    let stats = textures.stats();
    assert!(
        !stats.is_empty(),
        "a texture system should report statistics"
    );
}

#[test]
fn looks_up_a_texture() {
    let texture = a_texture();
    let path = texture.path.clone();

    let textures = TextureSystem::new().unwrap();
    let resolution = textures.resolution(&path).unwrap();
    println!(
        "{}: {resolution:?}",
        path.file_name().unwrap().to_string_lossy()
    );
    assert!(resolution[0] > 0 && resolution[1] > 0);

    let options = TextureOptions::default();
    let texel = 1.0 / resolution[0] as f32;

    // A filtered lookup in the middle of the texture.
    let mut rgb = [0.0_f32; 3];
    textures
        .texture(
            &path,
            &options,
            0.5,
            0.5,
            Derivatives::uniform(texel),
            &mut rgb,
        )
        .unwrap();
    println!("  centre: {rgb:?}");
    assert!(
        rgb.iter().all(|value| value.is_finite()),
        "a lookup should return finite values, got {rgb:?}"
    );

    // The number of channels asked for is the length of the destination.
    let mut single = [0.0_f32; 1];
    textures
        .texture(
            &path,
            &options,
            0.5,
            0.5,
            Derivatives::uniform(texel),
            &mut single,
        )
        .unwrap();
    assert!(
        (single[0] - rgb[0]).abs() < 1e-5,
        "one channel should match the first of three"
    );
}

/// Blur reaches the filter, so it changes what a lookup returns.
///
/// Deliberately not phrased as "blur smooths the result". Two attempts to
/// assert that on `grid.tx` failed, in both directions: samples spread across
/// the image vary *more* at a coarse mip level, since each step crosses more
/// picture, and neighbouring samples of a grid pattern can differ more when
/// blurred, since the blur pulls in lines that were not previously in range.
/// Both are properties of the fixture rather than of filtering, so what is
/// asserted here is the thing that is actually guaranteed: the option is
/// wired through, and the results stay sensible.
#[test]
fn blur_changes_what_a_lookup_returns() {
    let texture = a_texture();
    let path = texture.path.clone();

    let textures = TextureSystem::new().unwrap();
    let resolution = textures.resolution(&path).unwrap();
    let texel = 1.0 / resolution[0] as f32;

    let line = |blur: f32| -> Vec<f32> {
        let options = TextureOptions::default()
            .with_s_blur(blur)
            .with_t_blur(blur);
        (0..64)
            .map(|step| {
                let s = 0.25 + step as f32 * texel * 4.0;
                let mut sample = [0.0_f32; 1];
                textures
                    .texture(
                        &path,
                        &options,
                        s,
                        0.5,
                        Derivatives::uniform(texel),
                        &mut sample,
                    )
                    .unwrap();
                sample[0]
            })
            .collect()
    };

    let sharp = line(0.0);
    let blurred = line(0.05);
    let changed = sharp
        .iter()
        .zip(&blurred)
        .filter(|(a, b)| (*a - *b).abs() > 1e-6)
        .count();

    println!("{changed} of {} samples changed with blur", sharp.len());
    assert!(
        changed > 0,
        "blur should reach the filter and change something"
    );
    assert!(
        sharp.iter().chain(&blurred).all(|value| value.is_finite()),
        "every sample should be finite"
    );
}

/// Mip mode changes what a lookup reads, which is the point of having one.
#[test]
fn mip_mode_changes_the_result() {
    let texture = a_texture();
    let path = texture.path.clone();
    let textures = TextureSystem::new().unwrap();

    // A wide filter, so the mip pyramid is genuinely in play.
    let sample = |mip_mode: MipMode| -> f32 {
        let options = TextureOptions::default().with_mip_mode(mip_mode);
        let mut value = [0.0_f32; 1];
        textures
            .texture(
                &path,
                &options,
                0.3,
                0.3,
                Derivatives::uniform(0.05),
                &mut value,
            )
            .unwrap();
        value[0]
    };

    let highest = sample(MipMode::None);
    let filtered = sample(MipMode::Trilinear);
    println!("mip modes: none {highest:.5}, trilinear {filtered:.5}");
    assert!(highest.is_finite() && filtered.is_finite());
    assert!((0.0..=1.0).contains(&highest), "unexpected value {highest}");
    assert!(
        (0.0..=1.0).contains(&filtered),
        "unexpected value {filtered}"
    );

    // The name of this test, asserted. It used to stop at the two bounds
    // above on the ground that "whether they differ depends on the texture",
    // which was true of a flat texture and not of either fixture this has:
    // the made checker gives 0.00000 against 0.32400 and the corpus grid.tx
    // 0.00176 against 0.79219. Both clear this by a wide margin, and a mip
    // mode that stopped being honoured would not.
    assert!(
        (highest - filtered).abs() > 0.1,
        "the mip mode should change the answer: none {highest}, trilinear {filtered}"
    );
}

#[test]
fn options_change_the_result() {
    let texture = a_texture();
    let path = texture.path.clone();
    let textures = TextureSystem::new().unwrap();

    let sample = |options: &TextureOptions, s: f32| -> f32 {
        let mut value = [0.0_f32; 1];
        textures
            .texture(
                &path,
                options,
                s,
                0.5,
                Derivatives::uniform(0.001),
                &mut value,
            )
            .unwrap();
        value[0]
    };

    // Outside the unit square, wrapping decides the answer.
    let mut black = TextureOptions::default()
        .with_s_wrap(WrapMode::Black)
        .with_t_wrap(WrapMode::Black);
    black.interpolation = InterpolationMode::Closest;
    black.mip_mode = MipMode::None;

    let clamp = TextureOptions::default()
        .with_s_wrap(WrapMode::Clamp)
        .with_t_wrap(WrapMode::Clamp)
        .with_interpolation(InterpolationMode::Closest)
        .with_mip_mode(MipMode::None);

    let periodic = TextureOptions::default()
        .with_s_wrap(WrapMode::Periodic)
        .with_t_wrap(WrapMode::Periodic)
        .with_interpolation(InterpolationMode::Closest)
        .with_mip_mode(MipMode::None);

    let outside = 1.5_f32;
    let black_value = sample(&black, outside);
    let clamp_value = sample(&clamp, outside);
    println!("outside the texture: black {black_value}, clamp {clamp_value}");
    assert_eq!(
        black_value, 0.0,
        "black wrapping should read as zero outside"
    );

    // This used to compare black against clamp, on the stated ground that
    // "black must give zero where clamping gives an edge value". Both
    // fixtures answer zero for clamp as well, because the texel at the edge
    // they land on happens to be black, so the comparison held while
    // demonstrating nothing about wrapping.
    //
    // Periodic wrapping gives an identity instead, and one that does not
    // depend on which texel is where: s and s + 1 must read the same.
    //
    // It has to be read somewhere the texture is not black, or the identity
    // is 0 == 0 and this lands back where it started. Neither fixture is
    // black everywhere but both are black at the centre, so the coordinate is
    // searched for rather than assumed, and not finding one is a failure.
    let mut probe = None;
    for step in 1..64 {
        let s = step as f32 / 64.0;
        let value = sample(&periodic, s);
        if value > 0.01 {
            probe = Some((s, value));
            break;
        }
    }
    let (s, inside) = probe.expect(
        "the fixture should be non-black somewhere along t = 0.5, or this identity \
         compares zero against zero",
    );
    let wrapped = sample(&periodic, s + 1.0);
    println!(
        "periodic: s={s} reads {inside}, s={} reads {wrapped}",
        s + 1.0
    );
    assert_eq!(
        wrapped, inside,
        "periodic wrapping must make s and s + 1 the same lookup"
    );

    // fill supplies channels the texture does not have.
    let filled = TextureOptions::default()
        .with_first_channel(0)
        .with_fill(0.75);
    let mut many = [0.0_f32; 8];
    textures
        .texture(
            &path,
            &filled,
            0.5,
            0.5,
            Derivatives::uniform(0.001),
            &mut many,
        )
        .unwrap();
    println!("eight channels from a three-channel texture: {many:?}");
    assert!(
        many.iter()
            .skip(4)
            .all(|value| (*value - 0.75).abs() < 1e-5),
        "channels beyond the texture should take the fill value, got {many:?}"
    );
}

#[test]
fn reports_a_missing_texture() {
    let scratch = ScratchDir::new("notexture");
    let missing = scratch.file("no-such-texture.tx");
    let textures = TextureSystem::new().unwrap();

    assert!(textures.resolution(&missing).is_err());

    let mut rgb = [0.0_f32; 3];
    let error = textures
        .texture(
            &missing,
            &TextureOptions::default(),
            0.5,
            0.5,
            Derivatives::point(),
            &mut rgb,
        )
        .unwrap_err();
    println!("missing texture reported as: {error}");
}

#[test]
fn an_empty_destination_is_refused() {
    let textures = TextureSystem::new().unwrap();
    let scratch = ScratchDir::new("emptydest");
    let path = scratch.file("flat.exr");
    let spec = ImageSpec::new(8, 8, 3, PixelFormat::F32).unwrap();
    write_image(&path, &spec, &f32_ramp(spec.element_count().unwrap())).unwrap();

    let mut nothing: [f32; 0] = [];
    assert!(matches!(
        textures.texture(
            &path,
            &TextureOptions::default(),
            0.5,
            0.5,
            Derivatives::point(),
            &mut nothing,
        ),
        Err(Error::InvalidRoi(_))
    ));
}

#[test]
fn a_texture_system_can_be_shared_across_threads() {
    let texture = a_texture();
    let path = texture.path.clone();

    let textures = std::sync::Arc::new(TextureSystem::new().unwrap());
    let options = TextureOptions::default();

    std::thread::scope(|scope| {
        for thread in 0..4 {
            let textures = std::sync::Arc::clone(&textures);
            let path = path.clone();
            let options = options.clone();
            scope.spawn(move || {
                for step in 0..32 {
                    let s = (thread as f32 * 0.25) + step as f32 * 0.005;
                    let mut rgb = [0.0_f32; 3];
                    textures
                        .texture(
                            &path,
                            &options,
                            s,
                            0.5,
                            Derivatives::uniform(0.002),
                            &mut rgb,
                        )
                        .unwrap();
                    assert!(rgb.iter().all(|value| value.is_finite()));
                }
            });
        }
    });
}

/// Build a real mipmapped `.tx` so the bounds tests do not need the corpus.
fn a_built_texture(scratch: &ScratchDir) -> PathBuf {
    let source = scratch.file("source.exr");
    let spec = ImageSpec::new(64, 64, 3, PixelFormat::F32).unwrap();
    write_image(&source, &spec, &f32_ramp(64 * 64 * 3)).unwrap();

    let output = scratch.file("built.tx");
    oiio::make_texture(
        oiio::TextureMode::Texture,
        &source,
        &output,
        &oiio::TextureConfig::new(),
    )
    .unwrap();
    output
}

/// `subimage`, `first_channel` and the result slice's length all reached
/// OpenImageIO unchecked.
///
/// `subimageinfo` indexes `m_subimages` behind an `OIIO_DASSERT` that release
/// builds compile out, so a subimage the file does not have was an unchecked
/// vector index whose result was dereferenced on the next line. The samplers
/// clamp the channel *count* they accumulate but compute their texel addresses
/// from the raw `firstchannel`, and the more-than-four-channel path recurses
/// while walking `firstchannel` upward with no bound, so both of those read off
/// the end of a cached tile. A tile carries sixteen bytes of slack past its
/// last texel and no more.
#[test]
fn a_lookup_is_bounded_by_what_the_texture_has() {
    let scratch = ScratchDir::new("texbounds");
    let path = a_built_texture(&scratch);
    let textures = TextureSystem::new().unwrap();
    let derivatives = Derivatives::uniform(1.0 / 64.0);

    let mut rgb = [0.0_f32; 3];

    // A subimage the file does not have. One is already past the end of an
    // ordinary .tx; cube faces are the legitimate use of the field.
    for subimage in [1_u32, 2, 1_000_000] {
        let options = TextureOptions::default().with_subimage(subimage);
        let error = textures
            .texture(&path, &options, 0.5, 0.5, derivatives, &mut rgb)
            .expect_err("this texture has one subimage");
        assert!(error.to_string().contains("subimage"), "{error}");
    }

    // A first channel at or past the end.
    for first_channel in [3_u32, 4, 64, 1_000_000] {
        let options = TextureOptions::default().with_first_channel(first_channel);
        let error = textures
            .texture(&path, &options, 0.5, 0.5, derivatives, &mut rgb)
            .expect_err("this texture has three channels");
        assert!(error.to_string().contains("first channel"), "{error}");
    }

    // A result slice longer than the texture has channels needs no unusual
    // option at all: this is the default options and a long slice. It stays
    // legal, because the extra channels are documented to take the fill value,
    // but the channels that do not exist must not come from the tile.
    let filled = TextureOptions::default().with_fill(0.75);
    let mut many = vec![-1.0_f32; 100_000];
    textures
        .texture(&path, &filled, 0.5, 0.5, derivatives, &mut many)
        .unwrap();
    assert!(
        many[3..].iter().all(|value| (*value - 0.75).abs() < 1e-6),
        "channels past the third should all be the fill value"
    );
    assert!(many[..3].iter().any(|value| *value != 0.75));
}

/// `with_channel_count` reaches `ImageBufAlgo::channels`, which builds the
/// default channel order with `alloca` -- four bytes of stack per channel,
/// straight from the argument. Half a million channels overflowed the stack.
#[test]
fn a_texture_channel_count_cannot_overflow_the_stack() {
    let scratch = ScratchDir::new("texchannels");
    let source = scratch.file("source.exr");
    let spec = ImageSpec::new(64, 64, 3, PixelFormat::F32).unwrap();
    write_image(&source, &spec, &f32_ramp(64 * 64 * 3)).unwrap();
    let output = scratch.file("wide.tx");

    let config = oiio::TextureConfig::new().with_channel_count(1 << 19);
    // Clamped to MAX_CHANNELS, so this either succeeds with that many channels
    // or fails cleanly. What it must not do is take the process with it.
    let _ = oiio::make_texture(oiio::TextureMode::Texture, &source, &output, &config);
}

/// A missing color turns a lost texture into that color and success — the
/// mechanism renderers use so one lost file does not kill a frame — while a
/// texture that exists answers with its own pixels, and a missing color of
/// the wrong length is refused before OpenImageIO could read past it.
#[test]
fn missing_color_answers_for_lost_textures() {
    let scratch = ScratchDir::new("missingcolor");
    let real = a_built_texture(&scratch);
    let textures = TextureSystem::new().unwrap();
    let derivatives = Derivatives::uniform(1.0 / 64.0);

    let options = TextureOptions::default().with_missing_color(Some(vec![0.25, 0.5, 0.75]));

    // A file that was never made: the missing color, reported as success.
    let lost = scratch.file("never-made.tx");
    let mut rgb = [0.0_f32; 3];
    textures
        .texture(&lost, &options, 0.5, 0.5, derivatives, &mut rgb)
        .unwrap();
    assert_eq!(rgb, [0.25, 0.5, 0.75]);

    // The same lost file without a missing color stays an error.
    let plain = TextureOptions::default();
    assert!(textures
        .texture(&lost, &plain, 0.5, 0.5, derivatives, &mut rgb)
        .is_err());

    // A real texture is answered from its pixels, not the missing color.
    textures
        .texture(&real, &options, 0.5, 0.5, derivatives, &mut rgb)
        .unwrap();
    assert_ne!(rgb, [0.25, 0.5, 0.75], "the real texture's own pixels");
    assert!(rgb.iter().all(|v| v.is_finite()));

    // One value for a three-channel lookup cannot cover the result.
    let short = TextureOptions::default().with_missing_color(Some(vec![1.0]));
    let error = textures
        .texture(&lost, &short, 0.5, 0.5, derivatives, &mut rgb)
        .unwrap_err();
    assert!(
        error.to_string().contains("3-channel"),
        "unexpected error: {error}"
    );

    // The environment lookup honours the same contract.
    let mut env = [0.0_f32; 3];
    textures
        .environment(
            &lost,
            &options,
            [0.0, 0.0, 1.0],
            [0.01, 0.0, 0.0],
            [0.0, 0.01, 0.0],
            &mut env,
        )
        .unwrap();
    assert_eq!(env, [0.25, 0.5, 0.75]);
}

/// UDIM patterns: recognized, resolved to concrete tiles by texture
/// coordinate, and inventoried with `None` holes for sparse sets.
#[test]
fn udim_patterns_resolve_and_inventory() {
    let scratch = ScratchDir::new("udim");

    // Two tiles: 1001 at (u 0, v 0) and 1002 at (u 1, v 0), each its own
    // constant color.
    for (id, color) in [("1001", [0.9_f32, 0.1, 0.1]), ("1002", [0.1, 0.9, 0.1])] {
        let spec = ImageSpec::new(32, 32, 3, PixelFormat::F32).unwrap();
        let mut tile = oiio::ImageBuf::new(&spec).unwrap();
        oiio::algo::fill(&mut tile, &color, None).unwrap();
        oiio::make_texture_from_buffer(
            oiio::TextureMode::Texture,
            &tile,
            &scratch.file(&format!("tile.{id}.tx")),
            &oiio::TextureConfig::new(),
        )
        .unwrap();
    }

    let pattern = scratch.file("tile.<UDIM>.tx");
    let textures = TextureSystem::new().unwrap();

    assert!(textures.is_udim(&pattern).unwrap());
    assert!(!textures.is_udim(&scratch.file("tile.1001.tx")).unwrap());

    // Resolution walks the UDIM numbering: the integer part of s selects
    // the column.
    let first = textures.resolve_udim(&pattern, 0.5, 0.5).unwrap();
    assert_eq!(
        first.as_deref(),
        Some(scratch.file("tile.1001.tx").as_path())
    );
    let second = textures.resolve_udim(&pattern, 1.5, 0.5).unwrap();
    assert_eq!(
        second.as_deref(),
        Some(scratch.file("tile.1002.tx").as_path())
    );

    // A tile nobody made: None, not an error — UDIM sets are sparse.
    assert_eq!(textures.resolve_udim(&pattern, 7.5, 3.5).unwrap(), None);

    let inventory = textures.inventory_udim(&pattern).unwrap();
    assert!(inventory.u_tiles >= 2, "{inventory:?}");
    assert!(inventory.v_tiles >= 1, "{inventory:?}");
    assert_eq!(
        inventory.tiles.len(),
        (inventory.u_tiles * inventory.v_tiles) as usize
    );
    assert_eq!(
        inventory.tile(0, 0),
        Some(scratch.file("tile.1001.tx").as_path())
    );
    assert_eq!(
        inventory.tile(1, 0),
        Some(scratch.file("tile.1002.tx").as_path())
    );
    assert_eq!(inventory.tile(9, 0), None, "an unpopulated cell is None");
    assert_eq!(inventory.tile(99, 99), None, "outside the grid is None");
}

/// The missing-color bypass fires only for files that do not exist or
/// cannot be read — for those the lookup fills and succeeds — never for an
/// existing file that merely declined the probe, which would reach
/// unvalidated indexing upstream.
#[test]
fn missing_color_covers_corrupt_files_but_not_declined_probes() {
    let scratch = ScratchDir::new("missinggate");
    let corrupt = scratch.file("corrupt.tx");
    std::fs::write(&corrupt, b"garbage that is not a texture").unwrap();

    let textures = TextureSystem::new().unwrap();
    let options = TextureOptions::default().with_missing_color(Some(vec![0.1, 0.2, 0.3]));
    let mut rgb = [0.0_f32; 3];
    textures
        .texture(
            &corrupt,
            &options,
            0.5,
            0.5,
            Derivatives::uniform(0.01),
            &mut rgb,
        )
        .unwrap();
    assert_eq!(
        rgb,
        [0.1, 0.2, 0.3],
        "a corrupt file takes the missing color"
    );
}

/// A UDIM set whose every tile exists but none can be read is as lost as a
/// file that was never made, so a missing color answers for it, by name and
/// by handle, for both texture and environment lookups. Without a missing
/// color every one of those lookups is an error.
///
/// OpenImageIO answered `get_texture_info` on such a set with true and an
/// uninitialised count until 3.2.3.0 (upstream #5662), and answers false
/// from 3.2.3.0 on. The two libraries reach the same answer here by
/// different paths, which is why this is asserted on both rather than
/// branched.
#[test]
fn an_unreadable_udim_set_takes_the_missing_color() {
    let scratch = ScratchDir::new("udimunreadable");
    for id in ["1001", "1002"] {
        std::fs::write(
            scratch.file(&format!("broken.{id}.tx")),
            b"garbage that is not a texture",
        )
        .unwrap();
    }
    let pattern = scratch.file("broken.<UDIM>.tx");
    let textures = TextureSystem::new().unwrap();
    let derivatives = Derivatives::uniform(0.01);
    let color = vec![0.1_f32, 0.2, 0.3];
    let missing = TextureOptions::default().with_missing_color(Some(color.clone()));
    let plain = TextureOptions::default();
    let direction = (
        [0.0_f32, 0.0, 1.0],
        [0.01_f32, 0.0, 0.0],
        [0.0_f32, 0.01, 0.0],
    );

    let mut rgb = [0.0_f32; 3];
    textures
        .texture(&pattern, &missing, 0.5, 0.5, derivatives, &mut rgb)
        .unwrap();
    assert_eq!(rgb.to_vec(), color, "texture by name");
    assert!(textures
        .texture(&pattern, &plain, 0.5, 0.5, derivatives, &mut rgb)
        .is_err());

    rgb = [0.0; 3];
    textures
        .environment(
            &pattern,
            &missing,
            direction.0,
            direction.1,
            direction.2,
            &mut rgb,
        )
        .unwrap();
    assert_eq!(rgb.to_vec(), color, "environment by name");
    assert!(textures
        .environment(
            &pattern,
            &plain,
            direction.0,
            direction.1,
            direction.2,
            &mut rgb
        )
        .is_err());

    let handle = textures.handle(&pattern).unwrap();
    rgb = [0.0; 3];
    handle
        .texture(&missing, 0.5, 0.5, derivatives, &mut rgb)
        .unwrap();
    assert_eq!(rgb.to_vec(), color, "texture by handle");
    assert!(handle
        .texture(&plain, 0.5, 0.5, derivatives, &mut rgb)
        .is_err());

    rgb = [0.0; 3];
    handle
        .environment(&missing, direction.0, direction.1, direction.2, &mut rgb)
        .unwrap();
    assert_eq!(rgb.to_vec(), color, "environment by handle");
    assert!(handle
        .environment(&plain, direction.0, direction.1, direction.2, &mut rgb)
        .is_err());
}

/// One readable tile is enough for a UDIM set to answer from its pixels:
/// the readable tile gives its own color, the unreadable one takes the
/// missing color, and without a missing color only the unreadable tile is an
/// error.
#[test]
fn a_partly_readable_udim_set_answers_from_its_readable_tile() {
    let scratch = ScratchDir::new("udimpartial");
    let spec = ImageSpec::new(16, 16, 3, PixelFormat::F32).unwrap();
    let mut tile = oiio::ImageBuf::new(&spec).unwrap();
    oiio::algo::fill(&mut tile, &[0.9, 0.1, 0.1], None).unwrap();
    oiio::make_texture_from_buffer(
        oiio::TextureMode::Texture,
        &tile,
        &scratch.file("half.1001.tx"),
        &oiio::TextureConfig::new().with_format(PixelFormat::F32),
    )
    .unwrap();
    std::fs::write(
        scratch.file("half.1002.tx"),
        b"garbage that is not a texture",
    )
    .unwrap();

    let pattern = scratch.file("half.<UDIM>.tx");
    let textures = TextureSystem::new().unwrap();
    let derivatives = Derivatives::uniform(1.0 / 16.0);
    let missing = TextureOptions::default().with_missing_color(Some(vec![0.2, 0.4, 0.6]));
    let plain = TextureOptions::default();

    let mut rgb = [0.0_f32; 3];
    textures
        .texture(&pattern, &plain, 0.5, 0.5, derivatives, &mut rgb)
        .unwrap();
    for (got, wanted) in rgb.iter().zip([0.9_f32, 0.1, 0.1]) {
        assert!((got - wanted).abs() < 1e-3, "{rgb:?}");
    }
    textures
        .texture(&pattern, &missing, 1.5, 0.5, derivatives, &mut rgb)
        .unwrap();
    assert_eq!(
        rgb,
        [0.2, 0.4, 0.6],
        "the unreadable tile takes the missing color"
    );
    assert!(textures
        .texture(&pattern, &plain, 1.5, 0.5, derivatives, &mut rgb)
        .is_err());
}

/// A sparse UDIM set: tile 1001 is a `channels`-channel texture filled with
/// `value`, tile 1002 was never made. Returns the set's pattern.
fn sparse_udim_set(scratch: &ScratchDir, stem: &str, channels: u32, value: f32) -> PathBuf {
    let spec = ImageSpec::new(16, 16, channels, PixelFormat::F32).unwrap();
    let mut tile = ImageBuf::new(&spec).unwrap();
    algo::fill(&mut tile, &vec![value; channels as usize], None).unwrap();
    make_texture_from_buffer(
        TextureMode::Texture,
        &tile,
        &scratch.file(&format!("{stem}.1001.tx")),
        &TextureConfig::new().with_format(PixelFormat::F32),
    )
    .unwrap();
    scratch.file(&format!("{stem}.<UDIM>.tx"))
}

/// An unpopulated tile of an existing UDIM set takes every value of the
/// missing color, however wide the lookup. OpenImageIO splits a lookup wider
/// than four channels into four-channel chunks and advances the channel but
/// never the missing color, so each chunk used to restart at its first value;
/// and a lookup wider than the tiles' channels used to take the options' fill
/// past them, where a missing file takes the whole color.
#[test]
fn an_unpopulated_udim_tile_takes_the_whole_missing_color() {
    let scratch = ScratchDir::new("udimwide");
    let textures = TextureSystem::new().unwrap();
    let derivatives = Derivatives::uniform(1.0 / 16.0);
    let color: Vec<f32> = (10..18).map(|value| value as f32).collect();
    let options = TextureOptions::default()
        .with_fill(-1.0)
        .with_missing_color(Some(color.clone()));

    // Eight channels in the tiles, eight in the lookup.
    let wide = sparse_udim_set(&scratch, "wide", 8, 0.5);
    let mut result = [0.0_f32; 8];
    textures
        .texture(&wide, &options, 0.5, 0.5, derivatives, &mut result)
        .unwrap();
    assert!(
        result.iter().all(|value| (value - 0.5).abs() < 1e-3),
        "the populated tile answers from its pixels: {result:?}"
    );
    result = [0.0; 8];
    textures
        .texture(&wide, &options, 1.5, 0.5, derivatives, &mut result)
        .unwrap();
    assert_eq!(result.to_vec(), color, "by name; was 10..14 twice");

    let handle = textures.handle(&wide).unwrap();
    result = [0.0; 8];
    handle
        .texture(&options, 1.5, 0.5, derivatives, &mut result)
        .unwrap();
    assert_eq!(result.to_vec(), color, "by handle");

    // Starting at channel 2 the tiles hold six of the eight: OpenImageIO
    // is asked for six, in chunks of four and two.
    let shifted = options.clone().with_first_channel(2);
    result = [0.0; 8];
    textures
        .texture(&wide, &shifted, 1.5, 0.5, derivatives, &mut result)
        .unwrap();
    assert_eq!(result.to_vec(), color, "from channel 2");

    // Three channels in the tiles, six in the lookup: OpenImageIO is asked
    // for three and the shim used to fill the rest with -1.
    let narrow = sparse_udim_set(&scratch, "narrow", 3, 0.5);
    let mut six = [0.0_f32; 6];
    let options = options.with_missing_color(Some(color[..6].to_vec()));
    textures
        .texture(&narrow, &options, 0.5, 0.5, derivatives, &mut six)
        .unwrap();
    for (channel, value) in six.iter().enumerate() {
        let wanted = if channel < 3 { 0.5 } else { -1.0 };
        assert!(
            (value - wanted).abs() < 1e-3,
            "a populated tile fills past its channels: {six:?}"
        );
    }
    six = [0.0; 6];
    textures
        .texture(&narrow, &options, 1.5, 0.5, derivatives, &mut six)
        .unwrap();
    assert_eq!(
        six.to_vec(),
        &color[..6],
        "by name past the tiles' channels"
    );
    six = [0.0; 6];
    textures
        .handle(&narrow)
        .unwrap()
        .texture(&options, 1.5, 0.5, derivatives, &mut six)
        .unwrap();
    assert_eq!(
        six.to_vec(),
        &color[..6],
        "by handle past the tiles' channels"
    );
}

/// OpenImageIO has no UDIM support in environment lookups: it hands the
/// unresolved set to the sampler, which finds no subimage and answers with
/// the missing color, or fails without one. A set with a readable tile is
/// therefore refused rather than reported missing. A set none of whose
/// tiles can be read still takes the missing color, as
/// `an_unreadable_udim_set_takes_the_missing_color` shows.
#[test]
fn an_environment_lookup_refuses_a_readable_udim_set() {
    let scratch = ScratchDir::new("udimenv");
    let pattern = sparse_udim_set(&scratch, "env", 3, 0.5);
    let textures = TextureSystem::new().unwrap();
    let missing = TextureOptions::default().with_missing_color(Some(vec![0.1, 0.2, 0.3]));
    let direction = (
        [0.0_f32, 0.0, 1.0],
        [0.01_f32, 0.0, 0.0],
        [0.0_f32, 0.01, 0.0],
    );

    let mut rgb = [0.0_f32; 3];
    let by_name = textures.environment(
        &pattern,
        &missing,
        direction.0,
        direction.1,
        direction.2,
        &mut rgb,
    );
    assert!(by_name.is_err(), "by name answered {rgb:?}");
    assert!(textures
        .environment(
            &pattern,
            &TextureOptions::default(),
            direction.0,
            direction.1,
            direction.2,
            &mut rgb
        )
        .is_err());

    let handle = textures.handle(&pattern).unwrap();
    rgb = [0.0; 3];
    let by_handle = handle.environment(&missing, direction.0, direction.1, direction.2, &mut rgb);
    assert!(by_handle.is_err(), "by handle answered {rgb:?}");

    // The texture lookup on the same set is unaffected.
    textures
        .texture(
            &pattern,
            &missing,
            0.5,
            0.5,
            Derivatives::uniform(1.0 / 16.0),
            &mut rgb,
        )
        .unwrap();
    assert!(
        rgb.iter().all(|value| (value - 0.5).abs() < 1e-3),
        "{rgb:?}"
    );
}

/// A handle is the same lookup without the per-call name hash: bit-identical
/// answers to the by-name path, a real filename, and the same bounds
/// refusals.
#[test]
fn handle_lookups_match_by_name_lookups() {
    let scratch = ScratchDir::new("texhandle");
    let path = a_built_texture(&scratch);
    let textures = TextureSystem::new().unwrap();
    let options = TextureOptions::default();
    let derivatives = Derivatives::uniform(1.0 / 64.0);

    let handle = textures.handle(&path).unwrap();
    assert!(handle.is_good());
    assert!(
        handle.filename().ends_with("built.tx"),
        "unexpected filename: {}",
        handle.filename()
    );

    for (s, t) in [(0.1_f32, 0.2_f32), (0.5, 0.5), (0.9, 0.7), (0.25, 0.75)] {
        let mut by_name = [0.0_f32; 3];
        textures
            .texture(&path, &options, s, t, derivatives, &mut by_name)
            .unwrap();
        let mut by_handle = [0.0_f32; 3];
        handle
            .texture(&options, s, t, derivatives, &mut by_handle)
            .unwrap();
        assert_eq!(by_handle, by_name, "at ({s}, {t})");
    }

    // The same bounds the by-name path refuses, refused through the handle.
    let mut rgb = [0.0_f32; 3];
    let bad_subimage = TextureOptions::default().with_subimage(5);
    let error = handle
        .texture(&bad_subimage, 0.5, 0.5, derivatives, &mut rgb)
        .unwrap_err();
    assert!(
        error.to_string().contains("subimage"),
        "unexpected error: {error}"
    );
    let bad_channel = TextureOptions::default().with_first_channel(99);
    let error = handle
        .texture(&bad_channel, 0.5, 0.5, derivatives, &mut rgb)
        .unwrap_err();
    assert!(
        error.to_string().contains("channels"),
        "unexpected error: {error}"
    );

    // A missing file is refused at handle creation, not on every lookup.
    assert!(textures.handle(&scratch.file("never-made.tx")).is_err());
}

/// A UDIM pattern is a valid handle whose lookups resolve concrete tiles per
/// call, exactly like by-name lookups do.
#[test]
fn handles_resolve_udim_patterns() {
    let scratch = ScratchDir::new("texhandleudim");
    for (id, color) in [("1001", [0.9_f32, 0.1, 0.1]), ("1002", [0.1, 0.9, 0.1])] {
        let spec = ImageSpec::new(32, 32, 3, PixelFormat::F32).unwrap();
        let mut tile = oiio::ImageBuf::new(&spec).unwrap();
        oiio::algo::fill(&mut tile, &color, None).unwrap();
        oiio::make_texture_from_buffer(
            oiio::TextureMode::Texture,
            &tile,
            &scratch.file(&format!("tile.{id}.tx")),
            &oiio::TextureConfig::new().with_format(PixelFormat::F32),
        )
        .unwrap();
    }
    let pattern = scratch.file("tile.<UDIM>.tx");
    let textures = TextureSystem::new().unwrap();
    let options = TextureOptions::default();
    let derivatives = Derivatives::uniform(1.0 / 32.0);

    let handle = textures.handle(&pattern).unwrap();
    for (s, tile_color) in [(0.5_f32, [0.9_f32, 0.1, 0.1]), (1.5, [0.1, 0.9, 0.1])] {
        let mut by_handle = [0.0_f32; 3];
        handle
            .texture(&options, s, 0.5, derivatives, &mut by_handle)
            .unwrap();
        let mut by_name = [0.0_f32; 3];
        textures
            .texture(&pattern, &options, s, 0.5, derivatives, &mut by_name)
            .unwrap();
        assert_eq!(by_handle, by_name, "handle and name agree at s={s}");
        for (channel, (got, wanted)) in by_handle.iter().zip(tile_color).enumerate() {
            assert!(
                (got - wanted).abs() < 1e-3,
                "s={s} channel {channel}: {got} != {wanted}"
            );
        }
    }

    // A tile nobody made: an error without a missing color, that color with.
    let mut rgb = [0.0_f32; 3];
    assert!(handle
        .texture(&options, 7.5, 3.5, derivatives, &mut rgb)
        .is_err());
    let with_missing = TextureOptions::default().with_missing_color(Some(vec![0.2, 0.4, 0.6]));
    handle
        .texture(&with_missing, 7.5, 3.5, derivatives, &mut rgb)
        .unwrap();
    assert_eq!(
        rgb,
        [0.2, 0.4, 0.6],
        "the sparse hole takes the missing color"
    );
}

/// The seventh review's regressions: a missing fill wider than four channels
/// is exact (the shim fills it, where OpenImageIO would repeat the color's
/// first four values), and a UDIM-like name that is hostile to regex is
/// answered rather than aborted on. OpenImageIO compiles the tile pattern
/// into a std::regex with no guard, and the exception used to cross the
/// bridge as terminate.
///
/// Whether such a name is malformed at all depends on the library's
/// escaping, so the second half asks the library rather than a version
/// number: see `common::escapes_udim_metacharacters`.
#[test]
fn missing_fills_are_exact_and_regex_hostile_names_answer() {
    let scratch = ScratchDir::new("seventhtex");
    let textures = TextureSystem::new().unwrap();
    let derivatives = Derivatives::uniform(0.01);

    // Six distinct missing-color values through a six-channel lookup of a
    // file that was never made: every value lands, none repeat.
    let color = vec![0.1_f32, 0.2, 0.3, 0.4, 0.5, 0.6];
    let options = TextureOptions::default().with_missing_color(Some(color.clone()));
    let mut wide = [0.0_f32; 6];
    textures
        .texture(
            &scratch.file("never-made.tx"),
            &options,
            0.5,
            0.5,
            derivatives,
            &mut wide,
        )
        .unwrap();
    assert_eq!(wide.to_vec(), color, "the missing fill is exact past four");

    // A basename one regex metacharacter away from compiling. Every path
    // that touches it answers instead of aborting, on both libraries; what
    // the answer is depends on the escaping.
    let hostile = scratch.file("+<UDIM>.exr");
    assert!(textures.handle(&hostile).is_err());
    let mut rgb = [0.0_f32; 3];
    assert!(textures
        .texture(
            &hostile,
            &TextureOptions::default(),
            0.5,
            0.5,
            derivatives,
            &mut rgb
        )
        .is_err());

    // The lookup that separates the two libraries, asked of a cleared
    // buffer so the exact fill above cannot stand in for this one.
    wide = [0.0_f32; 6];
    let fill = textures.texture(&hostile, &options, 0.5, 0.5, derivatives, &mut wide);
    if common::escapes_udim_metacharacters() {
        // The name compiles, so it is an ordinary pattern whose tile set
        // is empty on disk, and filling the missing color is what asking
        // for one means.
        fill.unwrap();
        assert_eq!(wide.to_vec(), color, "an empty tile set takes the fill");
        // No tile matched, so the file is not a UDIM set (`is_udim()` reads
        // `m_udim_nutiles != 0`), and OpenImageIO returns a name that is
        // not a UDIM set unchanged: there is nothing to resolve.
        assert_eq!(
            textures
                .resolve_udim(&hostile, 0.5, 0.5)
                .unwrap()
                .as_deref(),
            Some(hostile.as_path())
        );
    } else {
        // The name cannot compile, so the shim refuses it even with a
        // missing color: a typo is to surface, not to paper over.
        let error = fill.unwrap_err();
        assert!(
            error.to_string().contains("tile pattern"),
            "unexpected error: {error}"
        );
        assert_eq!(textures.resolve_udim(&hostile, 0.5, 0.5).unwrap(), None);
    }

    // The rest agrees on both: the name is no UDIM set and inventories no
    // tiles.
    assert!(!textures.is_udim(&hostile).unwrap());
    let inventory = textures.inventory_udim(&hostile).unwrap();
    assert_eq!(inventory.tiles.len(), 0);
}
