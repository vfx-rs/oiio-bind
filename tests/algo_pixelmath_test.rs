//! The per-pixel arithmetic that was missing: mad, pow, clamp, min, max,
//! contrast_remap, saturate, invert, paste and cut — and the value-hygiene
//! pair fix_non_finite and rangecompress/rangeexpand.

mod common;

use oiio::algo::{ContrastRemap, NonFiniteFix, Operand};
use oiio::{algo, ImageBuf, ImageSpec, PixelFormat, Roi};

#[test]
fn fix_non_finite_counts_and_error_mode_refuses() {
    let mut poisoned = flat(4, 4, &[1.0]);
    algo::fill(&mut poisoned, &[f32::NAN], None).unwrap();

    // Black replaces and counts every touched pixel.
    let mut repaired = ImageBuf::empty().unwrap();
    let fixed = algo::fix_non_finite(&mut repaired, &poisoned, NonFiniteFix::Black, None).unwrap();
    assert_eq!(fixed, 16, "every pixel held a NaN");
    assert!(pixel(&repaired, 2, 2)[0] == 0.0);

    // Error mode reports rather than repairs.
    let mut untouched = ImageBuf::empty().unwrap();
    assert!(algo::fix_non_finite(&mut untouched, &poisoned, NonFiniteFix::Error, None).is_err());

    // A clean image is a copy that fixed nothing.
    let clean = flat(4, 4, &[0.5]);
    let mut copy = ImageBuf::empty().unwrap();
    let fixed = algo::fix_non_finite(&mut copy, &clean, NonFiniteFix::Box3, None).unwrap();
    assert_eq!(fixed, 0);
    close(&pixel(&copy, 0, 0), &[0.5]);
}

#[test]
fn normalize_makes_unit_vectors_and_names_its_requirements() {
    // A signed vector (3, 0, 4) has length 5; normalized it is (0.6, 0, 0.8).
    let vectors = flat(2, 2, &[3.0, 0.0, 4.0]);
    let mut unit = ImageBuf::empty().unwrap();
    algo::normalize(&mut unit, &vectors, 0.0, 0.0, 1.0, None).unwrap();
    close(&pixel(&unit, 0, 0), &[0.6, 0.0, 0.8]);

    // The wrong channel count is an error whose message survives, even
    // though OpenImageIO records it on the source rather than the result.
    let two_channels = flat(2, 2, &[1.0, 0.0]);
    let mut result = ImageBuf::empty().unwrap();
    let error = algo::normalize(&mut result, &two_channels, 0.0, 0.0, 1.0, None).unwrap_err();
    assert!(error.to_string().contains("channel"), "{error}");
}

#[test]
fn fillholes_pushpull_fills_zero_alpha_pixels() {
    // RGBA: opaque red everywhere except a transparent hole.
    let mut source = flat(8, 8, &[1.0, 0.0, 0.0, 1.0]);
    let hole = Roi::new(3..5, 3..5, 0..1, 0..4).unwrap();
    source.set_pixels(hole, &[0.0_f32; 2 * 2 * 4]).unwrap();

    let mut filled = ImageBuf::empty().unwrap();
    algo::fillholes_pushpull(&mut filled, &source).unwrap();
    let centre = pixel(&filled, 4, 4);
    assert!(
        centre[3] > 0.0 && centre[0] > 0.0,
        "the hole should be filled from its red surroundings: {centre:?}"
    );
}

#[test]
fn rangecompress_and_expand_round_trip_highlights() {
    let hot = flat(4, 4, &[8.0, 0.5, 0.1]);

    let mut compressed = ImageBuf::empty().unwrap();
    algo::rangecompress(&mut compressed, &hot, false, None).unwrap();
    let mid = pixel(&compressed, 1, 1);
    // The knee is 0.18: below it values pass through, above it the log curve
    // applies — even 0.5 moves, and 8.0 lands under 1.0.
    assert!(
        mid[0] < 1.0 && mid[0] > mid[1],
        "8.0 compresses, got {mid:?}"
    );
    assert!(mid[1] < 0.5, "0.5 is above the knee and moves: {mid:?}");
    assert!(
        (mid[2] - 0.1).abs() < 1e-6,
        "0.1 is below the knee: {mid:?}"
    );

    let mut expanded = ImageBuf::empty().unwrap();
    algo::rangeexpand(&mut expanded, &compressed, false, None).unwrap();
    // The pair round-trips values approximately, not bit patterns, as the
    // documentation says — the highlight needs a proportional tolerance.
    let back = pixel(&expanded, 1, 1);
    assert!((back[0] - 8.0).abs() < 8.0 * 1e-3, "got {back:?}");
    assert!((back[1] - 0.5).abs() < 1e-3, "got {back:?}");
    assert!((back[2] - 0.1).abs() < 1e-6, "got {back:?}");
}

/// An image whose every pixel holds the same value per channel.
fn flat(width: u32, height: u32, values: &[f32]) -> ImageBuf {
    let spec = ImageSpec::new(width, height, values.len() as u32, PixelFormat::F32).unwrap();
    let mut image = ImageBuf::new(&spec).unwrap();
    algo::fill(&mut image, values, None).unwrap();
    image
}

/// Every channel of one pixel.
fn pixel(image: &ImageBuf, x: i32, y: i32) -> Vec<f32> {
    let channels = image.spec().unwrap().channel_count();
    let roi = Roi::new(x..x + 1, y..y + 1, 0..1, 0..channels).unwrap();
    let mut values = vec![0.0_f32; channels as usize];
    image.get_pixels_into(roi, &mut values).unwrap();
    values
}

fn close(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?} vs {expected:?}");
    for (a, e) in actual.iter().zip(expected) {
        assert!(
            (a - e).abs() < 1e-5,
            "expected {expected:?}, got {actual:?}"
        );
    }
}

#[test]
fn mad_covers_every_operand_combination() {
    let a = flat(4, 4, &[2.0, 3.0, 4.0]);
    let b = flat(4, 4, &[5.0, 5.0, 5.0]);
    let c = flat(4, 4, &[1.0, 1.0, 1.0]);
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap();

    // image * image + image
    let mut result = ImageBuf::new(&spec).unwrap();
    algo::mad(
        &mut result,
        &a,
        Operand::Image(&b),
        Operand::Image(&c),
        None,
    )
    .unwrap();
    close(&pixel(&result, 0, 0), &[11.0, 16.0, 21.0]);

    // image * image + constant
    let mut result = ImageBuf::new(&spec).unwrap();
    algo::mad(
        &mut result,
        &a,
        Operand::Image(&b),
        Operand::Constant(&[10.0]),
        None,
    )
    .unwrap();
    close(&pixel(&result, 0, 0), &[20.0, 25.0, 30.0]);

    // image * constant + image
    let mut result = ImageBuf::new(&spec).unwrap();
    algo::mad(
        &mut result,
        &a,
        Operand::Constant(&[10.0]),
        Operand::Image(&c),
        None,
    )
    .unwrap();
    close(&pixel(&result, 0, 0), &[21.0, 31.0, 41.0]);

    // image * constant + constant, with one value per channel
    let mut result = ImageBuf::new(&spec).unwrap();
    algo::mad(
        &mut result,
        &a,
        Operand::Constant(&[2.0, 3.0, 4.0]),
        Operand::Constant(&[0.5, 0.5, 0.5]),
        None,
    )
    .unwrap();
    close(&pixel(&result, 0, 0), &[4.5, 9.5, 16.5]);
}

/// Too few constants repeat the last one, which is how one value covers every
/// channel.
#[test]
fn a_short_constant_slice_repeats_its_last_value() {
    let a = flat(2, 2, &[1.0, 1.0, 1.0]);
    let spec = ImageSpec::new(2, 2, 3, PixelFormat::F32).unwrap();

    let mut result = ImageBuf::new(&spec).unwrap();
    algo::mad(
        &mut result,
        &a,
        Operand::Constant(&[2.0, 7.0]),
        Operand::Constant(&[0.0]),
        None,
    )
    .unwrap();
    // The second value covers the third channel too.
    close(&pixel(&result, 0, 0), &[2.0, 7.0, 7.0]);
}

#[test]
fn invert_subtracts_from_one() {
    let source = flat(4, 4, &[0.25, 0.5, 1.0]);
    let mut result = ImageBuf::new(&ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap()).unwrap();
    algo::invert(&mut result, &source, None).unwrap();
    close(&pixel(&result, 0, 0), &[0.75, 0.5, 0.0]);
}

#[test]
fn pow_raises_each_channel() {
    let source = flat(4, 4, &[2.0, 3.0, 4.0]);
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap();

    let mut result = ImageBuf::new(&spec).unwrap();
    algo::pow(&mut result, &source, &[2.0], None).unwrap();
    close(&pixel(&result, 0, 0), &[4.0, 9.0, 16.0]);

    // An empty exponent slice is not "leave it alone": it is an exponent of
    // zero, so every channel becomes one.
    let mut result = ImageBuf::new(&spec).unwrap();
    algo::pow(&mut result, &source, &[], None).unwrap();
    close(&pixel(&result, 0, 0), &[1.0, 1.0, 1.0]);
}

#[test]
fn clamp_holds_each_channel_in_range() {
    let source = flat(4, 4, &[-1.0, 0.5, 2.0]);
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap();

    let mut result = ImageBuf::new(&spec).unwrap();
    algo::clamp(&mut result, &source, &[0.0], &[1.0], false, None).unwrap();
    close(&pixel(&result, 0, 0), &[0.0, 0.5, 1.0]);

    // Here an empty slice means "no bound on this side", the opposite of the
    // rule pow follows.
    let mut result = ImageBuf::new(&spec).unwrap();
    algo::clamp(&mut result, &source, &[0.0], &[], false, None).unwrap();
    close(&pixel(&result, 0, 0), &[0.0, 0.5, 2.0]);

    let mut result = ImageBuf::new(&spec).unwrap();
    algo::clamp(&mut result, &source, &[], &[1.0], false, None).unwrap();
    close(&pixel(&result, 0, 0), &[-1.0, 0.5, 1.0]);
}

#[test]
fn min_and_max_against_an_image_and_a_constant() {
    let a = flat(4, 4, &[1.0, 5.0, 3.0]);
    let b = flat(4, 4, &[4.0, 2.0, 3.0]);
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap();

    let mut result = ImageBuf::new(&spec).unwrap();
    algo::min(&mut result, &a, Operand::Image(&b), None).unwrap();
    close(&pixel(&result, 0, 0), &[1.0, 2.0, 3.0]);

    let mut result = ImageBuf::new(&spec).unwrap();
    algo::max(&mut result, &a, Operand::Image(&b), None).unwrap();
    close(&pixel(&result, 0, 0), &[4.0, 5.0, 3.0]);

    let mut result = ImageBuf::new(&spec).unwrap();
    algo::min(&mut result, &a, Operand::Constant(&[2.5]), None).unwrap();
    close(&pixel(&result, 0, 0), &[1.0, 2.5, 2.5]);

    let mut result = ImageBuf::new(&spec).unwrap();
    algo::max(&mut result, &a, Operand::Constant(&[2.5]), None).unwrap();
    close(&pixel(&result, 0, 0), &[2.5, 5.0, 3.0]);
}

/// `max` refuses two shapes that OpenImageIO would read or write out of
/// bounds for, and `min` — whose implementation is the correct mirror —
/// accepts the first of them.
///
/// OpenImageIO's image-against-image `max` widens its channel range to the
/// larger input's channel count, after the range has already been clamped to
/// what the buffers hold, where `min` narrows it to the smaller. The kernel
/// then indexes past the shorter input, and past the destination when the
/// destination is narrower still. Nothing bounds-checks it.
#[test]
fn max_refuses_the_channel_counts_openimageio_would_run_off_the_end_of() {
    let three = flat(4, 4, &[1.0, 2.0, 3.0]);
    let four = flat(4, 4, &[9.0, 9.0, 9.0, 9.0]);

    // Unequal inputs: max would read past the three-channel image.
    let mut result = ImageBuf::empty().unwrap();
    let error = algo::max(&mut result, &three, Operand::Image(&four), None).unwrap_err();
    println!("mismatched channels rejected as: {error}");
    assert!(
        error.to_string().contains("same number of channels"),
        "unexpected error {error}"
    );

    // min handles exactly this case correctly, and copies the surplus channel
    // through, so the restriction is max's alone.
    let mut result = ImageBuf::empty().unwrap();
    algo::min(&mut result, &three, Operand::Image(&four), None).unwrap();
    close(&pixel(&result, 0, 0), &[1.0, 2.0, 3.0, 9.0]);

    // A destination narrower than the inputs: max would write past it.
    let narrow = ImageSpec::new(4, 4, 2, PixelFormat::F32).unwrap();
    let mut result = ImageBuf::new(&narrow).unwrap();
    let other = flat(4, 4, &[0.0, 0.0, 0.0]);
    let error = algo::max(&mut result, &three, Operand::Image(&other), None).unwrap_err();
    println!("narrow destination rejected as: {error}");
    assert!(
        error.to_string().contains("destination"),
        "unexpected error {error}"
    );
}

#[test]
fn contrast_remap_rescales_levels() {
    let source = flat(4, 4, &[0.0, 0.5, 1.0]);
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap();

    // Defaults are the identity: black 0, white 1, min 0, max 1, no sigmoid.
    let mut result = ImageBuf::new(&spec).unwrap();
    algo::contrast_remap(&mut result, &source, &ContrastRemap::default(), None).unwrap();
    close(&pixel(&result, 0, 0), &[0.0, 0.5, 1.0]);

    // Map the input range 0..1 onto the output range 0.25..0.75.
    let mut result = ImageBuf::new(&spec).unwrap();
    algo::contrast_remap(
        &mut result,
        &source,
        &ContrastRemap::default().with_min(&[0.25]).with_max(&[0.75]),
        None,
    )
    .unwrap();
    close(&pixel(&result, 0, 0), &[0.25, 0.5, 0.75]);

    // Pulling black and white inward stretches what is between them, and the
    // result is deliberately not clamped.
    let mut result = ImageBuf::new(&spec).unwrap();
    algo::contrast_remap(
        &mut result,
        &source,
        &ContrastRemap::default()
            .with_black(&[0.25])
            .with_white(&[0.75]),
        None,
    )
    .unwrap();
    let values = pixel(&result, 0, 0);
    close(&values, &[-0.5, 0.5, 1.5]);
}

#[test]
fn saturate_moves_colour_toward_luminance() {
    let source = flat(4, 4, &[1.0, 0.0, 0.0]);
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32).unwrap();

    // Fully desaturated: every channel becomes the luminance, which for pure
    // red under linear sRGB weights is 0.2126.
    let mut result = ImageBuf::new(&spec).unwrap();
    algo::saturate(&mut result, &source, 0.0, 0, None).unwrap();
    close(&pixel(&result, 0, 0), &[0.2126, 0.2126, 0.2126]);

    // A scale of one leaves the image alone.
    let mut result = ImageBuf::new(&spec).unwrap();
    algo::saturate(&mut result, &source, 1.0, 0, None).unwrap();
    close(&pixel(&result, 0, 0), &[1.0, 0.0, 0.0]);
}

/// Fewer than three channels at `first_channel` is an error rather than a
/// partial result.
#[test]
fn saturate_needs_three_channels() {
    let source = flat(4, 4, &[1.0, 0.0]);
    let mut result = ImageBuf::empty().unwrap();
    let error = algo::saturate(&mut result, &source, 0.5, 0, None).unwrap_err();
    println!("two channels rejected as: {error}");
}

#[test]
fn paste_places_a_source_region_by_offset() {
    let mut destination = flat(8, 8, &[0.0, 0.0, 0.0]);
    let patch = flat(2, 2, &[1.0, 1.0, 1.0]);

    algo::paste(&mut destination, [3, 4, 0], 0, &patch, None).unwrap();

    close(&pixel(&destination, 3, 4), &[1.0, 1.0, 1.0]);
    close(&pixel(&destination, 4, 5), &[1.0, 1.0, 1.0]);
    // Just outside the pasted rectangle.
    close(&pixel(&destination, 5, 5), &[0.0, 0.0, 0.0]);
    close(&pixel(&destination, 2, 4), &[0.0, 0.0, 0.0]);
}

/// The region selects part of the *source*, which is the opposite of every
/// other region argument in this module.
#[test]
fn pastes_region_is_a_source_region() {
    let mut destination = flat(8, 8, &[0.0, 0.0, 0.0]);

    // A patch whose left half is 1 and right half is 2.
    let mut patch = flat(4, 2, &[1.0, 1.0, 1.0]);
    let right = Roi::new(2..4, 0..2, 0..1, 0..3).unwrap();
    algo::fill(&mut patch, &[2.0, 2.0, 2.0], Some(right)).unwrap();

    // Take only the right half of the source.
    let source_region = Roi::new(2..4, 0..2, 0..1, 0..3).unwrap();
    algo::paste(&mut destination, [0, 0, 0], 0, &patch, Some(source_region)).unwrap();

    // The offset is applied to the source's own coordinates, so source x=2
    // lands at destination x=2, not at x=0.
    close(&pixel(&destination, 2, 0), &[2.0, 2.0, 2.0]);
    close(&pixel(&destination, 3, 0), &[2.0, 2.0, 2.0]);
    // Nothing was taken from the left half.
    close(&pixel(&destination, 0, 0), &[0.0, 0.0, 0.0]);
    close(&pixel(&destination, 1, 0), &[0.0, 0.0, 0.0]);
}

#[test]
fn cut_moves_the_region_to_the_origin() {
    let mut source = flat(8, 8, &[0.0, 0.0, 0.0]);
    let marked = Roi::new(4..6, 4..6, 0..1, 0..3).unwrap();
    algo::fill(&mut source, &[1.0, 1.0, 1.0], Some(marked)).unwrap();

    let mut result = ImageBuf::empty().unwrap();
    algo::cut(&mut result, &source, Some(marked)).unwrap();

    let spec = result.spec().unwrap();
    assert_eq!(spec.dimensions(), [2, 2, 1]);
    assert_eq!(
        spec.origin(),
        [0, 0, 0],
        "cut should move the region to the origin"
    );
    assert_eq!(
        spec.full_origin(),
        [0, 0, 0],
        "and the display window should cover exactly it"
    );
    assert_eq!(spec.full_dimensions(), [2, 2, 1]);

    close(&pixel(&result, 0, 0), &[1.0, 1.0, 1.0]);

    // crop keeps the coordinates where they were; that is the difference.
    let mut cropped = ImageBuf::empty().unwrap();
    algo::crop(&mut cropped, &source, Some(marked)).unwrap();
    assert_eq!(cropped.spec().unwrap().origin(), [4, 4, 0]);
}

/// `over` has a float RGBA fast path that checks only the two sources: both
/// local, `f32`, four channels with alpha at 3. It then stores sixteen bytes
/// per pixel into the destination whatever the destination's own format is,
/// so an allocated `u8` destination is written four times wider than it is
/// and the last rows run past its allocation. The result must be the
/// composite, converted into the destination's format.
#[test]
fn over_into_a_narrower_allocated_format_writes_the_composite() {
    let foreground = flat(4, 4, &[0.5, 0.25, 0.0, 0.5]);
    let background = flat(4, 4, &[0.0, 0.0, 1.0, 1.0]);
    // 0.5 + (1 - 0.5) * 0, and so on, channel by channel.
    let expected = [0.5, 0.25, 0.5, 1.0];

    for format in [PixelFormat::U8, PixelFormat::F16, PixelFormat::U16] {
        let spec = ImageSpec::new(4, 4, 4, format).unwrap();
        let mut dst = ImageBuf::new(&spec).unwrap();
        algo::over(&mut dst, &foreground, &background, None).unwrap();
        for y in 0..4 {
            for x in 0..4 {
                let got = pixel(&dst, x, y);
                for (g, e) in got.iter().zip(expected) {
                    assert!(
                        (g - e).abs() < 1.0 / 255.0,
                        "{format:?} pixel {x},{y}: expected {expected:?}, got {got:?}"
                    );
                }
            }
        }
    }

    // A region inside the destination composites that region and nothing
    // else.
    let spec = ImageSpec::new(4, 4, 4, PixelFormat::U8).unwrap();
    let mut dst = ImageBuf::new(&spec).unwrap();
    algo::fill(&mut dst, &[0.0, 1.0, 0.0, 1.0], None).unwrap();
    let middle = Roi::new(1..3, 1..3, 0..1, 0..4).unwrap();
    algo::over(&mut dst, &foreground, &background, Some(middle)).unwrap();
    for y in 0..4 {
        for x in 0..4 {
            let inside = (1..3).contains(&x) && (1..3).contains(&y);
            let want = if inside {
                expected
            } else {
                [0.0, 1.0, 0.0, 1.0]
            };
            let got = pixel(&dst, x, y);
            for (g, e) in got.iter().zip(want) {
                assert!(
                    (g - e).abs() < 1.0 / 255.0,
                    "pixel {x},{y}: expected {want:?}, got {got:?}"
                );
            }
        }
    }

    // A region the destination does not reach still composites nothing and
    // succeeds, as it always has.
    let wide_fg = flat(16, 16, &[0.5, 0.25, 0.0, 0.5]);
    let wide_bg = flat(16, 16, &[0.0, 0.0, 1.0, 1.0]);
    let mut dst = ImageBuf::new(&spec).unwrap();
    algo::fill(&mut dst, &[0.0, 1.0, 0.0, 1.0], None).unwrap();
    let away = Roi::new(10..14, 10..14, 0..1, 0..4).unwrap();
    algo::over(&mut dst, &wide_fg, &wide_bg, Some(away)).unwrap();
    close(&pixel(&dst, 3, 3), &[0.0, 1.0, 0.0, 1.0]);

    // A float destination takes the fast path as before.
    let float_spec = ImageSpec::new(4, 4, 4, PixelFormat::F32).unwrap();
    let mut dst = ImageBuf::new(&float_spec).unwrap();
    algo::over(&mut dst, &foreground, &background, None).unwrap();
    close(&pixel(&dst, 3, 3), &expected);
}

/// Read a one-channel buffer over a region wider than its data window, so
/// the positions outside it come back as whatever the buffer holds for
/// "outside": black, unless something has written to that scratch pixel.
fn outside_reads(image: &ImageBuf, size: i32) -> Vec<f32> {
    let wide = Roi::new(0..size, 0..size, 0..1, 0..1).unwrap();
    let mut out = ImageBuf::empty().unwrap();
    algo::copy(&mut out, image, None, Some(wide)).unwrap();
    let mut values = vec![0.0_f32; (size * size) as usize];
    out.get_pixels_into(wide, &mut values).unwrap();
    values
}

/// `channel_sum`, `minchan` and `maxchan` hand IBAprep only a copy of the
/// region and walk the original, so an allocated destination smaller than
/// the source is walked past: every position outside its window writes the
/// buffer's shared black pixel, and every later read outside the window sees
/// that value instead of black. The destination must get the reduction over
/// its own window and keep reading black outside it.
#[test]
fn channel_reductions_into_a_smaller_destination_leave_its_outside_black() {
    let source = flat(4, 4, &[0.25, 0.5, 0.75]);
    let one_channel = ImageSpec::new(2, 2, 1, PixelFormat::F32).unwrap();

    let mut dst = ImageBuf::new(&one_channel).unwrap();
    algo::channel_sum(&mut dst, &source, &[1.0, 1.0, 1.0], None).unwrap();
    let values = outside_reads(&dst, 4);
    assert_eq!(&values[0..2], &[1.5, 1.5], "the window holds the sum");
    assert_eq!(
        values[15], 0.0,
        "pixel 3,3 lies outside the destination and must read as black"
    );

    // A region larger than the destination is the same walk.
    let mut dst = ImageBuf::new(&one_channel).unwrap();
    let all = Roi::new(0..4, 0..4, 0..1, 0..3).unwrap();
    algo::channel_sum(&mut dst, &source, &[1.0, 1.0, 1.0], Some(all)).unwrap();
    assert_eq!(outside_reads(&dst, 4)[15], 0.0);

    let mut dst = ImageBuf::new(&one_channel).unwrap();
    algo::maxchan(&mut dst, &source, None).unwrap();
    let values = outside_reads(&dst, 4);
    assert_eq!((values[0], values[15]), (0.75, 0.0));

    let mut dst = ImageBuf::new(&one_channel).unwrap();
    algo::minchan(&mut dst, &source, None).unwrap();
    let values = outside_reads(&dst, 4);
    assert_eq!((values[0], values[15]), (0.25, 0.0));

    // A destination the source does not overlap has no pixel to write.
    let mut away = ImageBuf::new(&one_channel).unwrap();
    away.set_origin([100, 100, 0]);
    assert!(algo::channel_sum(&mut away, &source, &[1.0, 1.0, 1.0], None).is_err());
    assert!(algo::maxchan(&mut away, &source, None).is_err());
}

/// The same walk in depth: a volume reduced into a flat destination writes
/// every slice past the first into the destination's black pixel.
#[test]
fn channel_reductions_of_a_volume_into_a_flat_destination_leave_its_outside_black() {
    let spec = ImageSpec::new(2, 2, 3, PixelFormat::F32)
        .unwrap()
        .with_depth(2)
        .unwrap();
    let mut volume = ImageBuf::new(&spec).unwrap();
    let mut values = Vec::new();
    for z in 0..2 {
        let slice: [f32; 3] = if z == 0 {
            [1.0, 2.0, 3.0]
        } else {
            [0.25, 0.5, 0.75]
        };
        for _ in 0..4 {
            values.extend_from_slice(&slice);
        }
    }
    volume
        .set_pixels(spec.data_window().unwrap(), &values)
        .unwrap();
    let flat_spec = ImageSpec::new(2, 2, 1, PixelFormat::F32).unwrap();

    let mut dst = ImageBuf::new(&flat_spec).unwrap();
    algo::minchan(&mut dst, &volume, None).unwrap();
    let read = outside_reads(&dst, 4);
    assert_eq!((read[0], read[15]), (1.0, 0.0), "minchan: {read:?}");

    let mut dst = ImageBuf::new(&flat_spec).unwrap();
    algo::maxchan(&mut dst, &volume, None).unwrap();
    let read = outside_reads(&dst, 4);
    assert_eq!((read[0], read[15]), (3.0, 0.0), "maxchan: {read:?}");

    let mut dst = ImageBuf::new(&flat_spec).unwrap();
    algo::channel_sum(&mut dst, &volume, &[1.0, 1.0, 1.0], None).unwrap();
    let read = outside_reads(&dst, 4);
    assert_eq!((read[0], read[15]), (6.0, 0.0), "channel_sum: {read:?}");
}
