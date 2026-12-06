//! The null reader's query string, and the one shape of it that ends the
//! process on OpenImageIO 3.2.
//!
//! A name such as `probe.null?note=hello` that does not exist on disk is read
//! by the null reader, which turns each `key=value` of the query into an
//! attribute. A value that is neither a number nor a typed list is parsed with
//! `Strutil::parse_string` (nullimageio.cpp:223 at v3.2.3.0), and that
//! function tests the unstripped input for emptiness before taking the first
//! character of the stripped one (strutil.cpp:1312-1316). A non-empty value
//! made only of blanks therefore calls `front()` on an empty view, and 3.2
//! enforces that contract by aborting (string_view.h:261). 3.1 has no such
//! check: the read lands on the library's own string terminator and the
//! value parses as empty.
//!
//! Kept in its own file because without the crate's refusal every test that
//! reaches the parse takes the whole test binary down with it.

mod common;

use std::path::Path;

use oiio::{
    Derivatives, ImageBuf, ImageCache, ImageInput, ImageSpec, PixelFormat, Roi, TextureOptions,
    TextureSystem,
};

/// Whether the linked library aborts on a blank string value. Every 3.2
/// release carries both the parse_string defect and the enforced contract;
/// no release fixes the parse yet.
fn blank_value_aborts() -> bool {
    oiio_sys::imageio::openimageio_version() >= 30_200
}

fn note(input: &ImageInput) -> Option<String> {
    input
        .image_spec()
        .unwrap()
        .attribute("note")
        .and_then(|value| value.as_str().map(str::to_owned))
}

/// Names that reach the parse with a blank value, each on its own path
/// through the null reader's parameter guessing.
const BLANK: &[&str] = &[
    // Untyped, unquoted: guessed to be a string.
    "probe.null?note= ",
    // Every blank parse_string skips, not only the space.
    "probe.null?note=\t\n",
    // Quoted: the quotes are removed before the parse, leaving the blanks.
    "probe.null?note=\"  \"",
    // A string array that runs out of tokens with a blank still to parse.
    "probe.null?string[2] note=a ",
    // The other extension the null reader answers to.
    "probe.nul?note= ",
];

/// Names that look close but never hand parse_string a blank, so they must
/// keep working on every library.
const PARSED: &[(&str, &str)] = &[
    ("probe.null?note=hello", "hello"),
    // One token, then a trailing blank that parse_string never revisits.
    ("probe.null?note=abc ", "abc"),
    // Quotes around nothing: the parse is handed an empty view, not a blank.
    ("probe.null?note=\"\"", ""),
    // An unterminated quote runs to the end of the value, blanks included.
    ("probe.null?note=\"a b ", "a b "),
];

#[test]
fn image_input_refuses_a_blank_string_in_a_null_query() {
    for (name, expected) in PARSED {
        let input = ImageInput::from_path(Path::new(name))
            .unwrap_or_else(|error| panic!("{name:?} should open: {error}"));
        assert_eq!(note(&input).as_deref(), Some(*expected), "{name:?}");
    }

    // Keys the null reader parses itself never reach parse_string, and a
    // value that names its type has the blank skipped with the type name.
    for name in ["probe.null?RES= ", "probe.null?note=string  "] {
        ImageInput::from_path(Path::new(name))
            .unwrap_or_else(|error| panic!("{name:?} should open: {error}"));
    }

    for name in BLANK {
        let opened = ImageInput::from_path(Path::new(name));
        if blank_value_aborts() {
            let error = opened
                .err()
                .unwrap_or_else(|| panic!("{name:?} should be refused"));
            println!("{name:?} refused: {error}");
            assert!(error.to_string().contains("blank"), "{error}");
        } else {
            // 3.1 reads the terminator and records an empty string.
            let input = opened.unwrap_or_else(|error| panic!("{name:?} should open: {error}"));
            if !name.contains("string[2]") {
                assert_eq!(note(&input).as_deref(), Some(""), "{name:?}");
            }
        }
    }
}

#[test]
fn image_input_valid_file_never_parses_a_null_query() {
    // The null reader's valid_file splits the query off and looks only at
    // the extension (nullimageio.cpp:127-135), so asking it is never refused.
    let input = ImageInput::from_path(Path::new("probe.null?note=x")).unwrap();
    assert!(input.is_valid_file(Path::new("probe.null?note= ")).unwrap());
}

#[test]
fn image_input_with_config_refuses_a_forced_null_query() {
    // `null:force` makes the null reader accept a name whatever its case,
    // and then it parses the query exactly as for `.null`.
    let forced = ImageSpec::new(4, 4, 3, PixelFormat::F32)
        .unwrap()
        .with_attribute("null:force", 1);

    let input = ImageInput::from_path_with_config(Path::new("probe.NULL?note=x"), &forced).unwrap();
    assert_eq!(note(&input).as_deref(), Some("x"));

    for name in ["probe.NULL?note= ", "probe.null?note= "] {
        let opened = ImageInput::from_path_with_config(Path::new(name), &forced);
        if blank_value_aborts() {
            let error = opened
                .err()
                .unwrap_or_else(|| panic!("{name:?} should be refused"));
            assert!(error.to_string().contains("blank"), "{error}");
        } else {
            let input = opened.unwrap_or_else(|error| panic!("{name:?} should open: {error}"));
            assert_eq!(note(&input).as_deref(), Some(""), "{name:?}");
        }
    }

    // Without the override the upper-case name is turned away before any
    // parsing, on every library, so it is not the crate's to refuse.
    let plain = ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap();
    let error = ImageInput::from_path_with_config(Path::new("probe.NULL?note= "), &plain)
        .map(|_| ())
        .expect_err("the null reader accepts only a lower-case extension");
    assert!(!error.to_string().contains("blank"), "{error}");
}

#[test]
fn image_input_from_memory_refuses_a_blank_null_query() {
    // The name hint is opened like a path when no file has it.
    let opened = ImageInput::from_memory("probe.null?note= ", vec![0_u8; 16]);
    if blank_value_aborts() {
        let error = opened
            .map(|_| ())
            .expect_err("the blank value should be refused");
        assert!(error.to_string().contains("blank"), "{error}");
    } else {
        let input = opened.unwrap();
        assert_eq!(note(&input).as_deref(), Some(""));
    }
}

#[test]
fn image_buf_refuses_a_blank_null_query() {
    let control = ImageBuf::from_path(Path::new("probe.null?RES=4x4&note=hello")).unwrap();
    assert_eq!(control.spec().unwrap().dimensions(), [4, 4, 1]);

    let opened = ImageBuf::from_path(Path::new("probe.null?RES=4x4&note= "));
    if blank_value_aborts() {
        let error = opened
            .map(|_| ())
            .expect_err("the blank value should be refused");
        assert!(error.to_string().contains("blank"), "{error}");
    } else {
        assert_eq!(opened.unwrap().spec().unwrap().dimensions(), [4, 4, 1]);
    }
}

#[test]
fn image_cache_refuses_a_blank_null_query() {
    let cache = ImageCache::new().unwrap();
    let good = Path::new("probe.null?RES=4x4&note=hello");
    assert!(cache.exists(good).unwrap());
    assert_eq!(cache.image_spec(good).unwrap().dimensions(), [4, 4, 1]);

    let blank = Path::new("probe.null?RES=4x4&note= ");
    let roi = Roi::new(0..1, 0..1, 0..1, 0..1).unwrap();
    let mut pixel = [0.0_f32; 1];
    let answers = [
        ("exists", cache.exists(blank).map(|_| ())),
        ("is_udim", cache.is_udim(blank).map(|_| ())),
        ("image_spec", cache.image_spec(blank).map(|_| ())),
        (
            "image_spec_at",
            cache.image_spec_at(blank, 0, 0).map(|_| ()),
        ),
        ("subimage_count", cache.subimage_count(blank).map(|_| ())),
        (
            "get_pixels_into",
            cache.get_pixels_into(blank, roi, &mut pixel),
        ),
        ("handle", cache.handle(blank).map(|_| ())),
        ("tile", cache.tile(blank, 0, 0, [0, 0, 0], 0..1).map(|_| ())),
        ("thumbnail", cache.thumbnail(blank, 0).map(|_| ())),
    ];
    for (operation, answer) in answers {
        if blank_value_aborts() {
            let error = answer
                .err()
                .unwrap_or_else(|| panic!("{operation} should be refused"));
            assert!(error.to_string().contains("blank"), "{operation}: {error}");
        } else {
            answer.unwrap_or_else(|error| panic!("{operation} should answer: {error}"));
        }
    }
}

#[test]
fn image_cache_invalidate_never_opens_a_blank_null_query() {
    // Invalidation looks the name up and never opens it, so it is not refused.
    let mut cache = ImageCache::new().unwrap();
    cache
        .invalidate(Path::new("probe.null?note= "), true)
        .unwrap();
}

#[test]
fn texture_system_refuses_a_blank_null_query() {
    let textures = TextureSystem::new().unwrap();
    let good = Path::new("probe.null?RES=4x4&CHANNELS=1&note=hello");
    assert_eq!(textures.resolution(good).unwrap(), [4, 4]);

    let blank = Path::new("probe.null?RES=4x4&CHANNELS=1&note= ");
    let options = TextureOptions::default();
    let mut colour = [0.0_f32; 1];
    let answers = [
        (
            "texture",
            textures.texture(
                blank,
                &options,
                0.5,
                0.5,
                Derivatives::uniform(0.25),
                &mut colour,
            ),
        ),
        (
            "environment",
            textures.environment(
                blank,
                &options,
                [0.0, 0.0, 1.0],
                [0.0; 3],
                [0.0; 3],
                &mut colour,
            ),
        ),
        ("handle", textures.handle(blank).map(|_| ())),
        ("resolution", textures.resolution(blank).map(|_| ())),
    ];
    for (operation, answer) in answers {
        if blank_value_aborts() {
            let error = answer
                .err()
                .unwrap_or_else(|| panic!("{operation} should be refused"));
            assert!(error.to_string().contains("blank"), "{operation}: {error}");
        } else {
            answer.unwrap_or_else(|error| panic!("{operation} should answer: {error}"));
        }
    }
}

#[test]
fn texture_system_name_queries_never_open_a_blank_null_query() {
    // These look at the name, or at a cache record, without opening a file,
    // so they answer on every library.
    let mut textures = TextureSystem::new().unwrap();
    let blank = Path::new("probe.null?note= ");
    assert!(!textures.is_udim(blank).unwrap());
    textures.resolve_udim(blank, 0.5, 0.5).unwrap();
    textures.inventory_udim(blank).unwrap();
    textures.invalidate(blank, true).unwrap();
}
