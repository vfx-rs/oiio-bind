//! Resizing, compositing, and channel layout.

mod common;

use oiio::algo::{self, ChannelSource, FitMode};
use oiio::{Error, ImageBuf, ImageSpec, PixelFormat};

fn spec(width: u32, height: u32, channels: u32) -> ImageSpec {
    ImageSpec::new(width, height, channels, PixelFormat::F32).unwrap()
}

fn filled(width: u32, height: u32, values: &[f32]) -> ImageBuf {
    let mut image = ImageBuf::new(&spec(width, height, values.len() as u32)).unwrap();
    algo::fill(&mut image, values, None).unwrap();
    image
}

fn pixels_of(image: &ImageBuf) -> Vec<f32> {
    let roi = image.spec().unwrap().data_window().unwrap();
    let mut values = vec![0.0_f32; roi.element_count().unwrap()];
    image.get_pixels_into(roi, &mut values).unwrap();
    values
}

#[test]
fn resize_uses_the_destinations_dimensions() {
    let source = filled(16, 16, &[0.5, 0.25, 0.75]);

    // The destination decides the output size.
    let mut smaller = ImageBuf::new(&spec(8, 8, 3)).unwrap();
    algo::resize(&mut smaller, &source, None, None, None).unwrap();
    assert_eq!(smaller.spec().unwrap().dimensions(), [8, 8, 1]);

    // A flat source stays flat whatever the filter does.
    for value in pixels_of(&smaller).chunks(3) {
        assert!((value[0] - 0.5).abs() < 1e-5, "got {value:?}");
        assert!((value[1] - 0.25).abs() < 1e-5);
        assert!((value[2] - 0.75).abs() < 1e-5);
    }
}

#[test]
fn resize_accepts_a_named_filter() {
    let source = filled(16, 16, &[1.0, 1.0, 1.0]);

    for filter in ["box", "triangle", "lanczos3", "blackman-harris"] {
        let mut destination = ImageBuf::new(&spec(8, 8, 3)).unwrap();
        algo::resize(&mut destination, &source, Some(filter), None, None)
            .unwrap_or_else(|error| panic!("filter {filter} failed: {error}"));
        assert_eq!(destination.spec().unwrap().dimensions(), [8, 8, 1]);
    }
}

#[test]
fn an_unknown_filter_is_reported() {
    let source = filled(8, 8, &[1.0, 1.0, 1.0]);
    let mut destination = ImageBuf::new(&spec(4, 4, 3)).unwrap();

    let result = algo::resize(
        &mut destination,
        &source,
        Some("definitely-not-a-filter"),
        None,
        None,
    );
    assert!(result.is_err(), "an unknown filter should not be accepted");
}

#[test]
fn resample_changes_size_without_a_filter() {
    let source = filled(16, 8, &[0.25, 0.5, 0.75]);
    let mut destination = ImageBuf::new(&spec(8, 4, 3)).unwrap();

    algo::resample(&mut destination, &source, true, None).unwrap();
    assert_eq!(destination.spec().unwrap().dimensions(), [8, 4, 1]);
}

#[test]
fn fit_preserves_the_aspect_ratio() {
    // A wide source into a square destination: letterboxing keeps the shape.
    let source = filled(16, 8, &[1.0, 1.0, 1.0]);
    let mut destination = ImageBuf::new(&spec(8, 8, 3)).unwrap();

    algo::fit(
        &mut destination,
        &source,
        None,
        None,
        FitMode::Letterbox,
        false,
        None,
    )
    .unwrap();

    // A 2:1 source fitted into an 8x8 frame yields 8x4 of pixel data. The
    // letterboxing is expressed by the display window staying 8x8, with the
    // data window sitting inside it, rather than by padding the pixels.
    let fitted = destination.spec().unwrap();
    assert_eq!(fitted.dimensions(), [8, 4, 1], "aspect ratio preserved");
    assert_eq!(fitted.full_dimensions(), [8, 8, 1], "frame is still square");
    assert_eq!(
        fitted.origin()[1],
        2,
        "the data window is centred in the frame"
    );
}

#[test]
fn zover_picks_the_closer_surface_and_scale_masks() {
    // R,G,B,A,Z with the alpha and depth channels designated — naming a
    // channel "Z" alone does not set the spec's z_channel index, and zover
    // requires it.
    let deep_spec = |z: f32| {
        let spec = ImageSpec::new(4, 4, 5, PixelFormat::F32)
            .unwrap()
            .with_channel_names(["R", "G", "B", "A", "Z"])
            .unwrap()
            .with_alpha_channel(Some(3))
            .unwrap()
            .with_z_channel(Some(4))
            .unwrap();
        let mut image = ImageBuf::new(&spec).unwrap();
        algo::fill(&mut image, &[0.0, 0.0, 0.0, 1.0, z], None).unwrap();
        image
    };
    let mut near = deep_spec(1.0);
    let far = deep_spec(9.0);
    // Make the near surface red so the winner is visible.
    algo::fill(&mut near, &[1.0, 0.0, 0.0, 1.0, 1.0], None).unwrap();

    let mut result = ImageBuf::empty().unwrap();
    algo::zover(&mut result, &far, &near, false, None).unwrap();
    let winner = pixels_of(&result);
    assert!(
        (winner[0] - 1.0).abs() < 1e-5,
        "the closer red surface wins"
    );

    // A channel-count mismatch is refused, not quietly mangled.
    let mut result = ImageBuf::empty().unwrap();
    assert!(algo::zover(
        &mut result,
        &near,
        &filled(4, 4, &[0.5, 0.5, 0.5]),
        false,
        None
    )
    .is_err());

    // scale: a single-channel mask multiplies every channel.
    let source = filled(4, 4, &[0.8, 0.4, 0.2]);
    let mask = filled(4, 4, &[0.5]);
    let mut masked = ImageBuf::empty().unwrap();
    algo::scale(&mut masked, &source, &mask, None).unwrap();
    for value in pixels_of(&masked).chunks(3) {
        assert!((value[0] - 0.4).abs() < 1e-5, "got {value:?}");
        assert!((value[1] - 0.2).abs() < 1e-5);
        assert!((value[2] - 0.1).abs() < 1e-5);
    }
}

#[test]
fn channel_append_concatenates_and_chan_reductions_pick_extremes() {
    let rgb = filled(4, 4, &[0.1, 0.2, 0.3]);
    let alpha = filled(4, 4, &[0.9]);

    // Append: three channels then one, into an empty destination only.
    let mut layered = ImageBuf::empty().unwrap();
    algo::channel_append(&mut layered, &rgb, &alpha).unwrap();
    assert_eq!(layered.channel_count(), 4);
    let values = pixels_of(&layered);
    assert!((values[0] - 0.1).abs() < 1e-5 && (values[3] - 0.9).abs() < 1e-5);

    let mut allocated = ImageBuf::new(&spec(4, 4, 4)).unwrap();
    assert!(
        algo::channel_append(&mut allocated, &rgb, &alpha).is_err(),
        "a pre-allocated destination keeps its shape while the kernel writes another"
    );

    // maxchan/minchan reduce to one channel.
    let mut maxed = ImageBuf::empty().unwrap();
    algo::maxchan(&mut maxed, &rgb, None).unwrap();
    assert_eq!(maxed.channel_count(), 1);
    assert!((pixels_of(&maxed)[0] - 0.3).abs() < 1e-5);

    let mut minned = ImageBuf::empty().unwrap();
    algo::minchan(&mut minned, &rgb, None).unwrap();
    assert!((pixels_of(&minned)[0] - 0.1).abs() < 1e-5);

    // A channel range naming nothing is refused, not answered from a[chbegin].
    let mut result = ImageBuf::empty().unwrap();
    let bad = oiio::Roi::new(0..4, 0..4, 0..1, 5..8).unwrap();
    assert!(algo::maxchan(&mut result, &rgb, Some(bad)).is_err());
}

#[test]
fn repremult_needs_alpha_and_round_trips() {
    // Half-opaque premultiplied grey.
    let premultiplied = filled(4, 4, &[0.25, 0.25, 0.25, 0.5]);

    // unpremult then repremult lands back where it started, keeping the
    // zero-alpha semantics that plain premult would not.
    let mut unpremultiplied = ImageBuf::empty().unwrap();
    algo::unpremult(&mut unpremultiplied, &premultiplied, None).unwrap();
    let mut back = ImageBuf::empty().unwrap();
    algo::repremult(&mut back, &unpremultiplied, None).unwrap();
    for value in pixels_of(&back).chunks(4) {
        assert!((value[0] - 0.25).abs() < 1e-5, "got {value:?}");
        assert!((value[3] - 0.5).abs() < 1e-5);
    }

    // No alpha channel: an error, not a silently misplaced paste.
    let no_alpha = filled(4, 4, &[0.5, 0.5, 0.5]);
    let mut result = ImageBuf::empty().unwrap();
    assert!(algo::repremult(&mut result, &no_alpha, None).is_err());
}

#[test]
fn demosaic_decodes_a_flat_mosaic_and_names_its_limits() {
    use oiio::algo::MosaicPattern;

    // A flat mosaic decodes to the same flat grey whatever the cell layout.
    let mosaic = filled(8, 8, &[0.5]);
    let mut decoded = ImageBuf::empty().unwrap();
    algo::demosaic(
        &mut decoded,
        &mosaic,
        MosaicPattern::Bayer,
        "linear",
        "RGGB",
        None,
    )
    .unwrap();
    assert_eq!(decoded.channel_count(), 3);
    let centre = pixels_of(&decoded);
    assert!(
        centre.iter().all(|value| (value - 0.5).abs() < 1e-5),
        "a flat mosaic decodes flat"
    );

    // A layout OpenImageIO does not know is an error, as is a pre-allocated
    // destination, a negative origin, and a lopsided white balance.
    let mut result = ImageBuf::empty().unwrap();
    assert!(algo::demosaic(
        &mut result,
        &mosaic,
        MosaicPattern::Bayer,
        "linear",
        "QQQQ",
        None
    )
    .is_err());
    let mut allocated = ImageBuf::new(&spec(8, 8, 3)).unwrap();
    assert!(algo::demosaic(
        &mut allocated,
        &mosaic,
        MosaicPattern::Bayer,
        "linear",
        "RGGB",
        None
    )
    .is_err());
    let offset = ImageSpec::new(8, 8, 1, PixelFormat::F32)
        .unwrap()
        .with_origin([-4, 0, 0]);
    let shifted = ImageBuf::new(&offset).unwrap();
    let mut result = ImageBuf::empty().unwrap();
    // A negative origin indexed the decoder table out of bounds until
    // upstream PR #5680, which 3.2.3.0 carries; there it decodes in place.
    let negative = algo::demosaic(
        &mut result,
        &shifted,
        MosaicPattern::Bayer,
        "linear",
        "RGGB",
        None,
    );
    if common::released_on_3_2_from(3) {
        negative.unwrap();
        assert_eq!(result.channel_count(), 3);
        assert_eq!(result.spec().unwrap().data_window().unwrap().x().start, -4);
    } else {
        assert!(negative.is_err());
    }
    let mut result = ImageBuf::empty().unwrap();
    assert!(algo::demosaic(
        &mut result,
        &mosaic,
        MosaicPattern::Bayer,
        "linear",
        "RGGB",
        Some(&[1.0, 2.0])
    )
    .is_err());
}

#[test]
fn over_composites_using_alpha() {
    // Foreground: half-opaque white, premultiplied. Background: opaque black.
    let foreground = filled(4, 4, &[0.5, 0.5, 0.5, 0.5]);
    let background = filled(4, 4, &[0.0, 0.0, 0.0, 1.0]);

    let mut result = ImageBuf::empty().unwrap();
    algo::over(&mut result, &foreground, &background, None).unwrap();

    // over = fg + bg * (1 - fg.alpha) = 0.5 + 0 * 0.5 = 0.5 for colour,
    // and alpha = 0.5 + 1 * 0.5 = 1.0.
    for pixel in pixels_of(&result).chunks(4) {
        assert!((pixel[0] - 0.5).abs() < 1e-5, "colour: {pixel:?}");
        assert!((pixel[3] - 1.0).abs() < 1e-5, "alpha: {pixel:?}");
    }
}

#[test]
fn premultiply_round_trips() {
    // Unassociated: full-intensity colour at half alpha.
    let straight = filled(4, 4, &[1.0, 0.5, 0.25, 0.5]);

    let mut premultiplied = ImageBuf::empty().unwrap();
    algo::premult(&mut premultiplied, &straight, None).unwrap();
    for pixel in pixels_of(&premultiplied).chunks(4) {
        assert!((pixel[0] - 0.5).abs() < 1e-5, "{pixel:?}");
        assert!((pixel[1] - 0.25).abs() < 1e-5);
        assert!((pixel[3] - 0.5).abs() < 1e-5, "alpha is left alone");
    }

    let mut back = ImageBuf::empty().unwrap();
    algo::unpremult(&mut back, &premultiplied, None).unwrap();
    for pixel in pixels_of(&back).chunks(4) {
        assert!((pixel[0] - 1.0).abs() < 1e-5, "{pixel:?}");
        assert!((pixel[1] - 0.5).abs() < 1e-5);
    }
}

#[test]
fn channels_reorders_drops_and_adds() {
    let rgb = filled(4, 4, &[0.1, 0.2, 0.3]);

    // RGB to BGRA, inventing an opaque alpha the source does not have.
    let mut bgra = ImageBuf::empty().unwrap();
    algo::channels(
        &mut bgra,
        &rgb,
        &[
            ChannelSource::Channel(2),
            ChannelSource::Channel(1),
            ChannelSource::Channel(0),
            ChannelSource::Constant(1.0),
        ],
        Some(&["B", "G", "R", "A"]),
    )
    .unwrap();

    let spec = bgra.spec().unwrap();
    assert_eq!(spec.channel_count(), 4);
    assert_eq!(spec.channel_names(), ["B", "G", "R", "A"]);
    for pixel in pixels_of(&bgra).chunks(4) {
        assert!((pixel[0] - 0.3).abs() < 1e-5, "{pixel:?}");
        assert!((pixel[1] - 0.2).abs() < 1e-5);
        assert!((pixel[2] - 0.1).abs() < 1e-5);
        assert!((pixel[3] - 1.0).abs() < 1e-5);
    }
}

#[test]
fn channels_can_extract_a_single_channel() {
    let rgb = filled(4, 4, &[0.1, 0.2, 0.3]);

    let mut green = ImageBuf::empty().unwrap();
    algo::channels(&mut green, &rgb, &[ChannelSource::Channel(1)], Some(&["Y"])).unwrap();

    assert_eq!(green.spec().unwrap().channel_count(), 1);
    for value in pixels_of(&green) {
        assert!((value - 0.2).abs() < 1e-5);
    }
}

#[test]
fn channels_rejects_a_mismatched_name_list() {
    let rgb = filled(4, 4, &[0.1, 0.2, 0.3]);
    let mut result = ImageBuf::empty().unwrap();

    assert!(matches!(
        algo::channels(&mut result, &rgb, &[], None),
        Err(Error::InvalidImageSpec(_))
    ));
    assert!(matches!(
        algo::channels(
            &mut result,
            &rgb,
            &[ChannelSource::Channel(0), ChannelSource::Channel(1)],
            Some(&["only-one"]),
        ),
        Err(Error::InvalidImageSpec(_))
    ));
}

#[test]
fn channel_sum_collapses_to_one_channel() {
    let rgb = filled(4, 4, &[0.25, 0.5, 0.25]);

    let mut luminance = ImageBuf::empty().unwrap();
    algo::channel_sum(&mut luminance, &rgb, &[1.0, 1.0, 1.0], None).unwrap();
    assert_eq!(luminance.spec().unwrap().channel_count(), 1);
    for value in pixels_of(&luminance) {
        assert!((value - 1.0).abs() < 1e-5, "got {value}");
    }

    // Weighted, as a luma calculation would be.
    let mut weighted = ImageBuf::empty().unwrap();
    algo::channel_sum(&mut weighted, &rgb, &[2.0, 0.0, 0.0], None).unwrap();
    for value in pixels_of(&weighted) {
        assert!((value - 0.5).abs() < 1e-5, "got {value}");
    }
}

/// A circular shift is a bijection: every pixel lands somewhere, wrapped
/// shifts land where modular arithmetic says, and a pre-allocated
/// destination — whose extra pixels the bijection would never write — is
/// refused.
#[test]
fn circular_shift_wraps_and_requires_an_empty_destination() {
    let mut source = ImageBuf::new(&spec(4, 4, 1)).unwrap();
    for y in 0..4 {
        for x in 0..4 {
            source.set_pixel_at(x, y, &[(x + 4 * y) as f32]).unwrap();
        }
    }

    let mut shifted = ImageBuf::empty().unwrap();
    algo::circular_shift(&mut shifted, &source, [1, 2, 0], None).unwrap();
    for y in 0..4_i32 {
        for x in 0..4_i32 {
            let sx = (x - 1).rem_euclid(4);
            let sy = (y - 2).rem_euclid(4);
            assert_eq!(
                shifted.channel_at(x, y, 0, oiio::Wrap::Default).unwrap(),
                (sx + 4 * sy) as f32,
                "({x}, {y})"
            );
        }
    }

    // The inverse shift restores the original, negative amounts wrapping
    // the other way.
    let mut back = ImageBuf::empty().unwrap();
    algo::circular_shift(&mut back, &shifted, [-1, -2, 0], None).unwrap();
    for y in 0..4 {
        for x in 0..4 {
            assert_eq!(
                back.channel_at(x, y, 0, oiio::Wrap::Default).unwrap(),
                (x + 4 * y) as f32
            );
        }
    }

    let mut allocated = ImageBuf::new(&spec(4, 4, 1)).unwrap();
    let error = algo::circular_shift(&mut allocated, &source, [1, 0, 0], None).unwrap_err();
    assert!(
        error.to_string().contains("empty destination"),
        "unexpected error: {error}"
    );
}

/// A one-channel `width` x `height` image whose every pixel holds its row.
fn rows(width: u32, height: u32) -> ImageBuf {
    let spec = spec(width, height, 1);
    let mut image = ImageBuf::new(&spec).unwrap();
    let values: Vec<f32> = (0..height)
        .flat_map(|y| std::iter::repeat_n(y as f32, width as usize))
        .collect();
    image
        .set_pixels(spec.data_window().unwrap(), &values)
        .unwrap();
    image
}

/// resize's non-separable path ("disk", "radial-lanczos3") positions its
/// window with the x radius in both directions and then walks it with the y
/// radius (imagebufalgo_xform.cpp:783-786 at v3.2.3.0). When the two radii
/// differ, the rows come out shifted, or the walk runs past the window and,
/// at the last pixels, past the source's allocation.
#[test]
fn a_non_separable_resize_with_unequal_radii_is_refused_or_right() {
    // 16x64 into 16x16 with disk: radius 1 across, 2 down. Each output row
    // is then the mean of four source rows, 4y to 4y+3.
    let tall = rows(16, 64);
    let mut dst = ImageBuf::new(&spec(16, 16, 1)).unwrap();
    match algo::resize(&mut dst, &tall, Some("disk"), None, None) {
        Err(error) => assert!(error.to_string().contains("disk"), "{error}"),
        Ok(()) => {
            let out = pixels_of(&dst);
            for y in 0..16 {
                for x in 0..16 {
                    let (got, want) = (out[y * 16 + x], 4.0 * y as f32 + 1.5);
                    assert!((got - want).abs() < 1e-3, "({x},{y}) = {got}, want {want}");
                }
            }
        }
    }

    // 64x16 into 16x16: radius 2 across, 1 down. Each output row is its own
    // source row.
    let wide = rows(64, 16);
    for filter in ["disk", "radial-lanczos3"] {
        let mut dst = ImageBuf::new(&spec(16, 16, 1)).unwrap();
        match algo::resize(&mut dst, &wide, Some(filter), None, None) {
            Err(error) => assert!(error.to_string().contains(filter), "{error}"),
            Ok(()) => {
                let out = pixels_of(&dst);
                for y in 0..16 {
                    let got = out[y * 16 + 8];
                    assert!((got - y as f32).abs() < 1e-3, "{filter}: row {y} = {got}");
                }
            }
        }
    }

    // An empty destination sized by the region takes the same path.
    let mut dst = ImageBuf::empty().unwrap();
    let region = oiio::Roi::new(0..16, 0..16, 0..1, 0..1).unwrap();
    match algo::resize(&mut dst, &tall, Some("disk"), None, Some(region)) {
        Err(error) => assert!(error.to_string().contains("disk"), "{error}"),
        Ok(()) => {
            let out = pixels_of(&dst);
            assert!((out[0] - 1.5).abs() < 1e-3, "region-sized: {}", out[0]);
        }
    }
}

/// An inexact fit rounds the resized size to whole pixels, so its two ratios
/// differ slightly and a non-separable filter meets the same defect: 100x101
/// into 25x25 is radius 2 across and 3 down with disk.
#[test]
fn an_inexact_fit_with_a_non_separable_filter_and_unequal_radii_is_refused() {
    let source = filled(100, 101, &[0.5]);
    let mut dst = ImageBuf::new(&spec(25, 25, 1)).unwrap();
    let error = algo::fit(
        &mut dst,
        &source,
        Some("disk"),
        None,
        FitMode::Letterbox,
        false,
        None,
    )
    .unwrap_err();
    println!("inexact fit with disk: {error}");
    assert!(error.to_string().contains("disk"), "{error}");

    // The exact fit warps instead, and is not affected.
    let mut dst = ImageBuf::new(&spec(25, 25, 1)).unwrap();
    algo::fit(
        &mut dst,
        &source,
        Some("disk"),
        None,
        FitMode::Letterbox,
        true,
        None,
    )
    .unwrap();
}

/// The refusal is about the filter object and the two radii, nothing wider.
#[test]
fn a_resize_whose_radii_agree_or_whose_filter_separates_still_runs() {
    let tall = rows(16, 64);
    // Separable filters, including nuke-lanczos6, which the filter table
    // calls non-separable but which is built as a separable lanczos3.
    for filter in ["box", "lanczos3", "nuke-lanczos6"] {
        let mut dst = ImageBuf::new(&spec(16, 16, 1)).unwrap();
        algo::resize(&mut dst, &tall, Some(filter), None, None)
            .unwrap_or_else(|error| panic!("{filter}: {error}"));
    }
    // disk at the same ratio both ways.
    let square = filled(64, 64, &[0.25]);
    let mut dst = ImageBuf::new(&spec(16, 16, 1)).unwrap();
    algo::resize(&mut dst, &square, Some("disk"), None, None).unwrap();
    for value in pixels_of(&dst) {
        assert!((value - 0.25).abs() < 1e-5, "{value}");
    }
    // And a fit whose ratios round to the same radius.
    let source = filled(100, 100, &[0.5]);
    let mut dst = ImageBuf::new(&spec(25, 25, 1)).unwrap();
    algo::fit(
        &mut dst,
        &source,
        Some("disk"),
        None,
        FitMode::Letterbox,
        false,
        None,
    )
    .unwrap();
}

/// Every pixel of `image` is 1.0, which is what a constant 1.0 source must
/// resize to under any normalised filter.
fn assert_all_one(image: &ImageBuf, what: &str) {
    let values = pixels_of(image);
    let off = values.iter().filter(|v| (**v - 1.0).abs() > 1e-4).count();
    assert_eq!(
        off,
        0,
        "{what}: {off} of {} pixels are not 1.0",
        values.len()
    );
}

/// Where resize_ samples the source along one axis, as the fraction of a
/// source pixel past its floor (imagebufalgo_xform.cpp:636-639 and :776-779
/// at v3.2.3.0), for full windows at the origin. The same float operations in
/// the same order.
fn sample_fractions(src: u32, dst: u32) -> Vec<f32> {
    let (srcf, dstf) = (src as f32, dst as f32);
    let pixel = 1.0_f32 / dstf;
    (0..dst)
        .map(|x| {
            let s = (x as f32 - 0.0 + 0.5) * pixel;
            let sf = 0.0 + s * srcf;
            sf - sf.floor()
        })
        .collect()
}

/// The radius resize_ walks, in whole source pixels (:620).
fn tap_radius(width: f32, ratio: f32) -> i32 {
    (width / 2.0 / ratio).ceil() as i32
}

/// Whether a square `src` to `dst` resize with "disk" leaves some output
/// pixel with no weight at all, worked out without OpenImageIO. The disk
/// counts a tap when (x / (w/2))^2 + (y / (h/2))^2 < 1 (filter.cpp:677-682),
/// so a pixel is unweighted when its column's nearest tap and its row's
/// nearest tap already sum to 1 or more.
fn disk_leaves_unweighted_pixels(src: u32, dst: u32, width: Option<f32>) -> bool {
    let ratio = dst as f32 / src as f32;
    let w = width.unwrap_or(1.0 * ratio.max(1.0));
    let rad = tap_radius(w, ratio);
    let nearest: Vec<f32> = sample_fractions(src, dst)
        .into_iter()
        .map(|frac| {
            (-rad..=rad)
                .map(|i| {
                    let u = ratio * (i as f32 - (frac - 0.5)) / (w * 0.5);
                    u * u
                })
                .fold(f32::MAX, f32::min)
        })
        .collect();
    let worst = nearest.iter().copied().fold(f32::MIN, f32::max);
    // Square, so the worst row is the worst column.
    worst + worst >= 1.0
}

/// The same question for "box", which separates: a column (or row) is
/// unweighted when none of its taps lies within half the width, inclusive
/// (filter.cpp:67-70).
fn box_leaves_unweighted_pixels(src: u32, dst: u32, width: Option<f32>) -> bool {
    let ratio = dst as f32 / src as f32;
    let w = width.unwrap_or(1.0 * ratio.max(1.0));
    let rad = tap_radius(w, ratio);
    sample_fractions(src, dst).into_iter().any(|frac| {
        (0..2 * rad + 1).all(|i| (ratio * ((i - rad) as f32 - (frac - 0.5))).abs() > w * 0.5)
    })
}

/// resize writes 0 into every output pixel whose filter reaches no source
/// pixel and reports success. "disk" does that at its own default width at
/// most scale factors, and any filter does with a narrow enough width. The
/// cases below are measured on 3.1.12 and 3.2.3; the constant 1.0 source
/// makes every wrong pixel visible.
#[test]
fn a_resize_that_leaves_output_pixels_unweighted_is_refused() {
    let refused = |src: (u32, u32), dst: (u32, u32), filter: &str, width: Option<f32>| {
        let source = filled(src.0, src.1, &[1.0]);
        let mut out = ImageBuf::new(&spec(dst.0, dst.1, 1)).unwrap();
        match algo::resize(&mut out, &source, Some(filter), width, None) {
            Err(error) => {
                println!("{filter} {width:?} {src:?} -> {dst:?}: {error}");
                assert!(error.to_string().contains(filter), "{error}");
                assert!(error.to_string().contains("no source pixel"), "{error}");
            }
            Ok(()) => {
                let values = pixels_of(&out);
                let zeros = values.iter().filter(|v| **v == 0.0).count();
                panic!(
                    "{filter} {width:?} {src:?} -> {dst:?} ran, and {zeros} of {} pixels are 0",
                    values.len()
                );
            }
        }
    };
    let runs = |src: (u32, u32), dst: (u32, u32), filter: &str, width: Option<f32>| {
        let source = filled(src.0, src.1, &[1.0]);
        let mut out = ImageBuf::new(&spec(dst.0, dst.1, 1)).unwrap();
        algo::resize(&mut out, &source, Some(filter), width, None)
            .unwrap_or_else(|error| panic!("{filter} {width:?} {src:?} -> {dst:?}: {error}"));
        assert_all_one(&out, &format!("{filter} {width:?} {src:?} -> {dst:?}"));
    };

    // disk at its default width: 1.5x leaves 5/9 of the pixels 0, 2x and 3x
    // are whole, and a mild reduction misses as well.
    refused((384, 384), (576, 576), "disk", None);
    runs((384, 384), (768, 768), "disk", None);
    runs((384, 384), (1152, 1152), "disk", None);
    refused((384, 384), (300, 300), "disk", None);
    // Equal ratios both ways pass the radius check and still miss.
    refused((384, 256), (576, 384), "disk", None);
    // A disk a little wider than its default 1.5 still misses at 1.5x; the
    // refusal names a width that does not.
    refused((384, 384), (576, 576), "disk", Some(2.0));
    let error = algo::resize(
        &mut ImageBuf::new(&spec(576, 576, 1)).unwrap(),
        &filled(384, 384, &[1.0]),
        Some("disk"),
        Some(2.0),
        None,
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("a filter width above 2.13"),
        "{error}"
    );
    runs((384, 384), (576, 576), "disk", Some(2.13));
    // radial-lanczos3 reaches far enough at its default width, but not at 1.
    runs((384, 384), (576, 576), "radial-lanczos3", None);
    refused((384, 384), (576, 576), "radial-lanczos3", Some(1.0));
    // A separable filter misses the same way when its width is too narrow.
    refused((384, 384), (576, 576), "box", Some(1.0));
    runs((384, 384), (576, 576), "lanczos3", None);

    // A destination sized by the region takes the same path.
    let source = filled(384, 384, &[1.0]);
    let mut out = ImageBuf::empty().unwrap();
    let region = oiio::Roi::new(0..576, 0..576, 0..1, 0..1).unwrap();
    let error = algo::resize(&mut out, &source, Some("disk"), None, Some(region)).unwrap_err();
    assert!(error.to_string().contains("no source pixel"), "{error}");

    // An inexact fit resizes with resize_, so it is refused the same way;
    // fitting into twice the size is whole.
    let mut out = ImageBuf::new(&spec(576, 576, 1)).unwrap();
    let error = algo::fit(
        &mut out,
        &source,
        Some("disk"),
        None,
        FitMode::Letterbox,
        false,
        None,
    )
    .unwrap_err();
    println!("inexact fit 384 -> 576 with disk: {error}");
    assert!(error.to_string().contains("no source pixel"), "{error}");
    let mut out = ImageBuf::new(&spec(768, 768, 1)).unwrap();
    algo::fit(
        &mut out,
        &source,
        Some("disk"),
        None,
        FitMode::Letterbox,
        false,
        None,
    )
    .unwrap();
    assert_all_one(&out, "inexact fit 384 -> 768 with disk");
}

/// Over a grid of square sizes, resize runs exactly when no output pixel is
/// left unweighted. Every call that runs is checked pixel by pixel on a
/// constant 1.0 source, and every refusal is checked against the arithmetic
/// above, which does not go through OpenImageIO.
#[test]
fn a_resize_is_refused_exactly_when_it_would_leave_pixels_unweighted() {
    type Predicate = fn(u32, u32, Option<f32>) -> bool;
    let cases: [(&str, Option<f32>, Option<Predicate>); 4] = [
        ("disk", None, Some(disk_leaves_unweighted_pixels)),
        ("disk", Some(2.0), Some(disk_leaves_unweighted_pixels)),
        ("box", Some(1.0), Some(box_leaves_unweighted_pixels)),
        // Reaches a source pixel from everywhere at its default width, so
        // nothing may be refused.
        ("radial-lanczos3", None, None),
    ];
    for (filter, width, predicate) in cases {
        let (mut ran, mut refused) = (0, 0);
        for src in 1..=24_u32 {
            let source = filled(src, src, &[1.0]);
            for dst in 1..=48_u32 {
                let expected = predicate.is_some_and(|leaves| leaves(src, dst, width));
                let what = format!("{filter} {width:?} {src} -> {dst}");
                let mut out = ImageBuf::new(&spec(dst, dst, 1)).unwrap();
                match algo::resize(&mut out, &source, Some(filter), width, None) {
                    Ok(()) => {
                        ran += 1;
                        assert_all_one(&out, &what);
                        assert!(!expected, "{what}: ran and is whole, but predicted to miss");
                    }
                    Err(error) => {
                        refused += 1;
                        assert!(
                            error.to_string().contains("no source pixel"),
                            "{what}: {error}"
                        );
                        assert!(
                            expected,
                            "{what}: refused, but every pixel is reached: {error}"
                        );
                    }
                }
            }
        }
        println!("{filter} {width:?}: {ran} ran, {refused} refused");
        assert!(ran > 0, "{filter} {width:?}: nothing ran");
        if predicate.is_some() {
            assert!(refused > 0, "{filter} {width:?}: nothing refused");
        }
    }
}

/// The width the disk refusal names, and any width more than 1.42 times the
/// scale factor, reaches a source pixel from every output pixel: over the
/// same grid, each resize the disk is refused at its default width runs whole
/// at the width its refusal names, and every resize runs whole at 1.42 times
/// the scale factor.
#[test]
fn a_disk_at_the_width_its_refusal_names_reaches_every_pixel() {
    let (mut named, mut ran) = (0, 0);
    for src in 1..=24_u32 {
        let source = filled(src, src, &[1.0]);
        for dst in 1..=48_u32 {
            let mut out = ImageBuf::new(&spec(dst, dst, 1)).unwrap();
            if let Err(error) = algo::resize(&mut out, &source, Some("disk"), None, None) {
                let message = error.to_string();
                let at = message
                    .find("a filter width above ")
                    .unwrap_or_else(|| panic!("disk {src} -> {dst} names no width: {message}"));
                let digits: String = message[at + "a filter width above ".len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '.')
                    .collect();
                let width: f32 = digits.parse().unwrap_or_else(|e| {
                    panic!("disk {src} -> {dst}: {e} parsing {digits:?} in {message}")
                });
                let what = format!("disk at the named width {width}, {src} -> {dst}");
                let mut out = ImageBuf::new(&spec(dst, dst, 1)).unwrap();
                algo::resize(&mut out, &source, Some("disk"), Some(width), None)
                    .unwrap_or_else(|error| panic!("{what}: {error}"));
                assert_all_one(&out, &what);
                named += 1;
            }
            let width = 1.42 * dst as f32 / src as f32;
            let what = format!("disk at width {width}, {src} -> {dst}");
            let mut out = ImageBuf::new(&spec(dst, dst, 1)).unwrap();
            algo::resize(&mut out, &source, Some("disk"), Some(width), None)
                .unwrap_or_else(|error| panic!("{what}: {error}"));
            assert_all_one(&out, &what);
            ran += 1;
        }
    }
    println!("{named} refusals named a width that runs, {ran} ran at 1.42x");
    assert!(named > 0, "the disk was never refused at its default width");
}
