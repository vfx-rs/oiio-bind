#include "ffi_imagebufalgo.h"
#include "ffi_deep_guard.h"
#include "ffi_null_query_guard.h"
#include "ffi_version.h"
#include "oiio-sys/src/imagebufalgo.rs.h"

#include <OpenImageIO/color.h>
#include <OpenImageIO/filter.h>
#include <OpenImageIO/fmath.h>
#include <OpenImageIO/paramlist.h>

#include <algorithm>
#include <cmath>
#include <limits>
#include <sstream>
#include <string>
#include <utility>

namespace oiio {
namespace {

// OpenImageIO's arithmetic takes Image_or_Const, which is constructible from
// either an ImageBuf or a span of constants. Each pairing gets its own shim so
// the choice is made in C++ rather than smuggled across the bridge.
inline OIIO::cspan<float>
to_cspan(rust::Slice<const float> values)
{
    return OIIO::cspan<float>(values.data(), std::ptrdiff_t(values.size()));
}

inline OIIO::string_view
to_string_view(const rust::Str text)
{
    return OIIO::string_view(text.data(), text.size());
}

bool
to_texture_mode(int32_t mode, OIIO::ImageBufAlgo::MakeTextureMode& out)
{
    if (mode < 0 || mode >= int32_t(OIIO::ImageBufAlgo::_MakeTxLast))
        return false;
    out = OIIO::ImageBufAlgo::MakeTextureMode(mode);
    return true;
}

// A refused input is explained on the operation's own stream, while a failed
// write lands in the global error channel. Report whichever spoke, and both
// when both did.
void
collect_texture_failure(const std::ostringstream& printed, rust::String& error)
{
    std::string message = OIIO::geterror();
    const std::string logged = printed.str();
    if (!logged.empty()) {
        if (!message.empty())
            message += '\n';
        message += logged;
    }
    error = rust::String::lossy(message);
}

// Every colour operation shares one pixel engine, and that engine corrupts
// channels past the fourth. Where color_ocio.cpp says
//
//     // If there are "leftover" channels, just copy them
//     // unaltered from the source.
//
// the loop underneath it writes `r[c] = 0.5 + 10 * a[c];`. It looks like
// debugging code that was committed; whatever its history, it is the content
// of both 3.1.9 and 3.2.0.2dev, and it means any colour conversion of an
// image with more than four channels — a multi-AOV EXR, say — silently
// scribbles over every channel after the first four.
//
// The four the transform actually reads are correct, so the repair is to copy
// the rest from the source afterwards, which is what the comment promises. The
// copy costs one pass over channels that were about to be wrong anyway.
bool
repair_leftover_channels(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                         int nthreads)
{
    if (detail::library_copies_channels_past_the_fourth())
        return true;
    // The region arrives already clamped to the source by color_region, and
    // beginning at channel zero, so the scribble genuinely starts at 4.
    ROI bounded = roi.defined() ? roi : src.roi();
    bounded.chend = std::min(bounded.chend, src.nchannels());
    if (bounded.chend <= 4)
        return true;

    ROI leftover    = bounded;
    leftover.chbegin = 4;
    leftover.chend   = std::min(bounded.chend, dst.nchannels());
    if (leftover.chend <= leftover.chbegin)
        return true;

    return OIIO::ImageBufAlgo::copy(dst, src, OIIO::TypeDesc(), leftover,
                                    nthreads);
}

// ociolook resolves "scene_linear" through the ColorConfig two statements
// before it checks whether that pointer is null, so the documented way of
// asking for the source's own colour space crashes on the default
// configuration. Every colour shim here passes a real ColorConfig, which side
// steps it entirely.
const OIIO::ColorConfig&
default_color_config()
{
    return OIIO::ColorConfig::default_colorconfig();
}

// None of the statistics guards against a deep image, and a deep ImageBuf's
// iterator has no pixel pointer, so the first read dereferences null. Refuse
// them here.
bool
reject_deep(const ImageBuf& src, const char* operation, rust::String& error)
{
    if (!src.deep())
        return false;
    error = rust::String::lossy(std::string(operation)
                         + ": deep images have no contiguous pixels to measure");
    return true;
}

// A defined region is used verbatim by these calls, and a default-constructed
// ROI carries chend = 10000. Bring it back to what the image actually holds,
// in space as well as in channels: OpenImageIO's iterators serve reads outside
// the data window as black, but three of its fast paths take a raw pointer
// from the region instead — simplePixelHashSHA1 and the float-RGBA colour path
// among them — and read past the allocation.
// Refuse two image sources that disagree on how many channels they have.
//
// `mad` builds its destination from the union of its sources, so the wider
// one decides the channel count, and the kernels then run that destination
// range over every operand: all four of them (`imagebufalgo_mad.cpp:77-78`,
// `:97-98`, `:115-116`, `:133-134` on v3.1.14.1) step
// `r[ch] = a[ch] * b[ch] + c[ch]` out to `roi.chend` without consulting any
// operand's own channel count. `ImageBuf::ConstIterator::operator[]` does not
// bounds-check either -- it indexes a proxy built over the raw pixel pointer
// (`imagebuf.h:2017`) -- so for a channel the narrower source does not have,
// the read runs past that source's pixel and the destination receives a real
// multiply-add over whatever it reached, under a success return.
//
// Nothing zeroes those channels first. IBAprep's "clear the extra channels"
// block is gated on `roi.chend < dst->nchannels()` (`imagebufalgo.cpp:274`,
// `:299` on 3.2.2.0), and `mad` calls IBAprep with no prepflags
// (`imagebufalgo_mad.cpp:185`), so `roi.chend` is still equal to the
// destination's channel count when the gate is tested and the block never
// runs. That holds on every 3.1.x and 3.2.x source checked; it is not a
// difference between versions.
//
// Property testing caught it on CI, as a one-against-two and a
// six-against-three. The shape is refused because the result is not defined
// by anything in OpenImageIO, rather than by what happens to sit in memory
// past the narrower source; `channels` is the operation for lining two
// images up first.
bool
refuse_channel_mismatch(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                        const char* operation)
{
    if (!a.initialized() || !b.initialized())
        return false;
    if (a.nchannels() == b.nchannels())
        return false;
    dst.errorfmt("{}: the sources have {} and {} channels; OpenImageIO sizes "
                 "the destination from the wider one and does not reliably "
                 "write the channels only that one has",
                 operation, a.nchannels(), b.nchannels());
    return true;
}

ROI
bounded_to_source(const ImageBuf& src, const ROI& roi)
{
    if (!roi.defined())
        return src.roi();
    ROI bounded     = roi;
    bounded.chbegin = std::max(bounded.chbegin, 0);
    bounded.chend   = std::min(bounded.chend, src.nchannels());
    ROI clipped     = OIIO::roi_intersection(bounded, src.roi());

    // roi_intersection takes the larger begin and the smaller end, so two
    // regions that do not overlap at all come back INVERTED — end before
    // begin. ROI::width() is a plain subtraction returning int, and callers
    // convert it to an unsigned size: simplePixelHashSHA1 multiplies it by the
    // pixel size into an imagesize_t, where a negative width becomes an
    // enormous one. Collapse an empty intersection to a genuinely empty region
    // instead of an inverted one.
    if (clipped.xend < clipped.xbegin)
        clipped.xend = clipped.xbegin;
    if (clipped.yend < clipped.ybegin)
        clipped.yend = clipped.ybegin;
    if (clipped.zend < clipped.zbegin)
        clipped.zend = clipped.zbegin;
    if (clipped.chend < clipped.chbegin)
        clipped.chend = clipped.chbegin;
    return clipped;
}

// A deep image has no contiguous pixels, so any kernel that walks them
// dereferences a null pointer. IBAprep refuses deep images, but it is only
// ever shown dst, A, B and C: an image passed separately — a convolution
// kernel, an ST map — never reaches it, and fft skips IBAprep altogether.
// Each such argument is checked here instead.
bool
refuse_deep(ImageBuf& dst, const ImageBuf& image, const char* operation,
            const char* which)
{
    if (!image.deep())
        return false;
    dst.errorfmt("{}: the {} is a deep image, and this reads the contiguous "
                 "pixels a deep image does not have",
                 operation, which);
    return true;
}

// copy and paste do support deep images, but only deep into deep. The mixed
// cases fall through to the flat kernel; copy additionally calls IBAprep with
// SUPPORT_DEEP and then discards its answer, so its own rejection never fires.
bool
refuse_mixed_deep(ImageBuf& dst, const ImageBuf& src, const char* operation)
{
    if (!dst.initialized() || dst.deep() == src.deep())
        return false;
    dst.errorfmt("{}: one of these images is deep and the other is not; "
                 "OpenImageIO copies deep to deep or flat to flat, not across",
                 operation);
    return true;
}

// warp_ sizes its per-pixel scratch buffer from the destination and then has
// filtered_sample fill it from the source, so a destination with fewer
// channels is written past the end of a stack allocation. rotate reaches the
// same kernel. The wider direction is refused as well, on
// the narrower ground that this family was never traced channel by channel
// the way mad and copy were: what these operations leave in the channels only
// the destination has is not established here, and a destination that matches
// its source needs no answer. A pre-allocated destination must match the
// source's channel count in both directions.
bool
refuse_narrow_destination(ImageBuf& dst, const ImageBuf& src,
                          const char* operation)
{
    if (!dst.initialized() || dst.deep()
        || dst.nchannels() == src.nchannels())
        return false;
    dst.errorfmt("{}: the destination is allocated with {} channels and the "
                 "source has {}; narrower overruns OpenImageIO's per-pixel "
                 "buffer and wider is returned partly unwritten, so line the "
                 "channel counts up first",
                 operation, dst.nchannels(), src.nchannels());
    return true;
}

// A defined region that does not overlap the source names no pixels at all.
// OpenImageIO sizes the destination from it, gets a buffer with no storage,
// and then asserts inside its own zeroing of the channels outside the range —
// which ends the process rather than returning false. Refusing is both safe
// and more use to the caller than an empty result would be.
bool
refuse_empty_region(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                    const char* operation)
{
    if (!roi.defined())
        return false;

    const auto empty = [](const ROI& r) {
        return r.xend <= r.xbegin || r.yend <= r.ybegin || r.zend <= r.zbegin;
    };

    if (empty(OIIO::roi_intersection(roi, src.roi()))) {
        dst.errorfmt("{}: the region {},{} to {},{} does not overlap the "
                     "source, whose pixels span {},{} to {},{}",
                     operation, roi.xbegin, roi.ybegin, roi.xend, roi.yend,
                     src.roi().xbegin, src.roi().ybegin, src.roi().xend,
                     src.roi().yend);
        return true;
    }

    // The destination matters too when it is already allocated: OpenImageIO
    // intersects the region with it, and an empty result leaves the kernel
    // dividing by a zero-width scanline.
    if (dst.initialized() && empty(OIIO::roi_intersection(roi, dst.roi()))) {
        dst.errorfmt("{}: the region {},{} to {},{} does not overlap the "
                     "destination, whose pixels span {},{} to {},{}",
                     operation, roi.xbegin, roi.ybegin, roi.xend, roi.yend,
                     dst.roi().xbegin, dst.roi().ybegin, dst.roi().xend,
                     dst.roi().yend);
        return true;
    }
    return false;
}

// Several operations support deep images on both sides but assert rather than
// erroring when only one side is deep: the deep path calls copy_deep_pixel,
// whose OIIO_ASSERT(dst.deep() && src.deep()) a release build does not check.
// With no explicit region, IBAprep uses the UNION of the inputs' data windows.
// Two images whose windows sit far apart — one at the origin, one at 100000 —
// union to everything in between, and OpenImageIO then tries to allocate a
// destination that size. The allocation fails, and what follows is a division
// by the resulting zero-width scanline. Same shape as the fft case above.
bool
refuse_distant_pair(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                    const char* operation)
{
    const OIIO::imagesize_t held = a.roi().npixels() + b.roi().npixels();
    const OIIO::imagesize_t spanned
        = OIIO::roi_union(a.roi(), b.roi()).npixels();
    if (spanned <= held * 16 + 1024)
        return false;
    dst.errorfmt("{}: the two images sit too far apart to combine: one spans "
                 "{},{} to {},{} and the other {},{} to {},{}, so the result "
                 "would cover {} pixels for {} of input. Give an explicit "
                 "region, or move them onto the same coordinates",
                 operation, a.roi().xbegin, a.roi().ybegin, a.roi().xend,
                 a.roi().yend, b.roi().xbegin, b.roi().ybegin, b.roi().xend,
                 b.roi().yend, spanned, held);
    return true;
}

// OpenImageIO's arithmetic accepts deep images and then handles them poorly:
// the surplus-channel fixup calls a deep copy over a channel range that copy
// asserts against, and several paths reach copy_deep_pixel with a destination
// that never came out deep. Those assertions are compiled away in a release
// build, so what a caller gets is a dead process.
//
// The crate has operations built for deep images — flatten, deepen,
// deep_merge, deep_holdout — and they are guarded properly. Deep arithmetic is
// not something OpenImageIO supports well enough to pass on, so these refuse
// it outright rather than passing on a landmine.
bool
refuse_deep_mismatch(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                     const char* operation)
{
    if (!a.deep() && !b.deep())
        return false;
    dst.errorfmt("{}: deep images are not supported here; flatten them first, "
                 "or use deep_merge or deep_holdout",
                 operation);
    return true;
}

// The deep compositing operations need every image deep, and OpenImageIO
// asserts rather than erroring when a destination it allocated does not come
// out deep. These say so before it can.
// A deep buffer backed by a file reads its pixels on first use. When that
// read fails, the spec still says deep but the DeepData was never
// initialised, and its channel queries (Z_channel, A_channel and the rest,
// deepdata.cpp:248-277) dereference a null implementation. The guards here
// ask those questions before OpenImageIO runs, so they ask first whether
// there is anything to ask. deepdata() runs the deferred read.
bool
refuse_unread_deep(ImageBuf& dst, const ImageBuf& image, const char* operation,
                   const char* which)
{
    if (!image.deep())
        return false;
    const OIIO::DeepData* deep = image.deepdata();
    if (deep && deep->initialized())
        return false;
    const std::string why = image.geterror();
    dst.errorfmt("{}: the {}'s deep pixels could not be read{}{}", operation,
                 which, why.empty() ? "" : ": ", why);
    return true;
}

bool
require_deep(ImageBuf& dst, const ImageBuf& image, const char* operation,
             const char* which)
{
    if (!image.deep()) {
        dst.errorfmt("{}: the {} is not a deep image", operation, which);
        return true;
    }
    return refuse_unread_deep(dst, image, operation, which);
}

bool
refuse_flat_destination(ImageBuf& dst, const char* operation)
{
    if (!dst.initialized() || dst.deep())
        return false;
    dst.errorfmt("{}: the destination is a flat image; pass an empty one or a "
                 "deep one",
                 operation);
    return true;
}

// resize_ is the mirror image: it sizes the same per-pixel buffer from the
// destination and then reads the SOURCE pixel to that length, so a WIDER
// destination reads past the source. warp overruns for a narrower one and
// resize for a wider one.
bool
refuse_wide_destination(ImageBuf& dst, const ImageBuf& src,
                        const char* operation)
{
    if (!dst.initialized() || dst.nchannels() <= src.nchannels())
        return false;
    dst.errorfmt("{}: the destination has {} channels and the source has {}; "
                 "OpenImageIO reads past the source pixel when the "
                 "destination is wider",
                 operation, dst.nchannels(), src.nchannels());
    return true;
}

// refuse_wide_destination for the call sites PR #5664 fixed, which stop
// refusing on a library that carries it. Each caller was measured on v3.2.3.0
// before it was switched to this; a new call site has to be measured too
// before it may use it. See ffi_version.h.
bool
refuse_wide_destination_before_5664(ImageBuf& dst, const ImageBuf& src,
                                    const char* operation)
{
    return !detail::library_clamps_mutual_channel_range()
           && refuse_wide_destination(dst, src, operation);
}

// The companion to the guard above, for the operations that pass the CALLER'S
// region through to the kernel rather than having IBAprep widen one for them.
//
// The two are not interchangeable and an operation needs whichever matches how
// its range is decided. `invert`, `clamp`, `contrast_remap` and `st_warp` call
// IBAprep with an undefined region, and its initialized-destination branch
// replaces that with the destination's whole window including chend, so the
// destination's width is what reaches the kernel and
// refuse_wide_destination is the guard that sees it. `flip`, `flop` and the
// three quarter rotations instead copy the region they were given straight
// into their own loop bounds: with an undefined region they substitute
// `src.roi()` and are correct, and only a DEFINED region whose chend runs past
// the source reaches an unchecked read. Guarding those on the destination's
// width instead would refuse the undefined case too, which works today.
//
// `transpose` already clamps its region to the source and is the model for what
// the others should have done.
bool
refuse_wide_region(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                   const char* operation)
{
    if (!roi.defined() || !src.initialized()
        || roi.chend <= src.nchannels())
        return false;
    dst.errorfmt("{}: the region asks for channels up to {} and the source has "
                 "{}; OpenImageIO reads past the source pixel rather than "
                 "clipping the region to it",
                 operation, roi.chend, src.nchannels());
    return true;
}

// The colour engine mishandles a region that starts above channel zero in
// three separate ways, all measured: it transforms channels 0..n rather than
// the ones asked for, it leaves the requested upper channels merely copied,
// and the scribble described above begins at min(4, roi.nchannels()) rather
// than at channel 4, so it lands below where the repair reaches. No ordering
// of the repair rescues that, so the region is refused instead — the same
// shape is_constant_color and nonzero_region already refuse.
//
// The region is clamped to the source as well, because the float-RGBA fast
// path memcpys from the source's pixel address across the region's width, and
// IBAprep has only intersected the region with the destination.
bool
color_region(ImageBuf& dst, const ImageBuf& src, const ROI& roi, ROI& bounded,
             const char* operation)
{
    if (refuse_deep(dst, src, operation, "source"))
        return false;
    bounded = bounded_to_source(src, roi);
    if (bounded.chbegin != 0) {
        dst.errorfmt("{}: the region must begin at channel zero; OpenImageIO "
                     "transforms the wrong channels otherwise",
                     operation);
        return false;
    }
    return true;
}

}  // namespace

PixelStatistics
imagebufalgo_pixel_stats(const ImageBuf& src, const ROI& roi, int nthreads)
{
    PixelStatistics result;
    result.ok = false;

    if (src.deep()) {
        result.error = rust::String::lossy(
            "pixel statistics: deep images are measured per sample, which this "
            "call does not report");
        return result;
    }

    // OpenImageIO decides success by asking whether `src` carries an error at
    // all, so anything left over from an earlier call would be attributed to
    // this one. Clear it before measuring.
    src.geterror(true);

    const OIIO::ImageBufAlgo::PixelStats stats
        = OIIO::ImageBufAlgo::computePixelStats(src, bounded_to_source(src, roi),
                                                nthreads);
    if (stats.min.empty()) {
        std::string message = src.geterror(true);
        if (message.empty())
            message = "OpenImageIO reported no statistics and no reason";
        result.error = rust::String::lossy(message);
        return result;
    }

    const auto copy_floats = [](const std::vector<float>& from,
                                rust::Vec<float>& to) {
        to.reserve(from.size());
        for (float value : from)
            to.push_back(value);
    };
    const auto copy_counts = [](const std::vector<OIIO::imagesize_t>& from,
                                rust::Vec<uint64_t>& to) {
        to.reserve(from.size());
        for (OIIO::imagesize_t value : from)
            to.push_back(uint64_t(value));
    };

    copy_floats(stats.min, result.min);
    copy_floats(stats.max, result.max);
    copy_floats(stats.avg, result.average);
    copy_floats(stats.stddev, result.standard_deviation);
    copy_counts(stats.nancount, result.nan_count);
    copy_counts(stats.infcount, result.infinite_count);
    copy_counts(stats.finitecount, result.finite_count);
    result.ok = true;
    return result;
}

rust::Vec<uint64_t>
imagebufalgo_histogram(const ImageBuf& src, int channel, int bins, float min,
                       float max, bool ignore_empty, const ROI& roi,
                       int nthreads, rust::String& error)
{
    rust::Vec<uint64_t> result;
    if (reject_deep(src, "histogram", error))
        return result;

    src.geterror(true);
    const std::vector<OIIO::imagesize_t> counts
        = OIIO::ImageBufAlgo::histogram(src, channel, bins, min, max,
                                        ignore_empty,
                                        bounded_to_source(src, roi), nthreads);
    if (counts.empty()) {
        std::string message = src.geterror(true);
        if (message.empty())
            message = "OpenImageIO produced no histogram and no reason";
        error = rust::String::lossy(message);
        return result;
    }

    result.reserve(counts.size());
    for (OIIO::imagesize_t count : counts)
        result.push_back(uint64_t(count));
    return result;
}

bool
imagebufalgo_is_constant_color(const ImageBuf& src, float threshold,
                               rust::Slice<float> color, const ROI& roi,
                               int nthreads, rust::String& error)
{
    if (reject_deep(src, "is_constant_color", error))
        return false;

    const ROI bounded = bounded_to_source(src, roi);
    if (bounded.chbegin != 0) {
        // imagebufalgo_compare.cpp sizes the reference vector to the region's
        // channel count but indexes it with absolute channel numbers, so a
        // region starting above channel zero writes past its end.
        error = rust::String::lossy(
            "is_constant_color: the region must begin at channel zero; "
            "OpenImageIO writes past its own buffer otherwise");
        return false;
    }

    src.geterror(true);
    const bool constant
        = OIIO::ImageBufAlgo::isConstantColor(src, threshold,
                                              OIIO::span<float>(color.data(),
                                                                std::ptrdiff_t(
                                                                    color.size())),
                                              bounded, nthreads);
    if (!constant) {
        const std::string message = src.geterror(true);
        if (!message.empty())
            error = rust::String::lossy(message);
    }
    return constant;
}

bool
imagebufalgo_is_constant_channel(const ImageBuf& src, int channel, float value,
                                 float threshold, const ROI& roi, int nthreads,
                                 rust::String& error)
{
    if (reject_deep(src, "is_constant_channel", error))
        return false;
    if (channel < 0 || channel >= src.nchannels()) {
        // OpenImageIO returns false here and records nothing, which is
        // indistinguishable from "the channel is not constant".
        error = rust::String::lossy("is_constant_channel: channel "
                             + std::to_string(channel) + " is outside the "
                             + std::to_string(src.nchannels())
                             + " the image has");
        return false;
    }

    src.geterror(true);
    const bool constant
        = OIIO::ImageBufAlgo::isConstantChannel(src, channel, value, threshold,
                                                bounded_to_source(src, roi),
                                                nthreads);
    if (!constant) {
        const std::string message = src.geterror(true);
        if (!message.empty())
            error = rust::String::lossy(message);
    }
    return constant;
}

bool
imagebufalgo_is_monochrome(const ImageBuf& src, float threshold, const ROI& roi,
                           int nthreads, rust::String& error)
{
    if (reject_deep(src, "is_monochrome", error))
        return false;

    src.geterror(true);
    const bool monochrome
        = OIIO::ImageBufAlgo::isMonochrome(src, threshold,
                                           bounded_to_source(src, roi),
                                           nthreads);
    if (!monochrome) {
        const std::string message = src.geterror(true);
        if (!message.empty())
            error = rust::String::lossy(message);
    }
    return monochrome;
}

ROI
imagebufalgo_nonzero_region(const ImageBuf& src, const ROI& roi, int nthreads,
                            rust::String& error)
{
    const ROI bounded = bounded_to_source(src, roi);
    if (bounded.chbegin != 0) {
        // nonzero_region trims by calling isConstantColor, so it inherits that
        // function's out-of-bounds write for a region above channel zero.
        error = rust::String::lossy(
            "nonzero_region: the region must begin at channel zero; "
            "OpenImageIO writes past its own buffer otherwise");
        return ROI();
    }
    src.geterror(true);
    return OIIO::ImageBufAlgo::nonzero_region(src, bounded, nthreads);
}

rust::String
imagebufalgo_pixel_hash_sha1(const ImageBuf& src, const rust::Str extrainfo,
                             const ROI& roi, int nthreads, rust::String& error)
{
    if (reject_deep(src, "pixel_hash_sha1", error))
        return rust::String();
    const ROI hashed = bounded_to_source(src, roi);
    if (!src.initialized() || src.spec().pixel_bytes() == 0
        || hashed.npixels() == 0) {
        // simplePixelHashSHA1 divides by roi.width() * pixel_bytes() without
        // checking it, so an empty region takes the process down with an
        // integer division by zero. That includes a region clamped to nothing
        // because it never overlapped the image.
        error = rust::String::lossy(
            "pixel_hash_sha1: the region holds no pixels to hash");
        return rust::String();
    }

    // Neither of OpenImageIO's paths honours the region's channel range.
    // simplePixelHashSHA1 sizes a row from pixel_bytes(), which counts every
    // channel (imagebufalgo_compare.cpp:834 at v3.2.3.0), and the file-backed
    // path asks get_pixels for an ROI built with the default channel range,
    // which is every channel too (:851). A region naming only some channels
    // would be answered with a digest of the ones the caller left out.
    if (hashed.chbegin != 0 || hashed.chend != src.nchannels()) {
        error = rust::String::lossy(OIIO::Strutil::fmt::format(
            "pixel_hash_sha1: the region names channels {}..{} of {}, and "
            "OpenImageIO hashes every channel of each pixel; copy the channels "
            "wanted into an image of their own with channels() and hash that",
            hashed.chbegin, hashed.chend, src.nchannels()));
        return rust::String();
    }

    // For pixels in memory, simplePixelHashSHA1 appends one run of
    // width * rows pixels starting at the region's first pixel
    // (imagebufalgo_compare.cpp:848-849). That run is the rectangle only when
    // the region spans whole rows: a narrower one takes in the pixels between
    // its right edge and the next row's left edge and stops short of its own
    // last row. A file-backed buffer is read through get_pixels over the
    // rectangle instead (:851-853), so the same pixels gave two digests. Copy
    // the rectangle into a buffer of its own, in the source's format, and hash
    // all of it: its rows are contiguous, so the run is exactly the
    // rectangle's bytes and the digest is the one the file-backed path gives.
    // A full-width region, or one row per slice, was already hashed right and
    // keeps its digest.
    const bool narrower_than_rows = (hashed.xbegin != src.xbegin()
                                     || hashed.xend != src.xend())
                                    && hashed.height() > 1;
    ImageBuf rectangle;
    const ImageBuf* hashing = &src;
    ROI hashing_roi         = hashed;
    if (src.localpixels() && narrower_than_rows) {
        if (!OIIO::ImageBufAlgo::copy(rectangle, src, src.spec().format,
                                      hashed, nthreads)) {
            std::string message = rectangle.geterror(true);
            if (message.empty())
                message = "copying the region out failed with no reason";
            error = rust::String::lossy("pixel_hash_sha1: " + message);
            return rust::String();
        }
        hashing     = &rectangle;
        hashing_roi = rectangle.roi();
    }

    src.geterror(true);
    // Block size fixed at 0: any other value changes the digest for identical
    // pixels, and combined with a region that does not start at the image's
    // first row it indexes past the end of the block-results vector.
    const std::string digest
        = OIIO::ImageBufAlgo::computePixelHashSHA1(*hashing,
                                                   to_string_view(extrainfo),
                                                   hashing_roi, 0, nthreads);
    if (digest.empty()) {
        std::string message = hashing->geterror(true);
        if (message.empty())
            message = "OpenImageIO produced no digest and no reason";
        error = rust::String::lossy(message);
    }
    return rust::String::lossy(digest);
}

bool
imagebufalgo_zero(ImageBuf& dst, const ROI& roi, int nthreads)
{
    return OIIO::ImageBufAlgo::zero(dst, roi, nthreads);
}

bool
imagebufalgo_fill(ImageBuf& dst, rust::Slice<const float> values, const ROI& roi,
                  int nthreads)
{
    return OIIO::ImageBufAlgo::fill(dst, to_cspan(values), roi, nthreads);
}

bool
imagebufalgo_add_images(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                        const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, b, "add")
        || refuse_deep_mismatch(dst, a, b, "add"))
        return false;
    return OIIO::ImageBufAlgo::add(dst, a, b, roi, nthreads);
}

bool
imagebufalgo_add_constant(ImageBuf& dst, const ImageBuf& a,
                          rust::Slice<const float> values, const ROI& roi,
                          int nthreads)
{
    return OIIO::ImageBufAlgo::add(dst, a, to_cspan(values), roi, nthreads);
}

bool
imagebufalgo_sub_images(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                        const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, b, "sub")
        || refuse_deep_mismatch(dst, a, b, "sub"))
        return false;
    return OIIO::ImageBufAlgo::sub(dst, a, b, roi, nthreads);
}

bool
imagebufalgo_sub_constant(ImageBuf& dst, const ImageBuf& a,
                          rust::Slice<const float> values, const ROI& roi,
                          int nthreads)
{
    return OIIO::ImageBufAlgo::sub(dst, a, to_cspan(values), roi, nthreads);
}

bool
imagebufalgo_mul_images(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                        const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, b, "mul")
        || refuse_deep_mismatch(dst, a, b, "mul"))
        return false;
    return OIIO::ImageBufAlgo::mul(dst, a, b, roi, nthreads);
}

bool
imagebufalgo_mul_constant(ImageBuf& dst, const ImageBuf& a,
                          rust::Slice<const float> values, const ROI& roi,
                          int nthreads)
{
    return OIIO::ImageBufAlgo::mul(dst, a, to_cspan(values), roi, nthreads);
}

bool
imagebufalgo_div_images(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                        const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, b, "div")
        || refuse_deep_mismatch(dst, a, b, "div"))
        return false;
    return OIIO::ImageBufAlgo::div(dst, a, b, roi, nthreads);
}

bool
imagebufalgo_div_constant(ImageBuf& dst, const ImageBuf& a,
                          rust::Slice<const float> values, const ROI& roi,
                          int nthreads)
{
    return OIIO::ImageBufAlgo::div(dst, a, to_cspan(values), roi, nthreads);
}

bool
imagebufalgo_abs(ImageBuf& dst, const ImageBuf& a, const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, a, roi, "abs"))
        return false;
    return OIIO::ImageBufAlgo::abs(dst, a, roi, nthreads);
}

bool
imagebufalgo_absdiff_images(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                            const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, b, "absdiff")
        || refuse_deep_mismatch(dst, a, b, "absdiff"))
        return false;
    return OIIO::ImageBufAlgo::absdiff(dst, a, b, roi, nthreads);
}

bool
imagebufalgo_copy(ImageBuf& dst, const ImageBuf& src, TypeDesc convert,
                  const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "copy"))
        return false;
    if (refuse_mixed_deep(dst, src, "copy"))
        return false;
    // A destination that is already allocated keeps its own shape, and the
    // clamp that looks like it protects the extra channels does not. `copy`
    // runs `roi.chend = std::min(roi.chend, src.nchannels())`
    // (`imagebufalgo_copy.cpp:196` on v3.1.14.1) against the ROI it was
    // handed, but a default ROI has `chend` 0 and is undefined, so that is a
    // no-op; IBAprep's initialized-destination branch then replaces the ROI
    // wholesale with the destination's own pixel window
    // (`imagebufalgo.cpp:110-112`). `copy_` goes on to run `d[c] = s[c]` over
    // that full range with no guard against the source's channel count
    // (`imagebufalgo_copy.cpp:145-146`) -- where `paste_`, a hundred lines
    // above it in the same file, does guard, with
    // `c < src_nchans ? s[c] : D(0)` (`:46`). So the destination's extra channels are written from an
    // unchecked read past the source's pixel: the same unbounded
    // `ConstIterator::operator[]` that makes mad unsafe, reached by a
    // different route. Property testing caught it on CI as a one-channel
    // source copied into a pre-allocated five-channel destination whose
    // window did not even overlap the source's: success, with inf in a
    // channel the source does not have. Refuse the shapes the copy cannot
    // cover.
    // The predicate sits on the channel check alone. The non-overlapping
    // window refusal below it waits on no upstream fix at all, and PR #5664
    // does not touch it, so gating the enclosing block would have retired it
    // on the strength of a fix that never reached it.
    if (dst.initialized() && !dst.deep()) {
        if (dst.nchannels() != src.nchannels()
            && !detail::library_clamps_mutual_channel_range()) {
            dst.errorfmt("copy: the destination is allocated with {} channels "
                         "and the source has {}; line them up with channels "
                         "first, or copy into an empty destination",
                         dst.nchannels(), src.nchannels());
            return false;
        }
        const OIIO::ROI overlap = OIIO::roi_intersection(dst.roi(), src.roi());
        if (overlap.xend <= overlap.xbegin || overlap.yend <= overlap.ybegin) {
            dst.errorfmt(
                "copy: the source's data window does not reach the allocated "
                "destination, so nothing would be copied and the destination "
                "would come back unchanged under a success return");
            return false;
        }
    }
    return OIIO::ImageBufAlgo::copy(dst, src, convert, roi, nthreads);
}

bool
imagebufalgo_crop(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                  int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "crop"))
        return false;
    return OIIO::ImageBufAlgo::crop(dst, src, roi, nthreads);
}

bool
imagebufalgo_flip(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                  int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "flip")
        || refuse_wide_region(dst, src, roi, "flip"))
        return false;
    return OIIO::ImageBufAlgo::flip(dst, src, roi, nthreads);
}

bool
imagebufalgo_flop(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                  int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "flop")
        || refuse_wide_region(dst, src, roi, "flop"))
        return false;
    return OIIO::ImageBufAlgo::flop(dst, src, roi, nthreads);
}

bool
imagebufalgo_transpose(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                       int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "transpose"))
        return false;
    if (refuse_deep(dst, src, "transpose", "source"))
        return false;
    return OIIO::ImageBufAlgo::transpose(dst, src, roi, nthreads);
}

bool
imagebufalgo_colorconvert(ImageBuf& dst, const ImageBuf& src,
                          const rust::Str fromspace, const rust::Str tospace,
                          bool unpremult, const ROI& roi, int nthreads)
{
    ROI bounded;
    if (!color_region(dst, src, roi, bounded, "colorconvert"))
        return false;

    const std::string from(to_string_view(fromspace));
    const std::string to(to_string_view(tospace));
    if (!OIIO::ImageBufAlgo::colorconvert(dst, src, from, to, unpremult, "", "",
                                          &default_color_config(), bounded,
                                          nthreads))
        return false;
    return repair_leftover_channels(dst, src, bounded, nthreads);
}

bool
imagebufalgo_colormatrixtransform(ImageBuf& dst, const ImageBuf& src,
                                  rust::Slice<const float> matrix,
                                  bool unpremult, const ROI& roi, int nthreads)
{
    if (matrix.size() != 16) {
        dst.errorfmt("colour matrix transform: the matrix needs sixteen "
                     "values, got {}",
                     matrix.size());
        return false;
    }
    ROI bounded;
    if (!color_region(dst, src, roi, bounded, "colour matrix transform"))
        return false;

    float m[4][4];
    for (std::size_t row = 0; row < 4; ++row)
        for (std::size_t column = 0; column < 4; ++column)
            m[row][column] = matrix[row * 4 + column];

    if (!OIIO::ImageBufAlgo::colormatrixtransform(dst, src, m, unpremult,
                                                  bounded, nthreads))
        return false;
    return repair_leftover_channels(dst, src, bounded, nthreads);
}

bool
imagebufalgo_ociolook(ImageBuf& dst, const ImageBuf& src,
                      const rust::Str looks, const rust::Str fromspace,
                      const rust::Str tospace, bool unpremult, bool inverse,
                      const rust::Str context_key,
                      const rust::Str context_value, const ROI& roi,
                      int nthreads)
{
    const std::string look_list(to_string_view(looks));
    const std::string from(to_string_view(fromspace));
    const std::string to(to_string_view(tospace));
    const std::string key(to_string_view(context_key));
    const std::string value(to_string_view(context_value));

    ROI bounded;
    if (!color_region(dst, src, roi, bounded, "ociolook"))
        return false;
    if (!OIIO::ImageBufAlgo::ociolook(dst, src, look_list, from, to, unpremult,
                                      inverse, key, value,
                                      &default_color_config(), bounded,
                                      nthreads))
        return false;
    return repair_leftover_channels(dst, src, bounded, nthreads);
}

bool
imagebufalgo_ociodisplay(ImageBuf& dst, const ImageBuf& src,
                         const rust::Str display, const rust::Str view,
                         const rust::Str fromspace, const rust::Str looks,
                         bool unpremult, bool inverse,
                         const rust::Str context_key,
                         const rust::Str context_value, const ROI& roi,
                         int nthreads)
{
    const std::string display_name(to_string_view(display));
    const std::string view_name(to_string_view(view));
    const std::string from(to_string_view(fromspace));
    const std::string look_list(to_string_view(looks));
    const std::string key(to_string_view(context_key));
    const std::string value(to_string_view(context_value));

    ROI bounded;
    if (!color_region(dst, src, roi, bounded, "ociodisplay"))
        return false;
    if (!OIIO::ImageBufAlgo::ociodisplay(dst, src, display_name, view_name,
                                         from, look_list, unpremult, inverse,
                                         key, value, &default_color_config(),
                                         bounded, nthreads))
        return false;
    return repair_leftover_channels(dst, src, bounded, nthreads);
}

bool
imagebufalgo_ociofiletransform(ImageBuf& dst, const ImageBuf& src,
                               const rust::Str name, bool unpremult,
                               bool inverse, const ROI& roi, int nthreads)
{
    // OpenImageIO hands this straight to OCIO through c_str(string_view),
    // which reads one byte past a view that is not NUL-terminated. A Rust
    // &str never is, so it becomes a std::string here first.
    const std::string transform(to_string_view(name));
    if (transform.empty()) {
        dst.errorfmt("colour file transform: no transform file was named");
        return false;
    }
    ROI bounded;
    if (!color_region(dst, src, roi, bounded, "ociofiletransform"))
        return false;
    if (!OIIO::ImageBufAlgo::ociofiletransform(dst, src, transform, unpremult,
                                               inverse, &default_color_config(),
                                               bounded, nthreads))
        return false;
    return repair_leftover_channels(dst, src, bounded, nthreads);
}

bool
imagebufalgo_ocionamedtransform(ImageBuf& dst, const ImageBuf& src,
                                const rust::Str name, bool unpremult,
                                bool inverse, const rust::Str context_key,
                                const rust::Str context_value, const ROI& roi,
                                int nthreads)
{
    const std::string transform(to_string_view(name));
    const std::string key(to_string_view(context_key));
    const std::string value(to_string_view(context_value));

    ROI bounded;
    if (!color_region(dst, src, roi, bounded, "ocionamedtransform"))
        return false;
    if (!OIIO::ImageBufAlgo::ocionamedtransform(dst, src, transform, unpremult,
                                                inverse, key, value,
                                                &default_color_config(),
                                                bounded, nthreads))
        return false;
    return repair_leftover_channels(dst, src, bounded, nthreads);
}

// Two ways resize_ answers a filtered resize wrongly while reporting success,
// both decided by the filter get_resize_filter builds (imagebufalgo_xform.cpp
// :820-850 at v3.2.3.0) and by where resize_ samples the source. The code is
// the same in every supported library.
//
// UNEQUAL RADII. resize_ computes a filter radius in source pixels for each
// axis, radi from the x ratio and radj from the y ratio (:620-621). Its
// non-separable path, the one "disk" and "radial-lanczos3" take, positions its
// window with radi in BOTH directions and walks it with radj rows (:783-786).
// When the two differ, every output pixel is built from rows shifted by the
// difference, or the walk runs past the window and, at the last output
// pixels, past the end of the source's allocation.
//
// UNSAMPLED OUTPUT PIXELS. Each output column samples the source at
// src_xf = srcfx + s * srcfw and weighs the source pixels at whole offsets i
// from it, i in [-radi, radi], with the filter at xratio * (i - (frac - 0.5))
// (:634-646 and :777-797), and each row likewise. When every one of those
// weights is zero, resize_ writes 0 for the pixel: totalweight_y == 0 at :755
// and an unweighted sum at :733 on the separable path, totalweight == 0 at
// :803 on the other. "disk" meets this at its own default width at most
// scale factors. Its width is the ratio on an enlargement, so its radius is
// half a source pixel, and it counts only points strictly inside that circle
// (filter.cpp:681): at 1.5x one column and one row in three fall exactly on
// the edge, and 5/9 of the pixels of a constant image come out 0. Any filter
// given a filterwidth narrow enough misses the same way.
//
// This repeats resize_'s float arithmetic over the columns and rows the call
// writes, which costs one pass over each axis with the filter's taps, and
// refuses when a pixel would be written that way. A separable filter's pixel
// is zero exactly when its column's or its row's weights sum to zero, so
// those sums are checked one by one. A non-separable filter's weights depend
// on both offsets, so the check finds the output pixel farthest from any
// source sample, measured in the filter's own units (x / (width / 2)) the
// way the disk measures it, and evaluates the filter at all of that pixel's
// taps. For the disk that is exact: its pixel is zero when the column's
// nearest squared distance plus the row's is 1 or more, and the largest such
// sum belongs to that pixel. nuke-lanczos6, which the filter table calls
// non-separable, is built as a separable lanczos3, so it is checked as one.
// An empty name selects blackman-harris or lanczos3, as get_resize_filter
// does. `full` is the destination's full window and `written` the pixels
// resize_ writes.
static bool
refuse_misfiltered_resize(ImageBuf& dst, const ImageSpec& srcspec,
                          const ROI& full, const ROI& written,
                          OIIO::string_view filtername, float filterwidth,
                          const char* operation)
{
    const int dst_full_width  = full.width();
    const int dst_full_height = full.height();
    if (srcspec.full_width <= 0 || srcspec.full_height <= 0
        || dst_full_width <= 0 || dst_full_height <= 0)
        return false;
    const float xratio = float(dst_full_width) / float(srcspec.full_width);
    const float yratio = float(dst_full_height) / float(srcspec.full_height);
    if (filtername.empty())
        filtername = (xratio > 1.0f || yratio > 1.0f) ? "blackman-harris"
                                                      : "lanczos3";
    std::shared_ptr<const OIIO::Filter2D> filter;
    for (int i = 0, e = OIIO::Filter2D::num_filters(); i < e && !filter; ++i) {
        OIIO::FilterDesc fd;
        OIIO::Filter2D::get_filterdesc(i, &fd);
        if (OIIO::string_view(fd.name) != filtername)
            continue;
        const float w = filterwidth > 0.0f ? filterwidth
                                           : fd.width * std::max(1.0f, xratio);
        const float h = filterwidth > 0.0f ? filterwidth
                                           : fd.width * std::max(1.0f, yratio);
        filter = OIIO::Filter2D::create_shared(filtername, w, h);
        if (!filter)
            return false;
    }
    if (!filter)
        return false;  // upstream reports the unknown name itself
    const bool separable  = filter->separable();
    const float filterrad = filter->width() / 2.0f;
    const int radi        = (int)ceilf(filterrad / xratio);
    const int radj        = (int)ceilf(filterrad / yratio);
    if (!separable && radi != radj) {
        dst.errorfmt(
            "{}: the \"{}\" filter does not separate, and scaling {}x{} to "
            "{}x{} gives it a radius of {} source pixels across and {} down; "
            "OpenImageIO's non-separable resize then reads the wrong rows, "
            "and past the source at its last pixels. Use a separable filter "
            "such as lanczos3, or sizes that scale both axes alike",
            operation, filtername, srcspec.full_width, srcspec.full_height,
            dst_full_width, dst_full_height, radi, radj);
        return true;
    }

    // One axis of resize_'s sampling, in its own order of float operations.
    // Returns whether some written column (or row) has taps whose separable
    // weights sum to zero; for a non-separable filter, leaves in `worst_frac`
    // the sample position of the column whose nearest tap is farthest away,
    // and in `worst` that tap's squared distance in the filter's units.
    const auto scan = [&](int begin, int end, float dstf_origin,
                          float dstf_size, float srcf_origin, float srcf_size,
                          float ratio, int rad, float extent, bool x_axis,
                          float& worst, float& worst_frac) {
        const float dstpixel = 1.0f / dstf_size;
        const int taps       = 2 * rad + 1;
        worst                = -1.0f;
        worst_frac           = 0.5f;
        for (int p = begin; p < end; ++p) {
            const float s  = (p - dstf_origin + 0.5f) * dstpixel;
            const float sf = srcf_origin + s * srcf_size;
            int whole;
            const float frac = OIIO::floorfrac(sf, &whole);
            if (separable) {
                float total = 0.0f;
                for (int i = 0; i < taps; ++i) {
                    const float at = ratio * (i - rad - (frac - 0.5f));
                    total += x_axis ? filter->xfilt(at) : filter->yfilt(at);
                }
                if (total == 0.0f)
                    return true;
            } else {
                float nearest = std::numeric_limits<float>::max();
                for (int i = -rad; i <= rad; ++i) {
                    const float u = ratio * (i - (frac - 0.5f))
                                    / (extent * 0.5f);
                    nearest = std::min(nearest, u * u);
                }
                if (nearest > worst) {
                    worst      = nearest;
                    worst_frac = frac;
                }
            }
        }
        return false;
    };

    if (written.xbegin >= written.xend || written.ybegin >= written.yend)
        return false;
    float worst_x = 0.0f, frac_x = 0.5f, worst_y = 0.0f, frac_y = 0.5f;
    bool unsampled = scan(written.xbegin, written.xend, float(full.xbegin),
                          float(dst_full_width), float(srcspec.full_x),
                          float(srcspec.full_width), xratio, radi,
                          filter->width(), true, worst_x, frac_x)
                     || scan(written.ybegin, written.yend, float(full.ybegin),
                             float(dst_full_height), float(srcspec.full_y),
                             float(srcspec.full_height), yratio, radj,
                             filter->height(), false, worst_y, frac_y);
    if (!separable) {
        // The pixel at the worst column and the worst row, weighed as resize_
        // weighs it (:785-795).
        float totalweight = 0.0f;
        for (int j = -radj; j <= radj; ++j)
            for (int i = -radi; i <= radi; ++i) {
                const float w = (*filter)(xratio * (i - (frac_x - 0.5f)),
                                          yratio * (j - (frac_y - 0.5f)));
                if (w)
                    totalweight += w;
            }
        unsampled = totalweight == 0.0f;
    }
    if (!unsampled)
        return false;
    const std::string size
        = filter->width() == filter->height()
              ? OIIO::Strutil::fmt::format("{}", filter->width())
              : OIIO::Strutil::fmt::format("{} by {}", filter->width(),
                                           filter->height());
    // A wider width is not enough for the disk: at 1.5x a width of 2 is wider
    // than its default and still misses. Every output pixel's nearest source
    // pixel is at most half a source pixel away on each axis, xratio / 2 and
    // yratio / 2 in the filter's units, so a width above
    // sqrt(xratio^2 + yratio^2) puts it strictly inside the circle. The bound
    // is offered only when that width keeps the radii equal.
    std::string remedy;
    if (separable) {
        remedy = filterwidth > 0.0f
                     ? "Use a wider filter width, or the filter's default width"
                     : "Use a wider filter width";
    } else {
        remedy = "Use a separable filter such as lanczos3";
        if (filtername == "disk") {
            const float reach = std::ceil(100.0f
                                          * std::sqrt(xratio * xratio
                                                      + yratio * yratio))
                                / 100.0f;
            if ((int)ceilf(reach / 2.0f / xratio)
                == (int)ceilf(reach / 2.0f / yratio))
                remedy += OIIO::Strutil::fmt::format(
                    ", or a filter width above {:.2f}", reach);
        } else if (filterwidth > 0.0f) {
            remedy += ", or the filter's default width";
        }
    }
    dst.errorfmt(
        "{}: the \"{}\" filter at width {}, scaling {}x{} to {}x{}, reaches "
        "no source pixel from some output pixels, and OpenImageIO's resize "
        "writes those pixels as 0 while reporting success. {}",
        operation, filtername, size, srcspec.full_width, srcspec.full_height,
        dst_full_width, dst_full_height, remedy);
    return true;
}

bool
imagebufalgo_resize(ImageBuf& dst, const ImageBuf& src,
                    const rust::Str filtername, float filterwidth,
                    const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "resize"))
        return false;
    if (refuse_wide_destination_before_5664(dst, src, "resize"))
        return false;
    // The full window resize_ scales into is the destination's own when it is
    // allocated, and it writes the caller's region cut to the destination's
    // data window, or all of that window. Otherwise IBAprep builds the
    // destination from the region, and with IBAprep_NO_COPY_ROI_FULL its full
    // window is the region too; with no region it is the source's, a ratio of
    // one both ways.
    {
        ROI full, written;
        if (dst.initialized()) {
            full    = dst.roi_full();
            written = roi.defined() ? OIIO::roi_intersection(roi, dst.roi())
                                    : dst.roi();
        } else if (roi.defined()) {
            full = written = roi;
        } else {
            full    = src.roi_full();
            written = src.roi();
        }
        if (refuse_misfiltered_resize(dst, src.spec(), full, written,
                                      to_string_view(filtername), filterwidth,
                                      "resize"))
            return false;
    }
    OIIO::ParamValueList options;
    if (filtername.size() != 0)
        options["filtername"] = std::string(filtername.data(),
                                            filtername.size());
    if (filterwidth > 0.0f)
        options["filterwidth"] = filterwidth;
    return OIIO::ImageBufAlgo::resize(dst, src, options, roi, nthreads);
}

bool
imagebufalgo_fit(ImageBuf& dst, const ImageBuf& src, const rust::Str filtername,
                 float filterwidth, const rust::Str fillmode, bool exact,
                 const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "fit"))
        return false;
    // No channel-count refusal: fit resets the destination to the source's
    // specification before warp_impl or resize runs, or copies the source
    // into it (imagebufalgo_xform.cpp:1017, :1034 and :1041 at v3.2.3.0, the
    // same at every supported tag), so a pre-allocated destination of any
    // width is replaced rather than overrun.
    if (!exact) {
        // An inexact fit resizes into whole pixels with resize_, so the same
        // defect applies, and rounding to whole pixels can leave the two
        // ratios slightly apart where the aspect was kept. This repeats
        // fit's arithmetic (imagebufalgo_xform.cpp:941-982 at v3.2.3.0) from
        // the region IBAprep leaves it: the destination's data window, cut to
        // the caller's region, when it is allocated, and otherwise the
        // caller's region or, with none, the source's data window.
        const ROI frame = dst.initialized()
                              ? (roi.defined()
                                     ? OIIO::roi_intersection(roi, dst.roi())
                                     : dst.roi())
                              : (roi.defined() ? roi : src.roi());
        const ImageSpec& srcspec(src.spec());
        const int fit_full_width  = frame.width();
        const int fit_full_height = frame.height();
        if (fit_full_width > 0 && fit_full_height > 0
            && srcspec.full_height > 0) {
            const float oldaspect = float(srcspec.full_width)
                                    / srcspec.full_height;
            const float newaspect = float(fit_full_width) / fit_full_height;
            int resize_full_width  = fit_full_width;
            int resize_full_height = fit_full_height;
            OIIO::string_view mode = to_string_view(fillmode);
            if (mode != "height" && mode != "width")
                mode = newaspect >= oldaspect ? "height" : "width";
            if (mode == "height")
                resize_full_width = int(resize_full_height * oldaspect + 0.5f);
            else
                resize_full_height = int(resize_full_width / oldaspect + 0.5f);
            // fit resizes into a destination whose data and full windows are
            // both this rectangle (:1028-1034), or copies the source when
            // nothing would move (:1041).
            const ROI resized(frame.xbegin, frame.xbegin + resize_full_width,
                              frame.ybegin, frame.ybegin + resize_full_height);
            const bool resizes = resize_full_width != srcspec.full_width
                                 || resize_full_height != srcspec.full_height
                                 || frame.xbegin != srcspec.full_x
                                 || frame.ybegin != srcspec.full_y;
            if (resizes
                && refuse_misfiltered_resize(dst, srcspec, resized, resized,
                                             to_string_view(filtername),
                                             filterwidth, "fit"))
                return false;
        }
    }
    OIIO::ParamValueList options;
    if (filtername.size() != 0)
        options["filtername"] = std::string(filtername.data(),
                                            filtername.size());
    if (filterwidth > 0.0f)
        options["filterwidth"] = filterwidth;
    if (fillmode.size() != 0)
        options["fillmode"] = std::string(fillmode.data(), fillmode.size());
    options["exact"] = int(exact);
    return OIIO::ImageBufAlgo::fit(dst, src, options, roi, nthreads);
}

bool
imagebufalgo_resample(ImageBuf& dst, const ImageBuf& src, bool interpolate,
                      const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "resample"))
        return false;
    return OIIO::ImageBufAlgo::resample(dst, src, interpolate, roi, nthreads);
}

// The alpha or depth channel an image designates, or -1 when the designation
// names no channel the image has.
//
// ImageSpec's alpha_channel and z_channel are plain ints, and nothing on the
// input side checks them against nchannels. The GIF reader designates channel
// 4 as alpha on every four-channel image it returns (gifinput.cpp:291 at
// v3.2.3.0, :261 at v3.1.12.0), one past the last channel, overwriting the 3
// that default_channel_names had just set. premult, unpremult and repremult
// test the designation only for being negative, over and zover take it from
// the destination, and fillholes_pushpull copies the source's into its
// pyramid; each then indexes every pixel with it. Channel 4 of a
// four-channel pixel is the next pixel's channel 0, and at the last pixel it
// is past the end of the buffer, all under a success return. On the Rust
// side ImageSpec::alpha_channel already reports such a designation as
// absent, and this gives the shims the same reading.
int
designated_channel(int index, int nchannels)
{
    return index >= 0 && index < nchannels ? index : -1;
}

// For the operations that index pixels with both designations and cannot
// treat a missing one as absent: over and zover take alpha and depth from the
// destination (decode_over_channels, imagebufalgo_pixelmath.cpp:2059 at
// v3.2.3.0), and fillholes_pushpull copies the source's into the pyramid it
// composites with over (imagebufalgo.cpp:1682). OpenImageIO refuses all three
// when alpha is absent, and zover when depth is, so for those the refusal
// here only says why. A depth designation that over or fillholes_pushpull
// could have done without is refused as well rather than dropped, since the
// sources are const here and the same rule then holds for every image. A
// destination is checked once it is allocated; an empty one gets from IBAprep
// only the designations it finds among the sources' channels
// (imagebufalgo.cpp:201-227).
bool
refuse_phantom_channel(ImageBuf& dst, const ImageBuf& image,
                       const char* operation, const char* which)
{
    if (&image == &dst && !dst.initialized())
        return false;
    const ImageSpec& spec(image.spec());
    const std::pair<int, const char*> designations[] = {
        { spec.alpha_channel, "alpha" },
        { spec.z_channel, "depth" },
    };
    for (const auto& [index, role] : designations) {
        if (index < 0 || designated_channel(index, spec.nchannels) >= 0)
            continue;
        dst.errorfmt("{}: the {} designates channel {} as {} but has {} "
                     "channels, and OpenImageIO would index each pixel past "
                     "its last channel. Copy it into an image whose "
                     "specification designates one of its own channels",
                     operation, which, index, role, spec.nchannels);
        return true;
    }
    return false;
}

bool
imagebufalgo_over(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                  const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, b, "over")
        || refuse_deep_mismatch(dst, a, b, "over")
        || refuse_phantom_channel(dst, a, "over", "first source")
        || refuse_phantom_channel(dst, b, "over", "second source")
        || refuse_phantom_channel(dst, dst, "over", "destination"))
        return false;

    // over has a fast path for float RGBA (imagebufalgo_pixelmath.cpp:2191-2201
    // at v3.2.3.0) whose test looks only at A, B and the region: both local,
    // float, four channels, alpha at 3, no z channel, and covering the region
    // with channels [0,4). over_impl_rgbafloat then stores sixteen bytes per
    // pixel through (float*)R.pixeladdr (:2163) whatever the destination's own
    // format is. IBAprep accepts an allocated four-channel destination with
    // an alpha channel in any format, so a uint8 destination is written four
    // times wider than its rows and the last rows run past its allocation;
    // half and uint16 run twice as wide. A destination IBAprep allocates is
    // float whenever both sources are, so only an allocated one is at risk.
    //
    // The test below repeats that one, with the region IBAprep would derive
    // for an allocated destination, plus a destination that is not float.
    // When it holds, composite into a float buffer of the region's own, where
    // the fast path is what it was written for, and copy that into the
    // destination: the copy converts to the destination's format exactly as
    // the general path's iterators would have. An empty region is left to
    // OpenImageIO, which composites nothing and returns true; repairing it
    // would hand an inverted region to a fresh destination.
    if (dst.initialized() && !dst.deep() && dst.nchannels() == 4
        && dst.spec().alpha_channel >= 0 && dst.spec().format != OIIO::TypeFloat
        && a.localpixels() && b.localpixels()
        && a.spec().format == OIIO::TypeFloat
        && b.spec().format == OIIO::TypeFloat && a.nchannels() == 4
        && b.nchannels() == 4 && a.spec().alpha_channel == 3
        && b.spec().alpha_channel == 3 && a.spec().z_channel < 0
        && b.spec().z_channel < 0) {
        ROI region = roi.defined() ? OIIO::roi_intersection(roi, dst.roi())
                                   : dst.roi();
        region.chend   = std::max(std::min(region.chend, 4), 0);
        region.chbegin = std::min(region.chbegin, region.chend);
        const bool empty = region.xend <= region.xbegin
                           || region.yend <= region.ybegin
                           || region.zend <= region.zbegin;
        if (!empty && a.roi().contains(region) && b.roi().contains(region)
            && region.chbegin == 0 && region.chend == 4) {
            ImageBuf composite;
            if (!OIIO::ImageBufAlgo::over(composite, a, b, region, nthreads)) {
                dst.errorfmt("over: {}", composite.geterror(true));
                return false;
            }
            return OIIO::ImageBufAlgo::copy(dst, composite, OIIO::TypeUnknown,
                                            region, nthreads);
        }
    }
    return OIIO::ImageBufAlgo::over(dst, a, b, roi, nthreads);
}

// premult and unpremult, given a source with no alpha channel, document that
// they "just copy instead of dividing by alpha" — and implement that copy as
//
//     paste(dst, src.spec().x, src.spec().y, src.spec().z, roi.chbegin, src, roi, ...)
//
// but paste ADDS its offset to the source's own coordinates, so the origin is
// counted twice. For a data window at 5,7 the pixels land 5,7 further along
// than they should: part of the destination gets the image, the rest is left
// as allocated. Measured on a 4x1 RGB image at origin 5,7 — every pixel of the
// result came back empty, and the call reported success.
//
// The copy is the intent, so do the copy -- but through `imagebufalgo_copy`
// rather than `OIIO::ImageBufAlgo::copy`, so that the guards that shim applies
// to a direct `copy` apply here too. Calling the library function directly
// routed around the channel guard at the top of this file, which made
// `premult` and `unpremult` on an alpha-less source the one public way into the
// unchecked read past the source's pixel: measured on a 4x4 one-channel ramp
// into a pre-allocated 4x4 five-channel destination, pixel 0,0 came back as the
// source's next four pixels and pixel 3,3 read past the end of its allocation,
// both under a success return. The policy belongs in one place.
bool
copy_instead_of_alpha_division(ImageBuf& dst, const ImageBuf& src,
                               const ROI& roi, int nthreads)
{
    return imagebufalgo_copy(dst, src, OIIO::TypeDesc(), roi, nthreads);
}

bool
imagebufalgo_premult(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                     int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "premult"))
        return false;
    // An alpha designation past the source's last channel is no alpha
    // channel, which is how ImageSpec::alpha_channel reports it, so it takes
    // the no-alpha copy rather than reaching OpenImageIO, whose test is only
    // for a negative one. premult_ takes both designations from the source,
    // and depth only ever as a channel to skip, so neither the destination's
    // designations nor the source's depth can send it out of the pixel.
    if (designated_channel(src.spec().alpha_channel, src.nchannels()) < 0)
        return copy_instead_of_alpha_division(dst, src, roi, nthreads);
    return OIIO::ImageBufAlgo::premult(dst, src, roi, nthreads);
}

bool
imagebufalgo_unpremult(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                       int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "unpremult"))
        return false;
    // As premult: an alpha designation past the last channel is none.
    if (designated_channel(src.spec().alpha_channel, src.nchannels()) < 0)
        return copy_instead_of_alpha_division(dst, src, roi, nthreads);
    return OIIO::ImageBufAlgo::unpremult(dst, src, roi, nthreads);
}

bool
imagebufalgo_repremult(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                       int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "repremult"))
        return false;
    // Unlike premult/unpremult, whose no-alpha fallback is a documented copy,
    // repremult with no alpha channel silently degenerates to a paste that
    // this file already documents as broken for offset origins. An image with
    // no alpha cannot be re-premultiplied; say so. As for premult, an alpha
    // designation past the last channel is none.
    if (designated_channel(src.spec().alpha_channel, src.nchannels()) < 0) {
        dst.errorfmt("repremult: the source has no alpha channel to "
                     "re-premultiply by");
        return false;
    }
    return OIIO::ImageBufAlgo::repremult(dst, src, roi, nthreads);
}

bool
imagebufalgo_zover(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                   bool z_zeroisinf, const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, b, "zover")
        || refuse_deep_mismatch(dst, a, b, "zover")
        || refuse_narrow_destination(dst, a, "zover")
        || refuse_channel_mismatch(dst, a, b, "zover")
        || refuse_phantom_channel(dst, a, "zover", "first source")
        || refuse_phantom_channel(dst, b, "zover", "second source")
        || refuse_phantom_channel(dst, dst, "zover", "destination"))
        return false;
    return OIIO::ImageBufAlgo::zover(dst, a, b, z_zeroisinf, roi, nthreads);
}

bool
imagebufalgo_scale(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                   const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, b, "scale")
        || refuse_deep_mismatch(dst, a, b, "scale"))
        return false;
    // A pre-allocated destination wider than the multi-channel input makes
    // the kernel read a[c] past that input's last pixel: IBAprep clamps the
    // channel range only to max(dst, a, b), and scale_impl loops it over
    // the wide operand unchecked. Same class the mad and copy guards close.
    const int wide = std::max(a.nchannels(), b.nchannels());
    if (dst.initialized() && !dst.deep() && dst.nchannels() != wide) {
        dst.errorfmt("scale: the destination is allocated with {} channels "
                     "and the wider source has {}; use an empty destination "
                     "or matching channel counts",
                     dst.nchannels(), wide);
        return false;
    }
    // The KWArgs parameter is reserved and ignored in 3.1; not forwarded.
    return OIIO::ImageBufAlgo::scale(dst, a, b, {}, roi, nthreads);
}

bool
imagebufalgo_fix_non_finite(ImageBuf& dst, const ImageBuf& src, int mode,
                            int64_t& pixels_fixed, const ROI& roi,
                            int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "fix_non_finite"))
        return false;
    // The kernel iterates Iterator<T,T> over the destination's type while
    // reading the source; a pre-allocated destination of a different width
    // walks the source at the wrong stride. Same guard unsharp_mask carries.
    if (dst.initialized() && !dst.deep()
        && dst.spec().format != src.spec().format) {
        dst.errorfmt("fix_non_finite: the destination is allocated as {} and "
                     "the source is {}; use an empty destination or matching "
                     "formats",
                     dst.spec().format, src.spec().format);
        return false;
    }
    int fixed    = 0;
    bool ok      = OIIO::ImageBufAlgo::fixNonFinite(
        dst, src, OIIO::ImageBufAlgo::NonFiniteFixMode(mode), &fixed, roi,
        nthreads);
    pixels_fixed = fixed;
    return ok;
}

bool
imagebufalgo_rangecompress(ImageBuf& dst, const ImageBuf& src, bool use_luma,
                           const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "rangecompress"))
        return false;
    return OIIO::ImageBufAlgo::rangecompress(dst, src, use_luma, roi,
                                             nthreads);
}

bool
imagebufalgo_rangeexpand(ImageBuf& dst, const ImageBuf& src, bool use_luma,
                         const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "rangeexpand"))
        return false;
    return OIIO::ImageBufAlgo::rangeexpand(dst, src, use_luma, roi, nthreads);
}

bool
imagebufalgo_channel_append(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                            int nthreads)
{
    // channel_append never calls IBAprep: it derives the union region and
    // writes both inputs' channels through iterators over the destination it
    // shaped itself. A deep input has no flat pixels for those iterators, and
    // a pre-allocated destination keeps its own shape while the kernel writes
    // the union's — scratch writes into blackpixel storage shared across
    // threads. Refuse both; the caller-supplied region is not forwarded
    // because upstream disregards it.
    if (a.deep() || b.deep() || dst.deep()) {
        dst.errorfmt("channel_append: deep images are not supported");
        return false;
    }
    if (dst.initialized()) {
        dst.errorfmt("channel_append: use an empty destination; a "
                     "pre-allocated one keeps its shape while the kernel "
                     "writes the union of the sources");
        return false;
    }
    if (refuse_distant_pair(dst, a, b, "channel_append"))
        return false;
    return OIIO::ImageBufAlgo::channel_append(dst, a, b, {}, nthreads);
}

// maxchan and minchan reduce across channels into one; neither is IBAprep'd
// against a deep source, and both read a[roi.chbegin] unconditionally, so the
// channel range must be real before OpenImageIO sees it.
static bool
refuse_bad_chan_reduce(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                       const char* operation)
{
    if (src.deep()) {
        dst.errorfmt("{}: deep images are not supported", operation);
        return true;
    }
    if (roi.defined()
        && (roi.chbegin >= src.nchannels() || roi.chend <= roi.chbegin)) {
        dst.errorfmt("{}: the channel range {}..{} names no channel of a "
                     "{}-channel image",
                     operation, roi.chbegin, roi.chend, src.nchannels());
        return true;
    }
    if (dst.initialized() && !dst.deep() && dst.nchannels() != 1) {
        dst.errorfmt("{}: the result has one channel and the destination is "
                     "allocated with {}; use an empty destination",
                     operation, dst.nchannels());
        return true;
    }
    return false;
}

// channel_sum, minchan and maxchan each default the region to the source's,
// then hand IBAprep only a copy of it to clamp against the destination and
// walk the ORIGINAL (imagebufalgo_pixelmath.cpp:529-543,
// imagebufalgo_minmaxchan.cpp:47-58 and :99-110 at v3.2.3.0). Every position
// outside an allocated destination's window, in x, y or z, puts the write
// iterator on the buffer's shared black pixel (imagebuf.cpp:3681-3682), so
// each later read outside the window returns the last value written there
// instead of black, and the pool's threads write that one pixel concurrently.
//
// Every other operation has IBAprep clip the region to an allocated
// destination; these mean to, and the in-window results are the same either
// way. So clip it here, in all three axes, and keep the channel range the
// kernel reads from the source. A region that leaves nothing of the
// destination is refused: there is no pixel to write.
static bool
clip_reduction_to_destination(ImageBuf& dst, const ImageBuf& src, ROI& roi,
                              const char* operation)
{
    if (!dst.initialized() || dst.deep())
        return false;
    ROI walked       = roi.defined() ? roi : src.roi();
    const ROI window = dst.roi();
    walked.xbegin    = std::max(walked.xbegin, window.xbegin);
    walked.xend      = std::min(walked.xend, window.xend);
    walked.ybegin    = std::max(walked.ybegin, window.ybegin);
    walked.yend      = std::min(walked.yend, window.yend);
    walked.zbegin    = std::max(walked.zbegin, window.zbegin);
    walked.zend      = std::min(walked.zend, window.zend);
    if (walked.xend <= walked.xbegin || walked.yend <= walked.ybegin
        || walked.zend <= walked.zbegin) {
        dst.errorfmt("{}: the region does not overlap the allocated "
                     "destination, whose pixels span {},{},{} to {},{},{}; "
                     "use an empty destination, or one that covers the source",
                     operation, window.xbegin, window.ybegin, window.zbegin,
                     window.xend, window.yend, window.zend);
        return true;
    }
    roi = walked;
    return false;
}

bool
imagebufalgo_maxchan(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                     int nthreads)
{
    ROI walked = roi;
    if (refuse_bad_chan_reduce(dst, src, roi, "maxchan")
        || clip_reduction_to_destination(dst, src, walked, "maxchan"))
        return false;
    return OIIO::ImageBufAlgo::maxchan(dst, src, walked, nthreads);
}

bool
imagebufalgo_minchan(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                     int nthreads)
{
    ROI walked = roi;
    if (refuse_bad_chan_reduce(dst, src, roi, "minchan")
        || clip_reduction_to_destination(dst, src, walked, "minchan"))
        return false;
    return OIIO::ImageBufAlgo::minchan(dst, src, walked, nthreads);
}

bool
imagebufalgo_demosaic(ImageBuf& dst, const ImageBuf& src, rust::Str pattern,
                      rust::Str algorithm, rust::Str layout,
                      rust::Slice<const float> white_balance, int nthreads,
                      rust::String& error)
{
    error = rust::String();
    if (src.deep()) {
        error = rust::String::lossy("demosaic: deep images are not supported");
        return false;
    }
    // The decoders fold the pixel coordinate into a channel-map cell with
    // arithmetic that goes negative for a data window left of the origin,
    // and the cell picks the decode routine — a negative index there is an
    // indirect call through whatever sits before the table. Mosaics from
    // cameras start at the origin; require that.
    if ((src.spec().x < 0 || src.spec().y < 0)
        && !detail::library_demosaics_negative_origins()) {
        error = rust::String::lossy(
            "demosaic: the source's data window must not start at negative "
            "coordinates");
        return false;
    }
    // The result is three channels decoded from a one-channel mosaic, and
    // IBAprep's verdict on a pre-allocated destination is ignored upstream;
    // an empty destination sidesteps both.
    if (dst.initialized()) {
        error = rust::String::lossy(
            "demosaic: use an empty destination; the result is shaped by the "
            "decode");
        return false;
    }

    OIIO::ParamValueList arguments;
    arguments.attribute("pattern", to_string_view(pattern));
    arguments.attribute("algorithm", to_string_view(algorithm));
    arguments.attribute("layout", to_string_view(layout));
    if (!white_balance.empty())
        arguments.attribute("white_balance",
                            OIIO::TypeDesc(OIIO::TypeDesc::FLOAT,
                                           int(white_balance.size())),
                            white_balance.data());

    dst.geterror(true);
    const bool ok = OIIO::ImageBufAlgo::demosaic(dst, src, arguments, {},
                                                 nthreads);
    if (!ok || dst.has_error()) {
        std::string recorded = dst.geterror(true);
        if (recorded.empty())
            recorded = "OpenImageIO could not demosaic the image";
        error = rust::String::lossy(recorded);
        return false;
    }
    return true;
}

bool
imagebufalgo_normalize(ImageBuf& dst, const ImageBuf& src, float in_center,
                       float out_center, float scale, const ROI& roi,
                       int nthreads, rust::String& error)
{
    error = rust::String();
    if (refuse_empty_region(dst, src, roi, "normalize"))
        return false;
    // The kernel reads the source through an iterator of the destination's
    // type, so a pre-allocated destination of a different width walks the
    // source at the wrong stride.
    if (dst.initialized() && !dst.deep()
        && dst.spec().format != src.spec().format) {
        dst.errorfmt("normalize: the destination is allocated as {} and the "
                     "source is {}; use an empty destination or matching "
                     "formats",
                     dst.spec().format, src.spec().format);
        return false;
    }
    // The kernel writes r[0..2] unconditionally, ignoring the channel
    // clamp, and upstream refuses only a destination WIDER than the source
    // -- so a pre-allocated one- or two-channel destination is written past
    // each pixel and past the end of the allocation at the last one. The
    // channel counts must match exactly.
    if (dst.initialized() && !dst.deep()
        && dst.nchannels() != src.nchannels()) {
        dst.errorfmt("normalize: the destination is allocated with {} "
                     "channels and the source has {}; the kernel writes "
                     "three channels regardless, so use an empty destination "
                     "or matching counts",
                     dst.nchannels(), src.nchannels());
        return false;
    }
    // The 3/4-channel refusal is recorded on the SOURCE, not the
    // destination, so both must be drained to say why the call failed.
    src.geterror(true);
    if (OIIO::ImageBufAlgo::normalize(dst, src, in_center, out_center, scale,
                                      roi, nthreads))
        return true;
    std::string recorded = dst.geterror(true);
    if (recorded.empty())
        recorded = src.geterror(true);
    if (recorded.empty())
        recorded = "OpenImageIO could not normalize the image";
    error = rust::String::lossy(recorded);
    return false;
}

bool
imagebufalgo_fillholes_pushpull(ImageBuf& dst, const ImageBuf& src,
                                int nthreads)
{
    // The push-pull pyramid always processes the whole source — a caller's
    // region would be quietly ignored, so the shim does not take one. Its
    // internal paste/resize/over returns are discarded upstream, which turns
    // an allocation failure part way down into a silently black result under
    // a success return; the error state check catches what the return does
    // not, and the try/catch covers the pyramid's own float allocations
    // (roughly twice the image again) escaping through this noexcept shim.
    if (src.deep() || dst.deep()) {
        dst.errorfmt("fillholes_pushpull: deep images are not supported");
        return false;
    }
    if (refuse_phantom_channel(dst, src, "fillholes_pushpull", "source")
        || refuse_phantom_channel(dst, dst, "fillholes_pushpull",
                                  "destination"))
        return false;
    try {
        dst.geterror(true);
        const bool ok = OIIO::ImageBufAlgo::fillholes_pushpull(dst, src, {},
                                                               nthreads);
        if (!ok)
            return false;
        if (dst.has_error())
            return false;
        return true;
    } catch (const std::exception& exception) {
        const std::string recorded = exception.what();
        dst.errorfmt("fillholes_pushpull: {}",
                     recorded.empty() ? "the pyramid could not be allocated"
                                      : recorded.c_str());
        return false;
    }
}

bool
imagebufalgo_color_range_check(const ImageBuf& src,
                               rust::Slice<const float> low,
                               rust::Slice<const float> high,
                               RangeCheckCounts& counts, const ROI& roi,
                               int nthreads, rust::String& error)
{
    error = rust::String();
    // The kernel iterates flat pixels; a deep source has none, and this
    // measurement is never IBAprep'd against one.
    if (src.deep()) {
        error = rust::String::lossy(
            "color_range_check: deep images are not supported");
        return false;
    }
    // chend is clamped to the source but chbegin is not, so a channel range
    // starting past the last channel loops over nothing and reports every
    // counter as zero under a success return. Refuse it instead.
    if (roi.defined()
        && (roi.chbegin >= src.nchannels() || roi.chend <= roi.chbegin)) {
        error = rust::String::lossy(
            "color_range_check: the channel range names no channel of the "
            "source");
        return false;
    }
    OIIO::imagesize_t lowcount = 0, highcount = 0, inrange = 0;
    src.geterror(true);
    const bool ok = OIIO::ImageBufAlgo::color_range_check(
        src, &lowcount, &highcount, &inrange, to_cspan(low), to_cspan(high),
        roi, nthreads);
    if (!ok) {
        std::string recorded = src.geterror(true);
        if (recorded.empty())
            recorded = "OpenImageIO could not check the range";
        error = rust::String::lossy(recorded);
        return false;
    }
    counts.low      = lowcount;
    counts.high     = highcount;
    counts.in_range = inrange;
    return true;
}

bool
imagebufalgo_color_map(ImageBuf& dst, const ImageBuf& src, int srcchannel,
                       int nknots, int channels, rust::Slice<const float> knots,
                       const ROI& roi, int nthreads)
{
    if (src.deep()) {
        dst.errorfmt("color_map: deep images are not supported");
        return false;
    }
    // The room check upstream multiplies nknots * channels as int, so a pair
    // whose product overflows passes it and the interpolation reads the knot
    // span far out of bounds. Do the multiply wide and against the actual
    // slice length here.
    if (nknots < 2 || channels < 1) {
        dst.errorfmt("color_map: at least two knots and one channel are "
                     "needed, got {} and {}",
                     nknots, channels);
        return false;
    }
    const uint64_t needed = uint64_t(nknots) * uint64_t(channels);
    if (needed != uint64_t(knots.size())) {
        dst.errorfmt("color_map: {} knots of {} channels need {} values, got "
                     "{}",
                     nknots, channels, needed, knots.size());
        return false;
    }
    if (srcchannel < -1 || srcchannel >= src.nchannels()) {
        dst.errorfmt("color_map: source channel {} is not -1 (luminance) or "
                     "a channel of a {}-channel image",
                     srcchannel, src.nchannels());
        return false;
    }
    return OIIO::ImageBufAlgo::color_map(dst, src, srcchannel, nknots,
                                         channels, to_cspan(knots), roi,
                                         nthreads);
}

bool
imagebufalgo_color_map_named(ImageBuf& dst, const ImageBuf& src,
                             int srcchannel, rust::Str mapname, const ROI& roi,
                             int nthreads)
{
    if (src.deep()) {
        dst.errorfmt("color_map: deep images are not supported");
        return false;
    }
    if (srcchannel < -1 || srcchannel >= src.nchannels()) {
        dst.errorfmt("color_map: source channel {} is not -1 (luminance) or "
                     "a channel of a {}-channel image",
                     srcchannel, src.nchannels());
        return false;
    }
    return OIIO::ImageBufAlgo::color_map(dst, src, srcchannel,
                                         OIIO::string_view(mapname.data(),
                                                           mapname.size()),
                                         roi, nthreads);
}

bool
imagebufalgo_channel_sum(ImageBuf& dst, const ImageBuf& src,
                         rust::Slice<const float> weights, const ROI& roi,
                         int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "channel_sum"))
        return false;
    if (refuse_deep(dst, src, "channel_sum", "source"))
        return false;
    // OpenImageIO pads the weights to the DESTINATION's channel count, which
    // is one, and then indexes them across the SOURCE's channels. A shorter
    // slice than the source has channels is read past its end.
    if (std::ptrdiff_t(weights.size()) != std::ptrdiff_t(src.nchannels())) {
        dst.errorfmt("channel_sum: expected one weight per source channel, "
                     "got {} for {} channels",
                     weights.size(), src.nchannels());
        return false;
    }
    // The result is one channel. A pre-allocated destination with a different
    // count carries its own hazard: `channel_sum` clamps the ROI to the
    // source's channels (`imagebufalgo_pixelmath.cpp:530` on v3.1.14.1) but
    // pads the weights to the *destination's*
    // (`IBA_FIX_PERCHAN_LEN(weights, dst.nchannels(), ...)`, `:537`), while
    // the kernel indexes `weights[c]` across the source's range (`:513-514`).
    // A source wider than the destination reads past that padded buffer.
    if (dst.initialized() && !dst.deep() && dst.nchannels() != 1) {
        dst.errorfmt("channel_sum: the result has one channel and the "
                     "destination is allocated with {}; use an empty "
                     "destination",
                     dst.nchannels());
        return false;
    }
    ROI walked = roi;
    if (clip_reduction_to_destination(dst, src, walked, "channel_sum"))
        return false;
    return OIIO::ImageBufAlgo::channel_sum(dst, src, to_cspan(weights), walked,
                                           nthreads);
}

bool
imagebufalgo_channels(ImageBuf& dst, const ImageBuf& src, int nchannels,
                      rust::Slice<const int> channelorder,
                      rust::Slice<const float> channelvalues,
                      const rust::Vec<rust::String>& newchannelnames,
                      bool shuffle_channel_names, int nthreads)
{
    std::vector<std::string> names;
    names.reserve(newchannelnames.size());
    for (const rust::String& name : newchannelnames)
        names.emplace_back(name.data(), name.size());

    return OIIO::ImageBufAlgo::channels(
        dst, src, nchannels,
        OIIO::cspan<int>(channelorder.data(),
                         std::ptrdiff_t(channelorder.size())),
        to_cspan(channelvalues),
        OIIO::cspan<std::string>(names.data(), std::ptrdiff_t(names.size())),
        shuffle_channel_names, nthreads);
}

CompareSummary
imagebufalgo_compare(const ImageBuf& a, const ImageBuf& b, float failthresh,
                     float warnthresh, float failrelative, float warnrelative,
                     const ROI& roi, int nthreads, rust::String& error)
{
    CompareSummary refused {};
    if (a.deep() != b.deep()) {
        // CompareResults is a plain aggregate with no initialisers. When the
        // images disagree about deepness, compare sets only `error` and
        // returns, leaving every measurement indeterminate — so there is
        // nothing here worth handing back.
        error = rust::String::lossy(
            "compare: one image is deep and the other is not");
        return refused;
    }
    if (!a.initialized() || !b.initialized()) {
        error = rust::String::lossy("compare: both images must hold pixels");
        return refused;
    }

    a.geterror(true);
    const OIIO::ImageBufAlgo::CompareResults results
        = OIIO::ImageBufAlgo::compare(a, b, failthresh, warnthresh,
                                      failrelative, warnrelative, roi,
                                      nthreads);
    if (results.error && results.nfail == 0) {
        // `error` means "some values exceeded the fail threshold" on the
        // normal path and "the comparison did not happen" otherwise; nfail
        // tells the two apart.
        std::string message = a.geterror(true);
        if (message.empty())
            message = "OpenImageIO could not compare these images";
        error = rust::String::lossy(message);
        return refused;
    }
    CompareSummary summary;
    summary.mean_error                = results.meanerror;
    summary.root_mean_square_error    = results.rms_error;
    summary.peak_signal_to_noise_ratio = results.PSNR;
    summary.max_error                 = results.maxerror;
    summary.max_x                     = results.maxx;
    summary.max_y                     = results.maxy;
    summary.max_z                     = results.maxz;
    summary.max_channel               = results.maxc;
    summary.warnings                  = uint64_t(results.nwarn);
    summary.failures                  = uint64_t(results.nfail);
    summary.failed                    = results.error;
    return summary;
}

CompareSummary
imagebufalgo_compare_yee(const ImageBuf& a, const ImageBuf& b, float luminance,
                         float fov, const ROI& roi, int nthreads,
                         rust::String& error)
{
    CompareSummary refused {};
    if (a.deep() || b.deep()) {
        error = rust::String::lossy(
            "compare_yee: deep images are not supported");
        return refused;
    }
    if (!a.initialized() || !b.initialized()) {
        error = rust::String::lossy(
            "compare_yee: both images must hold pixels");
        return refused;
    }
    // The comparison allocates three float working copies shaped by the
    // region, and reads outside either image come back as zeroes — a region
    // past both images would "compare equal" over pixels neither has. An
    // undefined region takes OpenImageIO's own default, the union of both.
    const OIIO::ROI reach = roi_union(get_roi(a.spec()), get_roi(b.spec()));
    OIIO::ROI region      = roi;
    if (!region.defined()) {
        region = reach;
    } else if (region.xbegin < reach.xbegin || region.xend > reach.xend
               || region.ybegin < reach.ybegin || region.yend > reach.yend
               || region.zbegin < reach.zbegin || region.zend > reach.zend) {
        error = rust::String::lossy(
            "compare_yee: the region must lie inside the images");
        return refused;
    }
    // compare_Yee pastes the region into a depth-1 scratch, silently
    // dropping every slice past the first while scanning rows for all of
    // them, so a volumetric comparison would report equality it never
    // measured.
    if (region.zend - region.zbegin > 1) {
        error = rust::String::lossy(
            "compare_yee: two-dimensional images only; OpenImageIO's "
            "comparison drops every slice past the first");
        return refused;
    }

    OIIO::ImageBufAlgo::CompareResults results {};
    const int failures = OIIO::ImageBufAlgo::compare_Yee(a, b, results,
                                                         luminance, fov,
                                                         region, nthreads);
    CompareSummary summary {};
    summary.max_error = results.maxerror;
    // compare_Yee reports the worst pixel relative to the region's corner;
    // every other comparison here speaks image coordinates, so translate.
    summary.max_x    = results.maxx + region.xbegin;
    summary.max_y    = results.maxy + region.ybegin;
    summary.failures = uint64_t(results.nfail);
    summary.failed   = failures > 0;
    return summary;
}

bool
imagebufalgo_color_count(const ImageBuf& src, rust::Slice<uint64_t> count,
                         rust::Slice<const float> color,
                         rust::Slice<const float> eps, const ROI& roi,
                         int nthreads, rust::String& error)
{
    error = rust::String();
    if (src.deep()) {
        error = rust::String::lossy(
            "color_count: deep images are not supported");
        return false;
    }
    // Each worker counts into an OIIO_ALLOCA scratch of one long long per
    // color, and a stack overflow never throws; bound it well below any
    // real palette.
    constexpr size_t max_colors = 32768;
    if (count.empty() || count.size() > max_colors) {
        error = rust::String::lossy(
            "color_count: between 1 and 32768 colors, which is the bound on "
            "OpenImageIO's per-thread stack scratch");
        return false;
    }
    if (color.size() < count.size() * size_t(src.nchannels())) {
        // OpenImageIO checks this too, but by recording an error on `src`;
        // saying it here keeps the source's error state untouched.
        error = rust::String::lossy(
            "color_count: the color array must hold one value per channel "
            "for every counted color");
        return false;
    }

    src.geterror(true);
    static_assert(sizeof(OIIO::imagesize_t) == sizeof(uint64_t),
                  "imagesize_t is the counts' type");
    // Iterating a region beyond the data window would count the zeroes the
    // iterator serves for pixels that do not exist.
    const ROI bounded = bounded_to_source(src, roi);
    const bool ok
        = OIIO::ImageBufAlgo::color_count(src,
                                          (OIIO::imagesize_t*)count.data(),
                                          int(count.size()), to_cspan(color),
                                          to_cspan(eps), bounded, nthreads);
    if (!ok) {
        std::string message = src.geterror(true);
        if (message.empty())
            message = "OpenImageIO could not count the colors";
        error = rust::String::lossy(message);
    }
    return ok;
}

bool
imagebufalgo_circular_shift(ImageBuf& dst, const ImageBuf& src, int xshift,
                            int yshift, int zshift, const ROI& roi,
                            int nthreads, rust::String& error)
{
    error = rust::String();
    if (src.deep()) {
        error = rust::String::lossy(
            "circular_shift: deep images are not supported");
        return false;
    }
    // The shift is a bijection of the region onto a destination the same
    // shape, so a fresh destination is fully written; a pre-allocated one
    // that outsizes the region would keep uninitialized pixels wherever the
    // wrapped writes never land.
    if (dst.initialized()) {
        error = rust::String::lossy(
            "circular_shift: use an empty destination; the result is shaped "
            "by the region");
        return false;
    }

    dst.geterror(true);
    const bool ok = OIIO::ImageBufAlgo::circular_shift(dst, src, xshift,
                                                       yshift, zshift, roi,
                                                       nthreads);
    if (!ok || dst.has_error()) {
        std::string recorded = dst.geterror(true);
        if (recorded.empty())
            recorded = "OpenImageIO could not shift the image";
        error = rust::String::lossy(recorded);
        return false;
    }
    return true;
}

bool
imagebufalgo_fill_vertical(ImageBuf& dst, rust::Slice<const float> top,
                           rust::Slice<const float> bottom, const ROI& roi,
                           int nthreads)
{
    return OIIO::ImageBufAlgo::fill(dst, to_cspan(top), to_cspan(bottom), roi,
                                    nthreads);
}

bool
imagebufalgo_fill_corners(ImageBuf& dst, rust::Slice<const float> topleft,
                          rust::Slice<const float> topright,
                          rust::Slice<const float> bottomleft,
                          rust::Slice<const float> bottomright, const ROI& roi,
                          int nthreads)
{
    return OIIO::ImageBufAlgo::fill(dst, to_cspan(topleft), to_cspan(topright),
                                    to_cspan(bottomleft),
                                    to_cspan(bottomright), roi, nthreads);
}

bool
imagebufalgo_checker(ImageBuf& dst, int width, int height, int depth,
                     rust::Slice<const float> color1,
                     rust::Slice<const float> color2, int xoffset, int yoffset,
                     int zoffset, const ROI& roi, int nthreads)
{
    if (width < 1 || height < 1 || depth < 1) {
        // These divide the coordinate, and nothing upstream checks them.
        dst.errorfmt("checker: every square dimension must be at least 1, got "
                     "{}x{}x{}",
                     width, height, depth);
        return false;
    }
    return OIIO::ImageBufAlgo::checker(dst, width, height, depth,
                                       to_cspan(color1), to_cspan(color2),
                                       xoffset, yoffset, zoffset, roi,
                                       nthreads);
}

bool
imagebufalgo_noise(ImageBuf& dst, const rust::Str noisetype, float a, float b,
                   bool mono, int seed, const ROI& roi, int nthreads)
{
    return OIIO::ImageBufAlgo::noise(dst, to_string_view(noisetype), a, b, mono,
                                     seed, roi, nthreads);
}

bool
imagebufalgo_render_point(ImageBuf& dst, int x, int y,
                          rust::Slice<const float> color, const ROI& roi,
                          int nthreads)
{
    return OIIO::ImageBufAlgo::render_point(dst, x, y, to_cspan(color), roi,
                                           nthreads);
}

bool
imagebufalgo_render_line(ImageBuf& dst, int x1, int y1, int x2, int y2,
                         rust::Slice<const float> color, bool skip_first_point,
                         const ROI& roi, int nthreads)
{
    return OIIO::ImageBufAlgo::render_line(dst, x1, y1, x2, y2, to_cspan(color),
                                           skip_first_point, roi, nthreads);
}

bool
imagebufalgo_render_box(ImageBuf& dst, int x1, int y1, int x2, int y2,
                        rust::Slice<const float> color, bool fill,
                        const ROI& roi, int nthreads)
{
    if (fill && (x2 < x1 || y2 < y1)) {
        // The filled path intersects an empty region and draws nothing, while
        // reporting success. The outline path accepts either corner order, so
        // only this one needs saying.
        dst.errorfmt("render_box: a filled box needs its first corner above "
                     "and left of its second, got {},{} to {},{}",
                     x1, y1, x2, y2);
        return false;
    }
    return OIIO::ImageBufAlgo::render_box(dst, x1, y1, x2, y2, to_cspan(color),
                                          fill, roi, nthreads);
}

namespace {

// Every glyph failing to rasterise leaves the measured box at its initial
// xbegin = ybegin = INT_MAX, xend = yend = INT_MIN. render_text builds an
// ImageSpec from that without clamping, and the width underflows.
bool
text_renders_something(const rust::Str text)
{
    for (std::size_t i = 0; i < text.size(); ++i) {
        const char c = text.data()[i];
        if (c != '\n' && c != '\r' && c != '\0')
            return true;
    }
    return false;
}

}  // namespace

bool
imagebufalgo_render_text(ImageBuf& dst, int x, int y, const rust::Str text,
                         int fontsize, const rust::Str fontname,
                         rust::Slice<const float> color, int alignx, int aligny,
                         int shadow, const ROI& roi, int nthreads)
{
    if (!text_renders_something(text)) {
        dst.errorfmt("render_text: there is nothing to draw; OpenImageIO "
                     "measures an inverted box for text with no glyphs and "
                     "builds an image from it");
        return false;
    }
    if (fontsize < 1) {
        dst.errorfmt("render_text: the font size must be at least 1, got {}",
                     fontsize);
        return false;
    }
    return OIIO::ImageBufAlgo::render_text(
        dst, x, y, to_string_view(text), fontsize, to_string_view(fontname),
        to_cspan(color), OIIO::ImageBufAlgo::TextAlignX(alignx),
        OIIO::ImageBufAlgo::TextAlignY(aligny), shadow, roi, nthreads);
}

ROI
imagebufalgo_text_size(const rust::Str text, int fontsize,
                       const rust::Str fontname)
{
    if (!text_renders_something(text) || fontsize < 1)
        return ROI();
    ROI measured = OIIO::ImageBufAlgo::text_size(to_string_view(text), fontsize,
                                                 to_string_view(fontname));
    if (!measured.defined())
        return measured;
    // text_size measures x and y and leaves the rest of the region at its
    // default, so z and the channels come back as empty 0..0 ranges. Text is
    // two-dimensional and single-channel; render_text applies exactly this
    // fixup to the same measurement before using it.
    measured.zbegin  = 0;
    measured.zend    = 1;
    measured.chbegin = 0;
    measured.chend   = 1;
    return measured;
}

namespace {

// The pixels a deep operation will walk, worked out the way IBAprep works
// them out (imagebufalgo.cpp:125-180 at v3.2.3.0): an allocated destination's
// window, cut to the region if there is one, and otherwise the region or the
// union of the inputs, which is what an empty destination is allocated to. A
// single-input operation passes its input twice.
ROI
deep_region(const ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
            const ROI& roi)
{
    if (dst.initialized())
        return roi.defined() ? OIIO::roi_intersection(roi, dst.roi())
                             : dst.roi();
    return roi.defined() ? roi : OIIO::roi_union(a.roi(), b.roi());
}

// Visit every pixel of a region until `visit` returns true, and say whether
// it did.
template<typename Visit>
bool
any_pixel(const ROI& region, Visit&& visit)
{
    for (int z = region.zbegin; z < region.zend; ++z)
        for (int y = region.ybegin; y < region.yend; ++y)
            for (int x = region.xbegin; x < region.xend; ++x)
                if (visit(x, y, z))
                    return true;
    return false;
}

bool
refuse_unallocated_deep(ImageBuf& dst, const ImageBuf& image,
                        const char* operation, const char* which)
{
    std::string allocation;
    if (deep_guard::materialise(image.deepdata(), allocation))
        return false;
    dst.errorfmt("{}: the {}'s deep samples could not be allocated: {}",
                 operation, which, allocation);
    return true;
}

}  // namespace

// The guards below walk pixels and build per-pixel tables, which can throw
// std::bad_alloc; these functions are called through cxx without a Result, so
// an exception leaving them would end the process.
template<typename Guarded>
bool
reporting_exceptions(ImageBuf& dst, const char* operation, Guarded&& guarded)
{
    try {
        return guarded();
    } catch (const std::exception& exception) {
        dst.errorfmt("{}: {}", operation, exception.what());
        return false;
    }
}

static bool
flatten_guarded(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "flatten"))
        return false;
    if (dst.initialized() && dst.nchannels() > src.nchannels()) {
        // The kernel allocates its accumulator with src.nchannels() floats and
        // then writes up to roi.chend, which IBAprep clamps only to the larger
        // of the two buffers. A wider destination reads stack past the end of
        // that allocation.
        dst.errorfmt("flatten: the destination has {} channels and the source "
                     "has {}; OpenImageIO reads past its own accumulator when "
                     "the destination is wider",
                     dst.nchannels(), src.nchannels());
        return false;
    }
    if (refuse_unread_deep(dst, src, "flatten", "source"))
        return false;
    if (src.deep()) {
        // flatten composites each pixel's samples in storage order, stops at
        // the first opaque one (imagebufalgo_deep.cpp:58-61), and rescales the
        // accumulated Z and Zback by the accumulated alpha before adding each
        // sample's own (:66), so a pixel out of depth order comes out with the
        // wrong colour and the wrong depth. OpenImageIO's own comment says it
        // assumes sorted samples (:26). The one unsorted pixel whose answer
        // does not depend on the order is a wholly transparent one flattened
        // without its depth channels, and that is left alone.
        const OIIO::DeepData& deep = *src.deepdata();
        const int first = roi.defined() ? std::max(roi.chbegin, 0) : 0;
        // IBAprep clamps the range to an allocated destination's channels
        // (imagebufalgo.cpp:125-131), so a narrower one never receives Z.
        int last = roi.defined() ? std::min(roi.chend, src.nchannels())
                                 : src.nchannels();
        if (dst.initialized())
            last = std::min(last, dst.nchannels());
        const auto requested = [&](int c) { return c >= first && c < last; };
        const bool depth_requested = requested(deep.Z_channel())
                                     || requested(deep.Zback_channel());
        const int alphas[] = { deep.AR_channel(), deep.AG_channel(),
                               deep.AB_channel() };
        const ROI region = deep_region(dst, src, src, roi);
        int at_x = 0, at_y = 0;
        const bool unsorted = any_pixel(
            OIIO::roi_intersection(region, src.roi()),
            [&](int x, int y, int z) {
                const int pixel = src.pixelindex(x, y, z, true);
                if (pixel < 0 || deep_guard::is_sorted(deep, deep, pixel))
                    return false;
                at_x = x;
                at_y = y;
                if (depth_requested)
                    return true;
                for (int s = 0, n = deep.samples(pixel); s < n; ++s)
                    for (int alpha : alphas)
                        if (!(deep.deep_value(pixel, alpha, s) == 0.0f))
                            return true;
                return false;
            });
        if (unsorted) {
            dst.errorfmt("flatten: the samples at {},{} are not sorted by "
                         "depth, and flattening composites them in the order "
                         "they are stored; sort them first with "
                         "ImageBuf::sort_deep_samples",
                         at_x, at_y);
            return false;
        }
    }
    return OIIO::ImageBufAlgo::flatten(dst, src, roi, nthreads);
}

bool
imagebufalgo_flatten(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                     int nthreads)
{
    return reporting_exceptions(dst, "flatten", [&] {
        return flatten_guarded(dst, src, roi, nthreads);
    });
}

bool
imagebufalgo_deepen(ImageBuf& dst, const ImageBuf& src, float zvalue,
                    const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "deepen"))
        return false;
    if (dst.initialized()) {
        // Only an uninitialized destination gets the deep, float specification
        // deepen builds. Into a pre-allocated one, writes to channels it does
        // not have are dropped without a word.
        dst.errorfmt("deepen: the destination must be empty, so it can take "
                     "the deep specification this builds");
        return false;
    }
    return OIIO::ImageBufAlgo::deepen(dst, src, zvalue, roi, nthreads);
}


// With no explicit region and an empty destination, IBAprep sizes the
// destination to the union of the two inputs, the same shape
// refuse_distant_pair bounds for the flat two-input operations. For deep
// images the allocation succeeds and the walk over it runs for minutes.
static bool
refuse_distant_deep_pair(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                         const ROI& roi, const char* operation)
{
    return !roi.defined() && !dst.initialized()
           && refuse_distant_pair(dst, a, b, operation);
}

static bool
deep_merge_guarded(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                   bool occlusion_cull, const ROI& roi, int nthreads)
{
    if (require_deep(dst, a, "deep_merge", "first image")
        || require_deep(dst, b, "deep_merge", "second image")
        || refuse_flat_destination(dst, "deep_merge")
        || refuse_empty_region(dst, a, roi, "deep_merge")
        || refuse_distant_deep_pair(dst, a, b, roi, "deep_merge"))
        return false;

    // Images whose channels differ are refused by IBAprep, which requires the
    // destination's names to equal both inputs' (imagebufalgo.cpp:339-360), so
    // the checks below only look at images it will accept, and read every
    // pixel through the first image's channel table.
    if (a.nchannels() == b.nchannels()) {
        const OIIO::DeepData& layout = *a.deepdata();
        const OIIO::DeepData& adeep  = *a.deepdata();
        const OIIO::DeepData& bdeep  = *b.deepdata();
        const std::vector<deep_guard::AlphaPairing> pairs
            = deep_guard::mispaired_alphas(layout);
        std::string conflict;
        bool unsorted = false;
        int at_x = 0, at_y = 0;
        // Only a pixel one of the images covers can hold samples, so the
        // walk covers each image's window rather than their bounding box.
        const ROI region = deep_region(dst, a, b, roi);
        const auto visit = [&](int x, int y, int z) {
            const int apixel   = a.pixelindex(x, y, z, true);
            const int bpixel   = b.pixelindex(x, y, z, true);
            const int asamples = adeep.samples(apixel);
            const int bsamples = bdeep.samples(bpixel);
            at_x = x;
            at_y = y;
            if (asamples > 0 && bsamples > 0) {
                // Both hold samples, so merge_deep_pixels splits and merges
                // them, scaling each colour by the alpha DeepData::init paired
                // it with. See deep_guard::mispaired_alphas.
                conflict = deep_guard::merge_layer_alpha_conflict(
                    layout, pairs, adeep, apixel, bdeep, bpixel);
                return !conflict.empty();
            }
            // Only one holds samples. merge_deep_pixels then returns before
            // its sort (deepdata.cpp:1167-1174), and the occlusion cull that
            // follows (imagebufalgo_deep.cpp:352-353) stops at the first
            // opaque sample in storage order.
            if (occlusion_cull && (asamples > 0 || bsamples > 0)) {
                unsorted = asamples > 0
                               ? deep_guard::occlusion_cull_depends_on_order(
                                     layout, adeep, apixel)
                               : deep_guard::occlusion_cull_depends_on_order(
                                     layout, bdeep, bpixel);
                return unsorted;
            }
            return false;
        };
        (void)(any_pixel(OIIO::roi_intersection(region, a.roi()), visit)
               || any_pixel(OIIO::roi_intersection(region, b.roi()),
                            [&](int x, int y, int z) {
                                return a.pixelindex(x, y, z, true) < 0
                                       && visit(x, y, z);
                            }));
        if (!conflict.empty()) {
            dst.errorfmt("deep_merge: at {},{}: {}", at_x, at_y, conflict);
            return false;
        }
        if (unsorted) {
            dst.errorfmt("deep_merge: the samples at {},{} are not sorted by "
                         "depth, and the occlusion cull keeps different ones "
                         "depending on their order; sort them first with "
                         "ImageBuf::sort_deep_samples, or merge without "
                         "culling",
                         at_x, at_y);
            return false;
        }
    }

    // The second image's pixels reach copy_deep_pixel and copy_deep_sample.
    // See deep_guard::materialise. The first is copied with copy_deep, which
    // reads through deep_value (imagebufalgo_copy.cpp:206-215) and already
    // reads missing storage as zeros, so it is left as it is.
    if (refuse_unallocated_deep(dst, b, "deep_merge", "second image"))
        return false;
    return OIIO::ImageBufAlgo::deep_merge(dst, a, b, occlusion_cull, roi,
                                          nthreads);
}

static bool
deep_holdout_guarded(ImageBuf& dst, const ImageBuf& src,
                     const ImageBuf& holdout, const ROI& roi, int nthreads)
{
    if (require_deep(dst, src, "deep_holdout", "source")
        || require_deep(dst, holdout, "deep_holdout", "holdout")
        || refuse_flat_destination(dst, "deep_holdout")
        || refuse_unread_deep(dst, dst, "deep_holdout", "destination")
        || refuse_empty_region(dst, src, roi, "deep_holdout")
        || refuse_distant_deep_pair(dst, src, holdout, roi, "deep_holdout"))
        return false;

    const auto empty = [](const ROI& r) {
        return r.xend <= r.xbegin || r.yend <= r.ybegin || r.zend <= r.zbegin;
    };
    const ROI region = deep_region(dst, src, holdout, roi);

    // deep_holdout copies whole source pixels with copy_deep_pixel, which
    // refuses a destination with another channel count before writing
    // anything (deepdata.cpp:922-926). 3.2 then returns false with no message
    // (imagebufalgo_deep.cpp:413-415); 3.1 ignores the failure and returns an
    // image with no samples. A destination that misses the source entirely
    // has no pixel copied and is left alone, as OpenImageIO leaves it.
    if (dst.initialized() && dst.nchannels() != src.nchannels()
        && !empty(OIIO::roi_intersection(region, src.roi()))) {
        dst.errorfmt("deep_holdout: the destination is allocated with {} "
                     "channels and the source has {}; deep_holdout copies "
                     "whole source pixels, so pass an empty destination or "
                     "one with the source's channels",
                     dst.nchannels(), src.nchannels());
        return false;
    }

    // Every source pixel the holdout covers is truncated in storage order
    // and split at the holdout's opaque frontier, by the destination's
    // channel table, which is the source's when the destination is empty.
    {
        const OIIO::DeepData& layout = dst.initialized()
                                           ? *dst.deepdata()
                                           : *src.deepdata();
        const OIIO::DeepData& sdeep  = *src.deepdata();
        const OIIO::DeepData& hdeep  = *holdout.deepdata();
        const std::vector<deep_guard::AlphaPairing> pairs
            = deep_guard::mispaired_alphas(layout);
        const char* unsorted   = nullptr;
        std::string conflict;
        int at_x = 0, at_y = 0;
        any_pixel(OIIO::roi_intersection(OIIO::roi_intersection(region,
                                                                src.roi()),
                                         holdout.roi()),
                  [&](int x, int y, int z) {
            const int spixel = src.pixelindex(x, y, z, true);
            const int hpixel = holdout.pixelindex(x, y, z, true);
            if (spixel < 0 || hpixel < 0)
                return false;
            at_x = x;
            at_y = y;
            // The frontier is the holdout's opaque_z, which stops at the
            // first opaque sample in storage order.
            if (deep_guard::opaque_z_depends_on_order(hdeep, hpixel)) {
                unsorted = "holdout";
                return true;
            }
            const float frontier = hdeep.opaque_z(hpixel);
            if (deep_guard::holdout_depends_on_order(layout, sdeep, spixel,
                                                     frontier)) {
                unsorted = "source";
                return true;
            }
            conflict = deep_guard::layer_alpha_conflict(
                layout, pairs, sdeep, spixel,
                deep_guard::Touched::spanning_depth, frontier);
            return !conflict.empty();
        });
        if (unsorted) {
            dst.errorfmt("deep_holdout: the {}'s samples at {},{} are not "
                         "sorted by depth, and holding out depends on their "
                         "order; sort them first with "
                         "ImageBuf::sort_deep_samples",
                         unsorted, at_x, at_y);
            return false;
        }
        if (!conflict.empty()) {
            dst.errorfmt("deep_holdout: at {},{}: {}", at_x, at_y, conflict);
            return false;
        }
    }

    // The source's pixels reach copy_deep_pixel. See
    // deep_guard::materialise. The holdout is only read through opaque_z and
    // deep_value, which already read missing storage as zeros.
    if (refuse_unallocated_deep(dst, src, "deep_holdout", "source"))
        return false;

    // The holdout's other channels are not read, and the crate documents it
    // as free to have a layout of its own. But IBAprep gives an empty
    // destination as many channels as the widest input
    // (imagebufalgo.cpp:194-198), and a destination wider than the source
    // fails every copy_deep_pixel above. So an empty destination is sized
    // here as IBAprep would size it from the source alone: the same region
    // and full window (:160-180), the source's specification, float when the
    // two inputs' formats differ (:236-238), no tiles (:245-247), and no
    // stale hash of the source's pixels (:280-287). IBAprep then keeps it as
    // it is.
    if (!dst.initialized() && holdout.nchannels() > src.nchannels()) {
        ROI full = roi.defined() ? src.roi_full()
                                 : OIIO::roi_union(src.roi_full(),
                                                   holdout.roi_full());
        ImageSpec spec = src.spec();
        if (src.spec().format != holdout.spec().format)
            spec.set_format(OIIO::TypeDesc::FLOAT);
        spec.tile_width  = 0;
        spec.tile_height = 0;
        spec.tile_depth  = 0;
        OIIO::set_roi(spec, region);
        OIIO::set_roi_full(spec, full);
        spec.erase_attribute("oiio:SHA-1");
        std::string description = spec.get_string_attribute(
            "ImageDescription");
        if (description.size()) {
            OIIO::Strutil::excise_string_after_head(description,
                                                    "oiio:SHA-1=");
            spec.attribute("ImageDescription", description);
        }
        dst.reset(spec);
    }

    if (!OIIO::ImageBufAlgo::deep_holdout(dst, src, holdout, roi, nthreads))
        return false;

    // A sample whose Z is exactly the frontier and whose Zback lies past it
    // is wholly behind the holdout. The first discard pass keeps it, since it
    // tests Z > frontier (imagebufalgo_deep.cpp:423-428), and the pass that
    // tests Zback runs only when the split found something to split
    // (:430-437). This runs that second pass on every pixel deep_holdout
    // wrote. Where it already ran it changes nothing, and without a Zback
    // channel Zback_channel() is Z, so it repeats the first pass. Pixels the
    // source does not cover are skipped, as deep_holdout skips them.
    OIIO::DeepData& ddeep       = *dst.deepdata();
    const OIIO::DeepData& hdeep = *holdout.deepdata();
    const int zback       = ddeep.Zback_channel();
    const ROI written = roi.defined() ? OIIO::roi_intersection(roi, dst.roi())
                                      : dst.roi();
    any_pixel(OIIO::roi_intersection(OIIO::roi_intersection(written,
                                                            src.roi()),
                                     holdout.roi()),
              [&](int x, int y, int z) {
                  const int dpixel = dst.pixelindex(x, y, z, true);
                  const int hpixel = holdout.pixelindex(x, y, z, true);
                  if (src.pixelindex(x, y, z, true) < 0 || dpixel < 0
                      || hpixel < 0)
                      return false;
                  const float frontier = hdeep.opaque_z(hpixel);
                  for (int s = 0, n = ddeep.samples(dpixel); s < n; ++s) {
                      if (ddeep.deep_value(dpixel, zback, s) > frontier) {
                          ddeep.set_samples(dpixel, s);
                          break;
                      }
                  }
                  return false;
              });
    return true;
}

bool
imagebufalgo_deep_merge(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                        bool occlusion_cull, const ROI& roi, int nthreads)
{
    return reporting_exceptions(dst, "deep_merge", [&] {
        return deep_merge_guarded(dst, a, b, occlusion_cull, roi, nthreads);
    });
}

bool
imagebufalgo_deep_holdout(ImageBuf& dst, const ImageBuf& src,
                          const ImageBuf& holdout, const ROI& roi, int nthreads)
{
    return reporting_exceptions(dst, "deep_holdout", [&] {
        return deep_holdout_guarded(dst, src, holdout, roi, nthreads);
    });
}

// The binomial branch of make_kernel sizes its tap arrays from the raw float
// extent and then indexes them over the odd-rounded image size. In
// `imagebufalgo.cpp` the size is `w = std::max(1, (int)ceilf(width)) | 1`,
// while the taps are `OIIO_ALLOCA(float, width)` filled by `i < width`, and
// the consuming loop reads `wfilter[p.x() - spec.x]` for `p.x() - spec.x` in
// `[0, w)`. For an even width the last tap is read past the end of the
// allocation; for a fractional one the fill itself writes past it.
//
// This is not cosmetic. Across six runs of `make_kernel("binomial", 4, 4)`
// here, three returned a kernel of NaN, one was numerically zero, and two
// were correct, because the value read is whatever the stack held. A NaN
// kernel poisons every pixel of whatever it convolves, and the caller is
// given no error.
//
// Odd integer extents are the case where the allocation and the loop agree,
// so they are the case this accepts.
// The one extent shape where the allocation and the consuming loop agree.
static bool
binomial_extent_is_safe(float extent)
{
    return extent >= 1.0f && extent == std::floor(extent)
           && std::fmod(extent, 2.0f) == 1.0f;
}

static bool
is_binomial(const rust::Str name)
{
    return OIIO::Strutil::iequals(to_string_view(name), "binomial");
}

static bool
refuse_unsafe_binomial_kernel(ImageBuf& dst, const rust::Str name, float width,
                              float height)
{
    // Gated inside the helper rather than at the call site, which is safe here
    // for the reason it is not safe for refuse_wide_destination: this one has a
    // single caller and upstream PR #5653 fixes the only kernel it protects. See
    // ffi_version.h.
    if (detail::library_handles_even_binomial_kernels())
        return false;
    if (!is_binomial(name)
        || (binomial_extent_is_safe(width) && binomial_extent_is_safe(height)))
        return false;
    dst.errorfmt(
        "make_kernel: a binomial kernel needs odd whole width and height, "
        "and was asked for {} by {}; OpenImageIO sizes the taps from the "
        "extent given and then indexes them over the next odd size, so an "
        "even or fractional one reads past its own allocation and can return "
        "a kernel of NaN",
        width, height);
    return true;
}

// The binomial taps, their products and the normalising sum are all float
// (imagebufalgo.cpp:921-927, :977-984 and :999-1005 at v3.2.3.0). The taps of
// an n by m binomial sum to 2^(n+m-2). Past 2^128 the float sum overflows,
// and normalising divides by infinity and returns zeros, or NaN where a tap
// overflowed too; at exactly 2^128 it depends on the order of the additions.
// A single axis of 133 taps or more has an infinite centre tap, C(132,66)
// being past FLT_MAX, normalised or not. Nothing reports any of it.
//
// So each extent is bounded before the call, which on 3.1 also bounds the
// OIIO_ALLOCA(float, width) its binomial branch makes on the caller's stack
// (imagebufalgo.cpp:906 at v3.1.12.0), and the kernel is checked after it: no
// tap may be non-finite, and a normalised one must sum to one. Checking the
// result rather than bounding the exponent settles the 2^128 cases as the
// library computed them, and leaves every finite unnormalised kernel alone.
constexpr float kLargestFiniteBinomialExtent = 131.0f;

static bool
refuse_overflowing_binomial_extent(ImageBuf& dst, const rust::Str name,
                                   float width, float height)
{
    // The positive comparison also refuses NaN, which upstream would turn
    // into an int without a defined result.
    if (!is_binomial(name)
        || (width <= kLargestFiniteBinomialExtent
            && height <= kLargestFiniteBinomialExtent))
        return false;
    dst.errorfmt(
        "make_kernel: a binomial kernel of {} by {} has more than {} taps "
        "on an axis, and its centre tap is beyond the range of float, so "
        "OpenImageIO would return infinities or NaN. Use {} or less, or a "
        "gaussian kernel for a wider blur",
        width, height, int(kLargestFiniteBinomialExtent),
        int(kLargestFiniteBinomialExtent));
    return true;
}

static bool
refuse_overflowed_binomial_kernel(ImageBuf& dst, const rust::Str name,
                                  float width, float height, bool normalize)
{
    if (!is_binomial(name))
        return false;
    bool finite = true;
    double sum  = 0.0;
    for (ImageBuf::ConstIterator<float> tap(dst); !tap.done(); ++tap) {
        finite = finite && std::isfinite(tap[0]);
        sum += tap[0];
    }
    if (finite && (!normalize || (sum >= 0.5 && sum <= 2.0)))
        return false;
    dst.clear();
    dst.errorfmt(
        "make_kernel: a binomial kernel of {} by {} has taps, or a tap sum, "
        "beyond the range of float, which OpenImageIO computes them in, so it "
        "{}. Use smaller extents, or a gaussian kernel for a wider blur",
        width, height,
        finite ? "normalises the kernel to zeros"
               : "returns infinite or NaN taps");
    return true;
}

bool
imagebufalgo_make_kernel(ImageBuf& dst, const rust::Str name, float width,
                         float height, float depth, bool normalize)
{
    if (refuse_unsafe_binomial_kernel(dst, name, width, height)
        || refuse_overflowing_binomial_extent(dst, name, width, height))
        return false;

    dst = OIIO::ImageBufAlgo::make_kernel(to_string_view(name), width, height,
                                          depth, normalize);
    // An unrecognised filter name still yields a box kernel, with the
    // complaint left on the buffer. Convolving with a silent substitute would
    // be worse than reporting it.
    if (dst.has_error())
        return false;
    return !refuse_overflowed_binomial_kernel(dst, name, width, height,
                                              normalize);
}

bool
imagebufalgo_convolve(ImageBuf& dst, const ImageBuf& src,
                      const ImageBuf& kernel, bool normalize, const ROI& roi,
                      int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "convolve"))
        return false;
    if (!kernel.initialized() || kernel.roi().npixels() == 0
        || kernel.nchannels() < 1) {
        // Otherwise the kernel sum stays zero, normalising divides by it, and
        // every pixel comes back NaN with the call reporting success.
        dst.errorfmt("convolve: the kernel is empty");
        return false;
    }
    // The kernel is a third image, so IBAprep never sees it.
    if (refuse_deep(dst, kernel, "convolve", "kernel"))
        return false;
    if (normalize) {
        // convolve_ normalises by 1/sum, summing channel 0 of every kernel
        // pixel in float in this order (imagebufalgo.cpp:850-856 at
        // v3.2.3.0). A sum of zero makes every pixel infinite or NaN, and a
        // sum past FLT_MAX makes every pixel zero, both under a success. The
        // same sum, in the same order, says which it would be.
        float sum = 0.0f;
        for (ImageBuf::ConstIterator<float> tap(kernel); !tap.done(); ++tap)
            sum += tap[0];
        const float scale = 1.0f / sum;
        if (!std::isfinite(scale) || scale == 0.0f) {
            dst.errorfmt(
                "convolve: the kernel's taps sum to {} in float, which "
                "normalising cannot divide by; OpenImageIO would return {}. "
                "Convolve without normalising, or with a kernel whose taps "
                "sum to a finite value other than zero",
                sum, scale == 0.0f ? "zeros" : "infinities or NaN");
            return false;
        }
    }
    return OIIO::ImageBufAlgo::convolve(dst, src, kernel, normalize, roi,
                                        nthreads);
}

bool
imagebufalgo_laplacian(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                       int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "laplacian"))
        return false;
    return OIIO::ImageBufAlgo::laplacian(dst, src, roi, nthreads);
}

// median_filter_impl keeps one window of floats per channel on the stack,
// OIIO_ALLOCA(float, width * height) for each of R's channels
// (imagebufalgo.cpp:1155-1158 at v3.2.3.0), on whichever thread runs the
// chunk: a pool thread, or the caller's own for a small image. A large window
// overflows that stack, which ends the process, and width * height itself
// overflows int above 46340. The thread pool takes the platform's default
// stack: 512 KB on macOS, 1 MB on Windows, 8 MB on most Linux systems. The
// windows are kept to half the smallest of those, 65536 floats (256 KB)
// across the channels, leaving the other half for the frames beneath: 256x256
// for one channel, 128x128 for four. dilate and erode keep one value per
// channel whatever the window, so they need no bound.
constexpr double kMedianStackFloats = 65536.0;

static bool
refuse_median_window_on_the_stack(ImageBuf& dst, const ImageBuf& src,
                                  double width, double height,
                                  const char* operation)
{
    // R is the destination, which IBAprep sizes from the source when it is
    // empty and which may be wider when it is not.
    const double channels = std::max({ 1, src.nchannels(),
                                       dst.initialized() ? dst.nchannels()
                                                         : 0 });
    if (width * height * channels <= kMedianStackFloats)
        return false;
    dst.errorfmt(
        "{}: a {} by {} median window over {} channels is {} floats, which "
        "OpenImageIO keeps on the thread's stack and would overflow it; the "
        "largest it takes here is {} floats. Use a smaller window, or "
        "median-filter fewer channels at a time",
        operation, width, height, channels, width * height * channels,
        kMedianStackFloats);
    return true;
}

bool
imagebufalgo_unsharp_mask(ImageBuf& dst, const ImageBuf& src,
                          const rust::Str kernel, float width, float contrast,
                          float threshold, const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "unsharp_mask"))
        return false;
    if (refuse_narrow_destination(dst, src, "unsharp_mask"))
        return false;
    // unsharp_mask builds its blur kernel by calling make_kernel with the
    // name and width given: `make_kernel(kernel, 1, width)` above a width of
    // three, `make_kernel(kernel, width, width)` at or below it. Either way
    // the width reaches the binomial branch as an extent, so the same
    // allocation defect applies and the same rule has to hold here.
    if (is_binomial(kernel) && !binomial_extent_is_safe(width)
        && !detail::library_handles_even_binomial_kernels()) {
        dst.errorfmt(
            "unsharp_mask: a binomial kernel needs an odd whole width, and "
            "was asked for {}; OpenImageIO sizes the taps from the width "
            "given and then indexes them over the next odd size, so an even "
            "or fractional one reads past its own allocation and can blur "
            "with a kernel of NaN",
            width);
        return false;
    }
    // Above a width of three the blur is a normalised 1 x width binomial,
    // whose taps sum to 2^(n-1) for n odd-rounded taps: from 129 the float
    // sum overflows or rounds to its edge, depending on the order of the
    // additions. Normalising an overflowed sum leaves zeros or NaN, the blur
    // is NaN, every difference fails unsharp_impl's threshold test, and the
    // image comes back unsharpened under a success. 127 is the widest whose
    // sum is certain to fit. The positive comparison refuses NaN too.
    if (is_binomial(kernel) && !(width <= 127.0f)) {
        dst.errorfmt(
            "unsharp_mask: a binomial blur of width {} has a tap sum beyond "
            "the range of float, so OpenImageIO would blur with a kernel of "
            "zeros or NaN and return the image unsharpened. Use a width of "
            "127 or less, or a gaussian blur",
            width);
        return false;
    }
    // The median branch runs median_filter(Blurry, src, ceilf(width), 0)
    // (imagebufalgo.cpp:1057 at v3.2.3.0). A window one pixel wide is not the
    // pixel itself there: w_2 = max(1, width / 2) (:1153) puts it one up and
    // one left, so a width of one or less sharpens against a shifted copy;
    // [1,2,3,4] came back as [2,4,6,8]. Widths in (1,2) round up to a real
    // 2x2 window and stay allowed. The positive comparison refuses NaN, and
    // the stack bound below keeps ceilf(width) well inside an int.
    if (to_string_view(kernel) == "median") {
        if (!(width > 1.0f)) {
            dst.errorfmt(
                "unsharp_mask: a median blur needs a width above 1, got {}; "
                "OpenImageIO's one-pixel median is the pixel up and to the "
                "left, which would sharpen against a shifted image",
                width);
            return false;
        }
        const double side = std::ceil(double(width));
        if (refuse_median_window_on_the_stack(dst, src, side, side,
                                              "unsharp_mask"))
            return false;
    }
    if (dst.initialized() && dst.spec().format != src.spec().format) {
        // The final pass dispatches on the destination's type and then reads
        // the source through an iterator of that same type. ImageBuf iterators
        // reinterpret the buffer rather than converting, so a mismatch misreads
        // the source, and reads past its end when the destination is wider.
        dst.errorfmt("unsharp_mask: the destination is {} and the source is "
                     "{}; OpenImageIO reads the source as the destination's "
                     "type, so they must match, or pass an empty destination",
                     dst.spec().format, src.spec().format);
        return false;
    }
    return OIIO::ImageBufAlgo::unsharp_mask(dst, src, to_string_view(kernel),
                                            width, contrast, threshold, roi,
                                            nthreads);
}

namespace {

// A width of one gives w_2 = max(1, 0) = 1, so the window is [x-1, x): one
// pixel, one to the left. The image comes back translated rather than
// unchanged, which no caller asking for a 1-pixel filter wants.
bool
check_window(ImageBuf& dst, const char* operation, int width, int height)
{
    if (width < 2) {
        dst.errorfmt("{}: the window must be at least 2 wide, got {}; "
                     "OpenImageIO translates the image by one pixel for 1",
                     operation, width);
        return false;
    }
    if (height > 0 && height < 2) {
        dst.errorfmt("{}: the window must be at least 2 high, got {}; "
                     "pass 0 or -1 to match the width",
                     operation, height);
        return false;
    }
    return true;
}

// dilate and erode leave -FLT_MAX or +FLT_MAX in any destination pixel that
// had no source pixel under it, and report success. Keeping the region inside
// the source's data window means that case cannot arise.
ROI
within_source(const ImageBuf& src, const ROI& roi)
{
    if (!roi.defined())
        return src.roi();
    return OIIO::roi_intersection(roi, src.roi());
}

}  // namespace

bool
imagebufalgo_median_filter(ImageBuf& dst, const ImageBuf& src, int width,
                           int height, const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "median_filter"))
        return false;
    if (!check_window(dst, "median_filter", width, height))
        return false;
    // Height 0 or -1 means the width, as median_filter_impl reads it.
    if (refuse_median_window_on_the_stack(dst, src, width,
                                          height > 0 ? height : width,
                                          "median_filter"))
        return false;
    return OIIO::ImageBufAlgo::median_filter(dst, src, width, height, roi,
                                             nthreads);
}

bool
imagebufalgo_dilate(ImageBuf& dst, const ImageBuf& src, int width, int height,
                    const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "dilate"))
        return false;
    if (!check_window(dst, "dilate", width, height))
        return false;
    return OIIO::ImageBufAlgo::dilate(dst, src, width, height,
                                      within_source(src, roi), nthreads);
}

bool
imagebufalgo_erode(ImageBuf& dst, const ImageBuf& src, int width, int height,
                   const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "erode"))
        return false;
    if (!check_window(dst, "erode", width, height))
        return false;
    return OIIO::ImageBufAlgo::erode(dst, src, width, height,
                                     within_source(src, roi), nthreads);
}

bool
imagebufalgo_fft(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                 int nthreads)
{
    // fft never calls IBAprep; it goes straight to paste, which walks the
    // source's pixels, and then to hfft_, whose assertions a release build
    // compiles away.
    if (refuse_deep(dst, src, "fft", "source"))
        return false;
    if (!src.initialized() || src.roi().npixels() == 0) {
        dst.errorfmt("fft: the source holds no pixels to transform");
        return false;
    }

    // fft transforms the union of the data and display windows, allocating a
    // complex buffer that size. Those two windows are independent — moving a
    // data window without moving the display window leaves them far apart —
    // and the union of two distant windows spans everything between. A 10x3
    // image whose data window sits at 100000,100000 with its display window
    // still at the origin asks for 100010 x 100003 pixels: the allocation
    // fails, and OpenImageIO then zeroes a buffer it never got, which takes
    // the process down.
    //
    // Zero-padding out to a display window a few times the data window is
    // ordinary; a union orders of magnitude larger is two windows that
    // disagree, not padding. A region the caller names is the size they asked
    // for, whatever the windows say, so this bounds the default region only.
    const ROI transformed = OIIO::roi_union(src.roi(), src.roi_full());
    const OIIO::imagesize_t held      = src.roi().npixels();
    const OIIO::imagesize_t requested = transformed.npixels();
    if (!roi.defined() && requested > held * 16 + 1024) {
        dst.errorfmt(
            "fft: the source's pixels span {},{} to {},{} but its display "
            "window spans {},{} to {},{}, so the transform would cover {} "
            "pixels for an image holding {}. Crop the source, or give it a "
            "display window near its pixels",
            src.roi().xbegin, src.roi().ybegin, src.roi().xend, src.roi().yend,
            src.roi_full().xbegin, src.roi_full().ybegin, src.roi_full().xend,
            src.roi_full().yend, requested, held);
        return false;
    }

    // fft copies the region into its origin-based working buffer with
    // paste(A, 0, 0, 0, 0, src, roi) (imagebufalgo.cpp:1414 at v3.2.3.0), and
    // paste's offsets are added to the region's own coordinates, not to the
    // origin (imagebufalgo_copy.cpp:148). So source pixel (x,y) of channel c
    // lands at A(x,y) in channel c: a region that does not start at (0,0) is
    // transformed as zeros, or as a shifted and part-zeroed copy, and one that
    // starts at channel 1 comes back as i times its transform. The documented
    // result is the transform of the region named, so the shim does the move
    // fft leaves out: it pastes that one channel into a buffer at the origin
    // and transforms the buffer. Pixels the region covers but the source does
    // not hold stay zero, which is the padding fft gives a region at the
    // origin. A volume is passed through for fft to refuse.
    const ROI region = roi.defined() ? roi : transformed;
    if ((region.xbegin == 0 && region.ybegin == 0 && region.zbegin == 0
         && region.chbegin == 0)
        || src.spec().depth > 1)
        return OIIO::ImageBufAlgo::fft(dst, src, roi, nthreads);

    ImageSpec spec = src.spec();
    spec.x = spec.y = spec.z = 0;
    spec.full_x = spec.full_y = spec.full_z = 0;
    spec.width = spec.full_width = region.width();
    spec.height = spec.full_height = region.height();
    spec.depth = spec.full_depth = 1;
    spec.tile_width = spec.tile_height = spec.tile_depth = 0;
    spec.nchannels = 1;
    spec.set_format(OIIO::TypeDesc::FLOAT);
    spec.channelformats.clear();
    spec.default_channel_names();
    spec.alpha_channel = -1;
    spec.z_channel     = -1;
    // A failed allocation leaves the buffer looking initialized with no
    // pixels behind it, and zero() and paste() would write through that.
    ImageBuf at_origin(spec);
    if (!at_origin.localpixels()) {
        dst.errorfmt("fft: could not allocate {} x {} floats for the region: "
                     "{}",
                     spec.width, spec.height, at_origin.geterror());
        return false;
    }
    OIIO::ImageBufAlgo::zero(at_origin);
    ROI one_channel  = region;
    one_channel.chend = one_channel.chbegin + 1;
    if (!OIIO::ImageBufAlgo::paste(at_origin, -region.xbegin, -region.ybegin,
                                   -region.zbegin, -region.chbegin, src,
                                   one_channel, nthreads)) {
        dst.errorfmt("fft: {}", at_origin.geterror());
        return false;
    }
    return OIIO::ImageBufAlgo::fft(dst, at_origin, ROI(), nthreads);
}

bool
imagebufalgo_ifft(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                  int nthreads)
{
    if (refuse_deep(dst, src, "ifft", "source"))
        return false;
    if (!src.initialized() || src.roi().npixels() == 0) {
        dst.errorfmt("ifft: the source holds no pixels to transform");
        return false;
    }
    if (!src.localpixels()) {
        // hfft_ casts src.pixeladdr(...) to a complex pointer behind an
        // assertion that a release build compiles out. A cache-backed buffer
        // answers that address with null.
        dst.errorfmt("ifft: the source's pixels are not in memory; read the "
                     "image before transforming it");
        return false;
    }

    // Being in memory is not enough. ifft transforms the union of the source's
    // data and display windows, allocates its working buffer at the origin
    // with that size, and then reads the SOURCE at those same coordinates —
    // hfft_'s own assertion says dst.roi() == src.roi(), and nothing enforces
    // it. So a data window that does not start at the origin, or that is
    // smaller than the display window, walks off the allocation: the first
    // crashes, the second quietly returns heap contents as pixels. An overscan
    // EXR is exactly the second shape, and so is anything algo::crop produced.
    const ROI transformed = OIIO::roi_union(src.roi(), src.roi_full());
    if (src.spec().x != 0 || src.spec().y != 0 || src.spec().z != 0
        || !src.roi().contains(transformed)) {
        dst.errorfmt(
            "ifft: the source's pixels must start at the origin and cover its "
            "display window. This one holds {},{} to {},{} with a display "
            "window of {},{} to {},{}; OpenImageIO would read outside it",
            src.roi().xbegin, src.roi().ybegin, src.roi().xend, src.roi().yend,
            src.roi_full().xbegin, src.roi_full().ybegin, src.roi_full().xend,
            src.roi_full().yend);
        return false;
    }

    // A region the caller names has the same flaw on its own. ifft takes only
    // its width and height, allocates its working buffer at the origin, and
    // reads the source at the buffer's coordinates (hfft_(B, src, ...) at
    // imagebufalgo.cpp:1476 at v3.2.3.0, reading src.pixeladdr(x, y) at
    // :1356). So a region away from the origin is transformed as the
    // source's top-left corner instead, and a region larger than the source
    // reads rows it does not have: on 3.2 image_span's bounds check aborts the
    // process, on 3.1 it reads past the allocation, and a region only wider
    // than the source reads past the end of the last row on both.
    //
    // Inside the source, the region is cut out to the origin and transformed
    // there, which is the documented result and keeps hfft_'s own
    // precondition, dst.roi() == src.roi(), true. A region reaching outside
    // the source is refused: there is nothing there to transform.
    const ROI held = src.roi();
    if (roi.defined()
        && (roi.xbegin != held.xbegin || roi.ybegin != held.ybegin
            || roi.xend != held.xend || roi.yend != held.yend)) {
        if (roi.xbegin < held.xbegin || roi.ybegin < held.ybegin
            || roi.xend > held.xend || roi.yend > held.yend) {
            dst.errorfmt(
                "ifft: the region {},{} to {},{} reaches outside the source, "
                "which holds {},{} to {},{}; OpenImageIO would read pixels "
                "that are not there. Name a region inside the source",
                roi.xbegin, roi.ybegin, roi.xend, roi.yend, held.xbegin,
                held.ybegin, held.xend, held.yend);
            return false;
        }
        // Leave the shapes ifft refuses on its own to it, so its message is
        // the one the caller sees.
        if (src.nchannels() == 2 && src.spec().format == OIIO::TypeDesc::FLOAT
            && src.spec().depth == 1) {
            ROI part    = roi;
            part.zbegin = held.zbegin;
            part.zend   = held.zend;
            part.chbegin = 0;
            part.chend   = 2;
            ImageBuf at_origin;
            if (!OIIO::ImageBufAlgo::cut(at_origin, src, part, nthreads)) {
                dst.errorfmt("ifft: {}", at_origin.geterror());
                return false;
            }
            return OIIO::ImageBufAlgo::ifft(dst, at_origin, ROI(), nthreads);
        }
    }
    return OIIO::ImageBufAlgo::ifft(dst, src, roi, nthreads);
}

bool
imagebufalgo_polar_to_complex(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                              int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "polar_to_complex"))
        return false;
    return OIIO::ImageBufAlgo::polar_to_complex(dst, src, roi, nthreads);
}

bool
imagebufalgo_complex_to_polar(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                              int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "complex_to_polar"))
        return false;
    return OIIO::ImageBufAlgo::complex_to_polar(dst, src, roi, nthreads);
}

namespace {

// rotate90 and rotate270 map pixels as though the source's display window
// started at (0,0). rotate90 reads src(d.y, full.xend - 1 - d.x) and places
// its pixels from full.yend - roi.yend (imagebufalgo_orient.cpp:153 and :184
// at v3.2.3.0); rotate270 reads src(full.yend - 1 - d.y, d.x) and places them
// from full.xend - roi.xend (:267 and :298). Neither term carries the window's
// origin, so a window anywhere else returns black where the reads miss the
// source, or the right pixels in a data window outside the display window,
// and reports success either way. reorient reaches the same code for its
// orientations 5 to 8. The arithmetic is the same on every supported
// library, so the refusal is unconditional.
bool
refuse_quarter_turn_off_origin(ImageBuf& dst, const ImageBuf& src,
                               const char* operation)
{
    const ROI full = src.roi_full();
    if (full.xbegin == 0 && full.ybegin == 0)
        return false;
    dst.errorfmt(
        "{}: the source's display window starts at {},{}; OpenImageIO turns "
        "it as though it started at 0,0 and misplaces every pixel. Move the "
        "display window and the pixels to the origin first (set_full_window "
        "and set_origin), turn that, and move the result back",
        operation, full.xbegin, full.ybegin);
    return true;
}

// The edge of the destination's display window a quarter-turn kernel reads.
enum class TurnReads { LeftEdge, RightEdge, BottomEdge };

// The kernels read the DESTINATION's display window (dst_roi_full in the
// lines above), and upstream installs the rotated window only on a
// destination it allocates itself (:195, :309). A pre-allocated destination
// whose window ends anywhere else is filled from the wrong source pixels.
// Only the one edge each kernel reads has to agree: rotate90 reads the right
// edge, rotate270 the bottom one, and flop, which reorient's orientation 5
// ends with, the left one (:81).
bool
refuse_disagreeing_turn_destination(ImageBuf& dst, const ImageBuf& src,
                                    TurnReads reads, const char* operation)
{
    if (!dst.initialized())
        return false;
    // The display window upstream would give the result: the source's,
    // turned about its own origin.
    const ROI from = src.roi_full();
    const ROI full = dst.roi_full();
    int edge = 0, wanted = 0;
    const char* which = "";
    switch (reads) {
    case TurnReads::LeftEdge:
        edge   = full.xbegin;
        wanted = from.xbegin;
        which  = "left";
        break;
    case TurnReads::RightEdge:
        edge   = full.xend;
        wanted = from.xbegin + from.height();
        which  = "right";
        break;
    case TurnReads::BottomEdge:
        edge   = full.yend;
        wanted = from.ybegin + from.width();
        which  = "bottom";
        break;
    }
    if (edge == wanted)
        return false;
    dst.errorfmt(
        "{}: the destination's display window has its {} edge at {}, where "
        "the turned source's has it at {}; OpenImageIO maps the pixels from "
        "the destination's window and would fill it from the wrong ones. "
        "Pass an empty destination, or one whose display window is the "
        "turned source's",
        operation, which, edge, wanted);
    return true;
}

}  // namespace

bool
imagebufalgo_rotate90(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                      int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "rotate90")
        || refuse_wide_region(dst, src, roi, "rotate90")
        || refuse_quarter_turn_off_origin(dst, src, "rotate90")
        || refuse_disagreeing_turn_destination(dst, src, TurnReads::RightEdge,
                                               "rotate90"))
        return false;
    return OIIO::ImageBufAlgo::rotate90(dst, src, roi, nthreads);
}

bool
imagebufalgo_rotate180(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                       int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "rotate180")
        || refuse_wide_region(dst, src, roi, "rotate180"))
        return false;
    return OIIO::ImageBufAlgo::rotate180(dst, src, roi, nthreads);
}

bool
imagebufalgo_rotate270(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                       int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "rotate270")
        || refuse_wide_region(dst, src, roi, "rotate270")
        || refuse_quarter_turn_off_origin(dst, src, "rotate270")
        || refuse_disagreeing_turn_destination(dst, src, TurnReads::BottomEdge,
                                               "rotate270"))
        return false;
    return OIIO::ImageBufAlgo::rotate270(dst, src, roi, nthreads);
}

bool
imagebufalgo_reorient(ImageBuf& dst, const ImageBuf& src, int nthreads)
{
    // Orientations 5 to 8 are quarter turns (imagebufalgo_orient.cpp:365-380
    // at v3.2.3.0): 6 is rotate90 and 8 rotate270 straight into dst, 7 is a
    // flop into a fresh buffer and then rotate90 into dst, and 5 is rotate90
    // into a fresh buffer and then a flop into dst. 1 to 4 copy, flop, flip
    // or rotate180, which carry the window's origin and need no check.
    const int orientation = src.orientation();
    if (orientation >= 5 && orientation <= 8) {
        const TurnReads reads = orientation == 5 ? TurnReads::LeftEdge
                                : orientation == 8 ? TurnReads::BottomEdge
                                                   : TurnReads::RightEdge;
        if (refuse_quarter_turn_off_origin(dst, src, "reorient")
            || refuse_disagreeing_turn_destination(dst, src, reads,
                                                   "reorient"))
            return false;
    }
    if (orientation == 5 || orientation == 7) {
        // Before 3.2 the two were swapped: 5 ran rotate270 and then flop,
        // giving the transverse, and 7 ran flip and then rotate90, giving the
        // transpose (v3.1.12.0 imagebufalgo_orient.cpp:364-378). Upstream
        // corrected both in PR #5350, first released in 3.2. This is that
        // corrected sequence, run the same way on every library, so the
        // guards above describe what happens.
        ImageBuf tmp;
        bool ok = orientation == 5
                      ? OIIO::ImageBufAlgo::rotate90(tmp, src, ROI(), nthreads)
                      : OIIO::ImageBufAlgo::flop(tmp, src, ROI(), nthreads);
        if (ok)
            ok = orientation == 5
                     ? OIIO::ImageBufAlgo::flop(dst, tmp, ROI(), nthreads)
                     : OIIO::ImageBufAlgo::rotate90(dst, tmp, ROI(), nthreads);
        else
            dst.errorfmt("{}", tmp.geterror());
        dst.set_orientation(1);
        return ok;
    }
    const bool succeeded = OIIO::ImageBufAlgo::reorient(dst, src, nthreads);
    if (!succeeded && !dst.has_error()) {
        // reorient's switch has no default arm, so an Orientation outside 1..8
        // leaves dst untouched and records nothing. Say what happened rather
        // than returning an empty error.
        dst.errorfmt("reorient: the source's Orientation is {}, which is not "
                     "one of the eight EXIF orientations",
                     src.orientation());
    }
    return succeeded;
}

bool
imagebufalgo_rotate(ImageBuf& dst, const ImageBuf& src, float angle,
                    bool has_center, float center_x, float center_y,
                    const rust::Str filtername, float filterwidth,
                    bool recompute_roi, const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "rotate"))
        return false;
    if (refuse_narrow_destination(dst, src, "rotate"))
        return false;
    if (!has_center)
        return OIIO::ImageBufAlgo::rotate(dst, src, angle,
                                          to_string_view(filtername),
                                          filterwidth, recompute_roi, roi,
                                          nthreads);
    return OIIO::ImageBufAlgo::rotate(dst, src, angle, center_x, center_y,
                                      to_string_view(filtername), filterwidth,
                                      recompute_roi, roi, nthreads);
}

bool
imagebufalgo_warp(ImageBuf& dst, const ImageBuf& src,
                  rust::Slice<const float> matrix, const rust::Str filtername,
                  float filterwidth, const rust::Str wrap, bool edgeclamp,
                  bool recompute_roi, const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "warp"))
        return false;
    if (matrix.size() != 9) {
        dst.errorfmt("warp: the transform needs nine values, got {}",
                     matrix.size());
        return false;
    }
    if (refuse_narrow_destination(dst, src, "warp"))
        return false;
    float m[3][3];
    for (std::size_t row = 0; row < 3; ++row)
        for (std::size_t column = 0; column < 3; ++column)
            m[row][column] = matrix[row * 3 + column];

    // Only names OpenImageIO recognises are sent: IBA_check_optional's report
    // of an unknown one is discarded upstream, so a typo would be silent.
    OIIO::ParamValueList options;
    if (filtername.size() != 0)
        options["filtername"] = std::string(to_string_view(filtername));
    if (filterwidth > 0.0f)
        options["filterwidth"] = filterwidth;
    if (wrap.size() != 0)
        options["wrap"] = std::string(to_string_view(wrap));
    options["edgeclamp"]     = int(edgeclamp);
    options["recompute_roi"] = int(recompute_roi);

    return OIIO::ImageBufAlgo::warp(dst, src, m, options, roi, nthreads);
}

bool
imagebufalgo_st_warp(ImageBuf& dst, const ImageBuf& src, const ImageBuf& stbuf,
                     const rust::Str filtername, float filterwidth, int chan_s,
                     int chan_t, bool flip_s, bool flip_t, const ROI& roi,
                     int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "st_warp"))
        return false;
    // OpenImageIO checks these against stbuf's channel count but never against
    // zero, and a negative index reads out of bounds. The safe wrapper takes
    // them as unsigned, so this is the belt to that braces.
    if (chan_s < 0 || chan_t < 0) {
        dst.errorfmt("st_warp: channel indices must not be negative, got "
                     "{} and {}",
                     chan_s, chan_t);
        return false;
    }
    // stbuf is a third image, so IBAprep never sees it.
    if (refuse_deep(dst, stbuf, "st_warp", "coordinate map"))
        return false;
    // warp clamps its region to the source before IBAprep; st_warp does not,
    // and deliberately restores the channel range IBAprep chose, so the
    // destination's width is what the sampler accumulates over.
    if (refuse_wide_destination_before_5664(dst, src, "st_warp"))
        return false;
    return OIIO::ImageBufAlgo::st_warp(dst, src, stbuf,
                                       to_string_view(filtername), filterwidth,
                                       chan_s, chan_t, flip_s, flip_t, roi,
                                       nthreads);
}

// Every `mad` variant needs TWO channel guards, and they answer different
// questions. `refuse_channel_mismatch` compares the image operands against
// each other, because a*b+c reads each of them over the union width.
// `refuse_wide_destination` compares the destination against operand `a`,
// because the kernel takes its channel range from the DESTINATION: a
// pre-allocated destination wider than the operands makes it read past each
// operand's pixel and, at the end of the buffer, past the allocation. Only the
// first was here, so a two-channel operand into a six-channel destination
// passed the guard and came back holding 12, 20, 30 and 42 in the channels the
// operands do not have, which is a*b+c computed on the NEXT pixel's values.
// `copy` has carried the destination check inline since 0.2.0; this is the same
// check, and `mad` is the same defect reached through another kernel.
//
// Found by tests/wide_destination_test.rs, which exists for this class.
bool
imagebufalgo_mad_iii(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                     const ImageBuf& c, const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, b, "mad")
        || refuse_deep_mismatch(dst, a, b, "mad")
        || refuse_channel_mismatch(dst, a, b, "mad")
        // a*b+c reads every image operand to the union channel count, so c has
        // to line up too, not only a and b.
        || refuse_channel_mismatch(dst, a, c, "mad")
        || refuse_wide_destination_before_5664(dst, a, "mad"))
        return false;
    return OIIO::ImageBufAlgo::mad(dst, a, b, c, roi, nthreads);
}

bool
imagebufalgo_mad_iic(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                     rust::Slice<const float> c, const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, b, "mad")
        || refuse_deep_mismatch(dst, a, b, "mad")
        || refuse_channel_mismatch(dst, a, b, "mad")
        || refuse_wide_destination_before_5664(dst, a, "mad"))
        return false;
    return OIIO::ImageBufAlgo::mad(dst, a, b, to_cspan(c), roi, nthreads);
}

bool
imagebufalgo_mad_ici(ImageBuf& dst, const ImageBuf& a,
                     rust::Slice<const float> b, const ImageBuf& c,
                     const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, c, "mad")
        || refuse_deep_mismatch(dst, a, c, "mad")
        // b is a constant; a and c are both images and must line up.
        || refuse_channel_mismatch(dst, a, c, "mad")
        || refuse_wide_destination_before_5664(dst, a, "mad"))
        return false;
    return OIIO::ImageBufAlgo::mad(dst, a, to_cspan(b), c, roi, nthreads);
}

bool
imagebufalgo_mad_icc(ImageBuf& dst, const ImageBuf& a,
                     rust::Slice<const float> b, rust::Slice<const float> c,
                     const ROI& roi, int nthreads)
{
    // One image operand, so there is nothing to line up against it, but the
    // destination's width still drives the kernel.
    if (refuse_wide_destination_before_5664(dst, a, "mad"))
        return false;
    return OIIO::ImageBufAlgo::mad(dst, a, to_cspan(b), to_cspan(c), roi,
                                   nthreads);
}

bool
imagebufalgo_invert(ImageBuf& dst, const ImageBuf& a, const ROI& roi,
                    int nthreads)
{
    // IBAprep widens an undefined region to the destination's whole window,
    // chend included, and the kernel then indexes the source with it. See
    // refuse_wide_region above for why these four need the destination guard
    // and the mirrors and rotations need the region one.
    if (refuse_empty_region(dst, a, roi, "invert")
        || refuse_wide_destination_before_5664(dst, a, "invert"))
        return false;
    return OIIO::ImageBufAlgo::invert(dst, a, roi, nthreads);
}

bool
imagebufalgo_pow(ImageBuf& dst, const ImageBuf& a, rust::Slice<const float> b,
                 const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, a, roi, "pow"))
        return false;
    return OIIO::ImageBufAlgo::pow(dst, a, to_cspan(b), roi, nthreads);
}

bool
imagebufalgo_clamp(ImageBuf& dst, const ImageBuf& src,
                   rust::Slice<const float> min, rust::Slice<const float> max,
                   bool clampalpha01, const ROI& roi, int nthreads)
{
    // IBAprep widens an undefined region to the destination's whole window,
    // chend included, and the kernel then indexes the source with it. See
    // refuse_wide_region above for why these four need the destination guard
    // and the mirrors and rotations need the region one.
    if (refuse_empty_region(dst, src, roi, "clamp")
        || refuse_wide_destination_before_5664(dst, src, "clamp"))
        return false;
    return OIIO::ImageBufAlgo::clamp(dst, src, to_cspan(min), to_cspan(max),
                                     clampalpha01, roi, nthreads);
}

bool
imagebufalgo_min_images(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                        const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, b, "min")
        || refuse_deep_mismatch(dst, a, b, "min"))
        return false;
    return OIIO::ImageBufAlgo::min(dst, a, b, roi, nthreads);
}

bool
imagebufalgo_min_constant(ImageBuf& dst, const ImageBuf& a,
                          rust::Slice<const float> values, const ROI& roi,
                          int nthreads)
{
    return OIIO::ImageBufAlgo::min(dst, a, to_cspan(values), roi, nthreads);
}

bool
imagebufalgo_max_images(ImageBuf& dst, const ImageBuf& a, const ImageBuf& b,
                        const ROI& roi, int nthreads)
{
    if (refuse_distant_pair(dst, a, b, "max")
        || refuse_deep_mismatch(dst, a, b, "max"))
        return false;
    // OpenImageIO's image/image max is not memory-safe when the channel counts
    // disagree. imagebufalgo_pixelmath.cpp:169 reads
    //
    //     roi.chend = std::max(roi.chend, std::max(A.nchannels(), B.nchannels()));
    //
    // where min at line 72 uses std::min twice. The widening is unconditional,
    // so no ROI a caller supplies can prevent it, and it happens after IBAprep
    // has clamped the range to what the buffers actually hold. The kernel then
    // reads a[c] and b[c] past the shorter input, and writes r[c] past dst if
    // dst has fewer channels than the inputs; ImageBuf's iterators do no
    // bounds checking. max's own OIIO_ASSERT(roi.chend <= dst.nchannels()),
    // in the now-unreachable block below the dispatch, records the intent that
    // was lost. Present in 3.1.9 and still in 3.2.0.2dev.
    //
    // So refuse exactly the shapes that would run off the end, and clamp the
    // channel range so the widening is a no-op. min needs none of this.
    if (a.nchannels() != b.nchannels()) {
        dst.errorfmt(
            "max: the two images must have the same number of channels, got "
            "{} and {} (OpenImageIO's max reads out of bounds otherwise)",
            a.nchannels(), b.nchannels());
        return false;
    }
    if (dst.initialized() && dst.nchannels() < a.nchannels()) {
        dst.errorfmt(
            "max: the destination has {} channels but the sources have {} "
            "(OpenImageIO's max writes out of bounds otherwise)",
            dst.nchannels(), a.nchannels());
        return false;
    }

    ROI bounded = roi;
    if (!bounded.defined())
        bounded = OIIO::roi_union(a.roi(), b.roi());
    bounded.chbegin = std::max(bounded.chbegin, 0);
    bounded.chend   = std::min(bounded.chend, a.nchannels());
    return OIIO::ImageBufAlgo::max(dst, a, b, bounded, nthreads);
}

bool
imagebufalgo_max_constant(ImageBuf& dst, const ImageBuf& a,
                          rust::Slice<const float> values, const ROI& roi,
                          int nthreads)
{
    // The image/constant path is the correct mirror of min's and needs no
    // guard: it goes through IBAprep_CLAMP_MUTUAL_NCHANNELS.
    return OIIO::ImageBufAlgo::max(dst, a, to_cspan(values), roi, nthreads);
}

bool
imagebufalgo_contrast_remap(ImageBuf& dst, const ImageBuf& src,
                            rust::Slice<const float> black,
                            rust::Slice<const float> white,
                            rust::Slice<const float> min,
                            rust::Slice<const float> max,
                            rust::Slice<const float> scontrast,
                            rust::Slice<const float> sthresh, const ROI& roi,
                            int nthreads)
{
    // IBAprep widens an undefined region to the destination's whole window,
    // chend included, and the kernel then indexes the source with it. See
    // refuse_wide_region above for why these four need the destination guard
    // and the mirrors and rotations need the region one.
    if (refuse_empty_region(dst, src, roi, "contrast_remap")
        || refuse_wide_destination_before_5664(dst, src, "contrast_remap"))
        return false;
    return OIIO::ImageBufAlgo::contrast_remap(dst, src, to_cspan(black),
                                              to_cspan(white), to_cspan(min),
                                              to_cspan(max),
                                              to_cspan(scontrast),
                                              to_cspan(sthresh), roi, nthreads);
}

bool
imagebufalgo_saturate(ImageBuf& dst, const ImageBuf& src, float scale,
                      int firstchannel, const ROI& roi, int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "saturate"))
        return false;
    return OIIO::ImageBufAlgo::saturate(dst, src, scale, firstchannel, roi,
                                        nthreads);
}

bool
imagebufalgo_paste(ImageBuf& dst, int xbegin, int ybegin, int zbegin,
                   int chbegin, const ImageBuf& src, const ROI& srcroi,
                   int nthreads)
{
    if (refuse_mixed_deep(dst, src, "paste"))
        return false;

    // chbegin offsets the source's channels into the destination and is not
    // clamped anywhere. Far enough negative and the destination's channel
    // count goes negative too, at which point IBAprep hands it to
    // default_channel_names(), which is noexcept and reserves that many:
    // std::terminate, with nothing printed.
    const ROI source = srcroi.defined() ? srcroi : src.roi();
    if (chbegin + source.chend <= 0) {
        dst.errorfmt("paste: a first channel of {} leaves the source's {} "
                     "channels entirely outside the destination",
                     chbegin, source.nchannels());
        return false;
    }

    ROI effective = srcroi;

    // Everything below is the deep path, which never goes through IBAprep.
    // ImageBufAlgo::paste sends a deep source to deep_paste_
    // (imagebufalgo_copy.cpp:56) and that function substitutes
    // dst.reset(src.spec()) for the IBAprep call. Three separate things
    // follow from the substitution and all three are reported as success.
    if (src.deep()) {
        // The region the caller asked the source to land on, computed the
        // way ImageBufAlgo::paste computes it.
        const ROI target(source.xbegin + xbegin,
                         source.xbegin + xbegin + source.width(),
                         source.ybegin + ybegin,
                         source.ybegin + ybegin + source.height(),
                         source.zbegin + zbegin,
                         source.zbegin + zbegin + source.depth(),
                         source.chbegin, source.chend);

        // One. deep_paste_ never reads the channel part of dstroi, so chbegin
        // is dropped. A flat paste with a first channel of 2 widens the
        // destination to seven channels and puts the source at channel 2; a
        // deep one returns five channels with the source at channel 0 and
        // says it worked. There is nothing to pass on here, so this refuses.
        if (srcroi.defined()
            && (srcroi.chbegin != 0 || srcroi.chend < src.nchannels())) {
            dst.errorfmt("paste: OpenImageIO's deep path copies whole pixels, "
                         "so a source channel range of {}..{} out of {} "
                         "cannot be honored; paste every channel and select "
                         "afterwards with channels",
                         srcroi.chbegin, srcroi.chend, src.nchannels());
            return false;
        }

        if (chbegin != 0) {
            dst.errorfmt("paste: OpenImageIO's deep path ignores the first "
                         "channel, so a value of {} would be dropped without "
                         "being reported; paste at channel zero and move the "
                         "channels afterwards with channels or channel_append",
                         chbegin);
            return false;
        }

        // Two. The reset takes the source's window, so the destination region
        // is gone before a sample is written. deep_paste_ then writes at
        // x + (dstroi.xbegin - srcroi.xbegin) through
        // ImageBuf::set_deep_samples and ImageBuf::copy_deep_pixel, and both
        // of those call pixelindex() with check_range defaulting to false. A
        // coordinate outside the destination is not clipped, it gets a linear
        // index that wraps into the next scanline: an 8x8 source pasted at
        // x=10 into an empty destination comes back shifted one row and two
        // columns, with the writes that ran off the end dropped by
        // DeepData::set_samples and its own bounds test. 128 samples became
        // 108. The flat path has none of this, because paste_ iterates and
        // tests d.exists().
        //
        // Sizing an uninitialized destination from the destination region is
        // what IBAprep does for the flat path (imagebufalgo.cpp:229,
        // set_roi(spec, roi)), so this makes the two agree rather than
        // inventing a third behaviour. At an offset of zero it is the same
        // reset OpenImageIO would have done.
        //
        // Three. deep_paste_ opens with
        // OIIO_ASSERT(dst.deep() && src.deep()) and only twelve lines later
        // handles an uninitialized destination itself, so it asserts against
        // the one shape it goes on to support. Where OIIO_ASSERT is live,
        // which is how conda-forge builds OpenImageIO, every such paste
        // prints one: 25 in a single CI run that reported success throughout.
        // Doing the reset here leaves the assertion looking at the deep
        // destination it expects.
        //
        // Separately from all three, deep_paste_ copies each source pixel
        // with copy_deep_pixel, which crashes on a source whose samples were
        // counted but never written. See deep_guard::materialise.
        if (refuse_unallocated_deep(dst, src, "paste", "source"))
            return false;
        if (!dst.initialized()) {
            // Both windows take the destination region, which is what
            // IBAprep does for the flat path (imagebufalgo.cpp:252, :233) and
            // what upstream's own fix does. The tile dimensions are cleared
            // for the same reason: a tiled source would otherwise hand back a
            // tiled destination that the flat path never produces.
            ImageSpec spec = src.spec();
            OIIO::set_roi(spec, target);
            OIIO::set_roi_full(spec, target);
            spec.tile_width  = 0;
            spec.tile_height = 0;
            spec.tile_depth  = 0;
            dst.reset(spec);
        } else {
            // An allocated destination cannot be resized, so the source
            // region is narrowed until what lands is inside it. That is both
            // the flat path's behaviour and what this call documents: pixels
            // outside the destination are dropped.
            const ROI landed = OIIO::roi_intersection(target, dst.roi());
            if (landed.xend <= landed.xbegin || landed.yend <= landed.ybegin
                || landed.zend <= landed.zbegin) {
                // Nothing overlaps, so nothing is pasted. This returns true
                // rather than an error because the flat path does: paste_
                // iterates and every destination pixel fails d.exists(), so
                // the call succeeds having copied nothing. Refusing here
                // would make a deep paste stricter than a flat one for the
                // same arguments, and stricter than the library once
                // upstream's fix ships.
                return true;
            }
            effective = ROI(landed.xbegin - xbegin, landed.xend - xbegin,
                            landed.ybegin - ybegin, landed.yend - ybegin,
                            landed.zbegin - zbegin, landed.zend - zbegin,
                            source.chbegin, source.chend);
        }
    }

    if (!OIIO::ImageBufAlgo::paste(dst, xbegin, ybegin, zbegin, chbegin, src,
                                   effective, nthreads))
        return false;
    if (!dst.initialized()) {
        // OpenImageIO can leave the destination unallocated and still report
        // success, having recorded its complaint through an assertion rather
        // than an error.
        dst.errorfmt("paste: the destination could not be sized from a first "
                     "channel of {}",
                     chbegin);
        return false;
    }
    return true;
}

bool
imagebufalgo_cut(ImageBuf& dst, const ImageBuf& src, const ROI& roi,
                 int nthreads)
{
    if (refuse_empty_region(dst, src, roi, "cut"))
        return false;
    return OIIO::ImageBufAlgo::cut(dst, src, roi, nthreads);
}

bool
imagebufalgo_make_texture_from_buffer(int32_t mode, const ImageBuf& input,
                                      const rust::Str outputfilename,
                                      const ImageSpec& config,
                                      rust::String& error)
{
    OIIO::ImageBufAlgo::MakeTextureMode texture_mode;
    if (!to_texture_mode(mode, texture_mode)) {
        error = rust::String::lossy("unknown make_texture mode");
        return false;
    }

    std::ostringstream printed;
    const bool succeeded
        = OIIO::ImageBufAlgo::make_texture(texture_mode, input,
                                           std::string(to_string_view(
                                               outputfilename)),
                                           config, &printed);
    if (!succeeded)
        collect_texture_failure(printed, error);
    return succeeded;
}

bool
imagebufalgo_make_texture_from_file(int32_t mode, const rust::Str filename,
                                    const rust::Str outputfilename,
                                    const ImageSpec& config,
                                    rust::String& error)
{
    OIIO::ImageBufAlgo::MakeTextureMode texture_mode;
    if (!to_texture_mode(mode, texture_mode)) {
        error = rust::String::lossy("unknown make_texture mode");
        return false;
    }

    // Update mode tokenises two command lines with Strutil::parse_string
    // before deciding whether to rebuild, and on 3.2 that parse ends the
    // process on trailing blanks (ffi_null_query_guard.h). The from-buffer
    // shim above needs no such check: OpenImageIO compares only when it read
    // the input from a file (maketexture.cpp:1185).
    if (detail::library_parse_string_aborts_on_blank()) {
        const std::string reason = null_query_guard::update_mode_refusal(
            std::string(to_string_view(filename)),
            std::string(to_string_view(outputfilename)), config);
        if (!reason.empty()) {
            error = rust::String::lossy(reason);
            return false;
        }
    }

    std::ostringstream printed;
    const bool succeeded
        = OIIO::ImageBufAlgo::make_texture(texture_mode,
                                           std::string(
                                               to_string_view(filename)),
                                           std::string(to_string_view(
                                               outputfilename)),
                                           config, &printed);
    if (!succeeded)
        collect_texture_failure(printed, error);
    return succeeded;
}

}  // namespace oiio
