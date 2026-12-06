//! Helpers shared by the integration tests.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use oiio::{f16, ImageOutput, ImageSpec, Pixel, PixelFormat, Result, TextureSystem};

/// A scratch directory that removes itself when the test ends.
pub struct ScratchDir(PathBuf);

impl ScratchDir {
    pub fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("oiio-bind-{name}-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&path).expect("could not create the scratch directory");
        Self(path)
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A deterministic ramp, distinct per channel and per pixel.
pub fn f32_ramp(count: usize) -> Vec<f32> {
    (0..count).map(|index| index as f32 * 0.125 - 4.0).collect()
}

pub fn f16_ramp(count: usize) -> Vec<f16> {
    (0..count)
        .map(|index| f16::from_f32(index as f32 * 0.5 - 2.0))
        .collect()
}

/// Write a whole image in one call.
pub fn write_image<T: Pixel>(path: &Path, spec: &ImageSpec, pixels: &[T]) -> Result<()> {
    let mut output = ImageOutput::create(path, spec)?;
    output.write_image(pixels)?;
    output.close()
}

/// Whether this OpenImageIO escapes every regex metacharacter in a UDIM
/// basename, which decides what a name like `+<UDIM>.exr` means.
///
/// `udim_setup` compiles the basename into a `std::regex` by way of
/// `Filesystem::filename_to_regex`. That function used to escape only the
/// dot, parens, brackets, braces and the glob characters, so a basename
/// holding a `+` produced invalid regex and the `ImageCacheFile`
/// constructor threw while a file-cache bin lock was manually held. The
/// shims stop such a name before the library sees it, in
/// `malformed_udim_pattern` (`oiio-sys/src/ffi_pixel.h`), so every UDIM
/// query on it refuses. Upstream #5665 escapes the full ECMAScript set,
/// which makes the same name an ordinary pattern and lets the queries
/// answer about its tiles instead.
///
/// Asked by behaviour, not by version. A `>= OIIO_MAKE_VERSION(3, 2, 3)`
/// would be a false positive on a development build: `main` was relabelled
/// 3.3.0.0 before any of these fixes merged, so such a build reports 30300
/// and still lacks the escaping. The crate's supported range in
/// `tests/imageio_test.rs` excludes 30300 today, which makes a threshold
/// defensible but leaves it depending on that range for its correctness.
/// The question is only whether two real tiles behind such a name are
/// found, and the library is the one thing that can answer it.
///
/// `oiio-sys/src/ffi_version.h` declares a `library_escapes_udim_metacharacters`
/// of its own, as a version threshold, and nothing reads it: the shims probe
/// `filename_to_regex` directly instead, for the reason above. This helper
/// agrees with that probe rather than with the threshold, because it asks the
/// same question of the same library.
pub fn escapes_udim_metacharacters() -> bool {
    let scratch = ScratchDir::new("udimescape");
    let spec = ImageSpec::new(4, 4, 3, PixelFormat::F32).expect("the probe's spec");
    for tile in ["1001", "1002"] {
        write_image(
            &scratch.file(&format!("+probe.{tile}.exr")),
            &spec,
            &f32_ramp(4 * 4 * 3),
        )
        .expect("the probe's tiles");
    }
    let textures = TextureSystem::new().expect("the probe's texture system");
    let inventory = textures
        .inventory_udim(&scratch.file("+probe.<UDIM>.exr"))
        .expect("the probe's inventory");
    // Both tiles, not merely a flag: the count is the evidence that the
    // pattern compiled and matched.
    inventory.tiles.iter().flatten().count() == 2
}

/// Whether the loaded OpenImageIO is a 3.2 release at or after 3.2.`patch`.
///
/// The same question `released_on_3_2_from` in `oiio-sys/src/ffi_version.h`
/// asks before a guard stands down, so a test can assert the refusal on a
/// library that still needs it and the library's own answer on one that does
/// not. Bounded above for the same reason: a 3.3 development build reports
/// 30300 and may predate the fixes, so the shims keep every guard there.
pub fn released_on_3_2_from(patch: i32) -> bool {
    let version = oiio_sys::imageio::openimageio_version();
    version >= 30_200 + patch && version < 30_300
}

/// Pull the region `x` by `y` and channels `channels` out of a whole-image
/// buffer, so a partial read can be compared against it.
pub fn crop<T: Copy>(
    pixels: &[T],
    width: u32,
    channels: u32,
    x: std::ops::Range<u32>,
    y: std::ops::Range<u32>,
    wanted_channels: std::ops::Range<u32>,
) -> Vec<T> {
    let mut cropped = Vec::new();
    for row in y {
        for column in x.clone() {
            let pixel = (row as usize * width as usize + column as usize) * channels as usize;
            for channel in wanted_channels.clone() {
                cropped.push(pixels[pixel + channel as usize]);
            }
        }
    }
    cropped
}
