#pragma once

// Checks and repairs shared by the DeepData shims (ffi_deepdata.cpp) and the
// deep ImageBufAlgo shims (ffi_imagebufalgo.cpp), which reach the same
// DeepData code through different doors. Line numbers are deepdata.cpp at
// v3.2.3.0 unless another file is named.

#include <OpenImageIO/deepdata.h>
#include <OpenImageIO/fmath.h>
#include <OpenImageIO/strutil.h>

#include <algorithm>
#include <cstdint>
#include <exception>
#include <numeric>
#include <string>
#include <utility>
#include <vector>

namespace oiio::deep_guard {

using OIIO::DeepData;

// ---------------------------------------------------------------------------
// Deferred allocation
// ---------------------------------------------------------------------------

// DeepData allocates its sample storage on the first non-const access. Until
// then set_samples only records the counts (:545-560) and the const data_ptr
// answers NULL (:645-651). deep_value reads that NULL as zero, but
// copy_deep_pixel memcpys from it (:931-933), an access violation, and
// copy_deep_sample treats it as failure (:872-876) after merge_deep_pixels has
// already grown the destination pixel to take the copies (:1179).
//
// all_data() is const and performs the allocation itself (:841-846), zeroing
// every counted sample, which is what deep_value already reports for them. So
// doing it first makes the copies read what every other accessor reads, and
// leaves an image that is already allocated exactly as it was.
//
// It changes a logically const object, as all_data and get_pointers always
// have; neither ImageBuf nor DeepImage is Sync, so no other thread can be
// reading it. It allocates the whole image's samples, not only the pixels the
// call touches, as the first write does. The allocation can throw, and every
// caller is noexcept through cxx.
inline bool
materialise(const DeepData* deep, std::string& error)
{
    if (!deep || deep->allocated() || deep->pixels() <= 0)
        return true;
    try {
        (void)deep->all_data();
        return true;
    } catch (const std::exception& exception) {
        error = exception.what();
        if (error.empty())
            error = "out of memory";
        return false;
    }
}

// ---------------------------------------------------------------------------
// Sample order
// ---------------------------------------------------------------------------

// The order DeepData::sort puts a pixel in: by Z, then by Zback, which
// Zback_channel() makes Z when there is none, with a stable sort so samples
// that tie on both keep their stored order (SampleComparator, :1031-1051, and
// sort, :1064-1090). `layout` supplies the channel roles and `values` the
// samples, which differ when a pixel is about to be copied into an image with
// its own channel table.
struct SampleOrder {
    const DeepData& values;
    int64_t pixel;
    int z;
    int zback;

    bool operator()(int i, int j) const
    {
        const float iz = values.deep_value(pixel, z, i);
        const float jz = values.deep_value(pixel, z, j);
        if (iz < jz)
            return true;
        if (iz > jz)
            return false;
        return values.deep_value(pixel, zback, i)
               < values.deep_value(pixel, zback, j);
    }
};

inline SampleOrder
sample_order(const DeepData& layout, const DeepData& values, int64_t pixel)
{
    return SampleOrder { values, pixel, layout.Z_channel(),
                         layout.Zback_channel() };
}

// Whether DeepData::sort would leave the pixel exactly as it is. Without a Z
// channel sort does nothing (:1067-1068), so every pixel counts as sorted.
inline bool
is_sorted(const DeepData& layout, const DeepData& values, int64_t pixel)
{
    if (layout.Z_channel() < 0)
        return true;
    const SampleOrder before = sample_order(layout, values, pixel);
    const int n              = values.samples(pixel);
    for (int s = 1; s < n; ++s)
        if (before(s, s - 1))
            return false;
    return true;
}

inline bool
same_value(float a, float b)
{
    return a == b || (a != a && b != b);
}

// opaque_z returns the far side of the first opaque sample in storage order,
// or the first sample's Z when there are no alpha channels (:1218-1255). It
// is documented against sorted samples. This says whether its answer would
// change if the pixel were sorted first, so a caller is refused only when the
// order actually changes the answer.
inline bool
opaque_z_depends_on_order(const DeepData& deep, int64_t pixel)
{
    const int n  = deep.samples(pixel);
    const int cZ = deep.Z_channel();
    if (n < 2 || cZ < 0 || is_sorted(deep, deep, pixel))
        return false;
    const SampleOrder before = sample_order(deep, deep, pixel);

    const int cA = deep.A_channel(), cAR = deep.AR_channel(),
              cAG = deep.AG_channel(), cAB = deep.AB_channel();
    if (cAR < 0 || cAG < 0 || cAB < 0) {
        int nearest = 0;
        for (int s = 1; s < n; ++s)
            if (before(s, nearest))
                nearest = s;
        return !same_value(deep.deep_value(pixel, cZ, 0),
                           deep.deep_value(pixel, cZ, nearest));
    }

    const auto opaque = [&](int s) {
        const float alpha = cA >= 0 ? deep.deep_value(pixel, cA, s)
                                    : (deep.deep_value(pixel, cAR, s)
                                       + deep.deep_value(pixel, cAG, s)
                                       + deep.deep_value(pixel, cAB, s))
                                          / 3.0f;
        return alpha >= 1.0f;
    };
    int stored = -1, sorted = -1;
    for (int s = 0; s < n; ++s) {
        if (!opaque(s))
            continue;
        if (stored < 0)
            stored = s;
        // Strictly before, so a tie keeps the earlier sample, as the stable
        // sort does.
        if (sorted < 0 || before(s, sorted))
            sorted = s;
    }
    if (stored < 0)
        return false;
    const int cZback = deep.Zback_channel();
    return !same_value(deep.deep_value(pixel, cZback, stored),
                       deep.deep_value(pixel, cZback, sorted));
}

// occlusion_cull keeps everything up to the first sample, in storage order,
// whose alpha is at least one (:1263-1276). This says whether the samples it
// keeps would be different ones if the pixel were sorted first.
inline bool
occlusion_cull_depends_on_order(const DeepData& layout, const DeepData& values,
                                int64_t pixel)
{
    const int cA = layout.A_channel();
    const int n  = values.samples(pixel);
    if (cA < 0 || n < 2 || is_sorted(layout, values, pixel))
        return false;
    const auto opaque = [&](int s) {
        return values.deep_value(pixel, cA, s) >= 1.0f;
    };

    int stored = -1;
    for (int s = 0; s < n && stored < 0; ++s)
        if (opaque(s))
            stored = s;
    if (stored < 0)
        return false;  // nothing is culled in either order

    std::vector<int> order(n);
    std::iota(order.begin(), order.end(), 0);
    std::stable_sort(order.begin(), order.end(),
                     sample_order(layout, values, pixel));
    int sorted = -1;
    for (int position = 0; position < n && sorted < 0; ++position)
        if (opaque(order[position]))
            sorted = position;

    // Stored order keeps samples 0..stored; sorted order keeps the samples
    // at positions 0..sorted. The same count of the same samples is the same
    // answer.
    if (stored != sorted)
        return true;
    for (int position = 0; position <= sorted; ++position)
        if (order[position] > stored)
            return true;
    return false;
}

// deep_holdout copies the source pixel and then discards from the first
// sample, in storage order, that lies past the frontier
// (imagebufalgo_deep.cpp:423-428), and from the first whose far side lies past
// it once the spanning samples are split (:430-437, which the crate's repair
// runs unconditionally). A sample stored after either of those is lost even
// when it lies in front. This says whether any sample in front of the
// frontier is stored after one that starts such a discard, in a pixel that is
// not sorted. A sorted pixel can only show that shape through samples that
// overlap in depth, which sorting would not change, so it is left alone.
inline bool
holdout_depends_on_order(const DeepData& layout, const DeepData& values,
                         int64_t pixel, float frontier)
{
    const int z = layout.Z_channel();
    if (z < 0 || is_sorted(layout, values, pixel))
        return false;
    const int zback  = layout.Zback_channel();
    bool discarding  = false;
    const int n      = values.samples(pixel);
    for (int s = 0; s < n; ++s) {
        const float zf = values.deep_value(pixel, z, s);
        const float zb = values.deep_value(pixel, zback, s);
        const bool in_front = zf < frontier
                              || (zf == frontier && zb <= frontier);
        if (discarding && in_front)
            return true;
        if (zf > frontier || zb > frontier)
            discarding = true;
    }
    return false;
}

// ---------------------------------------------------------------------------
// Layer alpha
// ---------------------------------------------------------------------------

// DeepData::init pairs every colour channel with an alpha for split and
// merge_overlaps to scale it by (:401-431). For `layer.R` it looks for
// `layer.AR` and, failing that, takes the image's first alpha-named channel,
// which is whichever `A` or `*.A` comes first. It never tries `layer.A`. So in
// an image with a main `A` and a `diffuse.A`, `diffuse.R` is split and merged
// by the main alpha. OpenEXR's layers nest, and a channel's alpha is the one
// in its own layer or, failing that, the nearest enclosing layer, never a
// sibling's.
struct AlphaPairing {
    int channel;   // the colour channel
    int used;      // the alpha OpenImageIO pairs it with, or -1
    int intended;  // the alpha of its own or an enclosing layer, or -1
};

inline bool
is_or_endswithdot(OIIO::string_view name, OIIO::string_view suffix)
{
    // The same test DeepData::init uses (:337-342).
    return OIIO::Strutil::iequals(name, suffix)
           || (name.size() > suffix.size()
               && OIIO::Strutil::iends_with(name, suffix)
               && name[name.size() - suffix.size() - 1] == '.');
}

inline int
find_channel(const DeepData& deep, const std::string& name)
{
    for (int c = 0; c < deep.channels(); ++c)
        if (OIIO::Strutil::iequals(deep.channelname(c), name))
            return c;
    return -1;
}

// Every colour channel whose alpha OpenImageIO picks differently from the
// layer rule. Channels are skipped exactly as DeepData::init skips them: the
// Z and Zback it found, by index, and UINT32 channels, then anything it treats
// as an alpha of its own.
inline std::vector<AlphaPairing>
mispaired_alphas(const DeepData& layout)
{
    std::vector<AlphaPairing> pairs;
    const int z     = layout.Z_channel();
    const int zback = layout.Zback_channel() != z ? layout.Zback_channel()
                                                  : -1;
    for (int c = 0; c < layout.channels(); ++c) {
        if (c == z || c == zback
            || layout.channeltype(c) == OIIO::TypeDesc::UINT32)
            continue;
        const OIIO::string_view name = layout.channelname(c);
        if (is_or_endswithdot(name, "A") || is_or_endswithdot(name, "AR")
            || is_or_endswithdot(name, "AG") || is_or_endswithdot(name, "AB")
            || is_or_endswithdot(name, "Alpha"))
            continue;

        const size_t dot = name.find_last_of('.');
        const std::string prefix = dot == OIIO::string_view::npos
                                       ? std::string()
                                       : std::string(name.substr(0, dot + 1));
        const std::string suffix = dot == OIIO::string_view::npos
                                       ? std::string(name)
                                       : std::string(name.substr(dot + 1));
        if (find_channel(layout, prefix + "A" + suffix) >= 0)
            continue;  // both rules take this one

        int intended      = -1;
        std::string layer = prefix;
        while (intended < 0) {
            intended = find_channel(layout, layer + "A");
            if (intended < 0)
                intended = find_channel(layout, layer + "Alpha");
            if (layer.empty())
                break;
            // "a.b." becomes "a.", and "a." becomes the root.
            layer.pop_back();
            const size_t outer = layer.find_last_of('.');
            layer = outer == std::string::npos ? std::string()
                                               : layer.substr(0, outer + 1);
        }

        const int used = layout.A_channel();
        if (used != intended)
            pairs.push_back(AlphaPairing { c, used, intended });
    }
    return pairs;
}

// Which samples a single-pixel operation scales by their alpha.
enum class Touched : int {
    // split(depth) scales only the samples that span the depth (:952-1024),
    // and only when there is a Zback channel to give them an extent.
    spanning_depth = 0,
    // merge_overlaps combines runs of samples whose Z and Zback are equal
    // (:1096-1159).
    exact_overlaps = 1,
};

// Whether OpenImageIO's alpha and the layer's alpha hold different values in
// any sample the operation touches. Where they agree, as they do when a
// renderer writes every layer's alpha equal to the main one, OpenImageIO's
// answer is the right one and nothing needs refusing. Both sides are clamped
// as split and merge_overlaps clamp them. A colour channel with no alpha of its
// own counts as opaque, which is how split treats it.
inline bool
alpha_values_differ(const DeepData& values, int64_t pixel,
                    const AlphaPairing& pair, int sample)
{
    const auto alpha = [&](int channel) {
        return channel < 0 ? 1.0f
                           : OIIO::clamp(values.deep_value(pixel, channel,
                                                           sample),
                                         0.0f, 1.0f);
    };
    return !same_value(alpha(pair.used), alpha(pair.intended));
}

inline std::string
describe(const DeepData& layout, const AlphaPairing& pair)
{
    const std::string colour(layout.channelname(pair.channel));
    const std::string used = pair.used >= 0
                                 ? std::string(layout.channelname(pair.used))
                                 : std::string();
    const size_t dot          = colour.find_last_of('.');
    const std::string per_channel
        = dot == std::string::npos
              ? "A" + colour
              : colour.substr(0, dot + 1) + "A" + colour.substr(dot + 1);
    std::string message = "OpenImageIO scales channel \"" + colour
                          + "\" by the alpha \"" + used + "\"";
    if (pair.intended >= 0)
        message += " rather than its own layer's \""
                   + std::string(layout.channelname(pair.intended)) + "\"";
    else
        message += ", which belongs to another layer, though \"" + colour
                   + "\" has no alpha of its own";
    message += ", and the two differ in the samples this touches. Name the "
               "alpha for that channel \""
               + per_channel
               + "\", which OpenImageIO does pair with it, or composite each "
                 "layer as an image of its own";
    return message;
}

// The first conflict in one pixel of `values`, read through `layout`'s
// channel table, as a message; empty when there is none.
// `pairs` is mispaired_alphas(layout), which depends only on the channel
// layout, so a caller walking many pixels builds it once.
inline std::string
layer_alpha_conflict(const DeepData& layout,
                     const std::vector<AlphaPairing>& pairs,
                     const DeepData& values, int64_t pixel, Touched touched,
                     float depth)
{
    const int n = values.samples(pixel);
    if (n == 0 || pairs.empty())
        return std::string();

    const int z      = layout.Z_channel();
    const int zback  = layout.Zback_channel();
    const auto front = [&](int s) { return values.deep_value(pixel, z, s); };
    const auto back = [&](int s) { return values.deep_value(pixel, zback, s); };
    const auto selected = [&](int s) {
        switch (touched) {
        case Touched::spanning_depth:
            return z >= 0 && zback != z && front(s) < depth && back(s) > depth;
        case Touched::exact_overlaps: {
            if (z < 0)
                return false;
            const auto equal = [&](int a, int b) {
                return front(a) == front(b) && back(a) == back(b);
            };
            return (s > 0 && equal(s, s - 1)) || (s + 1 < n && equal(s + 1, s));
        }
        }
        return false;
    };

    for (int s = 0; s < n; ++s) {
        if (!selected(s))
            continue;
        for (const AlphaPairing& pair : pairs)
            if (alpha_values_differ(values, pixel, pair, s))
                return describe(layout, pair);
    }
    return std::string();
}

// merge_deep_pixels appends the source pixel to the destination pixel, splits
// every sample at every other sample's Z and Zback, and merges the pieces that
// then coincide (:1176-1201); when either pixel is empty it copies or does
// nothing instead (:1167-1174). So a sample is scaled by its alpha only when
// another sample's Z or Zback falls strictly inside it, when it overlaps
// another over some depth, or when it and another are points at the same
// depth. Two layered images whose samples sit at distinct depths merge
// correctly whatever their alphas, and are not refused. Both pixels are read
// through `layout`, the destination's channel table.
inline std::string
merge_layer_alpha_conflict(const DeepData& layout,
                           const std::vector<AlphaPairing>& pairs,
                           const DeepData& dst, int64_t dstpixel,
                           const DeepData& src, int64_t srcpixel)
{
    if (pairs.empty() || dst.samples(dstpixel) == 0
        || src.samples(srcpixel) == 0)
        return std::string();
    const int z = layout.Z_channel();
    if (z < 0)
        return std::string();

    struct Sample {
        const DeepData* values;
        int64_t pixel;
        int index;
        float front, back;
    };
    const int zback = layout.Zback_channel();
    std::vector<Sample> samples;
    for (const auto& [values, pixel] :
         { std::pair<const DeepData*, int64_t>(&dst, dstpixel),
           std::pair<const DeepData*, int64_t>(&src, srcpixel) })
        for (int s = 0, n = values->samples(pixel); s < n; ++s)
            samples.push_back(Sample { values, pixel, s,
                                       values->deep_value(pixel, z, s),
                                       values->deep_value(pixel, zback, s) });

    const auto touched = [&](size_t t) {
        const Sample& a = samples[t];
        for (size_t u = 0; u < samples.size(); ++u) {
            if (u == t)
                continue;
            const Sample& b = samples[u];
            const bool split = (b.front > a.front && b.front < a.back)
                               || (b.back > a.front && b.back < a.back);
            const bool overlap = std::min(a.back, b.back)
                                 > std::max(a.front, b.front);
            const bool same_point = a.front == a.back && b.front == b.back
                                    && a.front == b.front;
            if (split || overlap || same_point)
                return true;
        }
        return false;
    };

    for (size_t t = 0; t < samples.size(); ++t) {
        if (!touched(t))
            continue;
        for (const AlphaPairing& pair : pairs)
            if (alpha_values_differ(*samples[t].values, samples[t].pixel, pair,
                                    samples[t].index))
                return describe(layout, pair);
    }
    return std::string();
}

}  // namespace oiio::deep_guard
