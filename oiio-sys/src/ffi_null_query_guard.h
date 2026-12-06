#pragma once

// The two places OpenImageIO hands Strutil::parse_string a value a caller of
// this crate chose, replayed far enough to see whether that value is a blank.
// Why a blank matters, and on which libraries, is in ffi_version.h at
// library_parse_string_aborts_on_blank; this header knows nothing about
// versions, and its callers decide whether to ask it. Line numbers are
// v3.2.3.0.
//
// - The null reader. A name that does not exist on disk and carries a query,
//   such as "probe.null?note=hello", is read by the null plugin, which makes
//   each key=value an attribute (nullimageio.cpp:248-319). A value that is not
//   a number goes to parse_string (:223). ImageInput::open, ImageBuf, and the
//   ImageCache and TextureSystem behind any by-name lookup all reach it.
//
// - make_texture in update mode. When the output exists and carries the
//   input's modification time, OpenImageIO compares the output's Software tag
//   with the new "maketx:full_command_line" by tokenising both with
//   parse_string (maketexture.cpp:1184-1195, :1008-1019).
//
// Neither the parse nor its callers are bound, so the replay uses the
// library's own functions for every step, including parse_string itself,
// and stops at the one input it must not be given. That keeps the refusal
// exactly as wide as the abort: a value with text and then blanks, such as
// "abc ", is one token for the null reader and is not refused.

#include <OpenImageIO/filesystem.h>
#include <OpenImageIO/imageio.h>
#include <OpenImageIO/strutil.h>
#include <OpenImageIO/typedesc.h>

#include <cstdint>
#include <limits>
#include <map>
#include <string>

namespace oiio::null_query_guard {

// Whether reading up to `count` tokens from `text` the way the library's
// loops do hands parse_string a view that is non-empty and all blank. Each
// read is parse_string followed, when `commas`, by parse_char(','). Only
// that one input is intercepted; every other one goes to parse_string as the
// library would send it, and is safe there. Each such read consumes at least
// one character, so the loop ends with the text whatever `count` is.
inline bool
parse_reaches_a_blank(OIIO::string_view text, int64_t count, bool commas)
{
    for (int64_t read = 0; read < count && !text.empty(); ++read) {
        OIIO::string_view rest = text;
        OIIO::Strutil::skip_whitespace(rest);
        if (rest.empty())
            return true;
        OIIO::string_view token;
        OIIO::Strutil::parse_string(text, token);
        if (commas)
            OIIO::Strutil::parse_char(text, ',');
    }
    return false;
}

// The keys NullInput::open interprets itself rather than passing to
// parse_param (nullimageio.cpp:284-316).
inline bool
null_reader_keyword(const std::string& key)
{
    return key == "RES" || key == "TILE" || key == "TILES"
           || key == "CHANNELS" || key == "MIP" || key == "TEX"
           || key == "TYPE" || key == "PIXEL";
}

// Why the null reader cannot be given `name`, or an empty string when it can.
// `config` is the configuration hint the caller opens with, if any.
//
// Mirrors NullInput::open: the query must split (:248), the name must end in
// ".null" or ".nul" exactly as spelled, or the hint must set "null:force"
// (:257-260), and then parse_param (:166-230) guesses each value's type.
// With "null:force" the extension is accepted in any case, because
// ImageInput::create picks the plugin by the lower-cased extension
// (imageioplugin.cpp:657) and then opens it with the hint; without it the
// reader turns an upper-case name away before parsing anything.
//
// The refusal does not ask whether the name exists. ImageInput::create
// strips the query only from a name that does not exist (:621-627), but the
// null reader strips it whatever the name, and on POSIX a file can be called
// "x.null?note= ": create then finds no plugin for its extension, and the
// fallback that tries every reader gives the null one a turn
// (imageioplugin.cpp:723-779). So it also refuses an existing file of another
// format with such a name that an earlier reader would have claimed.
inline std::string
null_reader_refusal(const std::string& name, const OIIO::ImageSpec* config)
{
    std::map<std::string, std::string> args;
    std::string filename;
    if (name.find('?') == std::string::npos
        || !OIIO::Strutil::get_rest_arguments(name, filename, args)
        || filename.empty() || args.empty())
        return {};
    const bool exact = OIIO::Strutil::ends_with(filename, ".null")
                       || OIIO::Strutil::ends_with(filename, ".nul");
    const bool forced
        = config && config->get_int_attribute("null:force") != 0
          && (OIIO::Strutil::iends_with(filename, ".null")
              || OIIO::Strutil::iends_with(filename, ".nul"));
    if (!exact && !forced)
        return {};

    for (const auto& arg : args) {
        // nullimageio.cpp:317 skips an empty key or value.
        if (arg.first.empty() || arg.second.empty()
            || null_reader_keyword(arg.first))
            continue;
        // parse_param, step for step: a type named by the key, else by the
        // value, else guessed from the value.
        OIIO::TypeDesc type;
        OIIO::string_view paramname = arg.first;
        OIIO::string_view value     = arg.second;
        if (size_t typeportion = type.fromstring(paramname)) {
            paramname.remove_prefix(typeportion);
            OIIO::Strutil::skip_whitespace(paramname);
        } else if (size_t typeportion = type.fromstring(value)) {
            value.remove_prefix(typeportion);
            OIIO::Strutil::skip_whitespace(value);
        }
        if (type.basetype == OIIO::TypeDesc::UNKNOWN) {
            if (value.size() >= 2 && value.front() == '\"'
                && value.back() == '\"') {
                value.remove_prefix(1);
                value.remove_suffix(1);
                type = OIIO::TypeString;
            } else if (OIIO::Strutil::string_is<int>(value)) {
                type = OIIO::TypeInt;
            } else if (OIIO::Strutil::string_is<float>(value)) {
                type = OIIO::TypeFloat;
            } else {
                type = OIIO::TypeString;
            }
        }
        if (type.basetype != OIIO::TypeDesc::STRING)
            continue;
        const int64_t count = int64_t(type.numelements()) * type.aggregate;
        if (parse_reaches_a_blank(value, count, true))
            return OIIO::Strutil::fmt::format(
                "the null reader would parse the blank value of query "
                "parameter \"{}\" with Strutil::parse_string, which ends the "
                "process on this OpenImageIO; drop the parameter, give it a "
                "value, or write {}=\"\" for an empty string",
                arg.first, arg.first);
    }
    return {};
}

// Why make_texture cannot turn `input` into `output` with `config`, or an
// empty string when it can.
//
// Replays maketexture.cpp:1120-1195 up to the comparison: update mode, an
// input that exists, an output (named after the input when none is given,
// :1147-1156) that exists with the input's modification time, and a
// non-empty Software tag on it, read the way OpenImageIO reads it. Only then
// are the two command lines tokenised, by stripdir_cmd_line, which calls
// parse_string until the text is empty (:1013-1019), so a line whose
// trailing blanks are not inside an open quote ends with a blank parse.
inline std::string
update_mode_refusal(const std::string& input, std::string output,
                    const OIIO::ImageSpec& config)
{
    if (config.get_int_attribute("maketx:updatemode") == 0
        || !OIIO::Filesystem::exists(input))
        return {};
    if (output.empty()) {
        if (OIIO::Filesystem::extension(input).length() > 1)
            output = OIIO::Filesystem::replace_extension(input, ".tx");
        else
            output = ".tx";
    }
    if (!OIIO::Filesystem::exists(output)
        || OIIO::Filesystem::last_write_time(input)
               != OIIO::Filesystem::last_write_time(output))
        return {};

    // OpenImageIO opens the output by name to read its Software tag, which
    // is a null-reader open of its own when the output is called that way.
    std::string refused = null_reader_refusal(output, nullptr);
    if (!refused.empty())
        return refused;
    std::string lastcmdline;
    if (auto existing = OIIO::ImageInput::open(output))
        lastcmdline = existing->spec().get_string_attribute("Software");
    if (lastcmdline.empty())
        return {};
    const std::string newcmdline = config.get_string_attribute(
        "maketx:full_command_line");

    constexpr int64_t every_token = std::numeric_limits<int64_t>::max();
    const char* blank = nullptr;
    if (parse_reaches_a_blank(lastcmdline, every_token, false))
        blank = "the existing texture's Software tag";
    else if (parse_reaches_a_blank(newcmdline, every_token, false))
        blank = "maketx:full_command_line";
    if (!blank)
        return {};
    return OIIO::Strutil::fmt::format(
        "update mode would compare command lines by tokenising {}, and "
        "Strutil::parse_string ends the process on this OpenImageIO when "
        "blanks outside a quote end the text; trim them, or turn "
        "maketx:updatemode off",
        blank);
}

}  // namespace oiio::null_query_guard
