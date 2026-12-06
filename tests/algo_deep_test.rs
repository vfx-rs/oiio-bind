//! Deep compositing, and the `ImageBuf` sample access it needs.

mod common;

use oiio::{algo, ImageBuf, ImageSpec, PixelFormat, Roi};

/// A deep image with `samples` samples in every pixel, each a little further
/// away and a little less opaque than the last.
///
/// Channels are R, G, B, A, Z, which is what the deep operations look for by
/// name.
fn deep_image(width: u32, height: u32, samples: u32) -> ImageBuf {
    let spec = ImageSpec::new(width, height, 5, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B", "A", "Z"])
        .unwrap()
        .as_deep();
    let mut image = ImageBuf::new(&spec).unwrap();

    for y in 0..height as i32 {
        for x in 0..width as i32 {
            image.set_deep_sample_count(x, y, samples).unwrap();
            for s in 0..samples {
                let depth = 1.0 + s as f32;
                image.set_deep_value(x, y, 0, s, 0.5).unwrap();
                image.set_deep_value(x, y, 1, s, 0.25).unwrap();
                image.set_deep_value(x, y, 2, s, 0.125).unwrap();
                image.set_deep_value(x, y, 3, s, 0.5).unwrap();
                image.set_deep_value(x, y, 4, s, depth).unwrap();
            }
        }
    }
    image
}

fn flat_pixel(image: &ImageBuf, x: i32, y: i32) -> Vec<f32> {
    let channels = image.spec().unwrap().channel_count();
    let roi = Roi::new(x..x + 1, y..y + 1, 0..1, 0..channels).unwrap();
    let mut values = vec![0.0_f32; channels as usize];
    image.get_pixels_into(roi, &mut values).unwrap();
    values
}

#[test]
fn an_image_buffer_can_hold_and_report_deep_samples() {
    let image = deep_image(4, 4, 3);

    assert!(image.is_deep());
    assert_eq!(image.deep_sample_count(0, 0), 3);
    assert_eq!(image.deep_value(0, 0, 4, 0).unwrap(), 1.0);
    assert_eq!(image.deep_value(0, 0, 4, 2).unwrap(), 3.0);
    assert_eq!(image.deep_value(2, 3, 3, 1).unwrap(), 0.5);

    // A pixel nobody wrote to holds nothing.
    let empty =
        ImageBuf::new(&ImageSpec::new(4, 4, 5, PixelFormat::F32).unwrap().as_deep()).unwrap();
    assert_eq!(empty.deep_sample_count(0, 0), 0);
}

/// OpenImageIO answers an out-of-range index with a null pointer and then
/// reads zero or drops the write, saying nothing either way.
#[test]
fn deep_indices_are_checked() {
    let mut image = deep_image(4, 4, 2);

    assert!(
        image.deep_value(0, 0, 9, 0).is_err(),
        "channel out of range"
    );
    assert!(image.deep_value(0, 0, 0, 5).is_err(), "sample out of range");
    assert!(image.set_deep_value(0, 0, 0, 5, 1.0).is_err());

    let error = image.deep_value(0, 0, 0, 5).unwrap_err();
    println!("out-of-range sample reported as: {error}");
}

#[test]
fn a_flat_image_refuses_deep_access() {
    let mut flat = ImageBuf::new(&ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap()).unwrap();
    assert!(!flat.is_deep());
    assert!(flat.set_deep_sample_count(0, 0, 1).is_err());
    assert!(flat.deep_value(0, 0, 0, 0).is_err());
}

#[test]
fn flatten_composites_samples_into_one_pixel() {
    let deep = deep_image(4, 4, 3);
    let mut flat = ImageBuf::empty().unwrap();
    algo::flatten(&mut flat, &deep, None).unwrap();

    assert!(!flat.is_deep(), "the result of flattening is a flat image");
    let pixel = flat_pixel(&flat, 0, 0);
    println!("three samples at alpha 0.5 flatten to: {pixel:?}");

    // Front to back with alpha 0.5 each: the first contributes fully, the
    // second at half, the third at a quarter. Alpha accumulates towards one.
    assert!(
        pixel[3] > 0.5 && pixel[3] < 1.0,
        "alpha should accumulate above one sample's but stay under one, got {}",
        pixel[3]
    );
    assert!(
        pixel[0] > 0.5,
        "the colour should accumulate past a single sample's, got {}",
        pixel[0]
    );
}

/// The accumulator is sized from the source but indexed up to the wider of the
/// two buffers, so a wider destination reads past the end of it.
#[test]
fn flatten_refuses_a_wider_destination() {
    let deep = deep_image(4, 4, 2);
    let mut wide = ImageBuf::new(&ImageSpec::new(4, 4, 8, PixelFormat::F32).unwrap()).unwrap();

    let error = algo::flatten(&mut wide, &deep, None).unwrap_err();
    println!("wider destination reported as: {error}");
    assert!(error.to_string().contains("channels"), "{error}");
}

#[test]
fn flatten_needs_an_alpha_channel() {
    // R, G, B, Z — no alpha for the compositing to use.
    let spec = ImageSpec::new(4, 4, 4, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B", "Z"])
        .unwrap()
        .as_deep();
    let mut deep = ImageBuf::new(&spec).unwrap();
    deep.set_deep_sample_count(0, 0, 1).unwrap();

    let mut flat = ImageBuf::empty().unwrap();
    let error = algo::flatten(&mut flat, &deep, None).unwrap_err();
    println!("no alpha reported as: {error}");
}

#[test]
fn deepen_turns_a_flat_image_into_one_sample_per_pixel() {
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B"])
        .unwrap();
    let mut flat = ImageBuf::new(&spec).unwrap();
    algo::fill(&mut flat, &[0.5, 0.5, 0.5], None).unwrap();

    let mut deep = ImageBuf::empty().unwrap();
    algo::deepen(&mut deep, &flat, 7.0, None).unwrap();

    assert!(deep.is_deep());
    assert_eq!(deep.deep_sample_count(0, 0), 1);
    assert_eq!(
        deep.spec().unwrap().channel_count(),
        4,
        "a Z channel is appended when the source has none"
    );
    assert_eq!(
        deep.deep_value(0, 0, 3, 0).unwrap(),
        7.0,
        "the depth should be the value asked for"
    );
    assert_eq!(deep.deep_value(0, 0, 0, 0).unwrap(), 0.5);
}

/// A pixel that is zero everywhere gets no sample, which is what makes an
/// empty background stay empty.
#[test]
fn deepen_leaves_black_pixels_empty() {
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B"])
        .unwrap();
    let mut flat = ImageBuf::new(&spec).unwrap();
    algo::zero(&mut flat, None).unwrap();
    // One non-black pixel.
    let one = Roi::new(1..2, 1..2, 0..1, 0..3).unwrap();
    algo::fill(&mut flat, &[1.0, 1.0, 1.0], Some(one)).unwrap();

    let mut deep = ImageBuf::empty().unwrap();
    algo::deepen(&mut deep, &flat, 1.0, None).unwrap();

    assert_eq!(
        deep.deep_sample_count(1, 1),
        1,
        "the lit pixel gets a sample"
    );
    assert_eq!(deep.deep_sample_count(0, 0), 0, "the black one does not");
}

/// A pre-allocated destination would keep its own shape and drop the writes
/// that did not fit, without a word.
#[test]
fn deepen_needs_an_empty_destination() {
    let flat = ImageBuf::new(&ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap()).unwrap();
    let mut already = ImageBuf::new(&ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap()).unwrap();

    let error = algo::deepen(&mut already, &flat, 1.0, None).unwrap_err();
    println!("pre-allocated destination reported as: {error}");
    assert!(error.to_string().contains("empty"), "{error}");
}

#[test]
fn flatten_and_deepen_round_trip_a_single_sample() {
    let spec = ImageSpec::new(4, 4, 4, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B", "A"])
        .unwrap();
    let mut flat = ImageBuf::new(&spec).unwrap();
    algo::fill(&mut flat, &[0.4, 0.5, 0.6, 1.0], None).unwrap();

    let mut deep = ImageBuf::empty().unwrap();
    algo::deepen(&mut deep, &flat, 1.0, None).unwrap();

    let mut back = ImageBuf::empty().unwrap();
    algo::flatten(&mut back, &deep, None).unwrap();

    let original = flat_pixel(&flat, 0, 0);
    let returned = flat_pixel(&back, 0, 0);
    println!("{original:?} -> deep -> {returned:?}");
    for channel in 0..4 {
        assert!(
            (original[channel] - returned[channel]).abs() < 1e-4,
            "a single opaque sample should survive the round trip: {original:?} \
             then {returned:?}"
        );
    }
}

#[test]
fn deep_merge_interleaves_two_images_samples() {
    let near = deep_image(2, 2, 1);
    let mut far = deep_image(2, 2, 1);
    // Push the second image's sample behind the first's.
    for y in 0..2 {
        for x in 0..2 {
            far.set_deep_value(x, y, 4, 0, 10.0).unwrap();
        }
    }

    let mut merged = ImageBuf::empty().unwrap();
    algo::deep_merge(&mut merged, &near, &far, false, None).unwrap();

    assert!(merged.is_deep());
    assert_eq!(
        merged.deep_sample_count(0, 0),
        2,
        "one sample from each should survive without culling"
    );

    // Sorted by depth: the nearer one first.
    let first = merged.deep_value(0, 0, 4, 0).unwrap();
    let second = merged.deep_value(0, 0, 4, 1).unwrap();
    println!("merged depths: {first} then {second}");
    assert!(first <= second, "samples should come back sorted by depth");
}

#[test]
fn deep_merge_needs_matching_channels() {
    // A superset rather than a subset, so the count is the ONLY difference.
    // This used to compare the 5-channel R,G,B,A,Z against an R,G,B,A one,
    // which is missing Z as well as being shorter, so the test could not
    // tell which of the two OpenImageIO objected to.
    let five = deep_image(2, 2, 1);
    let spec = ImageSpec::new(2, 2, 6, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B", "A", "Z", "extra"])
        .unwrap()
        .as_deep();
    let six = ImageBuf::new(&spec).unwrap();

    let mut merged = ImageBuf::empty().unwrap();
    let error = algo::deep_merge(&mut merged, &five, &six, true, None).unwrap_err();
    // Asserting the cause, not just that something failed. The body used to
    // be a println, so it passed for any error at all.
    assert!(
        error
            .to_string()
            .contains("images must have the same number of channels"),
        "unexpected message: {error}"
    );
}

#[test]
fn deep_holdout_removes_what_is_hidden() {
    // A source with a sample far away.
    let mut source = deep_image(2, 2, 1);
    for y in 0..2 {
        for x in 0..2 {
            source.set_deep_value(x, y, 4, 0, 100.0).unwrap();
        }
    }

    // A holdout that is opaque close to the camera.
    let mut holdout = deep_image(2, 2, 1);
    for y in 0..2 {
        for x in 0..2 {
            holdout.set_deep_value(x, y, 3, 0, 1.0).unwrap(); // fully opaque
            holdout.set_deep_value(x, y, 4, 0, 1.0).unwrap(); // right in front
        }
    }

    let mut held = ImageBuf::empty().unwrap();
    algo::deep_holdout(&mut held, &source, &holdout, None).unwrap();

    assert_eq!(
        held.deep_sample_count(0, 0),
        0,
        "a sample behind an opaque holdout should be culled"
    );

    // With the holdout further away than the source, nothing is hidden.
    let mut behind = deep_image(2, 2, 1);
    for y in 0..2 {
        for x in 0..2 {
            behind.set_deep_value(x, y, 3, 0, 1.0).unwrap();
            behind.set_deep_value(x, y, 4, 0, 1000.0).unwrap();
        }
    }
    let mut kept = ImageBuf::empty().unwrap();
    algo::deep_holdout(&mut kept, &source, &behind, None).unwrap();
    assert_eq!(
        kept.deep_sample_count(0, 0),
        1,
        "a sample in front of the holdout should survive"
    );
}

#[test]
fn the_deep_operations_refuse_flat_images() {
    let flat = ImageBuf::new(&ImageSpec::new(4, 4, 4, PixelFormat::F32).unwrap()).unwrap();
    let deep = deep_image(4, 4, 1);

    // require_deep's own wording, not just is_err. OpenImageIO refuses the
    // same shape itself, so a bare is_err passed with the guard removed and
    // pinned nothing.
    let mut result = ImageBuf::empty().unwrap();
    let error = algo::deep_merge(&mut result, &flat, &deep, true, None)
        .expect_err("deep_merge needs a deep first image");
    assert!(
        error.to_string().contains("is not a deep image"),
        "unexpected message: {error}"
    );

    let mut result = ImageBuf::empty().unwrap();
    let error = algo::deep_holdout(&mut result, &flat, &deep, None)
        .expect_err("deep_holdout needs a deep source");
    assert!(
        error.to_string().contains("is not a deep image"),
        "unexpected message: {error}"
    );
}

/// Pasting a deep source into an empty destination works, and must do so
/// without tripping OpenImageIO's own assertion on the way.
///
/// `deep_paste_` opens with `OIIO_ASSERT(dst.deep() && src.deep())` and then,
/// twelve lines down, handles an uninitialized destination itself with
/// `dst.reset(src.spec())`. So the assertion rejects a shape the function is
/// written to support. A build with assertions compiled out prints and
/// carries on; conda-forge ships one with them live.
///
/// This was invisible because it is not an error: the call returns Ok and the
/// result is correct. It showed up as 25 assertion lines in a CI run that
/// passed. The shim now does OpenImageIO's own reset first.
#[test]
fn pasting_a_deep_source_into_an_empty_destination_works() {
    let src = deep_image(4, 4, 2);
    let mut dst = ImageBuf::empty().unwrap();

    algo::paste(&mut dst, [0, 0, 0], 0, &src, None)
        .expect("a deep source pastes into an empty destination");

    assert!(dst.is_deep(), "the destination should have become deep");
    assert_eq!(dst.deep_sample_count(0, 0), 2);
    assert_eq!(dst.deep_sample_count(3, 3), 2);
}

/// A deep image whose samples have extent: each spans `Z` to `ZBack` rather
/// than sitting at a point.
///
/// Nothing in either public corpus is like this. Every deep file in the
/// OpenEXR and OpenImageIO corpora is `R G B A Z`, and the two production
/// renders I have carry a `ZBack` channel in which every sample has
/// `ZBack == Z`. `DeepData::Zback_channel()` returns `Z_channel()` when the
/// channel is absent, so the whole suite has been exercising that fallback
/// and the comparisons `deep_merge` makes have been between a value and
/// itself. This builds the other case.
///
/// `front` and `back` are the extent of the single sample in every pixel.
fn volumetric_image(width: u32, height: u32, front: f32, back: f32) -> ImageBuf {
    let spec = ImageSpec::new(width, height, 6, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B", "A", "Z", "ZBack"])
        .unwrap()
        .as_deep();
    let mut image = ImageBuf::new(&spec).unwrap();
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            image.set_deep_sample_count(x, y, 1).unwrap();
            image.set_deep_value(x, y, 0, 0, 0.5).unwrap();
            image.set_deep_value(x, y, 1, 0, 0.25).unwrap();
            image.set_deep_value(x, y, 2, 0, 0.125).unwrap();
            image.set_deep_value(x, y, 3, 0, 0.5).unwrap();
            image.set_deep_value(x, y, 4, 0, front).unwrap();
            image.set_deep_value(x, y, 5, 0, back).unwrap();
        }
    }
    image
}

fn samples_in(image: &ImageBuf) -> u32 {
    let window = image.spec().unwrap().data_window().unwrap();
    window
        .y()
        .flat_map(|y| window.x().map(move |x| (x, y)))
        .map(|(x, y)| image.deep_sample_count(x, y))
        .sum()
}

/// A deep paste at an offset has to land where a flat one lands.
///
/// It did not. `ImageBufAlgo::paste` sends a deep source to `deep_paste_`,
/// which is the one path in the function that never calls `IBAprep`: instead
/// of sizing an uninitialized destination to the destination region, it does
/// `dst.reset(src.spec())` and takes the source's window. It then writes at
/// `x + offset` through `ImageBuf::set_deep_samples` and
/// `ImageBuf::copy_deep_pixel`, and both of those call `pixelindex()` with
/// `check_range` defaulting to `false`, so a coordinate past the destination
/// is not clipped. It becomes a linear index that wraps into the next
/// scanline.
///
/// An 8x8 source with two samples a pixel, pasted at x=10 into an empty
/// destination, came back on an 0..8 window holding 108 of its 128 samples,
/// shifted one row and two columns, reported as success. The flat path has
/// none of this, because `paste_` iterates and tests `d.exists()`.
///
/// This is written as a comparison rather than a pair of expectations so
/// that it keeps holding the two paths to each other.
#[test]
fn a_deep_paste_at_an_offset_lands_where_a_flat_paste_does() {
    let offset = [10, 3, 0];

    let flat_src = ImageBuf::new(&ImageSpec::new(8, 8, 5, PixelFormat::F32).unwrap()).unwrap();
    let mut flat_dst = ImageBuf::empty().unwrap();
    algo::paste(&mut flat_dst, offset, 0, &flat_src, None).expect("a flat paste at an offset");
    let flat_window = flat_dst.spec().unwrap().data_window().unwrap();

    let deep_src = deep_image(8, 8, 2);
    let mut deep_dst = ImageBuf::empty().unwrap();
    algo::paste(&mut deep_dst, offset, 0, &deep_src, None).expect("a deep paste at an offset");
    let deep_window = deep_dst.spec().unwrap().data_window().unwrap();

    assert_eq!(
        (deep_window.x(), deep_window.y()),
        (flat_window.x(), flat_window.y()),
        "the deep and flat paths must put the source in the same place"
    );
    assert_eq!(deep_window.x(), 10..18);
}

/// The samples themselves, after the same paste.
#[test]
fn a_deep_paste_at_an_offset_keeps_every_sample() {
    let src = deep_image(8, 8, 2);
    let offset = [10, 3, 0];
    let before = samples_in(&src);
    assert_eq!(before, 8 * 8 * 2);

    let mut dst = ImageBuf::empty().unwrap();
    algo::paste(&mut dst, offset, 0, &src, None).expect("a deep paste at an offset");

    assert_eq!(samples_in(&dst), before, "an offset paste lost samples");
    for y in 0..8 {
        for x in 0..8 {
            assert_eq!(
                dst.deep_sample_count(x + offset[0], y + offset[1]),
                src.deep_sample_count(x, y),
                "the sample at {x},{y} should be at {},{}",
                x + offset[0],
                y + offset[1]
            );
            // And the depth, which a shift would carry along with it and so
            // would not catch on its own.
            assert_eq!(
                dst.deep_value(x + offset[0], y + offset[1], 4, 1).unwrap(),
                src.deep_value(x, y, 4, 1).unwrap()
            );
        }
    }
}

/// A paste that hangs over the edge of an allocated destination is clipped,
/// not wrapped.
///
/// This is the same defect seen from the other side. The destination here is
/// already allocated, so there is no reset to get wrong, but the writes still
/// go through an unchecked `pixelindex`: a negative offset indexes backwards
/// out of the row. 128 samples became 122, scattered.
///
/// What should happen is what `paste` documents and what the flat path does:
/// the part of the source that falls outside the destination is dropped and
/// the rest lands correctly.
#[test]
fn a_deep_paste_that_overhangs_its_destination_is_clipped_not_wrapped() {
    let src = deep_image(8, 8, 2);
    let spec = ImageSpec::new(8, 8, 5, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B", "A", "Z"])
        .unwrap()
        .as_deep();
    let mut dst = ImageBuf::new(&spec).unwrap();

    // Three columns off the left edge: source columns 3..8 land at 0..5.
    algo::paste(&mut dst, [-3, 0, 0], 0, &src, None).expect("an overhanging deep paste");

    assert_eq!(
        samples_in(&dst),
        5 * 8 * 2,
        "five of the eight columns should have landed"
    );
    for y in 0..8 {
        for x in 0..5 {
            assert_eq!(
                dst.deep_sample_count(x, y),
                2,
                "{x},{y} should hold a sample"
            );
        }
        for x in 5..8 {
            assert_eq!(
                dst.deep_sample_count(x, y),
                0,
                "{x},{y} is past the pasted region and must be empty"
            );
        }
    }
}

/// And a paste that misses the destination altogether changes nothing, and
/// says so by succeeding.
///
/// With the writes unchecked there was no offset large enough to miss: an
/// 8-wide destination and an offset of 10 wrapped into the next row and
/// reported success with the samples scrambled. Now nothing lands and nothing
/// is written.
///
/// This returns `Ok` rather than an error, which is a deliberate change from
/// how the crate first fixed it. The flat path succeeds for the same
/// arguments, because `paste_` iterates and every destination pixel fails
/// `d.exists()`, so it copies nothing and returns true. Refusing only the
/// deep case would make one path stricter than the other for identical
/// arguments. Upstream's own fix for this, PR #5652 against issue #5649,
/// made the same choice and pins it in `test_paste_deep`, so a crate that
/// refused here would also disagree with the library it binds.
#[test]
fn a_deep_paste_that_misses_its_destination_changes_nothing() {
    let src = deep_image(8, 8, 2);
    let spec = ImageSpec::new(8, 8, 5, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B", "A", "Z"])
        .unwrap()
        .as_deep();
    let mut dst = ImageBuf::new(&spec).unwrap();

    algo::paste(&mut dst, [10, 0, 0], 0, &src, None)
        .expect("a deep paste that lands nowhere is a no-op, not an error");
    assert_eq!(
        samples_in(&dst),
        0,
        "nothing landed, so nothing may have been written"
    );

    // The flat path, for the comparison the doc comment rests on.
    let flat_src = ImageBuf::new(&ImageSpec::new(8, 8, 5, PixelFormat::F32).unwrap()).unwrap();
    let mut flat_dst = ImageBuf::new(&ImageSpec::new(8, 8, 5, PixelFormat::F32).unwrap()).unwrap();
    algo::paste(&mut flat_dst, [10, 0, 0], 0, &flat_src, None)
        .expect("the flat path succeeds for the same arguments");
}

/// A source channel subset cannot be honoured either, for the same reason a
/// channel offset cannot: the deep copy is whole-pixel.
///
/// Upstream's fix refuses this alongside the offset, so the crate does too.
#[test]
fn a_deep_paste_refuses_a_source_channel_subset() {
    let src = deep_image(4, 4, 2);

    // Narrower than the source: the range stops short of its channel count.
    let narrower = Roi::new(0..4, 0..4, 0..1, 0..3).unwrap();
    let mut dst = ImageBuf::empty().unwrap();
    let error = algo::paste(&mut dst, [0, 0, 0], 0, &src, Some(narrower))
        .expect_err("a deep paste cannot copy a channel subset");
    assert!(
        error.to_string().contains("cannot be honored"),
        "unexpected message: {error}"
    );

    // And a range that starts above channel zero, which upstream's fix
    // refuses separately. Its channel count matches the source's, so only the
    // start makes it a subset.
    let offset = Roi::new(0..4, 0..4, 0..1, 1..5).unwrap();
    let mut dst = ImageBuf::empty().unwrap();
    let error = algo::paste(&mut dst, [0, 0, 0], 0, &src, Some(offset))
        .expect_err("a source channel range above zero cannot be honoured either");
    assert!(
        error.to_string().contains("cannot be honored"),
        "unexpected message: {error}"
    );

    // The whole range is the control, and goes through.
    let all = Roi::new(0..4, 0..4, 0..1, 0..5).unwrap();
    let mut dst = ImageBuf::empty().unwrap();
    algo::paste(&mut dst, [0, 0, 0], 0, &src, Some(all))
        .expect("the full channel range is what a deep paste can do");
}

/// `first_channel` is ignored on the deep path, so it is refused.
///
/// `deep_paste_` takes a destination region whose channel range carries
/// `chbegin`, and then never looks at it: the copy is `copy_deep_pixel`,
/// which is whole-pixel. A flat paste with a first channel of 2 widens the
/// destination to seven channels and puts the source at channel 2. The deep
/// one returns five channels with the source at channel 0 and reports
/// success, which is a different image from the one that was asked for.
#[test]
fn a_deep_paste_refuses_a_first_channel_openimageio_would_drop() {
    let src = deep_image(4, 4, 2);

    // The flat path honours it, which is what makes the deep answer wrong
    // rather than merely unsupported.
    let flat_src = ImageBuf::new(&ImageSpec::new(4, 4, 5, PixelFormat::F32).unwrap()).unwrap();
    let mut flat_dst = ImageBuf::empty().unwrap();
    algo::paste(&mut flat_dst, [0, 0, 0], 2, &flat_src, None).expect("a flat paste at channel 2");
    assert_eq!(
        flat_dst.channel_count(),
        7,
        "the flat path widens the destination to hold the source at channel 2"
    );

    let mut dst = ImageBuf::empty().unwrap();
    let error = algo::paste(&mut dst, [0, 0, 0], 2, &src, None)
        .expect_err("a deep paste cannot honour a first channel");
    assert!(
        error.to_string().contains("ignores the first channel"),
        "unexpected message: {error}"
    );
}

/// `deep_merge` on samples that have extent, which is the arithmetic the
/// corpora cannot reach.
///
/// Two samples that overlap in depth are not interleaved, they are split.
/// `DeepData::merge_deep_pixels` concatenates, sorts, splits every sample at
/// every other's `Z` and `ZBack`, sorts again and folds what then coincides.
/// One sample spanning 1 to 3 merged with one spanning 2 to 4 comes out as
/// three: 1 to 2, 2 to 3, and 3 to 4.
///
/// Every other deep test in this crate has `ZBack` absent or equal to `Z`,
/// where `Zback_channel()` falls back to `Z_channel()` and none of those
/// comparisons can be true. So this is the only test that reaches the split.
#[test]
fn deep_merge_splits_samples_that_overlap_in_depth() {
    let near = volumetric_image(2, 2, 1.0, 3.0);
    let far = volumetric_image(2, 2, 2.0, 4.0);

    let spec = near.spec().unwrap();
    assert_eq!(spec.channel_names()[5], "ZBack");
    assert_eq!(near.deep_value(0, 0, 4, 0).unwrap(), 1.0);
    assert_eq!(near.deep_value(0, 0, 5, 0).unwrap(), 3.0);

    let mut merged = ImageBuf::empty().unwrap();
    algo::deep_merge(&mut merged, &near, &far, false, None).expect("merging two volumetric images");

    assert!(merged.is_deep());
    assert_eq!(
        merged.deep_sample_count(0, 0),
        3,
        "two overlapping spans split into three, so this is the test that would \
         still pass at 2 if ZBack were being ignored"
    );

    // The three spans, in order, with no gap and no overlap left.
    let mut spans = Vec::new();
    for sample in 0..merged.deep_sample_count(0, 0) {
        spans.push((
            merged.deep_value(0, 0, 4, sample).unwrap(),
            merged.deep_value(0, 0, 5, sample).unwrap(),
        ));
    }
    assert_eq!(spans, vec![(1.0, 2.0), (2.0, 3.0), (3.0, 4.0)], "{spans:?}");

    // And two samples at the same depth with no extent do not split, which
    // is the control: it is the same call on the shape the corpora have.
    let a = volumetric_image(2, 2, 1.0, 1.0);
    let b = volumetric_image(2, 2, 2.0, 2.0);
    let mut merged = ImageBuf::empty().unwrap();
    algo::deep_merge(&mut merged, &a, &b, false, None).expect("merging two point-sample images");
    assert_eq!(
        merged.deep_sample_count(0, 0),
        2,
        "points at different depths are interleaved, not split"
    );
}

/// A 1x1 deep image with the given channel names whose one pixel holds the
/// given samples, each a full set of channel values in channel order.
fn deep_pixel(names: &[&str], samples: &[&[f32]]) -> ImageBuf {
    let spec = ImageSpec::new(1, 1, names.len() as u32, PixelFormat::F32)
        .unwrap()
        .with_channel_names(names.to_vec())
        .unwrap()
        .as_deep();
    let mut image = ImageBuf::new(&spec).unwrap();
    image
        .set_deep_sample_count(0, 0, samples.len() as u32)
        .unwrap();
    for (s, values) in samples.iter().enumerate() {
        for (c, &value) in values.iter().enumerate() {
            image
                .set_deep_value(0, 0, c as u32, s as u32, value)
                .unwrap();
        }
    }
    image
}

/// An R,G,B,A,Z deep image whose one pixel has `samples` samples counted and
/// no value ever written.
///
/// OpenImageIO allocates deep sample storage on the first write, so until
/// then the counts describe storage that does not exist yet.
/// `DeepData::deep_value` reads such a sample as zero, but
/// `DeepData::copy_deep_pixel` copies straight from the missing storage with
/// `memcpy` (`deepdata.cpp:931-933` at v3.2.3.0): an access violation.
fn counted_but_unwritten(samples: u32) -> ImageBuf {
    let spec = ImageSpec::new(1, 1, 5, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B", "A", "Z"])
        .unwrap()
        .as_deep();
    let mut image = ImageBuf::new(&spec).unwrap();
    image.set_deep_sample_count(0, 0, samples).unwrap();
    image
}

fn depths(image: &ImageBuf, z_channel: u32) -> Vec<f32> {
    (0..image.deep_sample_count(0, 0))
        .map(|s| image.deep_value(0, 0, z_channel, s).unwrap())
        .collect()
}

#[test]
fn a_deep_paste_reads_samples_that_were_never_written_as_zero() {
    let src = counted_but_unwritten(2);
    assert_eq!(src.deep_value(0, 0, 4, 1).unwrap(), 0.0);

    let mut pasted = ImageBuf::empty().unwrap();
    algo::paste(&mut pasted, [0, 0, 0], 0, &src, None).unwrap();
    assert_eq!(pasted.deep_sample_count(0, 0), 2);
    for sample in 0..2 {
        for channel in 0..5 {
            assert_eq!(pasted.deep_value(0, 0, channel, sample).unwrap(), 0.0);
        }
    }
}

#[test]
fn a_deep_holdout_reads_samples_that_were_never_written_as_zero() {
    let src = counted_but_unwritten(2);
    // Opaque at depth 10, well behind the source's zero-depth samples.
    let holdout = deep_pixel(&["R", "G", "B", "A", "Z"], &[&[0.0, 0.0, 0.0, 1.0, 10.0]]);

    let mut held = ImageBuf::empty().unwrap();
    algo::deep_holdout(&mut held, &src, &holdout, None).unwrap();
    assert_eq!(held.deep_sample_count(0, 0), 2);
    assert_eq!(depths(&held, 4), vec![0.0, 0.0]);
}

/// Both of `merge_deep_pixels`' copies read the second image's storage: the
/// whole-pixel copy into an empty pixel crashed, and the per-sample copy into
/// a non-empty one failed after the pixel had already grown. On 3.2 that
/// failure came back as an error with no message; on 3.1 it was ignored and
/// the merge went on over samples nothing had written.
#[test]
fn a_deep_merge_reads_samples_that_were_never_written_as_zero() {
    let unwritten = counted_but_unwritten(2);

    let empty_a = counted_but_unwritten(0);
    let mut merged = ImageBuf::empty().unwrap();
    algo::deep_merge(&mut merged, &empty_a, &unwritten, false, None).unwrap();
    assert_eq!(depths(&merged, 4), vec![0.0, 0.0]);

    let a = deep_pixel(&["R", "G", "B", "A", "Z"], &[&[0.5, 0.5, 0.5, 0.5, 5.0]]);
    let mut merged = ImageBuf::empty().unwrap();
    algo::deep_merge(&mut merged, &a, &unwritten, false, None).unwrap();
    // The two zero-depth samples overlap exactly and merge into one, in
    // front of A's sample at 5.
    assert_eq!(depths(&merged, 4), vec![0.0, 5.0]);
}

/// A sample that starts exactly at the holdout's opaque frontier lies wholly
/// behind it. OpenImageIO's first discard pass tests `Z > frontier`
/// (`imagebufalgo_deep.cpp:424` at v3.2.3.0), so it keeps a sample whose Z
/// equals the frontier, and the `Zback > frontier` pass that would drop it
/// runs only when some sample in the pixel was split (`:430`).
#[test]
fn a_deep_holdout_drops_a_sample_that_starts_at_the_frontier() {
    let names = ["R", "G", "B", "A", "Z", "Zback"];
    let src = deep_pixel(
        &names,
        &[
            &[0.5, 0.5, 0.5, 0.5, 1.0, 2.0],
            &[0.5, 0.5, 0.5, 0.5, 5.0, 9.0],
        ],
    );
    // Opaque from 4 to 5, so the frontier is at 5.
    let holdout = deep_pixel(&names, &[&[0.0, 0.0, 0.0, 1.0, 4.0, 5.0]]);

    let mut held = ImageBuf::empty().unwrap();
    algo::deep_holdout(&mut held, &src, &holdout, None).unwrap();
    assert_eq!(
        held.deep_sample_count(0, 0),
        1,
        "the 5..9 sample lies wholly behind the frontier"
    );
    assert_eq!(held.deep_value(0, 0, 5, 0).unwrap(), 2.0);
}

/// The repair for the frontier case runs over the destination's window, and
/// a destination larger than the source has pixels deep_holdout never
/// writes. Those keep whatever they held, as they do in OpenImageIO.
#[test]
fn a_deep_holdout_leaves_destination_pixels_outside_the_source_alone() {
    let names = ["R", "G", "B", "A", "Z", "Zback"];
    let src = deep_pixel(&names, &[&[0.5, 0.5, 0.5, 0.5, 1.0, 2.0]]);
    let wide = ImageSpec::new(2, 1, 6, PixelFormat::F32)
        .unwrap()
        .with_channel_names(names)
        .unwrap()
        .as_deep();
    let mut holdout = ImageBuf::new(&wide).unwrap();
    let mut dst = ImageBuf::new(&wide).unwrap();
    for x in 0..2 {
        holdout.set_deep_sample_count(x, 0, 1).unwrap();
        holdout.set_deep_value(x, 0, 3, 0, 1.0).unwrap();
        holdout.set_deep_value(x, 0, 4, 0, 4.0).unwrap();
        holdout.set_deep_value(x, 0, 5, 0, 5.0).unwrap();
    }
    // A sample at the frontier, in a pixel the source does not cover.
    dst.set_deep_sample_count(1, 0, 1).unwrap();
    dst.set_deep_value(1, 0, 4, 0, 5.0).unwrap();
    dst.set_deep_value(1, 0, 5, 0, 9.0).unwrap();

    algo::deep_holdout(&mut dst, &src, &holdout, None).unwrap();
    assert_eq!(dst.deep_sample_count(0, 0), 1);
    assert_eq!(dst.deep_sample_count(1, 0), 1, "a pixel the source misses");
    assert_eq!(dst.deep_value(1, 0, 4, 0).unwrap(), 5.0);
}

/// The holdout's other channels are not read, so it may be wider than the
/// source. With an empty destination, IBAprep gives the destination as many
/// channels as the widest input (`imagebufalgo.cpp:194-198` at v3.2.3.0), and
/// `copy_deep_pixel` then refuses every pixel on the channel count
/// (`deepdata.cpp:922-926`). 3.2 reported that as an error with no message;
/// 3.1 ignored it and returned an image with no samples at all.
#[test]
fn a_deep_holdout_accepts_a_holdout_wider_than_the_source() {
    let src = deep_pixel(&["R", "G", "B", "A", "Z"], &[&[0.5, 0.5, 0.5, 0.5, 1.0]]);
    let holdout = deep_pixel(
        &["R", "G", "B", "A", "Z", "extra"],
        &[&[0.0, 0.0, 0.0, 1.0, 10.0, 0.0]],
    );

    let mut dst = ImageBuf::empty().unwrap();
    algo::deep_holdout(&mut dst, &src, &holdout, None).unwrap();
    assert_eq!(dst.channel_count(), 5);
    assert_eq!(dst.deep_sample_count(0, 0), 1);
    assert_eq!(dst.deep_value(0, 0, 4, 0).unwrap(), 1.0);
}

/// A destination allocated with a different channel count from the source
/// cannot take a copy of a source pixel, which is what deep_holdout does.
/// One that does not overlap the source is never written, and is left alone.
#[test]
fn a_deep_holdout_refuses_a_destination_whose_channels_differ_from_the_source() {
    let src = deep_pixel(&["R", "G", "B", "A", "Z"], &[&[0.5, 0.5, 0.5, 0.5, 1.0]]);
    let holdout = deep_pixel(&["R", "G", "B", "A", "Z"], &[&[0.0, 0.0, 0.0, 1.0, 10.0]]);
    let six = ImageSpec::new(1, 1, 6, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B", "A", "Z", "extra"])
        .unwrap()
        .as_deep();

    let mut dst = ImageBuf::new(&six).unwrap();
    let error = algo::deep_holdout(&mut dst, &src, &holdout, None).unwrap_err();
    assert!(
        error.to_string().contains("6 channels"),
        "unexpected message: {error}"
    );

    let mut elsewhere = ImageBuf::new(&six.clone().with_origin([10, 10, 0])).unwrap();
    algo::deep_holdout(&mut elsewhere, &src, &holdout, None).unwrap();
    assert_eq!(elsewhere.deep_sample_count(10, 10), 0);
}

/// A layer's colour channel must split and merge with its own layer's alpha.
/// OpenImageIO pairs `diffuse.R` with `diffuse.AR` if there is one and
/// otherwise with the image's first alpha, never with `diffuse.A`
/// (`deepdata.cpp:409-431` at v3.2.3.0). Here that first alpha is the main
/// `A`, which is opaque, so the split copies `diffuse.R` unscaled into both
/// halves while `diffuse.A` is split.
#[test]
fn a_deep_holdout_splits_a_layer_with_its_own_alpha() {
    let names = ["A", "R", "Z", "Zback", "diffuse.A", "diffuse.R"];
    let src = deep_pixel(&names, &[&[1.0, 1.0, 0.0, 2.0, 0.5, 0.5]]);
    // Opaque at 1, which splits the source's 0..2 sample in half.
    let holdout = deep_pixel(&names, &[&[1.0, 0.0, 1.0, 1.0, 0.0, 0.0]]);

    let mut held = ImageBuf::empty().unwrap();
    match algo::deep_holdout(&mut held, &src, &holdout, None) {
        Err(error) => assert!(
            error.to_string().contains("diffuse.R"),
            "unexpected message: {error}"
        ),
        Ok(()) => {
            assert_eq!(held.deep_sample_count(0, 0), 1);
            let layer_alpha = held.deep_value(0, 0, 4, 0).unwrap();
            let layer_red = held.deep_value(0, 0, 5, 0).unwrap();
            assert!(
                (layer_red - layer_alpha).abs() < 1e-5,
                "diffuse.R {layer_red} against diffuse.A {layer_alpha}"
            );
        }
    }

    // Where the layer's alpha holds the same values as the one OpenImageIO
    // uses, its answer is right, and nothing is refused.
    let agreeing = deep_pixel(&names, &[&[0.5, 0.5, 0.0, 2.0, 0.5, 0.5]]);
    let mut held = ImageBuf::empty().unwrap();
    algo::deep_holdout(&mut held, &agreeing, &holdout, None).unwrap();
    let layer_alpha = held.deep_value(0, 0, 4, 0).unwrap();
    let layer_red = held.deep_value(0, 0, 5, 0).unwrap();
    assert!((layer_red - layer_alpha).abs() < 1e-5);
}

#[test]
fn a_deep_merge_splits_a_layer_with_its_own_alpha() {
    let names = ["A", "R", "Z", "Zback", "diffuse.A", "diffuse.R"];
    let a = deep_pixel(&names, &[&[1.0, 1.0, 0.0, 2.0, 0.5, 0.5]]);
    // A point sample at 1 splits A's 0..2 sample in half.
    let b = deep_pixel(&names, &[&[0.5, 0.5, 1.0, 1.0, 0.5, 0.5]]);

    let mut merged = ImageBuf::empty().unwrap();
    match algo::deep_merge(&mut merged, &a, &b, false, None) {
        Err(error) => assert!(
            error.to_string().contains("diffuse.R"),
            "unexpected message: {error}"
        ),
        Ok(()) => {
            for sample in 0..merged.deep_sample_count(0, 0) {
                let layer_alpha = merged.deep_value(0, 0, 4, sample).unwrap();
                let layer_red = merged.deep_value(0, 0, 5, sample).unwrap();
                assert!(
                    (layer_red - layer_alpha).abs() < 1e-5,
                    "sample {sample}: diffuse.R {layer_red} against diffuse.A {layer_alpha}"
                );
            }
        }
    }
}

/// deep_holdout discards from the first sample, in storage order, that lies
/// past the frontier (`imagebufalgo_deep.cpp:423-428` at v3.2.3.0), so a
/// far sample stored first takes the near one with it.
#[test]
fn a_deep_holdout_needs_sorted_samples() {
    let names = ["R", "G", "B", "A", "Z"];
    let mut src = deep_pixel(
        &names,
        &[&[0.5, 0.5, 0.5, 0.5, 10.0], &[0.5, 0.5, 0.5, 0.5, 2.0]],
    );
    let holdout = deep_pixel(&names, &[&[0.0, 0.0, 0.0, 1.0, 5.0]]);

    let mut held = ImageBuf::empty().unwrap();
    match algo::deep_holdout(&mut held, &src, &holdout, None) {
        Err(error) => assert!(
            error.to_string().contains("sort_deep_samples"),
            "unexpected message: {error}"
        ),
        Ok(()) => assert_eq!(depths(&held, 4), vec![2.0], "the near sample survives"),
    }

    src.sort_deep_samples(0, 0).unwrap();
    let mut held = ImageBuf::empty().unwrap();
    algo::deep_holdout(&mut held, &src, &holdout, None).unwrap();
    assert_eq!(depths(&held, 4), vec![2.0]);
}

/// Where only one input has samples, `merge_deep_pixels` returns before it
/// sorts (`deepdata.cpp:1167-1174` at v3.2.3.0), and the occlusion cull that
/// follows keeps everything up to the first opaque sample in storage order.
#[test]
fn a_culling_deep_merge_needs_sorted_samples() {
    let names = ["R", "G", "B", "A", "Z"];
    let mut a = deep_pixel(
        &names,
        &[&[0.5, 0.5, 0.5, 1.0, 10.0], &[0.5, 0.5, 0.5, 1.0, 2.0]],
    );
    let b = counted_but_unwritten(0);

    let mut merged = ImageBuf::empty().unwrap();
    match algo::deep_merge(&mut merged, &a, &b, true, None) {
        Err(error) => assert!(
            error.to_string().contains("sort_deep_samples"),
            "unexpected message: {error}"
        ),
        Ok(()) => assert_eq!(depths(&merged, 4), vec![2.0], "the nearer opaque sample"),
    }

    // Without the cull the order does not matter, and nothing is refused.
    let mut merged = ImageBuf::empty().unwrap();
    algo::deep_merge(&mut merged, &a, &b, false, None).unwrap();
    assert_eq!(merged.deep_sample_count(0, 0), 2);

    a.sort_deep_samples(0, 0).unwrap();
    let mut merged = ImageBuf::empty().unwrap();
    algo::deep_merge(&mut merged, &a, &b, true, None).unwrap();
    assert_eq!(depths(&merged, 4), vec![2.0]);
}

/// The safe API addresses deep pixels at z = 0, and OpenImageIO's sample
/// count setter does not check the range (`imagebuf.cpp:2959-2966` at
/// v3.2.3.0); `DeepData::set_samples` then drops the write. A z window that
/// excludes 0 used to report success for a count that was never set.
#[test]
fn a_deep_sample_count_outside_the_z_window_is_refused() {
    let spec = ImageSpec::new(4, 4, 1, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["Z"])
        .unwrap()
        .with_origin([0, 0, 5])
        .as_deep();
    let mut image = ImageBuf::new(&spec).unwrap();
    let result = image.set_deep_sample_count(1, 1, 3);
    assert!(
        result.is_err(),
        "set_deep_sample_count returned Ok but the count reads {}",
        image.deep_sample_count(1, 1)
    );
    println!("refused: {}", result.unwrap_err());
}

/// flatten composites in storage order and stops at the first opaque sample
/// (`imagebufalgo_deep.cpp:58-61` at v3.2.3.0), so a far sample stored first
/// is laid over a near one. OpenImageIO's own comment says it assumes sorted
/// samples (`:26`).
#[test]
fn flatten_needs_sorted_samples() {
    let names = ["R", "G", "B", "A", "Z"];
    // A red sample far away, stored before a black one close up.
    let mut src = deep_pixel(
        &names,
        &[&[1.0, 0.0, 0.0, 0.5, 10.0], &[0.0, 0.0, 0.0, 0.5, 2.0]],
    );
    let mut sorted = deep_pixel(
        &names,
        &[&[0.0, 0.0, 0.0, 0.5, 2.0], &[1.0, 0.0, 0.0, 0.5, 10.0]],
    );
    let mut expected = ImageBuf::empty().unwrap();
    algo::flatten(&mut expected, &sorted, None).unwrap();
    let expected = flat_pixel(&expected, 0, 0);
    assert_eq!(expected[0], 0.5, "the near black sample hides half the red");

    let mut flat = ImageBuf::empty().unwrap();
    match algo::flatten(&mut flat, &src, None) {
        Err(error) => assert!(
            error.to_string().contains("sort_deep_samples"),
            "unexpected message: {error}"
        ),
        Ok(()) => assert_eq!(flat_pixel(&flat, 0, 0), expected),
    }

    src.sort_deep_samples(0, 0).unwrap();
    let mut flat = ImageBuf::empty().unwrap();
    algo::flatten(&mut flat, &src, None).unwrap();
    assert_eq!(flat_pixel(&flat, 0, 0), expected);

    // Sorting a sorted pixel changes nothing.
    sorted.sort_deep_samples(0, 0).unwrap();
    assert_eq!(depths(&sorted, 4), vec![2.0, 10.0]);
}

/// Merging scales a sample by its alpha only where it is split or combined
/// with another. Layered samples at distinct depths are merged correctly
/// whatever their alphas, and are not refused.
#[test]
fn a_deep_merge_of_layers_that_do_not_overlap_is_not_refused() {
    let names = ["A", "R", "Z", "Zback", "diffuse.A", "diffuse.R"];
    let near = deep_pixel(&names, &[&[1.0, 1.0, 1.0, 1.0, 0.5, 0.5]]);
    let far = deep_pixel(&names, &[&[1.0, 1.0, 5.0, 5.0, 0.5, 0.5]]);

    let mut merged = ImageBuf::empty().unwrap();
    algo::deep_merge(&mut merged, &near, &far, false, None).unwrap();
    assert_eq!(depths(&merged, 2), vec![1.0, 5.0]);
    assert_eq!(merged.deep_value(0, 0, 5, 0).unwrap(), 0.5);
}

/// A deep buffer attached to a file reads its pixels on first use. When the
/// file can no longer be opened by then, the spec still says deep and the
/// DeepData behind it was never set up, so every operation that asks it about
/// its channels has to refuse rather than reach a null implementation.
#[test]
fn a_deep_file_whose_pixels_cannot_be_read_is_an_error_not_a_crash() {
    let scratch = common::ScratchDir::new("unreadabledeep");
    let good = deep_image(8, 8, 2);
    // One file per buffer: each is attached, has its header read, and is
    // then deleted before anything asks for its pixels.
    let mut count = 0;
    let mut open = || {
        count += 1;
        let path = scratch.file(&format!("gone{count}.exr"));
        deep_image(8, 8, 2).write(&path).unwrap();
        let image = ImageBuf::from_path(&path).unwrap();
        assert!(image.is_deep(), "the header should read as deep");
        std::fs::remove_file(&path).expect("the file could be deleted");
        image
    };

    let mut errors = Vec::new();
    errors.push(open().sort_deep_samples(0, 0).unwrap_err());
    let mut dst = ImageBuf::empty().unwrap();
    errors.push(algo::flatten(&mut dst, &open(), None).unwrap_err());
    let mut dst = ImageBuf::empty().unwrap();
    errors.push(algo::deep_merge(&mut dst, &open(), &good, true, None).unwrap_err());
    let mut dst = ImageBuf::empty().unwrap();
    errors.push(algo::deep_merge(&mut dst, &good, &open(), false, None).unwrap_err());
    let mut dst = ImageBuf::empty().unwrap();
    errors.push(algo::deep_holdout(&mut dst, &open(), &good, None).unwrap_err());
    let mut dst = ImageBuf::empty().unwrap();
    errors.push(algo::deep_holdout(&mut dst, &good, &open(), None).unwrap_err());
    let mut dst = open();
    errors.push(algo::deep_holdout(&mut dst, &good, &good, None).unwrap_err());
    for error in &errors {
        println!("{error}");
        assert!(error.to_string().contains("could not be read"), "{error}");
    }
}

/// Two deep images far apart, combined with no region into an empty
/// destination, would be merged over their whole bounding box. That is
/// refused, as it is for the flat two-input operations; a region, or a
/// destination already allocated, decides the extent instead and is allowed.
#[test]
fn deep_operations_on_images_far_apart_are_refused() {
    let near = deep_image(2, 2, 1);
    let spec = ImageSpec::new(2, 2, 5, PixelFormat::F32)
        .unwrap()
        .with_channel_names(["R", "G", "B", "A", "Z"])
        .unwrap()
        .with_origin([100_000, 100_000, 0])
        .as_deep();
    let far = ImageBuf::new(&spec).unwrap();

    let mut dst = ImageBuf::empty().unwrap();
    let error = algo::deep_merge(&mut dst, &near, &far, false, None).unwrap_err();
    assert!(error.to_string().contains("too far apart"), "{error}");
    let mut dst = ImageBuf::empty().unwrap();
    let error = algo::deep_holdout(&mut dst, &near, &far, None).unwrap_err();
    assert!(error.to_string().contains("too far apart"), "{error}");

    // With a region, the extent is the caller's.
    let region = Roi::new(0..2, 0..2, 0..1, 0..5).unwrap();
    let mut dst = ImageBuf::empty().unwrap();
    algo::deep_merge(&mut dst, &near, &far, false, Some(region)).unwrap();
    let mut dst = ImageBuf::empty().unwrap();
    algo::deep_holdout(&mut dst, &near, &far, Some(region)).unwrap();
}
