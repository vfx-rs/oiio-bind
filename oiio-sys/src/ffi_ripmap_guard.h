#pragma once

// OpenEXR RIPMAP levels above 0.
//
// A RIPMAP file stores a level for every pair of x and y reductions, (lx, ly).
// OpenImageIO counts its levels as max(levelsx, levelsy) (exrinput_c.cpp:594
// at v3.2.3.0, :523 at v3.1.12.0) and reads mip level m as rip level (m, m),
// but compute_mipres leaves the size of a RIPMAP level as a FIXME
// (exrinput_c.cpp:1174-1175 at v3.2.3.0, :1058-1059 at v3.1.12.0; the
// Imf-based reader has the same branch at exrinput.cpp:1077-1078). So every
// level reports the size of level 0, and a read sized from that spec asks
// OpenEXR for tiles the level does not have. A whole-level read fails. A
// region past the level's true edge returns success with zeros, and an
// ImageCache read returns success with tiles OpenImageIO allocated and never
// filled (imagecache.cpp:1909 at v3.2.3.0), so the pixels are whatever the
// heap held. OpenImageIO's own test of multi-resolution files leaves
// Kapaa.exr, a RIPMAP file, out
// (testsuite/openexr-multires/run.py:15 at v3.2.3.0).
//
// The level mode is not exposed as an attribute, so the guard asks for the
// symptom instead: a level above 0 the same size as level 0. A real MIP level
// is always smaller than level 0 on at least one axis, because a 1x1 level 0
// has no level 1, so the test cannot refuse a MIP-mapped file. It is also a
// behaviour probe rather than a version gate: once a library computes RIPMAP
// level sizes, the sizes differ and the guard stands down by itself.

#include <OpenImageIO/imageio.h>
#include <OpenImageIO/strutil.h>

#include <string>

namespace oiio::ripmap_guard {

// Whether `level`, the description of mip level `miplevel` of a file read by
// the `format` plugin, is an OpenEXR RIPMAP level reported at the size of
// `top`, the description of level 0 of the same subimage.
inline bool
misdescribed_level(OIIO::string_view format, int miplevel,
                   const OIIO::ImageSpec& top, const OIIO::ImageSpec& level)
{
    return miplevel > 0 && format == "openexr" && level.width > 0
           && level.width == top.width && level.height == top.height
           && level.depth == top.depth;
}

inline std::string
refusal(int miplevel)
{
    return OIIO::Strutil::fmt::format(
        "mip level {} is refused: this OpenEXR file stores RIPMAP levels, "
        "which OpenImageIO reports at the size of level 0 and does not read "
        "correctly; use mip level 0",
        miplevel);
}

}  // namespace oiio::ripmap_guard
