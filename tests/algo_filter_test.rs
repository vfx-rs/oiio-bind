//! Convolution, morphology and the Fourier pair.

mod common;

use oiio::{algo, ImageBuf, ImageSpec, PixelFormat, Roi};

fn single_channel(width: u32, height: u32) -> ImageBuf {
    let spec = ImageSpec::new(width, height, 1, PixelFormat::F32).unwrap();
    let mut image = ImageBuf::new(&spec).unwrap();
    algo::zero(&mut image, None).unwrap();
    image
}

fn value(image: &ImageBuf, x: i32, y: i32) -> f32 {
    let roi = Roi::new(x..x + 1, y..y + 1, 0..1, 0..1).unwrap();
    let mut one = [0.0_f32; 1];
    image.get_pixels_into(roi, &mut one).unwrap();
    one[0]
}

fn set(image: &mut ImageBuf, x: i32, y: i32, v: f32) {
    let roi = Roi::new(x..x + 1, y..y + 1, 0..1, 0..1).unwrap();
    image.set_pixels(roi, &[v]).unwrap();
}

#[test]
fn a_named_kernel_is_built_and_normalised() {
    let kernel = algo::make_kernel("gaussian", 5.0, 5.0, true).unwrap();
    let spec = kernel.spec().unwrap();
    println!(
        "gaussian 5x5: {:?} at {:?}",
        spec.dimensions(),
        spec.origin()
    );
    assert!(spec.dimensions()[0] >= 5 && spec.dimensions()[1] >= 5);

    // Normalised means the values sum to one.
    let stats = algo::pixel_stats(&kernel, None).unwrap();
    let total = stats.average[0] * stats.finite_count[0] as f32;
    assert!(
        (total - 1.0).abs() < 1e-3,
        "a normalised kernel should sum to one, got {total}"
    );

    // It is centred on the origin, which is what convolve wants.
    let origin = spec.origin();
    assert!(
        origin[0] < 0 && origin[1] < 0,
        "unexpected origin {origin:?}"
    );
}

/// OpenImageIO answers an unknown filter name with a box kernel and a
/// complaint recorded on the buffer, so a caller who does not look ends up
/// convolving with something they did not ask for.
#[test]
fn an_unknown_kernel_name_is_an_error_not_a_box() {
    let error = algo::make_kernel("no-such-filter", 3.0, 3.0, true).unwrap_err();
    println!("unknown kernel name reported as: {error}");
}

#[test]
fn convolving_with_a_blur_spreads_a_single_bright_pixel() {
    let mut source = single_channel(16, 16);
    set(&mut source, 8, 8, 1.0);

    let kernel = algo::make_kernel("gaussian", 5.0, 5.0, true).unwrap();
    let mut blurred = ImageBuf::empty().unwrap();
    algo::convolve(&mut blurred, &source, &kernel, true, None).unwrap();

    assert!(
        value(&blurred, 8, 8) < 1.0,
        "the peak should have spread out"
    );
    assert!(
        value(&blurred, 9, 8) > 0.0,
        "the neighbour should have picked something up"
    );

    // A normalised blur conserves total energy.
    let before = algo::pixel_stats(&source, None).unwrap();
    let after = algo::pixel_stats(&blurred, None).unwrap();
    let sum = |s: &oiio::algo::PixelStats| s.average[0] * s.finite_count[0] as f32;
    assert!(
        (sum(&before) - sum(&after)).abs() < 1e-3,
        "a normalised kernel should conserve the total: {} then {}",
        sum(&before),
        sum(&after)
    );
}

/// An empty kernel makes OpenImageIO divide by a zero sum, fill the image with
/// NaN, and report success.
#[test]
fn convolving_with_an_empty_kernel_is_refused() {
    let source = single_channel(8, 8);
    let empty = ImageBuf::empty().unwrap();
    let mut result = ImageBuf::empty().unwrap();

    let error = algo::convolve(&mut result, &source, &empty, true, None).unwrap_err();
    println!("empty kernel reported as: {error}");
    assert!(error.to_string().contains("empty"), "{error}");
}

#[test]
fn the_laplacian_finds_an_edge() {
    let mut source = single_channel(16, 16);
    // A step: the left half dark, the right half bright.
    for y in 0..16 {
        for x in 8..16 {
            set(&mut source, x, y, 1.0);
        }
    }

    let mut edges = ImageBuf::empty().unwrap();
    algo::laplacian(&mut edges, &source, None).unwrap();

    // Flat areas stay flat; the edge does not.
    assert!(
        value(&edges, 3, 8).abs() < 1e-5,
        "the flat left should be 0"
    );
    assert!(
        value(&edges, 13, 8).abs() < 1e-5,
        "the flat right should be 0"
    );
    let at_edge = value(&edges, 8, 8);
    println!("laplacian at the step: {at_edge}");
    assert!(
        at_edge.abs() > 0.5,
        "the edge should respond, got {at_edge}"
    );
}

#[test]
fn unsharp_mask_increases_local_contrast() {
    let mut source = single_channel(32, 32);
    for y in 0..32 {
        for x in 16..32 {
            set(&mut source, x, y, 0.5);
        }
    }

    let mut sharpened = ImageBuf::empty().unwrap();
    algo::unsharp_mask(&mut sharpened, &source, "gaussian", 3.0, 1.0, 0.0, None).unwrap();

    // Just inside the bright side of the step, sharpening overshoots upward.
    let plain = value(&source, 16, 16);
    let sharp = value(&sharpened, 16, 16);
    println!("at the step: {plain} then {sharp}");
    assert!(
        sharp > plain,
        "sharpening should overshoot at an edge, got {sharp} from {plain}"
    );
}

/// OpenImageIO reads the source through an iterator of the *destination's*
/// pixel type without converting, so a mismatch reinterprets the source's
/// bytes and, for a wider destination, reads past its end.
#[test]
fn unsharp_mask_refuses_a_destination_of_another_type() {
    let source = ImageBuf::new(&ImageSpec::new(16, 16, 1, PixelFormat::U8).unwrap()).unwrap();
    let mut wider = ImageBuf::new(&ImageSpec::new(16, 16, 1, PixelFormat::F32).unwrap()).unwrap();

    let error =
        algo::unsharp_mask(&mut wider, &source, "gaussian", 3.0, 1.0, 0.0, None).unwrap_err();
    println!("mismatched types reported as: {error}");
    assert!(error.to_string().contains("type"), "{error}");

    // An empty destination is fine: it takes the source's type.
    let mut empty = ImageBuf::empty().unwrap();
    algo::unsharp_mask(&mut empty, &source, "gaussian", 3.0, 1.0, 0.0, None).unwrap();
}

#[test]
fn the_median_filter_removes_a_speck_a_blur_would_smear() {
    let mut source = single_channel(16, 16);
    algo::fill(&mut source, &[0.5], None).unwrap();
    set(&mut source, 8, 8, 1.0); // one bright speck

    let mut cleaned = ImageBuf::empty().unwrap();
    algo::median_filter(&mut cleaned, &source, 3, None, None).unwrap();

    assert!(
        (value(&cleaned, 8, 8) - 0.5).abs() < 1e-5,
        "a lone speck should be replaced by its neighbours' median, got {}",
        value(&cleaned, 8, 8)
    );
}

/// A window of one is not a no-op upstream: it reads the pixel one to the left
/// and above, so the image comes back shifted.
#[test]
fn a_window_of_one_is_refused() {
    let source = single_channel(8, 8);

    for (name, outcome) in [
        ("median_filter", {
            let mut d = ImageBuf::empty().unwrap();
            algo::median_filter(&mut d, &source, 1, None, None)
        }),
        ("dilate", {
            let mut d = ImageBuf::empty().unwrap();
            algo::dilate(&mut d, &source, 1, None, None)
        }),
        ("erode", {
            let mut d = ImageBuf::empty().unwrap();
            algo::erode(&mut d, &source, 1, None, None)
        }),
    ] {
        let error = outcome.unwrap_err();
        println!("{name} with a window of 1: {error}");
        assert!(error.to_string().contains("at least 2"), "{error}");
    }
}

#[test]
fn dilate_grows_and_erode_shrinks() {
    let mut source = single_channel(16, 16);
    // A 2x2 bright square.
    for y in 8..10 {
        for x in 8..10 {
            set(&mut source, x, y, 1.0);
        }
    }

    let mut grown = ImageBuf::empty().unwrap();
    algo::dilate(&mut grown, &source, 3, None, None).unwrap();
    assert_eq!(
        value(&grown, 7, 8),
        1.0,
        "dilating should reach the pixel outside the square"
    );

    let mut shrunk = ImageBuf::empty().unwrap();
    algo::erode(&mut shrunk, &source, 3, None, None).unwrap();
    assert_eq!(
        value(&shrunk, 8, 8),
        0.0,
        "eroding a 2x2 square with a 3x3 window should erase it"
    );
}

/// Every pixel of the result has to come from somewhere in the source.
/// OpenImageIO leaves -FLT_MAX or +FLT_MAX in pixels that had no source under
/// them, and calls that success.
///
/// The region has to reach outside the source for that to be possible at all;
/// with the default region it already equals the data window and the guard
/// that clamps it has nothing to do. So this asks for a region twice the size
/// of the image, which is the shape the guard exists for.
#[test]
fn dilate_and_erode_never_leave_a_float_extreme() {
    let mut source = single_channel(8, 8);
    algo::fill(&mut source, &[0.25], None).unwrap();
    let beyond = Roi::new(-8..16, -8..16, 0..1, 0..1).unwrap();

    let mut grown = ImageBuf::empty().unwrap();
    algo::dilate(&mut grown, &source, 3, None, Some(beyond)).unwrap();
    let stats = algo::pixel_stats(&grown, None).unwrap();
    println!("dilate range: {} to {}", stats.min[0], stats.max[0]);
    assert!(
        stats.min[0] > -1e30 && stats.max[0] < 1e30,
        "dilate left a float extreme: {} to {}",
        stats.min[0],
        stats.max[0]
    );

    let mut shrunk = ImageBuf::empty().unwrap();
    algo::erode(&mut shrunk, &source, 3, None, Some(beyond)).unwrap();
    let stats = algo::pixel_stats(&shrunk, None).unwrap();
    println!("erode range: {} to {}", stats.min[0], stats.max[0]);
    assert!(
        stats.min[0] > -1e30 && stats.max[0] < 1e30,
        "erode left a float extreme: {} to {}",
        stats.min[0],
        stats.max[0]
    );
}

#[test]
fn the_fourier_transform_round_trips() {
    let mut source = single_channel(16, 16);
    for y in 0..16 {
        for x in 0..16 {
            set(&mut source, x, y, ((x + y) % 4) as f32 / 4.0);
        }
    }

    let mut frequency = ImageBuf::empty().unwrap();
    algo::fft(&mut frequency, &source, None).unwrap();

    let spec = frequency.spec().unwrap();
    assert_eq!(
        spec.channel_count(),
        2,
        "a transform is real and imaginary, whatever the source held"
    );
    assert_eq!(spec.format(), PixelFormat::F32);

    let mut back = ImageBuf::empty().unwrap();
    algo::ifft(&mut back, &frequency, None).unwrap();

    for (x, y) in [(0, 0), (5, 7), (15, 15)] {
        let want = value(&source, x, y);
        let got = value(&back, x, y);
        assert!(
            (want - got).abs() < 1e-3,
            "a round trip should return the original at {x},{y}: {want} then {got}"
        );
    }
}

/// A buffer whose pixels are not in memory has no pixel address, and
/// OpenImageIO would dereference the null it gets back rather than report
/// anything: `hfft_` casts `src.pixeladdr(...)` to a complex pointer behind an
/// assertion that a release build compiles away.
///
/// OpenImageIO reads a small file into local storage eagerly, so a fixture of
/// a size worth writing here comes back `Local` and takes the normal path.
/// The guard covers the cache-backed case, which needs a file large enough for
/// OpenImageIO to leave in the cache; what is asserted here is that the
/// ordinary route through a file still works, and that a buffer with no pixels
/// at all is refused rather than crashing.
#[test]
fn the_inverse_transform_needs_pixels_in_memory() {
    let scratch = common::ScratchDir::new("ifft");
    let path = scratch.file("frequency.exr");

    let mut source = single_channel(8, 8);
    algo::fill(&mut source, &[0.5], None).unwrap();
    let mut frequency = ImageBuf::empty().unwrap();
    algo::fft(&mut frequency, &source, None).unwrap();
    frequency.write(&path).unwrap();

    let attached = ImageBuf::from_path(&path).unwrap();
    println!("a small file comes back as {:?}", attached.storage());
    let mut back = ImageBuf::empty().unwrap();
    algo::ifft(&mut back, &attached, None).unwrap();

    // A buffer that holds nothing at all is refused, not dereferenced.
    // `soundness_test` covers the rest of ifft's preconditions.
    let nothing = ImageBuf::empty().unwrap();
    let error = algo::ifft(&mut back, &nothing, None).unwrap_err();
    println!("a source with no pixels reported as: {error}");
    assert!(error.to_string().contains("no pixels"), "{error}");
}

#[test]
fn polar_and_complex_are_inverses() {
    let spec = ImageSpec::new(8, 8, 2, PixelFormat::F32).unwrap();
    let mut polar = ImageBuf::new(&spec).unwrap();
    // Magnitude 2, phase 1 radian, everywhere.
    algo::fill(&mut polar, &[2.0, 1.0], None).unwrap();

    let mut complex = ImageBuf::empty().unwrap();
    algo::polar_to_complex(&mut complex, &polar, None).unwrap();

    let roi = Roi::new(0..1, 0..1, 0..1, 0..2).unwrap();
    let mut values = [0.0_f32; 2];
    complex.get_pixels_into(roi, &mut values).unwrap();
    println!("2 at 1 radian is {values:?}");
    assert!((values[0] - 2.0 * 1.0_f32.cos()).abs() < 1e-5);
    assert!((values[1] - 2.0 * 1.0_f32.sin()).abs() < 1e-5);

    let mut round_trip = ImageBuf::empty().unwrap();
    algo::complex_to_polar(&mut round_trip, &complex, None).unwrap();
    let mut back = [0.0_f32; 2];
    round_trip.get_pixels_into(roi, &mut back).unwrap();
    println!("and back: {back:?}");
    assert!((back[0] - 2.0).abs() < 1e-5);
    assert!((back[1] - 1.0).abs() < 1e-5);
}

#[test]
fn the_polar_conversions_need_exactly_two_channels() {
    let three = single_channel(8, 8);
    let mut result = ImageBuf::empty().unwrap();
    assert!(algo::complex_to_polar(&mut result, &three, None).is_err());
    assert!(algo::polar_to_complex(&mut result, &three, None).is_err());
}

/// Every value of a whole image, in data-window order.
fn every_value(image: &ImageBuf) -> Vec<f32> {
    let roi = image.spec().unwrap().data_window().unwrap();
    let mut values = vec![0.0_f32; roi.element_count().unwrap()];
    image.get_pixels_into(roi, &mut values).unwrap();
    values
}

/// The real and imaginary DC term of a transform. The transform is unitary,
/// so for a constant region it is the value times the square root of the
/// region's pixel count.
fn dc_term(frequency: &ImageBuf) -> [f32; 2] {
    let mut dc = [0.0_f32; 2];
    frequency
        .get_pixels_into(Roi::new(0..1, 0..1, 0..1, 0..2).unwrap(), &mut dc)
        .unwrap();
    dc
}

/// fft pastes the region into its working buffer at the region's own
/// coordinates rather than at the origin, so a region that does not start at
/// (0,0), or that starts above channel zero, used to transform zeros, or a
/// shifted and part-zeroed region, or i times the channel. The documented
/// result is the transform of the region named; that is what comes back now.
#[test]
fn fft_transforms_the_region_it_is_given_wherever_it_starts() {
    // Data and display windows both at (100,50), with the default region.
    let placed = ImageSpec::new(8, 8, 1, PixelFormat::F32)
        .unwrap()
        .with_origin([100, 50, 0])
        .with_full_window([100, 50, 0], [8, 8, 1])
        .unwrap();
    let mut source = ImageBuf::new(&placed).unwrap();
    algo::fill(&mut source, &[1.0], None).unwrap();
    let mut frequency = ImageBuf::empty().unwrap();
    algo::fft(&mut frequency, &source, None).unwrap();
    let dc = dc_term(&frequency);
    assert!(
        (dc[0] - 8.0).abs() < 1e-4 && dc[1].abs() < 1e-4,
        "an image away from the origin: DC {dc:?}, want (8,0)"
    );

    // An overscan-style window at negative coordinates.
    let overscan = ImageSpec::new(8, 8, 1, PixelFormat::F32)
        .unwrap()
        .with_origin([-4, -4, 0])
        .with_full_window([-4, -4, 0], [8, 8, 1])
        .unwrap();
    let mut source = ImageBuf::new(&overscan).unwrap();
    algo::fill(&mut source, &[1.0], None).unwrap();
    let mut frequency = ImageBuf::empty().unwrap();
    algo::fft(&mut frequency, &source, None).unwrap();
    let dc = dc_term(&frequency);
    assert!(
        (dc[0] - 8.0).abs() < 1e-4 && dc[1].abs() < 1e-4,
        "an image at negative coordinates: DC {dc:?}, want (8,0)"
    );

    // An explicit region away from the origin, on an image at the origin.
    // Only the right half holds ones, so the left half would give zero.
    let mut source = single_channel(16, 16);
    let right = Roi::new(8..16, 0..8, 0..1, 0..1).unwrap();
    algo::fill(&mut source, &[1.0], Some(right)).unwrap();
    let mut frequency = ImageBuf::empty().unwrap();
    algo::fft(&mut frequency, &source, Some(right)).unwrap();
    assert_eq!(frequency.spec().unwrap().dimensions(), [8, 8, 1]);
    let dc = dc_term(&frequency);
    assert!(
        (dc[0] - 8.0).abs() < 1e-4 && dc[1].abs() < 1e-4,
        "an offset region: DC {dc:?}, want (8,0)"
    );

    // A region whose channels start at 1 transforms channel 1 as the real
    // part, not as the imaginary one.
    let two = ImageSpec::new(8, 8, 2, PixelFormat::F32).unwrap();
    let mut source = ImageBuf::new(&two).unwrap();
    algo::fill(&mut source, &[0.0, 1.0], None).unwrap();
    let mut frequency = ImageBuf::new(&two).unwrap();
    algo::fft(
        &mut frequency,
        &source,
        Some(Roi::new(0..8, 0..8, 0..1, 1..2).unwrap()),
    )
    .unwrap();
    let dc = dc_term(&frequency);
    assert!(
        (dc[0] - 8.0).abs() < 1e-4 && dc[1].abs() < 1e-4,
        "channel 1: DC {dc:?}, want (8,0)"
    );

    // A region at the origin, zero-padded past the pixels, is unchanged:
    // eight ones in a 16x16 transform.
    let mut source = single_channel(8, 1);
    algo::fill(&mut source, &[1.0], None).unwrap();
    let mut frequency = ImageBuf::empty().unwrap();
    algo::fft(
        &mut frequency,
        &source,
        Some(Roi::new(0..16, 0..16, 0..1, 0..1).unwrap()),
    )
    .unwrap();
    let dc = dc_term(&frequency);
    assert!(
        (dc[0] - 0.5).abs() < 1e-5 && dc[1].abs() < 1e-5,
        "zero padding: DC {dc:?}, want (0.5,0)"
    );
}

/// The size bound on fft is about the default region, the union of two
/// windows that may sit far apart. A small region the caller names is not
/// that, so it is transformed even when the windows disagree.
#[test]
fn fft_takes_a_small_named_region_of_an_image_with_a_distant_display_window() {
    let spec = ImageSpec::new(8, 8, 1, PixelFormat::F32)
        .unwrap()
        .with_full_window([100_000, 100_000, 0], [8, 8, 1])
        .unwrap();
    let mut source = ImageBuf::new(&spec).unwrap();
    algo::fill(&mut source, &[1.0], None).unwrap();

    // The default region spans everything between the two windows.
    let mut frequency = ImageBuf::empty().unwrap();
    assert!(algo::fft(&mut frequency, &source, None).is_err());

    let mut frequency = ImageBuf::empty().unwrap();
    algo::fft(
        &mut frequency,
        &source,
        Some(Roi::new(0..8, 0..8, 0..1, 0..1).unwrap()),
    )
    .unwrap();
    let dc = dc_term(&frequency);
    assert!(
        (dc[0] - 8.0).abs() < 1e-4 && dc[1].abs() < 1e-4,
        "DC {dc:?}"
    );
}

/// A frequency-domain image to invert, with no symmetry that would hide a
/// region read from the wrong place.
fn complex_source() -> ImageBuf {
    let spec = ImageSpec::new(8, 8, 2, PixelFormat::F32).unwrap();
    let mut source = ImageBuf::new(&spec).unwrap();
    let values: Vec<f32> = (0..128).map(|i| ((i * 7) % 13) as f32).collect();
    source
        .set_pixels(spec.data_window().unwrap(), &values)
        .unwrap();
    source
}

/// ifft allocates its working buffer at the origin with the region's size and
/// then reads the source at those same coordinates, so any region but the
/// whole source used to come back as the transform of the source's top-left
/// corner. The documented result is the transform of the region named.
#[test]
fn ifft_transforms_the_region_it_is_given() {
    let source = complex_source();
    for region in [
        Roi::new(4..8, 4..8, 0..1, 0..1).unwrap(),
        Roi::new(0..4, 0..4, 0..1, 0..1).unwrap(),
        Roi::new(2..8, 1..5, 0..1, 0..2).unwrap(),
    ] {
        let mut spatial = ImageBuf::empty().unwrap();
        algo::ifft(&mut spatial, &source, Some(region)).unwrap();

        let mut part = ImageBuf::empty().unwrap();
        algo::cut(
            &mut part,
            &source,
            Some(region.with_channels(0..2).unwrap()),
        )
        .unwrap();
        let mut want = ImageBuf::empty().unwrap();
        algo::ifft(&mut want, &part, None).unwrap();

        let spec = spatial.spec().unwrap();
        assert_eq!(spec.origin(), [0, 0, 0], "{region:?}");
        assert_eq!(
            spec.dimensions(),
            [region.width() as u32, region.height() as u32, 1],
            "{region:?}"
        );
        let (got, want) = (every_value(&spatial), every_value(&want));
        for (index, (a, b)) in got.iter().zip(&want).enumerate() {
            assert!((a - b).abs() < 1e-4, "{region:?} at {index}: {a} vs {b}");
        }
    }
}

/// A region reaching past the source makes ifft read rows the source does
/// not have: on 3.2 that aborts the process in image_span's bounds check, on
/// 3.1 it reads past the allocation, and a region only wider than the source
/// reads past the end of its last row on both.
#[test]
fn ifft_of_a_region_reaching_outside_the_source_is_refused() {
    let source = complex_source();
    for region in [
        Roi::new(0..16, 0..16, 0..1, 0..1).unwrap(),
        Roi::new(0..16, 0..8, 0..1, 0..1).unwrap(),
        Roi::new(-2..6, 0..8, 0..1, 0..1).unwrap(),
        Roi::new(0..1000, 0..1000, 0..1, 0..3).unwrap(),
    ] {
        let mut spatial = ImageBuf::empty().unwrap();
        let error = algo::ifft(&mut spatial, &source, Some(region)).unwrap_err();
        println!("{region:?}: {error}");
        assert!(error.to_string().contains("outside"), "{error}");
    }
}

/// unsharp_mask's median branch runs `median_filter(src, ceilf(width), 0)`,
/// and a median window of one reads the pixel up and to the left of each
/// pixel rather than the pixel itself, so a width of one or less sharpened
/// against a shifted copy. Measured: [1,2,3,4] came back as [2,4,6,8].
#[test]
fn unsharp_mask_with_a_one_pixel_median_is_refused() {
    let spec = ImageSpec::new(4, 1, 1, PixelFormat::F32).unwrap();
    let mut source = ImageBuf::new(&spec).unwrap();
    let values = [1.0_f32, 2.0, 3.0, 4.0];
    source
        .set_pixels(spec.data_window().unwrap(), &values)
        .unwrap();
    for width in [1.0_f32, 0.5, 0.0, -3.0, f32::NAN, 1.0e10] {
        let mut dst = ImageBuf::empty().unwrap();
        let outcome = algo::unsharp_mask(&mut dst, &source, "median", width, 1.0, 0.0, None);
        if let Ok(()) = outcome {
            panic!("width {width}: accepted, giving {:?}", every_value(&dst));
        }
        println!("width {width}: {}", outcome.unwrap_err());
    }

    // A width between one and two rounds up to a real 2x2 median, which is
    // what width 2 gives.
    let mut source = single_channel(8, 8);
    for y in 0..8 {
        for x in 0..8 {
            set(&mut source, x, y, ((x * 3 + y * 5) % 7) as f32);
        }
    }
    let mut fractional = ImageBuf::empty().unwrap();
    algo::unsharp_mask(&mut fractional, &source, "median", 1.5, 1.0, 0.0, None).unwrap();
    let mut whole = ImageBuf::empty().unwrap();
    algo::unsharp_mask(&mut whole, &source, "median", 2.0, 1.0, 0.0, None).unwrap();
    assert_eq!(every_value(&fractional), every_value(&whole));
}

/// The median kernel keeps one window of floats per channel on the stack
/// (`OIIO_ALLOCA(float, width * height)`), so a large window is a stack
/// overflow, which ends the process, on every library.
#[test]
fn a_median_window_too_large_for_the_stack_is_refused() {
    let source = single_channel(4, 4);
    let mut dst = ImageBuf::empty().unwrap();
    let error = algo::median_filter(&mut dst, &source, 1000, None, None).unwrap_err();
    println!("median_filter 1000: {error}");
    assert!(error.to_string().contains("window"), "{error}");
    let mut dst = ImageBuf::empty().unwrap();
    let error = algo::median_filter(&mut dst, &source, 3, Some(100_000), None).unwrap_err();
    println!("median_filter 3x100000: {error}");
    let mut dst = ImageBuf::empty().unwrap();
    let error =
        algo::unsharp_mask(&mut dst, &source, "median", 1000.0, 1.0, 0.0, None).unwrap_err();
    println!("unsharp_mask median 1000: {error}");

    // An ordinary large window still runs. dilate and erode keep no window,
    // so they take any size.
    let mut dst = ImageBuf::empty().unwrap();
    algo::median_filter(&mut dst, &source, 63, None, None).unwrap();
    let mut dst = ImageBuf::empty().unwrap();
    algo::dilate(&mut dst, &source, 1000, None, None).unwrap();

    // The bound counts every channel of the window: four channels of 128x128
    // fit, and sixteen channels of 129x129 do not, though one would.
    let rgba = ImageBuf::new(&ImageSpec::new(4, 4, 4, PixelFormat::F32).unwrap()).unwrap();
    let mut dst = ImageBuf::empty().unwrap();
    algo::median_filter(&mut dst, &rgba, 128, None, None).unwrap();
    let wide = ImageBuf::new(&ImageSpec::new(4, 4, 16, PixelFormat::F32).unwrap()).unwrap();
    let mut dst = ImageBuf::empty().unwrap();
    let error = algo::median_filter(&mut dst, &wide, 129, None, None).unwrap_err();
    assert!(error.to_string().contains("window"), "{error}");
}
