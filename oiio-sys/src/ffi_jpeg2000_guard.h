#pragma once

// The JPEG-2000 refusals shared by the ImageOutput open shims
// (ffi_imageio.cpp) and ImageBuf::write (ffi_imagebuf.cpp). Line numbers are
// src/jpeg2000.imageio/jpeg2000output.cpp at v3.2.3.0; v3.1.12.0 has the
// same code a few lines earlier.
//
// The writer buffers the image and encodes it when the last scanline arrives
// (or at close, for a tiled spec), and it drops the encoder's verdict:
// write_scanline calls save_image() and returns true whatever it answered
// (:331-334), and close() returns true too (:352-396). A failed encode leaves
// a .jp2 with a header and no codestream, or an empty .j2k, behind a success.
//
// Every failure inside save_image() that gets as far as a codec records a
// message (:431-448, and OpenJPEG's own error callback at :148-154), so the
// crate's ImageOutput sees those through has_error. Two cases cannot be seen
// that way, and are refused here before anything is written:
//
// - No codec. open() picks OpenJPH for compression "htj2k..." or the exact
//   extension ".j2c" (:217-238), when the plugin was built with it, and
//   OpenJPEG otherwise. create_compressor()
//   then has a codec only for the exact, case-sensitive extensions ".jp2" and
//   ".j2k" (:530-540), while the plugin itself is found through the
//   lower-cased extension. So "X.JP2", "x.jph" without HTJ2K, or a bare file
//   named "jpeg2000" open fine and then fail in save_image() without a
//   message (:412-413).
//
// - ImageBuf::write builds and destroys its own ImageOutput, so the message
//   is gone before the caller could ask for it. There the deterministic
//   failure is refused instead: OpenJPEG keeps its default six resolution
//   levels, which nothing in setup_compression_params() changes (:619-661),
//   and its encoder rejects an image narrower or shorter than
//   2^(levels - 1) = 32 pixels ("Number of resolutions is too high in
//   comparison to the size of tiles"). 31 fails and 32 encodes, on each side.

#include <OpenImageIO/filesystem.h>
#include <OpenImageIO/imageio.h>
#include <OpenImageIO/strutil.h>

#include "ffi_plugin_catalog.h"

#include <string>

namespace oiio::jpeg2000_guard {

// Whether the plugin was built with OpenJPH. Without it, open() has no
// OpenJPH route (:217-238 is under USE_OPENJPH): it fails with its own
// message for compression "htj2k..." (:239-249) and sends everything else,
// ".j2c" included, to OpenJPEG, where ".j2c" has no codec. The plugin
// registers "j2c" and "jph" only when built with OpenJPH (:175-179), so the
// library's extension list answers the question.
inline bool
built_with_openjph()
{
    oiio::plugin_catalog::ensure_complete();
    const std::string list = OIIO::get_string_attribute("extension_list");
    for (OIIO::string_view format : OIIO::Strutil::splitsv(list, ";")) {
        if (!OIIO::Strutil::starts_with(format, "jpeg2000:"))
            continue;
        format.remove_prefix(9);
        for (OIIO::string_view ext : OIIO::Strutil::splitsv(format, ","))
            if (ext == "jph")
                return true;
    }
    return false;
}

// Why OpenImageIO's JPEG-2000 writer cannot encode `spec` into `filename`,
// or an empty string when it can (or when OpenJPH, not OpenJPEG, will
// encode it). `check_size` adds the size refusal for the callers that have
// no writer left to ask afterwards.
inline std::string
refusal(OIIO::string_view filename, const OIIO::ImageSpec& spec,
        bool check_size)
{
    const std::string compression = spec.get_string_attribute("compression");
    const std::string ext         = OIIO::Filesystem::extension(filename);
    if ((OIIO::Strutil::starts_with(compression, "htj2k") || ext == ".j2c")
        && built_with_openjph())
        return {};
    if (ext != ".jp2" && ext != ".j2k")
        return OIIO::Strutil::fmt::format(
            "JPEG-2000 refuses the extension \"{}\": OpenJPEG encodes only "
            "files named exactly .jp2 or .j2k (lower case), and OpenImageIO "
            "would report success for a file with no image in it; {}",
            ext,
            built_with_openjph()
                ? "rename the file, or set compression \"htj2k\" for an "
                  "HTJ2K file"
                : "rename the file (this OpenImageIO was built without "
                  "OpenJPH, so it cannot write HTJ2K)");
    if (check_size && (spec.width < 32 || spec.height < 32))
        return OIIO::Strutil::fmt::format(
            "JPEG-2000 refuses a {} x {} image: OpenJPEG cannot encode an "
            "image under 32 pixels on a side, and OpenImageIO's "
            "ImageBuf::write would report success for a file with no image "
            "in it; write a larger image or choose another format",
            spec.width, spec.height);
    return {};
}

}  // namespace oiio::jpeg2000_guard
