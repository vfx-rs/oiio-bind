//! A binomial kernel is refused unless its extents are odd whole numbers, on
//! a library older than 3.2.3.0. From 3.2.3.0 upstream sizes the taps from
//! the rounded extent (PR #5653) and the refusal stands down.
//!
//! OpenImageIO's binomial branch sizes its tap arrays from the extent it is
//! given and then indexes them over the next odd size
//! (`imagebufalgo.cpp:936`), so an even or fractional extent reads past the
//! allocation and a fractional one writes past it. The value that comes back
//! is whatever the stack held: measured here over six runs of a 4x4, three
//! returned a kernel of NaN, one was numerically zero and two were correct.
//!
//! A NaN kernel poisons every pixel of whatever it convolves and OpenImageIO
//! reports no error, so this is refused rather than passed on.

mod common;

use oiio::{algo, ImageBuf, ImageSpec, PixelFormat, Roi};

fn kernel_values(kernel: &ImageBuf) -> oiio::Result<Vec<f32>> {
    let spec = kernel.spec()?;
    let roi = spec.data_window()?;
    let mut values = vec![0.0_f32; roi.element_count()?];
    kernel.get_pixels_into(roi, &mut values)?;
    Ok(values)
}

#[test]
fn an_odd_binomial_kernel_is_built_and_is_sane() {
    for extent in [1.0_f32, 3.0, 5.0, 7.0] {
        let kernel = algo::make_kernel("binomial", extent, extent, true)
            .unwrap_or_else(|error| panic!("binomial {extent} should build: {error}"));

        let spec = kernel.spec().unwrap();
        assert_eq!(
            spec.dimensions()[0],
            extent as u32,
            "an odd extent should not be rounded"
        );

        let values = kernel_values(&kernel).unwrap();
        assert!(
            values.iter().all(|v| v.is_finite()),
            "binomial {extent} has a non-finite tap: {values:?}"
        );
        let sum: f32 = values.iter().sum();
        assert!(
            (sum - 1.0).abs() < 1e-5,
            "a normalised kernel should sum to one, got {sum}"
        );
    }
}

#[test]
fn the_3x3_binomial_is_the_values_it_should_be() {
    // [1 2 1] outer [1 2 1], over 16. Pinned so the guard cannot be
    // "correct" by refusing everything.
    let kernel = algo::make_kernel("binomial", 3.0, 3.0, true).unwrap();
    let values = kernel_values(&kernel).unwrap();
    let expected = [
        0.0625, 0.125, 0.0625, 0.125, 0.25, 0.125, 0.0625, 0.125, 0.0625_f32,
    ];
    assert_eq!(values.len(), expected.len());
    for (got, want) in values.iter().zip(expected) {
        assert!((got - want).abs() < 1e-6, "{values:?} != {expected:?}");
    }
}

/// The exact normalised binomial of `width` by `height` taps, row-major.
fn binomial(width: usize, height: usize) -> Vec<f32> {
    fn row(n: usize) -> Vec<f64> {
        let mut taps = vec![1.0_f64];
        for _ in 1..n {
            let mut next = vec![1.0_f64; taps.len() + 1];
            for i in 1..taps.len() {
                next[i] = taps[i - 1] + taps[i];
            }
            taps = next;
        }
        let sum: f64 = taps.iter().sum();
        taps.iter().map(|tap| tap / sum).collect()
    }
    let (xs, ys) = (row(width), row(height));
    ys.iter()
        .flat_map(|y| xs.iter().map(move |x| (x * y) as f32))
        .collect()
}

/// On a library with upstream PR #5653 (3.2.3.0 on), an extent that is not an
/// odd whole number rounds up to the next one and the kernel is exact: what
/// every other filter name already does. Below it, the call is refused.
fn assert_rounds_up_or_is_refused(width: f32, height: f32, rounded: [usize; 2]) {
    let result = algo::make_kernel("binomial", width, height, true);
    if common::released_on_3_2_from(3) {
        let kernel = result.unwrap_or_else(|error| panic!("{width}x{height}: {error}"));
        let dims = kernel.spec().unwrap().dimensions();
        assert_eq!(
            [dims[0] as usize, dims[1] as usize],
            rounded,
            "{width}x{height}"
        );
        let values = kernel_values(&kernel).unwrap();
        let expected = binomial(rounded[0], rounded[1]);
        for (got, want) in values.iter().zip(&expected) {
            assert!((got - want).abs() < 1e-6, "{width}x{height}: {values:?}");
        }
    } else {
        let text = result
            .expect_err(&format!("binomial {width}x{height} must be refused"))
            .to_string();
        assert!(
            text.contains("odd whole"),
            "the error should say what is wanted: {text}"
        );
        assert!(
            text.contains("NaN"),
            "the error should say what goes wrong: {text}"
        );
    }
}

#[test]
fn an_even_binomial_extent_is_refused() {
    for extent in [2_usize, 4, 6, 8] {
        assert_rounds_up_or_is_refused(extent as f32, extent as f32, [extent + 1, extent + 1]);
    }
}

#[test]
fn a_fractional_binomial_extent_is_refused() {
    // The fractional case is the worse one on an unfixed library: the fill
    // itself writes past the allocation rather than only reading past it.
    assert_rounds_up_or_is_refused(2.5, 2.5, [3, 3]);
    assert_rounds_up_or_is_refused(4.5, 4.5, [5, 5]);
    assert_rounds_up_or_is_refused(0.5, 0.5, [1, 1]);
}

#[test]
fn one_odd_and_one_even_extent_is_still_refused() {
    // Both extents get their own tap array, so either one being wrong is
    // enough.
    assert_rounds_up_or_is_refused(3.0, 4.0, [3, 5]);
    assert_rounds_up_or_is_refused(4.0, 3.0, [5, 3]);
}

#[test]
fn other_kernels_are_untouched_at_even_widths() {
    // The defect is the binomial branch alone: every other name goes through
    // a Filter2D, which is sized from the rounded image rather than the
    // extent. Refusing those too would be a gratuitous restriction.
    for name in ["gaussian", "box", "triangle", "blackman-harris", "lanczos3"] {
        let kernel = algo::make_kernel(name, 4.0, 4.0, true)
            .unwrap_or_else(|error| panic!("{name} at an even width should build: {error}"));
        let values = kernel_values(&kernel).unwrap();
        assert!(
            values.iter().all(|v| v.is_finite()),
            "{name} at an even width has a non-finite tap"
        );
    }
}

#[test]
fn unsharp_mask_refuses_an_even_binomial_width_too() {
    // unsharp_mask builds its blur with make_kernel(kernel, 1, width) above a
    // width of three and make_kernel(kernel, width, width) at or below it, so
    // the same extent reaches the same branch.
    let spec = ImageSpec::new(16, 16, 3, PixelFormat::F32).unwrap();
    let roi = spec.data_window().unwrap();
    let mut src = ImageBuf::new(&spec).unwrap();
    src.set_pixels(roi, &vec![0.5_f32; roi.element_count().unwrap()])
        .unwrap();

    let mut dst = ImageBuf::empty().unwrap();
    let result = algo::unsharp_mask(&mut dst, &src, "binomial", 4.0, 1.0, 0.0, None);
    if common::released_on_3_2_from(3) {
        // The width rounds up to five, so the result is the width-five call's.
        result.unwrap();
        let mut five = ImageBuf::empty().unwrap();
        algo::unsharp_mask(&mut five, &src, "binomial", 5.0, 1.0, 0.0, None).unwrap();
        let out_roi = Roi::new(0..16, 0..16, 0..1, 0..3).unwrap();
        let mut even = vec![0.0_f32; out_roi.element_count().unwrap()];
        let mut odd = even.clone();
        dst.get_pixels_into(out_roi, &mut even).unwrap();
        five.get_pixels_into(out_roi, &mut odd).unwrap();
        assert_eq!(even, odd);
    } else {
        let error = result.expect_err("an even binomial width must be refused here as well");
        assert!(
            error.to_string().contains("odd whole width"),
            "unexpected message: {error}"
        );
    }

    // And an odd one still works, so the guard has not simply disabled it.
    let mut dst = ImageBuf::empty().unwrap();
    algo::unsharp_mask(&mut dst, &src, "binomial", 3.0, 1.0, 0.0, None).unwrap();
    let out_roi = Roi::new(0..16, 0..16, 0..1, 0..3).unwrap();
    let mut values = vec![0.0_f32; out_roi.element_count().unwrap()];
    dst.get_pixels_into(out_roi, &mut values).unwrap();
    assert!(
        values.iter().all(|v| v.is_finite()),
        "an odd binomial unsharp should not produce NaN"
    );
}

/// The binomial taps, their products and the normalising sum are all float
/// (imagebufalgo.cpp:921-927, :977-984 and :999-1005 at v3.2.3.0). The taps
/// of an n-tap binomial sum to 2^(n-1), past FLT_MAX from 129 taps, and a
/// single tap passes it from 133. The sum then overflows to infinity and
/// normalising leaves a kernel of zeros, or a centre tap is itself infinite
/// and normalising leaves NaN. OpenImageIO reports neither.
#[test]
fn an_overflowing_binomial_kernel_is_refused_or_finite_and_normalised() {
    for (width, height) in [
        (129.0_f32, 1.0_f32),
        (1.0, 129.0),
        (67.0, 67.0),
        (69.0, 69.0),
        (133.0, 1.0),
        (1_000_001.0, 1.0),
    ] {
        match algo::make_kernel("binomial", width, height, true) {
            Err(error) => {
                println!("{width}x{height}: {error}");
                assert!(error.to_string().contains("binomial"), "{error}");
            }
            Ok(kernel) => {
                let values = kernel_values(&kernel).unwrap();
                assert!(
                    values.iter().all(|tap| tap.is_finite()),
                    "{width}x{height}: a non-finite tap"
                );
                let sum: f64 = values.iter().map(|&tap| f64::from(tap)).sum();
                assert!(
                    (sum - 1.0).abs() < 1e-3,
                    "{width}x{height}: taps sum to {sum}"
                );
            }
        }
    }

    // Sizes whose sum fits in float still build, exactly.
    let kernel = algo::make_kernel("binomial", 127.0, 1.0, true).unwrap();
    let values = kernel_values(&kernel).unwrap();
    let expected = binomial(127, 1);
    for (got, want) in values.iter().zip(&expected) {
        assert!((got - want).abs() <= want * 1e-4, "127x1: {got} vs {want}");
    }
    algo::make_kernel("binomial", 63.0, 63.0, true).unwrap();
}

/// Without normalising there is no sum to overflow, so the kernel is finite
/// until a single tap passes FLT_MAX, at 133 taps.
#[test]
fn an_unnormalised_binomial_is_refused_only_when_a_tap_overflows() {
    for (width, height) in [(67.0_f32, 67.0_f32), (131.0, 1.0), (129.0, 1.0)] {
        let kernel = algo::make_kernel("binomial", width, height, false)
            .unwrap_or_else(|error| panic!("{width}x{height}: {error}"));
        let values = kernel_values(&kernel).unwrap();
        assert!(
            values.iter().all(|tap| tap.is_finite() && *tap >= 1.0),
            "{width}x{height}: {:?}",
            values.iter().find(|tap| !tap.is_finite())
        );
    }
    let error = algo::make_kernel("binomial", 133.0, 1.0, false).unwrap_err();
    println!("133x1 unnormalised: {error}");
}

/// convolve's normalise divides by the float sum of the kernel's taps
/// (imagebufalgo.cpp:850-856 at v3.2.3.0). A sum of zero makes every pixel
/// NaN or infinite, and a sum past FLT_MAX makes every pixel zero; either
/// way the call reports success.
#[test]
fn convolve_refuses_to_normalise_by_a_sum_it_cannot_divide_by() {
    let spec = ImageSpec::new(8, 8, 1, PixelFormat::F32).unwrap();
    let mut src = ImageBuf::new(&spec).unwrap();
    algo::fill(&mut src, &[0.5], None).unwrap();

    // 129 binomial taps sum to 2^128.
    let wide = algo::make_kernel("binomial", 129.0, 1.0, false).unwrap();
    // The Laplacian sums to zero by design.
    let laplacian = algo::make_kernel("laplacian", 3.0, 3.0, false).unwrap();
    for (name, kernel) in [("binomial 129x1", &wide), ("laplacian", &laplacian)] {
        let mut dst = ImageBuf::empty().unwrap();
        match algo::convolve(&mut dst, &src, kernel, true, None) {
            Err(error) => {
                println!("{name}: {error}");
                assert!(error.to_string().contains("sum"), "{error}");
            }
            Ok(()) => {
                let values = kernel_values(&dst).unwrap();
                assert!(
                    values.iter().all(|v| (v - 0.5).abs() < 1e-4),
                    "{name}: a normalised blur of a flat image changed it: {:?}",
                    &values[..4]
                );
            }
        }
    }

    // Unnormalised, the Laplacian of a flat image is zero, as it should be.
    let mut dst = ImageBuf::empty().unwrap();
    algo::convolve(&mut dst, &src, &laplacian, false, None).unwrap();
    assert!(kernel_values(&dst).unwrap().iter().all(|v| v.abs() < 1e-6));
}

/// unsharp_mask blurs with `make_kernel(kernel, 1, width)` above a width of
/// three, normalised, so a binomial width of 129 or more blurs with a kernel
/// of zeros or NaN. The blur is then NaN, every difference fails the
/// threshold test, and the image comes back unsharpened under a success.
#[test]
fn unsharp_mask_refuses_a_binomial_width_whose_kernel_overflows() {
    // A step across x, so a blur changes it and sharpening has work to do.
    let spec = ImageSpec::new(8, 8, 1, PixelFormat::F32).unwrap();
    let step: Vec<f32> = (0..64).map(|i| if i % 8 < 4 { 0.0 } else { 1.0 }).collect();
    let mut src = ImageBuf::new(&spec).unwrap();
    src.set_pixels(spec.data_window().unwrap(), &step).unwrap();

    // What a normalised n-tap binomial blur with clamped edges gives at
    // column x of the step, and so what sharpening with contrast 1 gives.
    let sharpened = |taps: usize| -> Vec<f32> {
        let mut row = vec![1.0_f64];
        for _ in 1..taps {
            let mut next = vec![0.5_f64; row.len() + 1];
            next[0] = row[0] / 2.0;
            for i in 1..row.len() {
                next[i] = (row[i - 1] + row[i]) / 2.0;
            }
            next[row.len()] = row[row.len() - 1] / 2.0;
            row = next;
        }
        let half = (taps / 2) as i64;
        (0..64)
            .map(|i| {
                let x = (i % 8) as i64;
                let blur: f64 = row
                    .iter()
                    .enumerate()
                    .map(|(k, w)| w * f64::from(step[(x + k as i64 - half).clamp(0, 7) as usize]))
                    .sum();
                let s = f64::from(step[i]);
                (2.0 * s - blur) as f32
            })
            .collect()
    };

    for (width, taps) in [(129.0_f32, 129), (135.0, 135), (1001.0, 1001)] {
        let mut dst = ImageBuf::empty().unwrap();
        match algo::unsharp_mask(&mut dst, &src, "binomial", width, 1.0, 0.0, None) {
            Err(error) => {
                println!("{width}: {error}");
                assert!(error.to_string().contains("binomial"), "{error}");
            }
            Ok(()) => {
                let got = kernel_values(&dst).unwrap();
                let want = sharpened(taps);
                for (index, (a, b)) in got.iter().zip(&want).enumerate() {
                    assert!((a - b).abs() < 1e-3, "{width} at {index}: {a}, want {b}");
                }
            }
        }
    }
    // 127 taps still fit, and sharpen as they should.
    let mut dst = ImageBuf::empty().unwrap();
    algo::unsharp_mask(&mut dst, &src, "binomial", 127.0, 1.0, 0.0, None).unwrap();
    let got = kernel_values(&dst).unwrap();
    for (index, (a, b)) in got.iter().zip(&sharpened(127)).enumerate() {
        assert!((a - b).abs() < 1e-3, "127 at {index}: {a}, want {b}");
    }
}
