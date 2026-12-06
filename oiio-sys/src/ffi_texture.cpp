#include "ffi_pixel.h"
#include "ffi_texture.h"
#include "oiio-sys/src/texture.rs.h"

#include <Imath/ImathVec.h>

#include <limits>
#include <string>
#include <vector>

namespace oiio {
namespace {

inline OIIO::string_view
to_string_view(const rust::Str text) noexcept
{
    return OIIO::string_view(text.data(), text.size());
}

// Clamp an option that crossed the bridge as an integer back onto its enum,
// so a value from outside cannot select something OpenImageIO does not have.
template<typename Enum>
inline Enum
to_enum(int value, int limit, Enum fallback)
{
    if (value < 0 || value >= limit)
        return fallback;
    return static_cast<Enum>(value);
}

OIIO::TextureOpt
to_texture_opt(const TextureLookupOptions& options)
{
    OIIO::TextureOpt opt;
    opt.firstchannel = options.first_channel;
    opt.subimage     = options.subimage;
    opt.swrap        = to_enum(options.s_wrap, int(OIIO::Tex::Wrap::Last),
                               OIIO::Tex::Wrap::Default);
    opt.twrap        = to_enum(options.t_wrap, int(OIIO::Tex::Wrap::Last),
                               OIIO::Tex::Wrap::Default);
    opt.mipmode      = to_enum(options.mip_mode, 5, OIIO::Tex::MipMode::Default);
    opt.interpmode   = to_enum(options.interp_mode, 4,
                               OIIO::Tex::InterpMode::SmartBicubic);
    opt.sblur        = options.s_blur;
    opt.tblur        = options.t_blur;
    opt.swidth       = options.s_width;
    opt.twidth       = options.t_width;
    opt.fill         = options.fill;
    opt.conservative_filter = options.conservative_filter;
    opt.anisotropic         = options.anisotropic;
    return opt;
}

rust::String
take_texture_error(TextureSystem& texturesystem)
{
    const std::string error = texturesystem.geterror(true);
    return rust::String::lossy(error.data(), error.size());
}

// One lookup target, by name or by handle; the difference between the two
// public paths is confined to how get_texture_info is asked.
struct LookupTarget {
    TextureSystem& system;
    OIIO::ustring name;
    OIIO::TextureSystem::TextureHandle* handle = nullptr;

    bool info(int subimage, const char* dataname, int* value) const
    {
        // A malformed UDIM-like name ("+<UDIM>.exr") throws std::regex_error
        // out of OpenImageIO's udim_setup, which compiles the pattern
        // unguarded (imagecache.cpp:4159); uncaught it would cross the cxx
        // noexcept boundary and abort the process. A thrown probe is a
        // failed probe.
        try {
            if (handle)
                return system.get_texture_info(handle, nullptr, subimage,
                                               OIIO::ustring(dataname),
                                               OIIO::TypeInt, value);
            return system.get_texture_info(name, subimage,
                                           OIIO::ustring(dataname),
                                           OIIO::TypeInt, value);
        } catch (const std::exception&) {
            return false;
        }
    }

    // Whether the target is a UDIM set. Asked of is_udim rather than of the
    // "udim" info query, which libraries before 3.2.3.0 know only as "UDIM":
    // the lowercase name falls into the tile aggregate, which answers true
    // with an uninitialised value when no tile is readable.
    bool is_udim() const
    {
        try {
            return handle ? system.is_udim(handle) : system.is_udim(name);
        } catch (const std::exception&) {
            return false;
        }
    }

    // Whether any populated tile of a UDIM set can be read, asked of the
    // tiles one at a time and stopping at the first that answers. The
    // aggregate the set reports for itself cannot be used for this: until
    // 3.2.3.0 it answers true with an uninitialised count when no tile is
    // readable (upstream #5662), and from 3.2.3.0 it answers false, which is
    // also its answer for readable tiles that disagree. Asking the tiles
    // gives the same decision on every library.
    bool any_tile_readable() const
    {
        std::vector<OIIO::ustring> tiles;
        int nutiles = 0;
        int nvtiles = 0;
        try {
            if (handle)
                system.inventory_udim(handle, nullptr, tiles, nutiles,
                                      nvtiles);
            else
                system.inventory_udim(name, tiles, nutiles, nvtiles);
        } catch (const std::exception&) {
            return false;
        }
        for (const OIIO::ustring& tile : tiles) {
            if (tile.empty())
                continue;
            int exists = 0;
            try {
                if (system.get_texture_info(tile, 0, OIIO::ustring("exists"),
                                            OIIO::TypeInt, &exists)
                    && exists)
                    return true;
            } catch (const std::exception&) {
            }
        }
        return false;
    }

    // Whether a texture lookup at (s, t) lands on a UDIM tile that is not
    // there or cannot be read. OpenImageIO resolves the tile with the same
    // call and answers with missing_texture when the result is null or
    // broken (texturesys.cpp:1581 and :1594 at v3.2.3.0, :1578 and :1591 at
    // v3.1.12.0); "exists" is file && !broken after the same verify_file.
    // A plain file never lands on a lost tile here: prepare_lookup already
    // answered for one that cannot be opened.
    bool lands_on_lost_tile(float s, float t) const
    {
        if (!is_udim())
            return false;
        try {
            OIIO::TextureSystem::TextureHandle* tile
                = handle ? system.resolve_udim(handle, nullptr, s, t)
                         : system.resolve_udim(name, s, t);
            if (!tile)
                return true;
            int exists = 0;
            return !system.get_texture_info(tile, nullptr, 0,
                                            OIIO::ustring("exists"),
                                            OIIO::TypeInt, &exists)
                   || !exists;
        } catch (const std::exception&) {
            return false;
        }
    }
};

enum class Prepared { Proceed, AnswerMissing, Refused };

// The shared preamble of every filtered lookup: bound the result slice, wire
// the missing color, and validate subimage and firstchannel against the
// file. OpenImageIO checks neither: subimageinfo() indexes m_subimages with
// an OIIO_DASSERT that release builds compile out, and while the samplers
// clamp the channel *count* they compute their texel addresses from the raw
// firstchannel, so both walk off the end of a cached tile. A tile carries
// only OIIO_SIMD_MAX_SIZE_BYTES of slack past its last texel.
//
// Sets `asked` to the channel count the lookup should request: asking for
// more channels than remain is allowed and documented — the extra ones take
// the fill value — but OpenImageIO does not implement it that way past four
// channels (it recurses, walking firstchannel upward with no bound), so the
// lookup asks only for what exists and the caller fills the rest.
//
// AnswerMissing means the file, or every populated tile of a UDIM set,
// cannot be opened and a missing color is set: the caller fills the result
// itself and never reaches OpenImageIO's lookup. The probe also fails for an
// existing UDIM set whose readable tiles disagree on the answer; only a file
// that cannot be opened may bypass the bounds checks, because an existing
// file would carry the raw subimage into an unchecked vector index upstream.
//
// The exact missing-color fill. OpenImageIO's own fill would repeat the
// color's first four values across wider lookups — its >4-channel recursion
// advances the result pointer but never the missingcolor pointer — so the
// shim answers directly; the color was validated to one value per result
// channel before it was wired into the options.
void
fill_missing(rust::Slice<const float> missing_color, rust::Slice<float> result)
{
    for (std::size_t i = 0; i < result.size(); ++i)
        result[i] = missing_color[i];
}

// Run one lookup of `asked` channels. OpenImageIO answers a lookup wider
// than four channels by recursing in four-channel chunks, advancing the
// result and firstchannel but never the missing color (texturesys.cpp:1543,
// environment.cpp:303 at v3.2.3.0; :1540 and :303 at v3.1.12.0), so each
// chunk that reaches missing_texture (texturesys.cpp:1449 at v3.2.3.0, :1446
// at v3.1.12.0) restarts at the color's first value. With a missing color
// set the shim splits the lookup itself and hands each chunk its own part of
// the color, so OpenImageIO never recurses. Each chunk gets a fresh copy of
// the options, and the split stops at the first chunk that fails, as
// OpenImageIO's own does. prepare_lookup and lands_on_lost_tile answer the
// cases they can see before the lookup; this covers a texture that becomes
// unreadable between the probe and the lookup.
template<typename Lookup>
bool
lookup_in_chunks(const OIIO::TextureOpt& opt, int asked, float* result,
                 Lookup&& lookup)
{
    if (!opt.missingcolor || asked <= 4) {
        OIIO::TextureOpt whole = opt;
        return lookup(whole, asked, result);
    }
    for (int first = 0; first < asked; first += 4) {
        OIIO::TextureOpt chunk = opt;
        chunk.firstchannel     = opt.firstchannel + first;
        chunk.missingcolor     = opt.missingcolor + first;
        if (!lookup(chunk, std::min(4, asked - first), result + first))
            return false;
    }
    return true;
}

Prepared
prepare_lookup(const LookupTarget& target, OIIO::TextureOpt& opt,
               rust::Slice<const float> missing_color,
               rust::Slice<float> result, int& asked, rust::String& error)
{
    error = rust::String();
    if (result.empty()
        || result.size() > std::size_t(std::numeric_limits<int>::max())) {
        error = rust::String::lossy(
            "the result slice must hold between one and INT_MAX channels");
        return Prepared::Refused;
    }
    if (!missing_color.empty()) {
        // missing_texture() reads missingcolor[0..nchannels), so a short
        // slice would be read past its end.
        if (missing_color.size() < result.size()) {
            error = rust::String::lossy(
                "the missing color needs one value per result channel");
            return Prepared::Refused;
        }
        opt.missingcolor = missing_color.data();
    }

    // A UDIM set none of whose tiles can be read is as lost as a missing
    // file. Decided from the tiles before the set's own aggregate is asked,
    // because that aggregate is only trustworthy once one tile is readable:
    // see LookupTarget::any_tile_readable.
    if (target.is_udim() && !target.any_tile_readable()) {
        (void)target.system.geterror(true);
        if (opt.missingcolor)
            return Prepared::AnswerMissing;
        error = rust::String::lossy("no tile of the UDIM set can be read");
        return Prepared::Refused;
    }

    int subimages       = 0;
    const bool answered = target.info(0, "subimages", &subimages);
    if (!answered || subimages <= 0) {
        int exists = 0;
        (void)target.info(0, "exists", &exists);
        // Only a file that cannot be opened may take the missing color. A
        // probe that failed outright on an existing file stays a refusal:
        // a UDIM set with readable tiles that disagree answers false, and
        // filling a missing color there would lie.
        const bool unreadable = !exists;
        if (opt.missingcolor && unreadable) {
            (void)target.system.geterror(true);
            return Prepared::AnswerMissing;
        }
        error = take_texture_error(target.system);
        if (error.empty())
            error = rust::String::lossy(
                unreadable ? "the texture could not be opened"
                           : "the texture exists but could not answer its "
                             "subimage count; for a UDIM pattern, its tiles "
                             "may disagree");
        return Prepared::Refused;
    }
    if (opt.subimage < 0 || opt.subimage >= subimages) {
        error = rust::String::lossy(OIIO::Strutil::fmt::format(
            "subimage {} does not exist; the texture has {}", opt.subimage,
            subimages));
        return Prepared::Refused;
    }

    int channels          = 0;
    const bool ch_answered = target.info(opt.subimage, "channels", &channels);
    if (!ch_answered || channels <= 0) {
        error = take_texture_error(target.system);
        if (error.empty())
            error = rust::String::lossy(
                "the texture did not report a channel count");
        return Prepared::Refused;
    }
    if (opt.firstchannel < 0 || opt.firstchannel >= channels) {
        error = rust::String::lossy(OIIO::Strutil::fmt::format(
            "first channel {} is outside the texture's {} channels",
            opt.firstchannel, channels));
        return Prepared::Refused;
    }

    asked = std::min(int(result.size()), channels - opt.firstchannel);
    return Prepared::Proceed;
}

// OpenImageIO's environment lookup has no UDIM handling: it hands the
// unresolved set to the sampler, which finds no subimage on it and answers
// with missing_texture (environment.cpp:350 at v3.2.3.0 and v3.1.12.0). With
// a missing color that reports an existing set as missing; without one it
// fails with a message about subimages. A set with a readable tile is
// therefore refused here, after prepare_lookup, so a set none of whose
// tiles can be read still takes the missing color like a missing file.
bool
environment_can_sample(const LookupTarget& target, rust::String& error)
{
    if (!target.is_udim())
        return true;
    error = rust::String::lossy(
        "an environment lookup cannot sample a UDIM set, which OpenImageIO "
        "supports only for texture lookups; pass a single environment map");
    return false;
}

}  // namespace

std::shared_ptr<TextureSystem>
texturesystem_create(bool shared)
{
    return OIIO::TextureSystem::create(shared);
}

bool
texturesystem_texture(TextureSystem& texturesystem, const rust::Str filename,
                      const TextureLookupOptions& options,
                      rust::Slice<const float> missing_color, float s, float t,
                      float dsdx, float dtdx, float dsdy, float dtdy,
                      rust::Slice<float> result, rust::String& error)
{
    if (detail::malformed_udim_pattern(to_string_view(filename))) {
        // Stopped before find_file: OpenImageIO would throw compiling the
        // tile regex and leak a file-cache bin lock (see ffi_pixel.h).
        error = rust::String::lossy(
            "the UDIM-like name cannot form a valid tile pattern");
        return false;
    }
    OIIO::TextureOpt opt = to_texture_opt(options);
    const OIIO::ustring name(filename.data(), filename.size());
    int asked = 0;
    const LookupTarget target { texturesystem, name };
    switch (prepare_lookup(target, opt, missing_color, result, asked, error)) {
    case Prepared::Refused: return false;
    case Prepared::AnswerMissing: fill_missing(missing_color, result); return true;
    case Prepared::Proceed: break;
    }

    if (opt.missingcolor && target.lands_on_lost_tile(s, t)) {
        // Answered here rather than by OpenImageIO, which fills only the
        // channels it is asked for and would leave the rest to the fill.
        (void)texturesystem.geterror(true);
        fill_missing(missing_color, result);
        return true;
    }
    if (!lookup_in_chunks(opt, asked, result.data(),
                          [&](OIIO::TextureOpt& chunk, int n, float* out) {
                              return texturesystem.texture(name, chunk, s, t,
                                                           dsdx, dtdx, dsdy,
                                                           dtdy, n, out);
                          })) {
        error = take_texture_error(texturesystem);
        return false;
    }
    for (int channel = asked; channel < int(result.size()); ++channel)
        result[std::size_t(channel)] = opt.fill;
    return true;
}

bool
texturesystem_texture_by_handle(TextureSystem& texturesystem,
                                TextureHandle* handle,
                                const TextureLookupOptions& options,
                                rust::Slice<const float> missing_color,
                                float s, float t, float dsdx, float dtdx,
                                float dsdy, float dtdy,
                                rust::Slice<float> result, rust::String& error)
{
    if (!handle) {
        error = rust::String::lossy("the texture handle is null");
        return false;
    }
    OIIO::TextureOpt opt = to_texture_opt(options);
    int asked            = 0;
    const LookupTarget target { texturesystem, OIIO::ustring(), handle };
    switch (prepare_lookup(target, opt, missing_color, result, asked, error)) {
    case Prepared::Refused: return false;
    case Prepared::AnswerMissing: fill_missing(missing_color, result); return true;
    case Prepared::Proceed: break;
    }

    if (opt.missingcolor && target.lands_on_lost_tile(s, t)) {
        // As in texturesystem_texture.
        (void)texturesystem.geterror(true);
        fill_missing(missing_color, result);
        return true;
    }
    if (!lookup_in_chunks(opt, asked, result.data(),
                          [&](OIIO::TextureOpt& chunk, int n, float* out) {
                              return texturesystem.texture(handle, nullptr,
                                                           chunk, s, t, dsdx,
                                                           dtdx, dsdy, dtdy,
                                                           n, out);
                          })) {
        error = take_texture_error(texturesystem);
        return false;
    }
    for (int channel = asked; channel < int(result.size()); ++channel)
        result[std::size_t(channel)] = opt.fill;
    return true;
}

bool
texturesystem_environment(TextureSystem& texturesystem,
                          const rust::Str filename,
                          const TextureLookupOptions& options,
                          rust::Slice<const float> missing_color, float r_x,
                          float r_y, float r_z, float drdx_x, float drdx_y,
                          float drdx_z, float drdy_x, float drdy_y,
                          float drdy_z, rust::Slice<float> result,
                          rust::String& error)
{
    // The bounds and fill are the plain texture lookup's, shared through
    // prepare_lookup; the past-the-file channel fill is done here because
    // OpenImageIO zero-fills instead of honouring the fill value. Derivative
    // outputs are not exposed: upstream's zeroing loop dereferences the
    // second output when only one is given.
    if (detail::malformed_udim_pattern(to_string_view(filename))) {
        error = rust::String::lossy(
            "the UDIM-like name cannot form a valid tile pattern");
        return false;
    }
    OIIO::TextureOpt opt = to_texture_opt(options);
    const OIIO::ustring name(filename.data(), filename.size());
    int asked = 0;
    const LookupTarget target { texturesystem, name };
    switch (prepare_lookup(target, opt, missing_color, result, asked, error)) {
    case Prepared::Refused: return false;
    case Prepared::AnswerMissing: fill_missing(missing_color, result); return true;
    case Prepared::Proceed: break;
    }
    if (!environment_can_sample(target, error))
        return false;

    if (!lookup_in_chunks(
            opt, asked, result.data(),
            [&](OIIO::TextureOpt& chunk, int n, float* out) {
                return texturesystem.environment(
                    name, chunk, Imath::V3f(r_x, r_y, r_z),
                    Imath::V3f(drdx_x, drdx_y, drdx_z),
                    Imath::V3f(drdy_x, drdy_y, drdy_z), n, out);
            })) {
        error = take_texture_error(texturesystem);
        return false;
    }
    for (int channel = asked; channel < int(result.size()); ++channel)
        result[std::size_t(channel)] = opt.fill;
    return true;
}

bool
texturesystem_environment_by_handle(TextureSystem& texturesystem,
                                    TextureHandle* handle,
                                    const TextureLookupOptions& options,
                                    rust::Slice<const float> missing_color,
                                    float r_x, float r_y, float r_z,
                                    float drdx_x, float drdx_y, float drdx_z,
                                    float drdy_x, float drdy_y, float drdy_z,
                                    rust::Slice<float> result,
                                    rust::String& error)
{
    if (!handle) {
        error = rust::String::lossy("the texture handle is null");
        return false;
    }
    OIIO::TextureOpt opt = to_texture_opt(options);
    int asked            = 0;
    const LookupTarget target { texturesystem, OIIO::ustring(), handle };
    switch (prepare_lookup(target, opt, missing_color, result, asked, error)) {
    case Prepared::Refused: return false;
    case Prepared::AnswerMissing: fill_missing(missing_color, result); return true;
    case Prepared::Proceed: break;
    }
    if (!environment_can_sample(target, error))
        return false;

    if (!lookup_in_chunks(
            opt, asked, result.data(),
            [&](OIIO::TextureOpt& chunk, int n, float* out) {
                return texturesystem.environment(
                    handle, nullptr, chunk, Imath::V3f(r_x, r_y, r_z),
                    Imath::V3f(drdx_x, drdx_y, drdx_z),
                    Imath::V3f(drdy_x, drdy_y, drdy_z), n, out);
            })) {
        error = take_texture_error(texturesystem);
        return false;
    }
    for (int channel = asked; channel < int(result.size()); ++channel)
        result[std::size_t(channel)] = opt.fill;
    return true;
}

TextureHandle*
texturesystem_get_texture_handle(TextureSystem& texturesystem,
                                 const rust::Str filename)
{
    // Stopped before find_file: OpenImageIO would throw compiling the tile
    // regex and leak a file-cache bin lock (see ffi_pixel.h). The catch is
    // belt and braces.
    if (detail::malformed_udim_pattern(to_string_view(filename)))
        return nullptr;
    try {
        return texturesystem.get_texture_handle(
            OIIO::ustring(filename.data(), filename.size()));
    } catch (const std::exception&) {
        return nullptr;
    }
}

bool
texturesystem_handle_good(TextureSystem& texturesystem, TextureHandle* handle)
{
    return handle && texturesystem.good(handle);
}

bool
texturesystem_handle_exists(TextureSystem& texturesystem, TextureHandle* handle)
{
    // good() alone is only the broken flag, which a never-opened record has
    // not earned yet — a handle to a missing file passes it. The exists
    // query verifies the file (opening its header if needed) and eats any
    // error it generates, by upstream design.
    if (!handle)
        return false;
    int exists = 0;
    if (!texturesystem.get_texture_info(handle, nullptr, 0,
                                        OIIO::ustring("exists"), OIIO::TypeInt,
                                        &exists))
        return false;
    return exists != 0;
}

rust::String
texturesystem_handle_filename(TextureSystem& texturesystem,
                              TextureHandle* handle)
{
    if (!handle)
        return rust::String();
    const OIIO::ustring name = texturesystem.filename_from_handle(handle);
    if (!name.size())
        return rust::String();
    return rust::String::lossy(name.data(), name.size());
}

rust::String
texturesystem_geterror(TextureSystem& texturesystem)
{
    const std::string error = texturesystem.geterror(true);
    return rust::String::lossy(error.data(), error.size());
}

bool
texturesystem_is_udim(TextureSystem& texturesystem, const rust::Str filename)
{
    // A name that cannot even be compiled into a tile pattern is not a
    // usable UDIM set; stopping it here also keeps OpenImageIO from
    // throwing mid-lock (see ffi_pixel.h).
    if (detail::malformed_udim_pattern(to_string_view(filename)))
        return false;
    try {
        return texturesystem.is_udim(
            OIIO::ustring(filename.data(), filename.size()));
    } catch (const std::exception&) {
        return false;
    }
}

rust::String
texturesystem_resolve_udim(TextureSystem& texturesystem,
                           const rust::Str pattern, float s, float t)
{
    if (detail::malformed_udim_pattern(to_string_view(pattern)))
        return rust::String();
    try {
        const OIIO::ustring name(pattern.data(), pattern.size());
        OIIO::TextureSystem::TextureHandle* handle
            = texturesystem.resolve_udim(name, s, t);
        if (!handle)
            return rust::String();
        const OIIO::ustring resolved
            = texturesystem.filename_from_handle(handle);
        return rust::String::lossy(resolved.data(), resolved.size());
    } catch (const std::exception&) {
        // Regex barrier; an uncompilable pattern resolves nothing.
        return rust::String();
    }
}

void
texturesystem_inventory_udim(TextureSystem& texturesystem,
                             const rust::Str pattern,
                             rust::Vec<rust::String>& filenames, int& nutiles,
                             int& nvtiles)
{
    const OIIO::ustring name(pattern.data(), pattern.size());
    std::vector<OIIO::ustring> tiles;
    nutiles = 0;
    nvtiles = 0;
    if (detail::malformed_udim_pattern(to_string_view(pattern))) {
        filenames.clear();
        return;
    }
    try {
        texturesystem.inventory_udim(name, tiles, nutiles, nvtiles);
    } catch (const std::exception&) {
        // Regex barrier; an uncompilable pattern has no inventory.
        tiles.clear();
        nutiles = 0;
        nvtiles = 0;
    }
    filenames.clear();
    filenames.reserve(tiles.size());
    for (const OIIO::ustring& tile : tiles) {
        // An unpopulated tile is a default ustring whose data pointer is
        // null; hand it over as an empty string rather than a null read.
        if (tile.size())
            filenames.push_back(rust::String::lossy(tile.data(), tile.size()));
        else
            filenames.push_back(rust::String());
    }
}

bool
texturesystem_attribute_int(TextureSystem& texturesystem, const rust::Str name,
                            int value)
{
    return texturesystem.attribute(to_string_view(name), value);
}

bool
texturesystem_attribute_float(TextureSystem& texturesystem,
                              const rust::Str name, float value)
{
    return texturesystem.attribute(to_string_view(name), value);
}

rust::String
texturesystem_getstats(const TextureSystem& texturesystem, int level)
{
    const std::string stats = texturesystem.getstats(level);
    return rust::String::lossy(stats.data(), stats.size());
}

void
texturesystem_invalidate(TextureSystem& texturesystem, const rust::Str filename,
                         bool force)
{
    texturesystem.invalidate(OIIO::ustring(filename.data(), filename.size()),
                             force);
}

void
texturesystem_invalidate_all(TextureSystem& texturesystem, bool force)
{
    texturesystem.invalidate_all(force);
}

bool
texturesystem_resolution(TextureSystem& texturesystem, const rust::Str filename,
                         rust::Slice<int> resolution)
{
    if (resolution.size() < 2)
        return false;
    resolution[0] = 0;
    resolution[1] = 0;

    if (detail::malformed_udim_pattern(to_string_view(filename)))
        return false;
    const OIIO::ustring name(filename.data(), filename.size());
    int values[2] = { 0, 0 };
    try {
        if (!texturesystem.get_texture_info(name, 0,
                                            OIIO::ustring("resolution"),
                                            OIIO::TypeDesc(OIIO::TypeDesc::INT,
                                                           2),
                                            values))
            return false;
    } catch (const std::exception&) {
        // Regex barrier, as in LookupTarget::info.
        return false;
    }
    resolution[0] = values[0];
    resolution[1] = values[1];
    return true;
}

}  // namespace oiio
