# Security

## Reporting a vulnerability

Use the **Report a vulnerability** button on the repository's
[Security tab](https://github.com/KMean/oiio-bind/security/advisories/new).
That opens a private advisory, visible only to you and the maintainer
until there is a fix.

Please report privately rather than opening something public, and allow time
for a fix before disclosing. A report is welcome even if you are not sure the
behaviour is a defect: several of the defects this crate now guards against
were found by someone being unsure.

Useful in a report, roughly in order: the OpenImageIO version
(`oiiotool --buildinfo`), the platform, the smallest program that shows the
behaviour, and whether it reproduces through `oiiotool` as well. That last
one decides where the fix belongs.

## Supported versions

| version | supported |
|---|---|
| `oiio` 0.3.x, `oiio-sys` 0.4.x | yes |
| earlier | no; upgrade |

Each release is cut from `main`, and there are no maintenance branches. A fix
goes into the next release rather than being backported.

## What this crate claims

That safe Rust code using the `oiio` API cannot cause undefined behaviour,
and that a mistake becomes a typed error rather than a crash. Where
OpenImageIO would read or write out of bounds for arguments it accepts, this
crate refuses those arguments instead of passing them on, and says why. There
are roughly a dozen such refusals; each carries a comment naming the upstream
mechanism it is avoiding.

**A way to make safe code misbehave is a bug in this crate, and worth
reporting here**, including:

- undefined behaviour reachable without writing `unsafe`;
- a wrong `unsafe impl Send`, or a borrow that can outlive what it points at;
- a refusal that is wrong in either direction: an argument accepted that
  OpenImageIO mishandles, or one refused that is actually fine;
- a panic where an `Err` was documented.

## What it does not claim

That OpenImageIO itself is sound. It is a large C++ library and this crate
does not audit it, so a malformed file that crashes a reader will crash the
process. That risk is measured rather than assumed: the opt-in corpus suite
reads OpenEXR's `Damaged` directory, 68 files from a fuzzing corpus, and
requires an error rather than a crash from each.

Nor does it claim that `oiio-sys` is safe to use directly. That crate is the
raw FFI surface and its functions are `unsafe` for the usual reasons.

## Known read defects in older libraries

In each of these the library reports success, so the read returns `Ok` with
the wrong pixels. Each is fixed upstream; the remedy is a library that carries
the fix.

- **DDS, OpenImageIO before 3.2.** A DDS file whose pixel data is cut short
  reads as `Ok` with every pixel zero. Fixed by
  [PR #5402](https://github.com/AcademySoftwareFoundation/OpenImageIO/pull/5402),
  which every 3.2 release carries, betas included. No 3.1 release carries
  it, 3.1.20.0 included.
- **Uncompressed OpenEXR, OpenEXR without PR #2548.** A scanline chunk stored
  without compression and shorter than its declared size reads as `Ok`, with
  pixels taken from memory that was never written. Fixed by OpenEXR
  [PR #2548](https://github.com/AcademySoftwareFoundation/openexr/pull/2548)
  (advisories GHSA-7hgm-jxjc-6hgg and GHSA-fwhm-jj7c-mx7v), released in
  OpenEXR 3.4.14 and 3.5.0. This one is in OpenEXR, so it applies whichever
  OpenImageIO version loads it.
- **PFM, OpenImageIO before 3.2.3.0.** A PFM file opened without
  configuration hints, as `ImageBuf::from_path` and `ImageInput::from_path`
  open it, reads upside down. Fixed by
  [PR #5644](https://github.com/AcademySoftwareFoundation/OpenImageIO/pull/5644),
  released in 3.2.3.0 only; 3.1.20.0 does not carry it.

## Defects found in OpenImageIO

Work on this binding has turned up defects in OpenImageIO itself. Where one
is reachable from this crate, it is guarded here and reported upstream:

| upstream | what | state |
|---|---|---|
| [#5400](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5400) | `read_image` with an `image_span` transposed x and y on tiled files | 3.2.1.1 and 3.1.18.1 |
| [#5638](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5638) | the colour engine wrote `0.5 + 10 * src` into channels past the fourth | 3.2.3.0 |
| [#5645](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5645) | `ImageBufAlgo::max` reads past the narrower input | 3.2.3.0 and 3.1.20.0 |
| [#5648](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5648) | `make_kernel("binomial", ...)` indexes its tap arrays past their allocation for even or fractional extents | 3.2.3.0 |
| [#5649](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5649) | a deep `paste` wraps into the next scanline instead of clipping, and drops `chbegin` | 3.2.3.0 |
| [#5660](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5660) | a UDIM pattern holding a regex metacharacter threw out of the `ImageCache`, matched nothing, or matched the wrong file | 3.2.3.0 |
| [#5662](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5662) | `get_image_info` returned true after copying an uninitialised buffer, for a UDIM set with no readable tile | 3.2.3.0 |
| [#5661](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5661) | operations take their channel range from the destination and index the source with it unchecked | 3.2.3.0 |

The state column names the first release carrying the fix, because that is
what changes an installed library. All eight are now released: #5400's in
3.2.1.1 and 3.1.18.1 of 2026-10-02, and the other seven in 3.2.3.0, tagged
2026-11-30, of which only #5645 is also on the 3.1 line. Each entry was read
from the commits between consecutive tags rather than from a version number,
because these fixes reached the release branches as cherry-picks: the ancestry
of the `main` commit says nothing about which tag carries its content.

Each guard here is retired against the first release that carries its fix, so a
guard outlives the merge that makes it unnecessary. A version threshold is not
always the way to do that. `OIIO_MAKE_VERSION` carries no tweak field, so a fix
that first ships in a tweak release cannot be written as one at all; and `main`
was relabelled 3.3.0.0 before any of these fixes merged, so a development build
reports a higher version than the release that carries them while lacking them.
Where either applies the guard can retire by probing the library's behaviour
instead: `common::escapes_udim_metacharacters` in the test suite is the worked
example, and the shims' own `malformed_udim_pattern` is the same idea in C++.
The fix gates in `oiio-sys/src/ffi_version.h`, built on `released_on_3_2_from`,
meet the relabelling another way: they are bounded above, so a guard behind one
stands down only on a 3.2 release at or after the one carrying its fix, and a
3.3 development build keeps it.

On 3.2.3.0 the guards for #5638, #5648 and #5661, and the `demosaic`
negative-origin guard (fixed by PR #5680), stand down, so those calls answer as
the library does; older libraries keep them. The guards for #5645
and #5649 stay on every library. The UDIM guards (#5660, #5662) ask the library
what it does instead of comparing a version.

A defect that is only reachable by calling OpenImageIO directly, not through
this crate, is an upstream matter rather than a vulnerability here.
