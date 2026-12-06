//! Safe Rust bindings to OpenImageIO 3.1 and 3.2.
//!
//! Read and write every format OpenImageIO supports, in `u8`, `u16`,
//! [`f16`](struct@f16) or `f32`. Dimensions, regions and buffer lengths are
//! all checked before anything crosses into C++, so a mistake is a typed
//! error rather than undefined behaviour.
//!
//! # Reading
//!
//! ```no_run
//! use oiio::ImageInput;
//! use std::path::Path;
//!
//! # fn main() -> oiio::Result<()> {
//! let mut input = ImageInput::from_path(Path::new("image.exr"))?;
//! let spec = input.image_spec()?;
//! let mut pixels = vec![0.0_f32; spec.element_count()?];
//! input.read_image_into(&mut pixels)?;
//! input.close()?;
//! # Ok(())
//! # }
//! ```
//!
//! Part of an image is a [`Roi`], which selects pixels *and* channels, so
//! reading one AOV out of a 38-channel EXR does not decode the other 37:
//!
//! ```no_run
//! # use oiio::ImageInput;
//! # use std::path::Path;
//! # fn main() -> oiio::Result<()> {
//! # let mut input = ImageInput::from_path(Path::new("image.exr"))?;
//! # let spec = input.image_spec()?;
//! let roi = spec.data_window()?.with_y(0..64)?.with_channels(0..3)?;
//! let mut pixels = vec![0.0_f32; roi.element_count()?];
//! input.read_region_into(roi, &mut pixels)?;
//! # Ok(())
//! # }
//! ```
//!
//! # What else is here
//!
//! - [`ImageOutput`] writes files, whole or in scanline and tile pieces,
//!   with subimages, mip levels and multi-part files.
//! - [`ImageCache`] serves regions from many files under a memory budget,
//!   with [`ImageHandle`] to skip repeated name lookups and [`TileGuard`] to
//!   borrow one tile at a time.
//! - [`ImageBuf`] holds an image in memory and [`algo`] operates on it:
//!   arithmetic, compositing, resizing, channel shuffling and colour
//!   conversion.
//! - [`DeepImage`] reads deep files, where each pixel holds a list of
//!   samples rather than one value.
//! - [`ColorConfig`] reports which colour spaces the active OpenColorIO
//!   configuration defines, so conversions need not guess at names.
//! - [`make_texture`] writes the tiled, MIP-mapped files a renderer wants,
//!   and [`TextureSystem`] does the filtered lookups into them.
//! - Neither reading nor writing needs the filesystem:
//!   [`ImageInput::from_memory`] and [`ImageOutput::to_memory`] work on
//!   buffers.
//!
//! # Metadata
//!
//! Attributes arrive as [`AttributeValue`]. Integers, floats and strings are
//! modelled directly; everything else keeps the bytes OpenImageIO stored, so
//! an attribute this crate does not understand still survives being read from
//! one image and written to another.

#![warn(missing_docs)]

use oiio_sys as sys;

/// Give a fieldless enum one table of names, and derive everything from it.
///
/// `name` is the single source of truth: [`Display`](std::fmt::Display)
/// prints it and [`FromStr`](std::str::FromStr) parses it, case
/// insensitively, so a value can come from a command line or a
/// configuration file. The names are OpenImageIO's own wherever OpenImageIO
/// has one, so a string written for `oiiotool` means the same thing here.
macro_rules! enum_names {
    ($kind:literal, $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        impl $name {
            #[doc = concat!("The name this ", $kind, " is known by.")]
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $text,)+
                }
            }

            #[doc = concat!("Every name a ", $kind, " can be parsed from or printed as.")]
            pub const NAMES: &'static [&'static str] = &[$($text),+];
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                formatter.write_str(self.name())
            }
        }

        impl ::std::str::FromStr for $name {
            type Err = $crate::Error;

            fn from_str(text: &str) -> ::std::result::Result<Self, Self::Err> {
                $(if text.eq_ignore_ascii_case($text) {
                    return Ok(Self::$variant);
                })+
                Err($crate::Error::UnknownName {
                    kind: $kind,
                    input: text.to_owned(),
                    expected: Self::NAMES.join(", "),
                })
            }
        }
    };
}

pub mod algo;
pub mod config;

mod attribute;
mod color;
mod deep;
mod error;
mod image_buf;
mod image_cache;
mod image_spec;
mod imageio;
mod pixel;
mod pixel_format;
mod roi;
mod texture;

pub use attribute::AttributeValue;
pub use color::ColorConfig;
pub use deep::{DeepChannel, DeepImage};
pub use error::{Error, Result};
pub use half::f16;

// The README's samples are written as Rust, but nothing compiled them: the
// file is not included anywhere, so rustdoc never saw it and a sample could
// drift from the API with every release and still look right. This item
// exists only under `cfg(doctest)`, so the blocks become doctests without
// appearing in the rendered documentation.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeSamples;

pub use image_buf::{ImageBuf, Storage, Wrap};
pub use image_cache::{ImageCache, ImageCacheBuilder, ImageHandle, Perthread, TileGuard};
pub use image_spec::ImageSpec;
pub use imageio::{ImageInput, ImageOutput};
pub use pixel::Pixel;
pub use pixel_format::PixelFormat;
pub use roi::Roi;
pub use texture::{
    make_texture, make_texture_from_buffer, Derivatives, InterpolationMode, MipMode, TextureConfig,
    TextureHandle, TextureMode, TextureOptions, TextureSystem, UdimInventory, WrapMode,
};

/// Backwards-compatible name for errors returned by `ImageInput`.
#[deprecated(note = "use `oiio::Error`, which this has always been")]
pub type ImageInputIoError = Error;

pub(crate) fn path_to_utf8(path: &std::path::Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| Error::NonUtf8Path(path.to_path_buf()))
}

/// `path_to_utf8` for a name OpenImageIO will open for reading.
///
/// A name that does not exist and carries a query, such as
/// `probe.null?note=hello`, is read by OpenImageIO's null reader, and on 3.2
/// a query value made only of blanks ends the process inside the library
/// (`oiio-sys/src/ffi_null_query_guard.h`). Every reader the crate reaches by
/// name goes there, so every by-name open that can reach it asks this first.
/// Writers do not: they never parse the query.
pub(crate) fn readable_path(path: &std::path::Path) -> Result<&str> {
    let name = path_to_utf8(path)?;
    // The null reader parses only what follows a `?`, so an ordinary name
    // skips the call into C++ that every lookup would otherwise make.
    if name.contains('?') {
        refuse_unreadable_name(path, sys::imageio::null_query_refusal(name))?;
    }
    Ok(name)
}

/// [`readable_path`] for an open with configuration hints, whose
/// `null:force` widens the names the null reader takes.
pub(crate) fn readable_path_with_config<'a>(
    path: &'a std::path::Path,
    config: &sys::imageio::ImageSpec,
) -> Result<&'a str> {
    let name = path_to_utf8(path)?;
    if name.contains('?') {
        refuse_unreadable_name(
            path,
            sys::imageio::null_query_refusal_with_config(name, config),
        )?;
    }
    Ok(name)
}

fn refuse_unreadable_name(path: &std::path::Path, refusal: String) -> Result<()> {
    if refusal.is_empty() {
        Ok(())
    } else {
        Err(Error::OpenImage {
            path: path.to_path_buf(),
            message: refusal,
        })
    }
}
