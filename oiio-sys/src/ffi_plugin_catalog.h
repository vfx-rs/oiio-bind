#pragma once

// The plugin lists OpenImageIO reports ("format_list", "extension_list",
// "library_list", the input and output format lists, the extension map, and
// `is_imageio_format_name`) are filled in one format at a time by the first
// call that needs a plugin. `getattribute` reads them under a different mutex
// from the one that guards the filling, and goes ahead as soon as a list is
// non-empty, so a query made while another thread's first `open` or `create`
// is still registering the built-in formats returns a truncated list: as
// little as "openexr". The code is the same from 3.1.4 through 3.2.3.0; on
// 3.1.12 and 3.2.3.0 it reproduces in about one fresh process in three, with
// one thread creating an output and others reading "format_list" meanwhile.
// It is also an unsynchronised read of a string being appended to.
//
// The barrier is `ImageOutput::create` for a format that does not exist. Not
// finding it, `create` calls `catalog_all_plugins`, whose `std::call_once`
// over the built-in registration waits for a registration already under way
// on another thread, and which then scans the plugin search path itself. Once
// that returns, every list is complete. A function-local static runs it once
// per process, and C++ makes concurrent first callers wait for it.
//
// The failed `create` records an error on the calling thread. It is consumed
// here, and an error that was already pending is put back, so the barrier
// leaves the caller's error state as it found it.

#include <OpenImageIO/imageio.h>

#include <string>
#include <string_view>

namespace oiio::plugin_catalog {

inline void
ensure_complete()
{
    static const bool complete = [] {
        const std::string pending = OIIO::has_error() ? OIIO::geterror(true)
                                                      : std::string();
        try {
            auto barrier = OIIO::ImageOutput::create(
                "oiio-bind-plugin-catalog.oiio-bind-no-such-format");
        } catch (...) {
            // Nothing escapes a shim; a failed barrier only means the lists
            // may be read early, which is the state without it.
        }
        OIIO::geterror(true);
        if (!pending.empty())
            OIIO::errorfmt("{}", pending);
        return true;
    }();
    (void)complete;
}

// Whether a global attribute is one of the lists the plugin catalogue fills.
inline bool
is_catalogue_list(std::string_view name)
{
    return name == "format_list" || name == "input_format_list"
           || name == "output_format_list" || name == "extension_list"
           || name == "library_list";
}

}  // namespace oiio::plugin_catalog
