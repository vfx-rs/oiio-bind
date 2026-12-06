# Changelog

This fork's changes, newest first.

## Unreleased

Support for OpenImageIO 3.2.3.0. `oiio::ImageInputIoError` is now deprecated;
it has always been an alias of `oiio::Error`, so code that names it should
name `Error` instead.

The sections after the first come from a second pass over the library for
arguments it mishandles.

Some of their entries come instead from running the crate over every image
in three collections of test images.

`oiio-sys` changes one signature (`deepdata_merge_deep_pixels` now returns
whether the merge happened and why not), so its next release is a minor bump.

### Guards that 3.2.3.0 makes unnecessary stand down there

The fixes for #5638, #5648 and #5661, and PR #5680's fix for `demosaic` on a
data window that starts at negative coordinates, first ship in 3.2.3.0, and
their guards now stand down on that release, so those calls answer as the
library does. Each was measured against a 3.2.3.0 build before it was retired.
Older libraries, and 3.3 development builds that may predate the fixes, keep
every guard. The tests assert the refusal on a library that needs it and the
library's own answer on one that does not.

`fit` no longer refuses a pre-allocated destination with another channel
count. It replaces its destination with one shaped like the source on every
supported library, so the refusal guarded nothing.

### UDIM lookups

- A texture or environment lookup on a UDIM set with no readable tile takes
  the missing colour, by name and by handle. Before 3.2.3.0 a lookup by
  handle could proceed on a subimage count the library had not written.
- On an unpopulated or unreadable tile of a UDIM set, a missing colour wider
  than four channels fills every channel with its own value instead of
  restarting at its first value every four channels, and one wider than the
  tile's channels fills the channels past them with the colour instead of the
  fill value.
- An environment lookup on a readable UDIM set is refused, because the
  environment path does not resolve tiles.

### Operations that returned a wrong answer or crashed

Each now returns an error, or is repaired so it returns the documented
result, and each has a test.

- Reading a damaged file through `ImageInput` returns an error. Before
  3.1.19 and 3.2.2 (OpenImageIO PR #5519), a tile size taken from the file's
  header sizes a scratch buffer for tiled reads, so one of OpenEXR's damaged
  test files made a plain `read_image` throw, and the exception aborted the
  process. Every `ImageInput` read, and a copy from one into an
  `ImageOutput`, now catches what the library throws, and the corpus test
  reads all 185 of OpenEXR's damaged files instead of the 68 whose names it
  recognised.
- `config::format_names`, `extension_names` and `library_versions` return
  the complete lists when another thread is opening the first image at the
  same moment. OpenImageIO registers its formats one at a time on first use
  and answered these queries with whatever it had so far, which could be a
  single format.
- `fft` transforms the region it is given wherever it starts, and a region
  the caller names is no longer refused for the distance between the source's
  two windows. `ifft` transforms a region inside its source rather than the
  source's top-left corner, and refuses a region reaching outside it, which
  aborted the process on 3.2 and read past the source on 3.1.
- `resize` and inexact `fit` are refused when some output pixel's filter
  reaches no source pixel, which OpenImageIO writes as 0 while reporting
  success. `disk` does this at its own default width at most scale factors:
  enlarging 384 pixels to 576 left 5/9 of a constant image 0, while 2x and 3x
  are whole. Any filter does it with a narrow enough `filter_width`. A width
  a little wider than the disk's default can still miss (2 at 1.5x does);
  more than 1.42 times the larger scale factor reaches every pixel, and the
  refusal names the width to use. A non-separable filter (`disk`,
  `radial-lanczos3`) is also refused when the two scale factors give it a
  different radius, in whole source pixels, across than down.
- `rotate_90`, `rotate_270` and the transposing `reorient` orientations refuse
  a source whose display window is not at the origin, and a destination whose
  window disagrees on the edge they read. `reorient` 5 and 7 are correct on
  3.1 as well.
- `unsharp_mask` refuses a median width of one or less and a binomial width
  above 127, and the median filters refuse a window too large for a thread's
  stack.
- A binomial kernel whose taps overflow is refused, and so is a normalised
  `convolve` whose kernel sums to zero or overflows.
- `over` of two float RGBA sources into an allocated destination of another
  pixel type writes the composite instead of writing past the destination's
  rows.
- `pixel_hash_sha1` of a region narrower than the image hashes that region,
  and a region naming only some channels is refused.
- `channel_sum`, `minchan` and `maxchan` into a smaller destination write only
  its own pixels, and now succeed where they used to be refused.
- Deep images: samples that were counted but never written read as zero in
  `deep_merge`, `deep_holdout`, deep `paste` and `merge_pixel_from`, and a
  failed `merge_pixel_from` is reported. `deep_holdout` drops a sample that
  starts at the holdout's frontier, accepts a holdout wider than its source,
  and refuses a destination with other channels. Operations that would scale
  a layer's colour by another layer's alpha where the two alphas differ, or
  whose answer depends on the order of unsorted samples, are refused; the new
  `ImageBuf::sort_deep_samples` sorts a pixel first. `deep_merge` and
  `deep_holdout` of two images far apart are refused, as the flat two-input
  operations already were. A deep buffer attached to a file whose pixels
  cannot be read is an error in these operations rather than a crash.
- `set_deep_sample_count` and `set_pixel_at` refuse an image whose z window
  leaves out the z = 0 plane they address.
- `ImageOutput::copy_image_from` copies an image whose channels have
  different formats, and copies into a tiled IFF file, without losing values.
- A JPEG-2000 encode that fails is an error through `ImageOutput` and
  `ImageBuf::write_to`, rather than a success over an empty file.
  `ImageBuf::write` and `write_as` cannot see the writer's message, so they
  refuse the failures that can be known in advance: a file name OpenJPEG has
  no codec for, and an image under 32 pixels on a side. Before 3.2.3.0 a tiled
  JPEG-2000 spec is refused, because those libraries close it without
  encoding anything.
- On 3.2, a name the null reader would parse with a blank query value, such
  as `x.null?note= `, is an error rather than the end of the process, and so
  is `make_texture` in update mode with a command line ending in a blank.
- `ImageCache` reads zero the columns of an edge tile past the data window.
  `TileGuard::pixels` refuses an edge tile, one that reaches past the data
  window, as a whole, because the cache leaves its padding uninitialised;
  `ImageCache::tile` still returns the guard, so its geometry and format
  still answer, and `ImageCache::get_pixels_into` reads the region with the
  padding zeroed. A held tile keeps the pointer it was lent.
- `make_texture` keeps a caller's `Software` tag in any letter case.
- An image whose alpha or depth designation names a channel it does not
  have no longer reads past each pixel. OpenImageIO's GIF reader designates
  channel 4 as alpha on every four-channel image. `premult` and `unpremult`
  took the next pixel's first channel as alpha and returned success; they
  now copy, as they do for an image with no alpha, which is what
  `ImageSpec::alpha_channel` already reported. `repremult` refuses as it does
  with no alpha, and `over`, `zover` and `fillholes_pushpull` refuse such an
  image, including a destination copied from one. To composite a GIF, copy it
  into an image whose specification designates channel 3.
- Mip levels above 0 of an OpenEXR file that stores RIPMAP levels are
  refused by `ImageInput`, `ImageBuf` and `ImageCache`, by name and by
  handle. OpenImageIO describes every such level at the size of level 0, so
  a whole-level read failed, a region past the level's true edge read as
  zeros with success, and `ImageCache::get_pixels_into_at` returned success
  with tiles the library never filled. Level 0 still reads. A texture lookup
  chooses its level inside OpenImageIO, so it cannot be refused;
  `TextureSystem::texture` documents that such a file is not a usable
  texture.
- `ImageBuf::write_as` with a format, and `make_texture` with
  `TextureConfig::with_format`, write the bit depth asked for. A buffer read
  from a 10-bit DPX or Cineon file carries `oiio:BitsPerSample` = 10, which
  OpenImageIO passes to the writer unchanged, and the TIFF writer honours it
  for uint16: `Some(PixelFormat::U16)` wrote a 10-bit file, and a value off
  the 10-bit grid such as 32769 came back as 32799. An explicit format now
  sets the inherited depth aside, as `oiiotool -d` does, and the buffer's own
  metadata is unchanged. `write` and `write_as(None)` keep the source's
  depth, as a plain `oiiotool` copy does.
- A subimage or mip level past the last one is `Error::InvalidImageLevel`
  from `ImageBuf::from_path_at`, `read_at`, `read` and `read_channels_at`,
  and from `ImageCache::image_spec_at` and the reads and queries built on it,
  by name and by handle, as it already was from `ImageInput::image_spec_at`.
  OpenImageIO reports a missing level only in message text, so these
  returned `OpenImage` or `Operation`, the variants an unreadable file also
  gets. The level is checked only after a failure, against a separate reader
  for a buffer and against the cache's own counts for the cache. A file that
  cannot be opened is still `OpenImage` from `from_path_at`, and its message
  is no longer doubled.

### Documentation

- `ImageBuf::subimage_count` documents that 0 means OpenImageIO cannot tell
  without walking the file, which is the answer for every TIFF, `.tx`, GIF,
  ICO and DICOM file, and that a PSD file answers 1 whatever its layer
  count. `ImageCache::subimage_count` gives the real count.
- `SECURITY.md` lists three read defects fixed upstream that older libraries
  still have, each of which returns `Ok` with the wrong pixels: truncated DDS
  pixel data before OpenImageIO 3.2, short uncompressed OpenEXR scanline
  chunks before OpenEXR's PR #2548, and upside-down PFM files before
  OpenImageIO 3.2.3.0.

## 0.3.2 — 2026-11-06

`oiio` moves to 0.3.2 and `oiio-sys` to 0.4.1. Both are patches: no signature
moved and nothing was removed. Ten operations that returned a wrong answer now
return an error instead, which is the whole content of the release.

The theme is one defect class and the test that finds it. OpenImageIO's kernels
take their channel range from the destination and index the source with it
unchecked, so an operation handed a destination wider than its source reads
past each source pixel. `copy` has been guarded against that since 0.2.0 and
0.3.1 fixed `premult` and `unpremult`, which reached the kernel through a
fallback that bypassed the guard. This release adds the invariant that looks
for the rest of the class systematically, and fixes the ten it found.

### Nine more operations no longer read past a narrower source

Widening the invariant below from one shape to thirteen, and adding the
operations an audit of the shims said were exposed, found nine more members of
the same class. Each is verified by arithmetic rather than by the absence of a
crash, and each is OpenImageIO's kernel rather than this crate's code; the
crate's part is the guard that was missing.

Two guards, because the operations decide their channel range two different
ways and one guard would have refused working calls.

**Four take their range from the destination**, because they hand `IBAprep` an
undefined region and its initialized-destination branch replaces that with the
destination's whole window, `chend` included. They now carry
`refuse_wide_destination`, the check `copy` has had inline since 0.2.0:

- `invert`, which OpenImageIO implements as `mad(A, -1.0, 1.0)`, so it reaches
  the kernel the `mad` shims guard. It called the library directly rather than
  routing through the guarded shim, which is the same bypass shape as the
  no-alpha copy fallback in `premult`. A two-channel source into a six-channel
  destination came back with `-2 -3 -4 -5` in the channels the source does not
  have, which is `1 - x` of the next pixels' `3 4 5 6`.
- `clamp`, where empty `min` and `max` are the documented pass-through, so the
  value read past the source pixel lands verbatim: `3 4 5 6` for the same
  fixture, reading straight through the two following pixels.
- `contrast_remap`, whose default remap is the identity, with the same result.
- `st_warp`. `warp` clamps its region to the source before calling `IBAprep`;
  `st_warp` does not, and then deliberately restores the range `IBAprep` chose.

**Five take the range from the region they were given**, substituting
`src.roi()` when it is undefined. Those are correct with no region, and only a
region whose `chend` runs past the source reaches an unchecked read, so
guarding them on the destination's width would have refused the working case.
They now carry a new `refuse_wide_region`: `flip`, `flop`, `rotate_90`,
`rotate_180` and `rotate_270`. `transpose` already clamped its region to the
source and is the model for what the others should have done.

Upstream has the same unguarded read in all nine places.
[PR #5664](https://github.com/AcademySoftwareFoundation/OpenImageIO/pull/5664)
fixes it in `copy` and `circular_shift`, which are the two
[#5661](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5661)
reported, with one clamp each after `IBAprep`. The same clamp is what these
nine need.

### `mad` no longer reads past a narrower operand, and an invariant now covers the class

`mad` computes `a * b + c`, and the shim already refused operands that
disagreed with each other, because the kernel reads each of them to the union
channel count. It did not compare the operands against the **destination**,
and the channel range the kernel runs comes from the destination. A
two-channel operand into a pre-allocated six-channel destination therefore
passed the guard and came back holding 12, 20, 30 and 42 in the channels the
operands do not have: `a * b + c` computed on the *next pixel's* values, and
at the end of the buffer on whatever followed the allocation. All four operand
combinations were affected, and the one taking two constants had no guard at
all.

`copy` has carried that destination check inline since 0.2.0. `mad` now
carries it too, which makes the two consistent, and the remaining difference
between them is only where the check is written.

`tests/wide_destination_test.rs` is new and is what found it. It asks one
question of every operation that takes a source and a destination: given a
source whose values are all distinct and all non-zero, and a destination with
more channels than the source, does any channel the source lacks come back
holding something other than its sentinel or zero? A refusal counts as a pass,
since refusing these shapes is what the guards are for.

The reason it needed writing is that neither existing suite can see this
class. `property_test` asks whether a value is plausible, `is_finite()` and
`abs() < 1e30`, and an over-read lands on the next pixel, so it returns a
small finite number and passes. `differential_algo_test` compares the safe
layer against the raw sys bridge, and both go through the same C++ shim, as
its own header says, so a defect inside a shim is invisible to it. The
`premult` defect in 0.3.1 was inside a shim and produced `0 1 2 3 4`, every
value plausible.

It asks that question of thirteen shapes rather than one, because the shape
that found `mad` was the only one the first version probed and a shape that
has not been probed is an unknown one rather than a safe one. The shapes vary
the pixel format across `F16`, `F32` and `F64`, which is three strides and
therefore three typed kernels, and in both mismatched directions; the channel
gap from one-against-five through three-against-four to one-against-eight; the
dimensions, so a row-stride error cannot hide behind a square; and the data
windows, including a source at a negative origin as an overscan render has and
a destination a million pixels from its source. The integer formats are left
out on purpose, with the reason in the file: `set_pixel_at` normalises a float
into them, so the ramp would clamp to one value and lose the distinctness the
oracle rests on.

Widening it found no further defect, and one flaw in the oracle itself. `fft`
produces a two-channel complex image whatever the destination held, so against
a one-channel source it writes channel 1 legitimately, and the invariant
reported that as an over-read. Its coefficients came back as 2, -2, 8 and -8,
and 2 and 8 are genuinely values in the source, so the false positive looked
convincing. `fft` is now excluded with that reasoning recorded, since an
operation whose output channel count is defined by the transform rather than
inherited from the destination cannot be asked this question at all.

## 0.3.1 — 2026-11-06

`oiio` moves to 0.3.1 and `oiio-sys` to 0.4.0. The theme is defects found by
running the crate against real images rather than synthetic ones, and by
reading the library's source rather than inferring from its behaviour. Most of
them were OpenImageIO's own; those are filed upstream and linked from the
entries below.

**`oiio-sys` takes a minor bump rather than a patch.**
`TextureLookupOptions` in the cxx bridge gained two fields and is
constructible, so `cargo-semver-checks` reports
`constructible_struct_adds_field` against it. `oiio`'s own additions sit on
`#[non_exhaustive]` structs and are additive. Checked with the tool rather
than by reading the diff.

`oiio` is a patch rather than a minor. Its one behavioural change is
`premult` and `unpremult` refusing a destination wider than the source where
they previously returned success with values read past the source's pixel, so
no signature moved and the call that changes was returning garbage.

### A docs-mode build no longer poisons the target directory

`oiio-sys/build.rs` skips OpenImageIO discovery and linking when `DOCS_RS` is
set, which is what lets docs.rs build a crate it cannot link. It did that by
returning early, before emitting any `rerun-if-env-changed` directives, so
cargo had no reason to run the script again once `DOCS_RS` was unset. The
target directory stayed in docs mode and every later build failed at the link
step with unresolved externals until `cargo clean`.

The release checklist runs `DOCS_RS=1 cargo doc` before the test gates, so
following it in order hit this. `rerun-if-env-changed=DOCS_RS` is now emitted
before the early return.

### `premult` and `unpremult` no longer reach past the source's pixel

`premult` and `unpremult` on a source with no alpha channel are documented to
copy instead of dividing, and this fork already replaced the library's own
copy-by-paste with a real copy, because paste adds its offset to the source's
own coordinates and counted the origin twice. That replacement called
`ImageBufAlgo::copy` directly, which routed around the channel guard `copy`
itself carries here, and so made these two functions the only way through this
crate into the unchecked read the guard exists for.

A 4 by 4 one-channel ramp holding 0 through 15, copied into a pre-allocated 4
by 4 five-channel destination filled with -1, came back from `premult` as
success with pixel 0,0 holding `0 1 2 3 4`, the source's value followed by its
next four pixels, and pixel 3,3 holding `15 3157.1953 9.5e-44 0.0037381276
-3.8537407e-34`, the last two from past the end of the source's 16-float
allocation. `unpremult` was identical. A direct `copy` with the same arguments
was refused, as it has been since 0.2.0, and `repremult` was refused for having
no alpha to re-premultiply by.

The no-alpha copy now goes through the same shim a direct `copy` does, so the
guard applies once and in one place. Reported upstream as
[#5661](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5661),
where OpenImageIO's own `copy` and `circular_shift` have the same unguarded
read; Larry Gritz opened
[PR #5664](https://github.com/AcademySoftwareFoundation/OpenImageIO/pull/5664),
which clamps the channel range after `IBAprep` and leaves the destination's
extra channels as it found them.

### A deep paste lands where it was asked

`ImageBufAlgo::paste` sends a deep source down a path that never calls
`IBAprep`. Where the flat path sizes an uninitialized destination to the
destination region, the deep path substitutes `dst.reset(src.spec())` and
takes the source's window, then writes at the requested offset through
`ImageBuf::set_deep_samples` and `copy_deep_pixel`. Both of those index with
range checking off, so a coordinate past the destination is not clipped: it
wraps into the next scanline.

An 8 by 8 deep source with two samples a pixel, pasted at x = 10 into an empty
destination, came back on an 0..8 window holding 108 of its 128 samples,
shifted one row and two columns, reported as success. A real render element of
162,877 samples came back with 138,536 of its 310,184 pixels empty.

`algo::paste` now sizes an empty deep destination from the destination region,
which is what `IBAprep` does for flat pixels, and clips the source region when
the destination is already allocated and cannot hold it, which is what the
flat path does and what the call documents. A paste where nothing would land
is refused rather than scattered. It also refuses a non-zero `first_channel`
on a deep source, because the deep path ignores it: a flat paste at channel 2
widens the destination to seven channels and a deep one returns five with the
source at channel 0, reporting success either way.

The same omission is why pasting into an empty deep destination printed
`OIIO_ASSERT(dst.deep() && src.deep())`. That is gone as a consequence rather
than as a separate fix. Note that it printed on every build, not only on one
configured with assertions live: `OIIO_ASSERT` always evaluates and always
writes to stderr, and only its abort is conditional. `OIIO_DASSERT` is the one
that compiles out. Reported upstream as
[#5649](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5649).

### The deep paste workaround now answers as the fixed library will

OpenImageIO accepted [#5649](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5649)
and Larry Gritz opened
[PR #5652](https://github.com/AcademySoftwareFoundation/OpenImageIO/pull/5652)
against it, which fixes `deep_paste_` the way the report proposed. Comparing
that patch against this crate's workaround turned up four places where the two
disagreed, and a disagreement is the one thing a workaround must not have: it
would mean the same call returning different answers depending on which
OpenImageIO the caller linked, which is what the workaround exists to prevent.

All four now follow the upstream patch:

- A paste that lands entirely outside the destination returns `Ok` and changes
  nothing. It used to be refused. The flat path succeeds for the same
  arguments, since `paste_` iterates and every destination pixel fails
  `d.exists()`, so refusing only the deep case made one path stricter than the
  other for identical input.
- An empty destination takes the destination region for *both* its data and
  its display window, through `set_roi` and `set_roi_full`, which is what
  `IBAprep` does for flat pixels. It used to keep the source's display window
  and shift it by the same offset as the data window, which preserved more but
  matched neither the flat path nor the fix.
- An empty destination is untiled. A tiled deep source used to hand back a
  tiled destination, which the flat path never produces.
- A source channel *subset* is refused, alongside the channel offset that was
  already refused. The deep copy is whole-pixel, so neither can be honoured.

The assertion fix and the offset fix from the previous entry are unchanged. The
workaround stays in place regardless, because this crate supports OpenImageIO
3.1.4 and newer and the patch is not in any release yet.

### `ImageBuf::read` keeps the mip level it was attached to

It called `read_at(0, 0, None)` whatever the buffer was opened on, so
`from_path_at(path, 0, 3)` reported a 64 by 64 level-3 specification and then
`read` returned the 512 by 512 base image with `mip_level` back at 0. Nothing
said so. OpenImageIO's `read` defaults both indices to zero, which is visible
in a C++ call signature and invisible behind a Rust method that takes no
arguments at all.

`read` now reads the subimage and mip level the buffer reports. A caller who
wants a different one has `read_at`, unchanged. Code that called `from_path`
and then `read` is unaffected, since that attaches to 0 and 0.

Found on `ColorCodedLevels.exr`, whose mip levels are deliberately different
colours. On the ramps and checkers the tests used before, the wrong level is a
different number of similar numbers.

### `deep_value` on an unsigned channel, and `mip_level_count`

Two documentation corrections, both about a return value that looks fine.

`ImageBuf::deep_value` does not round an unsigned channel, it normalises it:
OpenImageIO converts through `convert_type`, which divides by `u32::MAX`. A
deep EXR from a renderer carries `id` and `particleid` as `uint32` beside half
colour channels, so an object id of 2,056,745,377 reads back as 0.47887334,
which is a plausible colour value rather than a wrong-looking number.
`deep_value_uint` is the accessor that answers, and its documentation now says
what the other one does instead of calling it approximate.

`ImageBuf::mip_level_count` returns 0 for every file **on OpenImageIO older
than 3.2.2.0**. `ImageBufImpl::init_spec` used to fill `m_nmiplevels` only on
its cache-backed branch; the branch that opens through `ImageInput` set
`m_nsubimages` beside it and left `m_nmiplevels` at zero. Every buffer this
crate opens from a file passes a null cache, which is what the `Send`
reasoning on the type rests on, so that is the only branch it takes.

OpenImageIO PR #5437 gave that branch a real value from `oiio:miplevels`, and
it reached the 3.2 release line as a backport that ships in 3.2.2.0, so from
that release on the accessor answers. The documentation says which versions
answer, and `ImageCache::mip_level_count`, which reports the real number on
every version, is still the one to reach for if you do not want to care. The
corpus tripwire asserts both sides rather than pinning one, so it keeps
testing the asymmetry instead of failing on the versions that are correct.

### The guards run against real pixels

`tests/guard_coverage_test.rs` pins every refusal with an 8 by 8 buffer of F32
zeroes whose data window starts at the origin and whose deep variant holds no
samples at all. The guards are made of data windows, channel formats and deep
samples, so a new suite, `tests/corpus_guard_test.rs`, runs them again against
the corpora: a file whose display window and data window do not overlap, one
whose overlap is a single pixel, a 1500-square data window starting at -250,
channels that are four halves and a float, and render elements holding 160,000
samples.

It also asserts the direction a refusal cannot, which nothing did before: that
a real four-element composite goes through. A guard that refuses legitimate
work cannot be worked around, and a suite full of `expect_err` goes on passing
when one starts to.

A third opt-in variable, `OIIO_BIND_TEST_DEEP_IMAGES`, takes a list of
directories, because the deep fixtures worth having are in neither corpus.
Every deep file in both is `R G B A Z` with a float `Z` and point samples, and
`DeepData::Zback_channel()` silently returns `Z_channel()` when `ZBack` is
absent, so the whole suite had been exercising the fallback.

### The corpus guards run in CI, and a missing fixture fails

No job set any of the corpus variables, so every test gated on one printed a
line to a stderr nobody reads while `test result` said ok. One job now fetches
the files the guard suite names, sparsely: 39MB against the 700MB the corpora
weigh, in about six seconds. `tests/deep_test.rs` comes along with it, which
is how `reads_a_deep_image_and_its_samples` came to run on a runner for the
first time, against a render element of 162,877 samples.

`OIIO_BIND_REQUIRE_CORPUS` turns a skip in `corpus_guard_test` into a failure.
Without it a path that does not exist is indistinguishable from a variable
that was never set, so a renamed fixture would put the new step straight back
to passing silently. One fixture is exempt by name, a deep render carrying a
real `ZBack` channel, because no public corpus has one.

The `openexr-images` path in the README was also wrong: a fresh clone has
`DisplayWindow/`, `ScanLines/` and `v2/` at its root, not under an
`exr-images/` directory. Anyone who followed it set the variable to a
directory that does not exist, and every EXR corpus test skipped and passed.

### A binomial kernel with an even or fractional extent is refused

OpenImageIO's `make_kernel` sizes its binomial tap arrays from the extent
asked for and then indexes them over the odd-rounded image size. An even
extent reads one float past the allocation; a fractional one writes past it
and then reads past it.

The value read is whatever was there, so the result depends on which of the
two arrays overruns. An even or fractional *width* overruns the last of the
three allocations and varies from run to run: of 20 runs of a 4 by 4 on
OpenImageIO 3.2.2.0, twelve gave the correct maximum of 0.140625, five gave
1.000000, which is a delta rather than a blur, one gave 0.125335, and two gave
a maximum of -0.000000, meaning no value in the kernel was positive. A product
of binomial coefficients cannot be non-positive, and convolving with that
kernel returns black. An even or fractional *height* with an odd width
overruns the middle allocation instead and is stably wrong rather than
variable: `1x4` returns 0.333333 every run where `[1,3,3,1]/8` gives 0.375.

`make_kernel` and `unsharp_mask` now refuse a binomial whose extents are not
odd whole numbers, and say why. Every other kernel name is untouched, since
those go through a `Filter2D` sized from the rounded image rather than from
the extent, and a test pins that they still build at even widths.

Reported upstream as
[#5648](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5648).

### Texture filtering quality is reachable

`TextureOptions` gained `conservative_filter` and `anisotropic`, the two
knobs a renderer normally exposes, with OpenImageIO's own defaults of `true`
and `32` so nothing changes for a caller who leaves them alone. The tests
check that setting them changes the result of a grazing lookup rather than
merely that they can be set.

`Derivatives` gained `with_*` builders. It is `#[non_exhaustive]` and it is
an input, so without them a caller had only mutable field assignment for any
footprint that is not square.

### A security policy

`SECURITY.md` says what the crate claims, what it does not, and which
upstream defects are filed. The reporting channel is still to be chosen:
issues, discussions and private vulnerability reporting are all disabled on
the repository.

### CI

A Windows job on the 3.2 line, built from conda-forge rather than vcpkg, so
3.2 on Windows no longer rests on one person's machine. It is also the first
coverage of the `OIIO_INCLUDE_DIR` and `OIIO_LIBRARY_DIR` overrides, since
`build.rs` sends Windows straight to vcpkg and a conda install is only
reachable through them.

A push to `main` no longer cancels the run before it. That had destroyed two
runs in one afternoon, and a cancelled run reports as a failed one.
## 0.3.0 — 2026-11-02

`oiio` moves to 0.3.0; `oiio-sys` is unchanged at 0.3.0. A breaking release
that makes the API say the same thing the same way twice, and closes the
option structs before anyone depends on their fields.

### One type for one concept

`channel_count` returned three different types depending on which object you
asked: `i32` on `ImageBuf`, `u32` on `ImageSpec`, `usize` on `Roi` and
`DeepImage`. A loop over channels needed a different cast per object. It is
`u32` everywhere now, which is what the ten channel *parameters* in the API
already took.

The same confusion ran through `DeepImage`, whose channel and sample indices
were `usize` while the identical concepts on `ImageBuf` were `u32`:
`value`, `value_uint`, `samples`, `set_value`, `set_value_uint`,
`sample_count`, `set_sample_count`, `z_channel`, `z_back_channel` and
`alpha_channel` all move to `u32`.

`element_count` stays `Result<usize>`, because that one is a slice length.

Migrating is mostly deleting casts. `spec.channel_count() as usize` becomes
`spec.channel_count()`. Where a channel index is used to index a slice, the
cast moves to the point of indexing, which is where it belongs.

### The option structs are `#[non_exhaustive]`, and have builders

`TextureOptions` had twelve public fields and no `#[non_exhaustive]`, so
adding a thirteenth would have broken every downstream struct literal. The
same was true of `TextOptions`, `OcioOptions`, `WarpOptions` and
`ContrastRemap`, and of the result structs `PixelStats`, `YeeComparison`,
`UdimInventory` and `Derivatives`.

All nine are now `#[non_exhaustive]`. That forbids `Struct { .. }` and
`..Default::default()` from outside the crate, so the five option structs
gained 33 `with_*` methods:

```rust,ignore
// before
let options = TextOptions { size: 24, ..TextOptions::default() };
// after
let options = TextOptions::default().with_size(24);
```

That is shorter than what it replaces, and it settles the configuration
style question: everything configurable now reads the way `ImageSpec` and
`config::Limits` already did, rather than there being three styles.

The point of the attribute is that the next field is additive. Anisotropy
and conservative filtering are missing from `TextureOptions` and need new
C++ shims; with this release they can arrive in a 0.3.x.

### What did not change, and why

An audit suggested five `algo` functions had kept C++ spelling. Checked,
and they had not: `fft`, `ifft`, `absdiff`, `premult`, `unpremult`,
`st_warp`, `laplacian`, `deepen` and `nonzero_region` are domain terms,
correctly snake_case. Renaming public functions is the most disruptive
change available and there was no case for it.

### A note on the semver gate

CI gained `cargo-semver-checks` this release. It caught the
`#[non_exhaustive]` change in this batch. It did **not** catch the
`channel_count` return types: of its 261 lints the return-type ones only
cover `-> T` becoming `-> ()`, so a change from one concrete type to another
passes silently. The gate is a floor, not a proof.

### Tests

400 to 413.
## 0.2.3 — 2026-11-02

`oiio` moves to 0.2.3 and `oiio-sys` to 0.3.0. The theme is that the crate
stopped being a single-threaded tool that owns its process, and became
something a host or a service can embed: images can cross threads,
OpenImageIO can be configured, and pixels can be handed to other Rust code
without being copied first.

**`oiio-sys` takes a minor bump rather than a patch** because three shims
gained a required parameter. `imageinput_read_native_deep_scanlines`,
`_deep_tiles` and `_deep_image` now take a `rust::String& error`. Nothing
that only uses the `oiio` crate is affected; anything calling `oiio-sys`
directly has to pass the extra argument.

### The image values are `Send`

`ImageBuf`, `ImageInput`, `ImageOutput`, `DeepImage` and `ColorConfig` could
not leave the thread that made them, which ruled out the pattern this
library's own domain assumes: a frame per worker, collected at the end.
`paths.par_iter().map(ImageBuf::from_path)` did not compile, and nothing
said why.

All five are now `Send`. None is `Sync`, which is the honest line rather than
a hedge: OpenImageIO supports moving these objects between threads and does
not support two threads touching one. `ImageBuf` is the clearest case,
because `void threads(int n) const { m_threads = n; }` writes a non-atomic
`mutable int` through a `const` path, so a `&self` method in C++ is not
read-only there.

Each `unsafe impl` carries the upstream mechanism it rests on and states what
it does not claim. Two things worth repeating here. `ImageBuf::write` reaches
OpenImageIO's process-wide shared cache precisely *because* the buffer's own
cache is null, which is harmless in a pure-crate process and is not created
by `Send`. And OpenImageIO's error channel is thread-local, so a diagnostic
raised before a move reads back empty after it.

### `oiio::config`, for processes the crate does not own

There was no way to tell OpenImageIO how much of the machine to use or what
a file is allowed to ask for. A host already running its own thread pool had
no knob, and a service reading files it did not create could not tighten a
ceiling.

The new module has typed functions for the settings that matter, and
`set_attribute_int`/`_float`/`_string` for everything else:

```rust,no_run
# fn main() -> oiio::Result<()> {
oiio::config::set_threads(4)?;
oiio::config::set_limits(&oiio::config::Limits::current().with_channels(64))?;
# Ok(()) }
```

Two details that are easy to get wrong and are therefore documented. `threads`
reads back the *resolved* count, so after `set_threads(0)` it reports the
number of cores rather than zero. And `limits:resolution` did not exist before
OpenImageIO 3.1.19 (upstream #5297), so `Limits::resolution` is an
`Option<u32>`: absent where the linked library has no such ceiling, and an
error to set there rather than a silent no-op.

`imagebuf:use_imagecache` is refused with a reason rather than passed through.
Turning it on would make every file-backed `ImageBuf` a client of the shared
cache, whose invalidation on drop would then land on arbitrary threads now
that `ImageBuf` is `Send`.

### Pixels can be borrowed instead of copied

Every route out of an `ImageBuf` was a full copy. A 4K float RGBA frame is
132 MB, paid on every handoff to another Rust library, which is most of the
argument for having a binding rather than calling `oiiotool`.

`ImageBuf::pixels` and `pixels_mut` return a slice into the buffer's own
memory. The slice borrows the buffer, and every method that could reallocate
takes `&mut self`, so the compiler refuses to let one outlive the pixels it
points at.

They return an error rather than a slice when the pixels are not the
buffer's to lend: a deep image, an unread or cache-backed buffer, a type that
is not the one stored, or rows that are not contiguous. That last one matters
more than it looks: OpenImageIO says plainly that `localpixels` data need not
be contiguous, and a flat slice cannot describe a buffer with gaps, so this
refuses rather than quietly indexing the wrong pixels. `get_pixels_into`
still copies, and still converts.

### An exception boundary in the I/O shims

`ffi_imageio.cpp` had no `catch` at all, while the other C++ translation
units have forty-one between them. cxx wraps these shims `noexcept`, so an
escaping exception is `std::terminate`: a process abort, in the one crate
whose contract is that a mistake is a typed error.

The three deep read paths now have one. They are the only place in that file
where OpenImageIO sizes an allocation from the *file* rather than from a
buffer this side validated, and `DeepData::init` resizes without a try/catch
of its own. The ordinary reader paths defend themselves and the bounded reads
are bounded by a caller-sized buffer, so the boundary belongs here rather
than on all sixty-odd shims.

The catch has not been observed firing. Of OpenEXR's 68 damaged fixtures
exactly one is deep, and it reads cleanly. The mechanism is verified from
upstream source; no test here proves a throw is caught.

### Upstream

Two further OpenImageIO defects found by this binding were filed. #5638, the
colour engine writing `0.5 + 10 * src` into channels past the fourth, was
fixed upstream within two days. #5645, `ImageBufAlgo::max` clamping its
channel range with `std::max` where `min`, `absdiff`, `add` and `sub` all use
`std::min`, is open. The binding already refused the affected `max` shapes.

### Tests

376 to 400. The new suites are `send_test`, `config_test` and
`zero_copy_test`, and `corpus_test` now drives the deep read path against
damaged fixtures where before it only drove the flat one.
## 0.2.2 — 2026-10-31

`oiio` moves to 0.2.2 and `oiio-sys` to 0.2.1. No library behaviour changes:
this release documents OpenImageIO 3.2 as supported, makes the suite run
against it, and corrects a set of source comments that explained the
`IBAprep`-family refusals with the wrong cause.

### OpenImageIO 3.2 is supported

OpenImageIO 3.2 became a supported release on 2026-10-01 and is what
`vcpkg install openimageio` now provides. The only compiled version gate is
a 3.1.4 floor, so depending on this crate and building against 3.2 was never
blocked. What was missing is that the README said 3.1.x only, and two tests
rejected 3.2 — so 3.2 was neither documented as supported nor verifiable by
running the suite. Both are now fixed, and the support is verified.

- The runtime version assertion accepted only `30104..30200`, i.e. 3.1.x.
  It now accepts 3.1.4 and newer through 3.2.x, keeping an explicit ceiling
  so a future 3.3 is opted into rather than assumed. Note the integer it
  checks is `10000*major + 100*minor + patch` and carries no TWEAK, so
  3.1.18.0 and 3.1.18.1 are both 30118.
- The Targa thumbnail round trip pinned the pre-3.1.16 behaviour, where the
  writer dumped RGB bytes raw and the reader decoded BGR. 3.1.16 fixed the
  writer (#5236), so that assertion failed on every OpenImageIO from 3.1.16
  on, both lines. It now asserts whichever round trip the linked version
  actually performs, so it keeps testing the behaviour instead of failing on
  the versions that are correct.

Verified by running the full suite against a locally built OpenImageIO
3.2.2.0 release on Windows/MSVC: every test passes. CI gains a 3.2.1.2 job
on Linux and macOS alongside the existing 3.1.14.1 one, which between them
exercise both branches of the Targa assertion. The Windows job still builds
against its pinned vcpkg baseline (3.1.14.0), so 3.2 on Windows is covered
by the local run rather than by CI.

A 3.1-built and a 3.2-built `oiio-sys` are not link-compatible, because
OpenImageIO puts the minor version in an inline namespace. 3.2 does keep
`v3_1` and `v3_0` as legacy namespaces and re-exports symbols forward from
them, so the source-level surface is more stable than that implies.

### The upstream span defects are fixed

OpenImageIO PR #5531 (merged 2026-10-02, first released in 3.1.18.1 and
3.2.1.1) fixed both `image_span` defects this crate works around: the
`read_tiles` x/y transposition reported as issue #5400, and the
`write_scanlines` data window origin rejection, which was never filed and
was found upstream by auditing the family after reading #5400. Three more
in that family were fixed at the same time.

The explicit-stride paths are unchanged and stay. They are correct on every
OpenImageIO version, including the many that predate the fix. Only the
comments and `ROADMAP.md` changed, which had described the original — and
since retracted — diagnosis that partial edge tiles were the trigger.

### The IBAprep-family refusals were documented with the wrong cause

No behaviour changes, and every refusal stands. Seven comments in
`oiio-sys/src/ffi_imagebufalgo.cpp` and `tests/soundness_test.rs` explained
why `mad`, `copy`, `warp` and `channel_sum` refuse mismatched channel counts,
and the explanation was wrong in two ways. Each refusal is now justified from
the OpenImageIO source rather than from an observation.

They said the behaviour held on OpenImageIO 3.1.12 and not on the 3.1.14
builds CI uses, and that refusing the shape avoided depending "on which
OpenImageIO is linked". There is no such version difference.
`imagebufalgo.cpp`, `imagebufalgo_mad.cpp`, `imagebufalgo_copy.cpp`,
`imagebufalgo_xform.cpp`, `imagebufalgo_channels.cpp` and `imagebuf.cpp` are
byte-identical across v3.1.12.0, v3.1.14.0 and v3.1.14.1, compared by blob
hash, and the relevant code is unchanged at v3.2.2.0.

They also said the bad values were uninitialised destination memory the
kernel never wrote. They are not. The kernels write every destination channel
in the ROI; the bad value is a real computation over a read past the
*narrower source*, because `ImageBuf::ConstIterator::operator[]` does not
bounds-check against that source's channel count (`imagebuf.h:2017`). The
Windows sighting lands where that predicts and not where an unwritten channel
would: element 47 of an 8x7x2 destination is the last pixel of the narrower
source's data window, the one place the read leaves its allocation. An
unwritten channel would have failed at the first element.

`mad`, `copy` and `channel_sum` each reach it by a different route, and
`copy`'s is the sharpest — its clamp to `src.nchannels()` is a no-op for a
default ROI, `IBAprep` then replaces that ROI with the destination's own
window, and `copy_` indexes the source across it with no guard, where
`paste_` in the same file does guard. All three routes are written up as the
open observation, recorded outside this repository.

Two claims are withdrawn. The guess that a Highway SIMD path skipped a
clearing step is wrong: there is no Highway code in OpenImageIO 3.1.x at all,
it arrives in 3.2. And the 0.2.0 entry below, describing the `copy` sighting
as "the second operation in the `IBAprep` uninitialised-destination class",
misnames the class; it is the same unchecked read reached by another route.
That entry is left as written, since it records what was believed then.

`contrib/publishing.md` carried a related error, now corrected in place: that
quiet CI runs evidence the class being exhausted. They cannot. The refusals
make those shapes return `Err` before the property test inspects anything,
and the test checks plausibility rather than correctness in any case, so an
over-read that lands on real neighbouring data passes silently.

### Documentation

- `ROADMAP.md` no longer says the crates have never been published, and the
  defect count is current (nineteen found, two now
  fixed upstream, seventeen outstanding, re-checked against 3.1.19.0,
  3.2.2.0 and `main` on 2026-10-30). One of the seventeen — the colour engine
  writing `0.5 + 10 * src` into channels past the fourth — has since been
  filed as
  [OpenImageIO#5638](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5638).
- The OpenImageIO documentation links no longer point at v3.1.12.0.

## 0.2.1 — 2026-08-17

`oiio` alone moves to 0.2.1; `oiio-sys` stays at 0.2.0, and not a line of
library code changed. This release refreshes what the package carries: the
README (the crates.io page gains the "See it working" demo section, the
scope note, and a dependency line that no longer says `0.1`) and the
`oiiox` example's sequence support. The viewer items below live in the
repository, not the package.

- `oiio-viewer` grew from a minimal proof into a review tool, rebuilt on
  `eframe`/`egui`: playback with a scrubber, an adjustable rate and a
  background decode thread feeding a prefetching frame cache; cursor-centred
  zoom and pan with fit and pixel-exact 1:1; an exposure slider in stops and
  channel isolation (R/G/B/A/luma); a part selector for multi-part EXR
  files; and an inspector panel with the spec and the full metadata table.
  Everything the first viewer established carries over — one decode path
  shared with `--check`, linearisation of display-encoded sources, the
  dominant-extension sequence rule, and placeholders instead of crashes for
  broken files. An adversarial review of the rebuild confirmed twelve
  defects, all fixed before it shipped, the notable ones being: the decode
  worker now skips requests made stale by a scrub or reload and serves the
  newest request first instead of grinding through the whole backlog;
  eviction protects the frames about to be re-requested, closing a
  decode/evict/re-request livelock when a frame outgrows the cache budget;
  colour spaces that name sRGB primaries but declare a linear response
  (`lin_srgb`, "Linear Rec.709 (sRGB)") are no longer linearised a second
  time; sequence frames order numerically rather than lexicographically, so
  `frame2` precedes `frame10`; EXR data windows are framed inside their
  display windows instead of being centred as if they were the whole image;
  frames beyond the GPU's texture limit are subsampled instead of failing to
  display; minification is linear so zoomed-out images do not alias; a
  header claiming an absurd size becomes an error placeholder instead of an
  aborting allocation, and a decoder panic is caught and reported the same
  way; and keyboard shortcuts are gated on text editing specifically, not on
  any widget holding focus. A directory argument then resolves to one
  sequence rather than everything in the folder: dominant extension first,
  then the largest name pattern — `beauty.####.exr` next to
  `depth.####.exr` no longer plays concatenated — and a `#` pattern
  argument names a sequence directly, as it does in `oiiox`. When data and
  display windows differ, both are outlined: the display window solid, the
  data window as a dashed bounding box. Sequences open from inside the
  window too — a File menu with native dialogs, `Ctrl+O`, and drag-and-drop
  of files or a folder — and launching with no arguments gives an empty
  window that says so. Multichannel images group into Nuke-style layers by
  their channel names (`ID01.red` is `red` of layer `ID01`; suffixes order
  the components; undotted `Z` stays out of the colour slots), picked from
  a dropdown or cycled with `L`, remembered by name across frames and
  parts, and switched without re-decoding. The README now draws the scope
  line plainly: this is an example of the crate's use, not a review-tool
  product — every channel decodes to `f32` even when four of a hundred
  are shown, and a real player would use the crate's channel-subset reads
  instead; the code stays simple enough to read in a sitting.
- `oiiox` runs sequences the way `oiiotool` does: a `#` (four digits) or
  `%0Nd` wildcard in an `-i` or `--o` path makes the chain execute once
  per frame, over the frames found on disk for the first wildcarded
  input or an explicit `--frames 1-8` list — a colour-managed proxy
  sequence is one command instead of a shell loop.
- Two demonstration applications built entirely on the public API:
  `examples/oiiox.rs`, an `oiiotool`-flavoured command chain (read, write,
  info, stats, resize, flip/flop, premult/unpremult, colour conversion,
  channel shuffles, and a CI-friendly `--diff` that exits non-zero on
  differences) with no dependencies beyond the crate; and `viewer/`, a
  minimal image and sequence viewer in its own workspace-excluded crate,
  with exposure control, sequence stepping, a proper linear-to-sRGB
  display transform, and title-bar errors instead of crashes for broken
  files.

## 0.2.0 — 2026-08-15

Both crates move to 0.2.0 together: `oiio-sys` gained the handle bridge and
the pattern barriers, and `oiio` builds its new surface on them.

- The seventh adversarial review, scoped to the handle surface, confirmed
  four findings, fixed here: missing-color fills are now exact for lookups
  wider than four channels when the file cannot be read (the shim fills
  them itself; OpenImageIO's own fill repeats the color's first four
  values — upstream issue 18 — and still does so for an existing UDIM
  set's unpopulated tile, which the `missing_color` documentation now
  says); a UDIM-like name that cannot form a valid tile pattern (such as
  `+<UDIM>.exr`) is refused with a clear error everywhere a name enters —
  OpenImageIO compiles the pattern into a `std::regex` with no guard
  *while holding a manually released file-cache bin lock*, so the escaping
  exception used to abort the process through the bridge, and merely
  catching it would leak the lock and deadlock the next query (upstream
  issue 19); and a UDIM set whose every populated tile is unreadable is
  now treated as missing — upstream's aggregate can report success while
  copying uninitialised stack (issue 15), which previously could turn
  into a spurious refusal quoting garbage.
- `TextureHandle`: resolve a texture name once, look up many times without
  the per-call name hash — `TextureSystem::handle` returns a handle that
  borrows the system, so invalidation (which destroys the state handles
  point into, and takes `&mut self`) cannot happen while one is alive; the
  borrow checker refuses it. Handle lookups (`texture`, `environment`)
  carry the identical bounds checks and missing-color contract as their
  by-name twins, through the same shared validation. Creation verifies the
  file for real: OpenImageIO's `good()` is only the broken flag, which a
  never-opened missing file has not earned, so the wrapper also runs the
  `exists` probe — while UDIM patterns remain valid handles whose lookups
  resolve concrete tiles per call.
- A fully independent corpus differential: `contrib/corpus_hash.cpp` is a
  standalone C++ program using nothing but public OpenImageIO API — none of
  this crate's shims — and `examples/corpus_hash.rs` prints the identical
  per-subimage FNV-1a hash of the pixels as `f32` through the safe crate.
  Fed the same 408-file list from the OpenImageIO and OpenEXR test corpora
  (multipart EXRs, planar and depth TIFFs, the BMP suite, DDS, PSD, RLA,
  OpenEXR's `Damaged` fuzzing set), the two arms agree on every one of 505
  subimages — 463 pixel hashes byte-for-byte, and error/deep verdicts in
  parity — closing the shared-shim blind spot the in-process differential
  tests honestly document.
- Documentation corrections from a second, empirically-grounded verification
  of every claim this crate makes about OpenImageIO (eighteen independent
  checks, each ordered to refute; all seventeen drafted upstream findings
  survived, several now with running reproductions — a six-channel image
  really does come back with channels four and five turned into
  `0.5 + 10 × a[c]` by a colour conversion). Two crate doc sentences were
  wrong and are fixed: `rangecompress` does not move mid-grey (0.18 is the
  knee and passes through; highlights beyond ~16.0 exceed 1.0), and
  `ColorConfig::has_color_space` does match defined roles like
  `scene_linear`, exactly as conversions do. Version claims tightened: the
  Targa thumbnail fixes shipped in 3.1.16 (#5236), not merely on `main`,
  so "broken through 3.1" now reads "through 3.1.15" everywhere, and the
  `has_thumbnail` flag fix likewise.

## 0.1.1 — 2026-08-15

README only, no code changes: the README packaged into 0.1.0 predated the
release by minutes and told dependents the crates were not on crates.io,
which crates.io then displayed. `oiio-sys` stays at 0.1.0 — its own README
never made that claim.

## 0.1.0 — 2026-08-15

The first release of this fork, and the first release under these names:
neither `oiio` nor `oiio-sys` had been published to crates.io before.

Both crates are versioned 0.1.0 together. `oiio-sys` carried 0.2.0-beta0 from
before the fork, but nothing was ever published under it, so starting both at
0.1.0 says what is true — this is a first release, and the API may still move.

### Added

- `ImageOutput`: create and write files, whole images, scanline ranges or
  blocks of tiles, with subimages, mip levels and multi-part files. A writer
  is always open, so there is no state in which a write can be attempted
  against an unopened file.
- `ImageInput::read_region_into`: read part of an image. A region is a `Roi`,
  which selects channels as well as pixels, so one AOV can be read out of a
  many-channel EXR without decoding the rest.
- `ImageCache`: `ImageHandle` to skip repeated file-name lookups, `Perthread`
  for per-thread state, and `TileGuard` to borrow a single tile, released on
  drop.
- Reading and writing in memory, through `ImageInput::from_memory` and
  `ImageOutput::to_memory`, without touching the filesystem.
- `ImageBuf`, and `oiio::algo` over it: `zero`, `fill`, arithmetic against
  another image or a constant, `abs`, `absdiff`, `copy`, `crop`, `flip`,
  `flop`, `transpose`, `compare`, `resize`, `resample`, `fit`, `over`,
  `premult`, `unpremult`, `channel_sum`, `channels` and `color_convert`.
- `oiio::algo` drawing and generators: `fill_gradient`, `fill_corners`,
  `checker`, `noise`, `render_point`, `render_line`, `render_box`,
  `render_text` and `text_size`. `Noise` names what OpenImageIO's two
  anonymous floats mean for each kind, and the documentation says plainly
  that noise is added to the destination rather than replacing it — every
  kind but `Salt`, which assigns. A checkerboard square of zero, a filled box
  with reversed corners, and text with nothing to draw are all refused; each
  is respectively a division by zero, a silent no-op reported as success, and
  an inverted bounding box that OpenImageIO builds an image from without
  checking. Text rendering itself is untested against glyphs, because the
  OpenImageIO this builds against has no FreeType.
- `oiio::algo` deep compositing: `flatten`, `deepen`, `deep_merge` and
  `deep_holdout`, together with the `ImageBuf` sample access they need —
  `is_deep`, `deep_sample_count`, `deep_value`, `deep_value_uint` and their
  setters. Indices are checked in Rust, because OpenImageIO answers an
  out-of-range channel or sample with a null pointer and then reads zero or
  drops the write without a word. `flatten` refuses a destination with more
  channels than its source, whose per-pixel accumulator it would read past;
  `deepen` requires an empty destination, since it can only install its deep
  specification into one.
- `oiio::algo` filtering: `make_kernel` and `convolve`, `laplacian`,
  `unsharp_mask`, `median_filter`, `dilate` and `erode`, `fft` and `ifft`, and
  `polar_to_complex`/`complex_to_polar`. Several refuse arguments OpenImageIO
  accepts and then answers wrongly: an unknown kernel name (which yields a box
  kernel and a complaint on a buffer nobody inspects), an empty kernel (which
  divides by a zero sum and fills the image with `NaN` while reporting
  success), a filter window of one (which translates the image by a pixel
  rather than leaving it alone), and an `unsharp_mask` destination whose pixel
  type differs from the source's (which OpenImageIO reads the source through,
  without converting). `dilate` and `erode` keep to the source's data window,
  since outside it they leave a float extreme rather than an error; and `ifft`
  insists the source's pixels are in memory, since OpenImageIO casts the pixel
  address to a complex pointer behind an assertion a release build removes.
- `oiio::algo` colour transforms beyond a space change:
  `color_matrix_transform` by a 4x4 matrix, and `ocio_look`, `ocio_display`,
  `ocio_file_transform` and `ocio_named_transform` through OpenColorIO.
  `OcioOptions` carries the settings they share, defaulting as OpenImageIO
  does — which means unpremultiplication is on.
- `oiio::algo` measurements: `pixel_stats` for range, mean, spread and how
  many values were not finite; `histogram`; `constant_color`,
  `is_constant_channel` and `is_monochrome`; `nonzero_region` to shrink-wrap
  the content; and `pixel_hash_sha1`. `constant_color` returns the colour
  itself rather than a bool and an out parameter, since OpenImageIO leaves
  that buffer untouched when the answer is no.
- `oiio::algo` rotation and warping: `rotate_90`, `rotate_180`, `rotate_270`,
  `reorient`, `rotate` by an arbitrary angle, `warp` by a 3x3 matrix, and
  `st_warp` by a map of source coordinates. `rotate` takes radians and turns
  clockwise; its edges are black and not adjustable, so `warp` is where a wrap
  mode is chosen. `reorient` now reports the orientation it did not recognise
  instead of failing silently, which is what OpenImageIO does on its own.
- `oiio::algo` pixel maths: `mad`, `pow`, `clamp`, `min`, `max`,
  `contrast_remap`, `saturate`, `invert`, `paste` and `cut`. `Operand` is
  OpenImageIO's `Image_or_Const`, so `mad`, `min` and `max` take either an
  image or one constant per channel. Note that `paste`'s region selects part
  of the source rather than of the destination, and that an empty slice of
  per-channel constants means zero for most of these and "no bound" for
  `clamp`; both are OpenImageIO's rules, and both are documented per
  operation.
- `DeepImage`: read deep files, where each pixel holds a list of samples, and
  build one from Rust to write. A channel keeps the type its specification
  gave it, so an unsigned channel survives a round trip through
  `set_value_uint` rather than through a float that cannot hold it.
- `TextureSystem`: filtered texture lookups, with wrap, mip and interpolation
  modes and explicit derivatives — the mip selection and filtering a renderer
  would otherwise write itself.
- `make_texture`, which writes the tiled, MIP-mapped files `TextureSystem`
  reads, from a file or from an `ImageBuf`. `TextureConfig` gives the common
  `maketx` settings names and types, and still reaches the rest by attribute.
  The crate no longer needs `maketx` or `oiiotool` to produce a texture, so
  the texture tests no longer need an external corpus to have a real one.
- `ColorConfig`: report which colour spaces and roles the active
  OpenColorIO configuration defines.
- `PixelFormat`, describing what a file stores, including formats the
  contiguous buffer API does not itself read or write.
- `AttributeValue`, and metadata that survives a round trip: types this crate
  does not model keep the bytes OpenImageIO stored, so a `float2`, a
  `timecode` or an ICC profile is not lost on the way out.
- Tests against OpenImageIO's and OpenEXR's own image corpora, opt-in through
  `OIIO_BIND_TEST_IMAGES` and `OIIO_BIND_TEST_EXR_IMAGES`, including
  OpenEXR's `Damaged` directory of reader crash cases.
- The transcode and reader-probe surface from the second (docs-driven)
  sweep: `ImageOutput::copy_image_from`, the lossless native-data copy
  `iconvert` is built on, with the untouched-subimage guard and the
  scanline cursor advanced; `ImageInput::from_path_with_config` for
  configuration hints like `oiio:UnassociatedAlpha`;
  `ImageInput::supports` and `is_valid_file` for capability and header
  probes.
- Deep streaming I/O: `ImageOutput::write_deep_scanlines` and
  `write_deep_tiles`, `ImageInput::read_deep_scanlines_at` and
  `read_deep_tiles_at`. Each band or block is its own `DeepImage`, shaped
  exactly like the region it covers. Scanline bands must arrive in order
  and tile ranges must be tile-aligned, because OpenEXR positions the
  sample arrays by trusting the caller's coordinates — out of order or
  misaligned, it reads outside them. Deep region reads always include
  every channel: OpenImageIO's channel-subset path pairs each kept
  channel's data with the wrong channel's name, mislabelling Z and alpha
  with it.
- `ImageOutput::write_rectangle`, for formats whose writers can place
  pixels at random. No format shipped with OpenImageIO 3.1 reports the
  `rectangles` capability and the fallback fails without a message, so the
  wrapper refuses with a clear one; the method exists for third-party
  plugins.
- The `ImageCache` image queries: `exists` (the one question that is not
  an error to ask of a missing file), `is_udim`, `subimage_count`,
  `mip_level_count`, `file_format`, `texture_type`, `texture_format`,
  `average_color`/`average_alpha` (from the 1×1 mip level; `None` without
  one) and `constant_color`/`constant_alpha` (`None` unless marked
  constant). Answers OpenImageIO declines without recording an error are
  `None`; reported failures are errors. `make_texture` now stamps a
  `Software` tag when the configuration sets none, because the cache only
  honours a texture's own constant-color metadata under one — without it,
  API-made
  textures silently lose what `maketx` wrote into them.
- `ImageInput::read_native_image` (and `_at`): the image in its declared
  native channel formats, each channel packed per pixel — the read for
  value-preserving transcoding or decoding values yourself.
  `ImageSpec::native_pixel_bytes` is its stride. The buffer is sized and
  validated against the file's own specification on both sides of the
  bridge before OpenImageIO sees a pointer. (Bit-packed formats declare
  the next whole type as native and are handed back unpacked, which the
  documentation says plainly.)
- The sixth adversarial review, scoped to everything above, found and
  fixed eleven defects before release, the standouts being:
  `ImageCache::is_udim` now queries `"UDIM"` — OpenImageIO documents the
  lowercase name but its implementation only answers the capitalized one,
  so every real UDIM set answered false; `is_valid_file` probes on a
  throwaway reader, because OpenImageIO's fallback re-opens and closes
  the probing reader itself for eleven formats without an override,
  silently invalidating it; the texture missing-color path only bypasses
  the bounds pre-checks for files that truly do not exist or cannot be
  read, never for an existing file that declined the probe (a UDIM set
  with disagreeing tiles would have carried an unchecked subimage index
  into OpenImageIO); `compare_yee` refuses volumetric images instead of
  letting OpenImageIO silently drop every slice past the first; the
  cache string queries refuse UDIM patterns, whose aggregate answer can
  be a copy of uninitialised stack when every tile has become unreadable
  (upstream issue 15); `ImageCache::thumbnail` refuses UDIM patterns —
  OpenImageIO would open the literal pattern and permanently poison its
  cache record (issue 16) — and reports unreadable files as errors on
  every call, not just the first; stale queued cache errors are drained
  before queries so a documented `None` cannot become a later call's
  `Err`; and `subimage_count`/`mip_level_count` error instead of
  inventing zero when a file declines to answer.
- `TextureOptions::missing_color`: set, a lookup against a missing or
  broken texture fills the result with it and succeeds — the mechanism
  renderers use so one lost file does not kill a frame. It needs one value
  per requested channel (OpenImageIO reads exactly that many), and it
  works for files that never existed: the wrapper's usual open-and-check
  probe steps aside, because the missing-texture path is the point.
  `TextureOptions` is no longer `Copy` for it; it stays `Clone`.
- UDIM: `TextureSystem::is_udim`, `resolve_udim` (the concrete tile file
  for a texture coordinate, `None` where the sparse set has no tile) and
  `inventory_udim`, returning a `UdimInventory` whose grid is indexed
  u-fastest with a `u_tiles` stride — the layout OpenImageIO builds, not
  the `v_tiles` stride its header documents. OpenImageIO's
  `TextureHandle` values never cross the bridge; the shims resolve them
  back to filenames.
- `algo::circular_shift`, with the wrap-around semantics OpenImageIO
  documents and an empty-destination requirement: the shifted writes are a
  bijection of the region, so a larger pre-allocated destination would keep
  uninitialized pixels wherever the wrapping never lands.
- `algo::color_count`, counting pixels that match each given color within a
  per-channel tolerance. The colors array must be a whole number of
  per-channel colors, and at most 32768 colors are counted at once — the
  workers tally into stack-allocated scratch OpenImageIO never bounds.
- `algo::compare_yee`, Yee's perceptual metric, returning its own
  `YeeComparison` type rather than a zero-padded `CompareSummary` because
  the metric measures no mean, RMS or PSNR. The worst-pixel position is
  translated to image coordinates (OpenImageIO reports it relative to the
  region), the region must lie inside the images (outside, pixels read as
  zeroes and would "compare equal"), and the viewing parameters must be
  sane — a zero field of view otherwise folds into NaN thresholds.
- Thumbnails: `ImageCache::thumbnail` reads the postage stamp PSD, camera
  raw and Targa files carry (`None` where the format stores none);
  `ImageBuf::{has_thumbnail, thumbnail, set_thumbnail, clear_thumbnail}`
  carry one in memory — `has_thumbnail` probes the stored image rather
  than OpenImageIO's flag, which `set_thumbnail` forgets to raise through
  3.1.15; `ImageOutput::set_thumbnail` writes one, refusing the shapes
  Targa fails on silently (channel mismatch, and either dimension at 256
  or above, which OpenImageIO through 3.1.15 truncates to a zero-size
  stamp). The written stamp comes back with red and blue exchanged
  through 3.1.15 — an upstream writer/reader disagreement fixed in
  3.1.16 (#5236) — and the test suite pins the behaviour of the 3.1.12
  and 3.1.14 this crate builds and tests against, so linking a fixed
  OpenImageIO breaks loudly.
- `ImageBuf::write_to`: write the whole current subimage through an
  already-open [`ImageOutput`] — multi-part files, in-memory writers, and
  open-time format conversion. OpenImageIO never compares the two
  specifications on this path and walks the writer's window over the
  buffer's memory, so the wrapper requires exact data-window and
  channel-count equality, matching deepness, and an untouched subimage;
  the writer is left open for `close` or `append_subimage`, and the
  crate's scanline cursor is advanced so a later out-of-order
  `write_scanlines` is refused with a clear message.
- `ImageBuf::read_channels` and `read_channels_at`: read a channel subset of
  a file-backed buffer. The range is validated against the native spec of
  the subimage actually being read — upstream never checks `chbegin`,
  silently clamps `chend`, terminates on a reversed range, and writes one
  channel into a zero-channel allocation when the range is empty — and the
  result is verified afterwards, because OpenImageIO's re-read early-out
  compares only the channel count and would otherwise keep a previously
  read same-sized subset while reporting success.
- `ImageSpec` carries per-channel pixel formats — the mixed `half`/`float`
  layout most multi-AOV EXRs use — as `channel_formats`, with
  `with_channel_formats`, `channel_format` and a full write/read round trip.
  A list must hold exactly one format per channel, checked at every entry
  and both FFI crossings, because OpenImageIO indexes its per-channel vector
  for every channel with no length check of its own — the byte-size helpers
  and the writer's per-channel conversion loop alike. `PixelFormat::Other`
  entries are carried for inspection but refuse to be written, and
  `with_format` clears the list as OpenImageIO's own `set_format` does.
- `algo::demosaic`, decoding a camera mosaic with a typed `MosaicPattern`.
  The destination must be empty (OpenImageIO ignores its own preparation
  verdict on a pre-allocated one), the source's data window must not start
  at negative coordinates — the decoders' pattern arithmetic goes negative
  there and indexes the decode dispatch table before its start — and a
  queued destination error is a failure even under a success return.
- `TextureSystem::environment`, the lat-long environment lookup by
  direction, carrying the plain lookup's bounds — subimage and first channel
  validated against the file before OpenImageIO trusts them unchecked — and
  filling channels past the file's with the options' fill value itself,
  since OpenImageIO zero-fills environment lookups instead of honouring it.
  Derivative outputs stay unexposed: upstream's zeroing loop dereferences
  the second output when only one is given.
- `ImageCache` typed setting getters from the binding gap map:
  `setting_int`, `setting_float` and `setting_string`. The `stat:` names are
  refused on this shared-borrow path — OpenImageIO computes them by merging
  per-thread counters with no lock, the same race that makes
  `ImageCache::stats` exclusive — so statistics stay on the exclusive path.
- `DeepImage` per-pixel operations from the binding gap map: `sort_samples`,
  `merge_overlap_samples`, `merge_pixel_from`, `split_samples`,
  `opaque_depth` (an `Option`, where OpenImageIO spells absence `f32::MAX`)
  and `occlusion_cull_samples`. A missing `Z` or alpha channel is an error
  rather than upstream's silent return; merging requires matching channel
  layouts; and the sort-based operations bound the pixel's samples against
  the stack scratch OpenImageIO `alloca`s them into, which no error path
  survives overflowing.
- `ImageBuf` point access from the binding gap map: `channel_at`,
  `pixel_at_into`, `set_pixel_at` (a write outside the data window is an
  error, where OpenImageIO skips it silently), and the four interpolators,
  with `Wrap` as a closed enum. The periodic and mirror wraps require a
  display window with positive size, since OpenImageIO divides by it; the
  interpolators require a slice of exactly the channel count and cap the
  count at 1024, because their scratch is `alloca`'d from it on a stack no
  catch can save.
- `ImageBuf` metadata mutation from the binding gap map: `set_origin`,
  `set_full_window` (validated positive and overflow-checked before
  OpenImageIO stores a window that would later divide the wrap modes and
  NDC mappings by zero), `set_display_window`, `set_orientation` (EXIF's
  1..=8 enforced), `copy_metadata`, and `merge_metadata` — whose selection
  pattern reaches `std::regex`, so an invalid pattern is an error here
  rather than a `regex_error` ending the process.
- `oiio::algo` quality control and texture preparation from the binding gap
  map: `color_range_check` returning its three counters as a struct (and
  refusing the channel range OpenImageIO would answer with zeroes under a
  success return), `color_map`/`color_map_named` with the knot table
  validated in `u64` — upstream's own room check multiplies in `int`, where
  a large pair overflows into an out-of-bounds read — plus
  `compare_with_relative`, `normalize` (draining the source's error stack,
  where OpenImageIO records the 3/4-channel refusal) and
  `fillholes_pushpull`, whose internal failures upstream discards into a
  silently black success.
- `oiio::algo` channel layout from the binding gap map: `channel_append`
  (which requires an empty destination and refuses deep images, since
  OpenImageIO shapes the union result itself with no `IBAprep` in sight) and
  the `maxchan`/`minchan` reductions, whose channel range is validated
  before OpenImageIO reads `a[chbegin]` unconditionally. `Roi` gained its
  algebra — `union`, `intersection` as an `Option`, and the two containment
  tests — validated rather than inverted on disjoint inputs.
- `oiio::algo` compositing and value hygiene from the binding gap map:
  `repremult` (which refuses a source with no alpha channel rather than
  degrading to OpenImageIO's silently misplaced paste), `zover` depth
  compositing, `scale` for single-channel mask multiplies, `fix_non_finite`
  with a typed `NonFiniteFix` mode returning the repaired-pixel count, and
  the `rangecompress`/`rangeexpand` pair, documented with their real 0.18
  knee — the identity-below-1.0 wisdom is not what OpenImageIO ships.
- `ImageBuf::try_clone`, the copy with the failure reportable: `Clone` still
  works and panics with the reason when the copy's pixels cannot be
  allocated, where OpenImageIO's own copy constructor would have handed back
  a broken copy that crashed on its first read.
- `ImageBuf::pixels_valid`, which says whether the pixels in memory were ever
  filled in. OpenImageIO allocates before it opens the file, so a failed read
  leaves the allocation behind untouched, and nothing exposed the difference.
- `ImageSpec::pixel_count`, and `TextureConfig::MAX_CHANNELS`.
- `tests/soundness_test.rs` and `tests/property_test.rs`: one test per
  reproduced crash, a sweep that hands deep and empty buffers to every
  operation, and a proptest harness over structurally awkward image shapes.
  `contrib/fuzzing.md` explains why the second layer is proptest rather than
  cargo-fuzz.

### Fixed

- A fifth review, scoped to the surface the binding gap map added and run
  with the same adversarial verification, confirmed eleven findings and
  refuted none. The two heap violations: `normalize` writes three channels
  regardless of the destination's count, so a pre-allocated narrower one
  was written past its allocation, and `scale` reads the wide operand out
  to the destination's channel range, so a wider destination read past the
  operand — both refused now. The channel reductions walked the whole
  source region across a smaller destination, landing every out-of-window
  write on the buffer's shared blackpixel scratch from concurrent threads —
  the walked region must fit the destination now. The NDC interpolators
  were wired to the pixel-space functions in the shim, so every NDC lookup
  sampled the wrong location; they call the real NDC entry points now, with
  a test that catches the corner-vs-centre difference. The point reads and
  `write_to` served or published the untouched allocation after a failed
  deferred read, the exact leak `get_pixels_into` already refused — all
  seven paths now error and scrub. `require_inside`'s subtraction could
  wrap on a huge coordinate and read as inside; it is widened to `i64`.
  The periodic wraps now refuse a display window with a zero-sized *depth*
  too, which OpenImageIO divides by. `merge_pixel_from`'s stack-scratch
  bound modelled the merge's growth as linear where mutual splitting is
  quadratic; the bound is quadratic now. `write_image` and `write_tiles`
  advance the scanline cursor so `write_to`'s untouched-subimage rule sees
  them. And three documentation contracts tell the truth: `pixel_at_into`'s
  oversized tail is zeroed by the crate (OpenImageIO leaves it untouched),
  `Roi::contains` really does test depth zero, and `scale` accepts the
  single-channel operand on either side.

- A fourth review — six property lenses rather than another per-module pass:
  concurrency claims, unsafe contracts, panic and drop paths, FFI
  conversions, discarded results and documentation contracts, every finding
  adversarially verified against the OpenImageIO source — found fourteen
  more, and none was refuted. The prior rounds hardened the operations; what
  remained was the properties around them.

  Statistics are exclusive now. `ImageCache::stats`, `reset_stats` and
  `TextureSystem::stats` took `&self`, but OpenImageIO gathers statistics
  with no lock: the merge reads per-thread counters that concurrent lookups
  update, and the file walk reads each file's subimage vector while a first
  open on another thread resizes it — the same free-under-read invalidation
  can cause, reached by a diagnostic call. All three take `&mut self` now,
  matching `invalidate`. Recorded for upstream, since it contradicts the
  manual's claim that
  the cache is completely thread-safe.

  Reading a deep file with one high byte in a channel name no longer aborts
  the process. OpenEXR checks channel names only for termination and length
  — never encoding — and the shim built a borrowed `rust::Str` from those
  file bytes, a throwing constructor inside a `noexcept` wrapper. A borrowed
  string has no lossy form, so the name now comes back owned and lossy, like
  the error strings before it; a regression test binary-patches a channel
  name to `0xE9` bytes and reads the file back.

  The deep sample axis is guarded like the pixel axis. A pixel's sample
  storage is allocated on the first value written, sized from the recorded
  counts, by a vector resize OpenImageIO does not guard; the third review
  capped the pixel count, but no pixel cap bounds `i32::MAX` samples of a
  many-channel pixel. Every shim that can reach that allocation — the
  sample-count setters, the value setters, insert, capacity, the deep
  copies, and the pointer utilities — now catches the failure and reports
  it instead of terminating, on both the `DeepImage` and `ImageBuf` paths.

  `ImageBuf::clone` cannot hand back a copy that crashes on its first read.
  OpenImageIO's copy constructor catches its own allocation failure, records
  an error on the copy, and returns it anyway — with the source's
  valid-pixels flag still set, so reading the broken copy reached a division
  by a zero tile width, or a null cache pointer, inside OpenImageIO. The
  copy's error state is checked now: `Clone` panics with the reason, and the
  new `ImageBuf::try_clone` returns it as an `Err` instead.

  `AttributeValue::is_writable` answers `false` for an empty string array,
  whose write the third review had already made an error; the predicate had
  kept saying `true`.

  Five documentation contracts now say what the code does: a cached tile
  holds the format the cache stores — `f32` for everything but `uint8`,
  `uint16` and `half` — not the file's native format; `constant_color`'s
  threshold-zero comparison is stricter than the float comparison for
  formats wider than `f32`, not equivalent to it; `deepen` also grants a
  sample for a lone non-zero `Z` below OpenImageIO's 1e30 cutoff, and
  excludes `Zback` like `Z`; `write_scanlines` no longer claims only tiled
  EXRs advertise `random_access` — DPX, FITS, GIF, RLA and WebP do so
  unconditionally, and honour it; and the `algo` module's region text
  counts its seven source-region operations and no longer pretends the
  parameter name marks them out. `DeepImage::set_sample_count` documents
  the sample resurrection its `ImageBuf` sibling already admitted — shrink
  keeps the room, regrow brings the old values back — pinned by a test.

- The whole family the property test probes with mismatched destinations —
  `warp`, `rotate`, `fit`, `unsharp_mask`, `channel_sum` — now refuses a
  pre-allocated destination wider than its result, not only the narrower one
  that overran a stack buffer, closing the remaining known members of the
  class below by construction rather than waiting for the property test to
  catch them one at a time.

- `copy` refuses a pre-allocated destination it cannot cover — a channel
  count that disagrees with the source's, or a data window the source does
  not reach. Property testing on the 3.1.14 CI builds caught the second
  operation in the `IBAprep` uninitialised-destination class `mad` was the
  first of: a one-channel source copied into a disjoint five-channel
  destination returned success with `inf` in a channel the copy never wrote.
  The class is recorded as the open observation, now with three sightings.

- A third review — nine reviewers fanned across every module plus a
  cross-cutting sweep, each finding verified against the OpenImageIO source —
  found eight more. What it caught, again, were guards applied to one family
  and not a sibling. All are closed, and each behavioural fix has a
  regression test that fails without it.

  The deep sample editors are bounded now. `DeepData::insert_samples` and
  `erase_samples` are the only two `DeepData` operations OpenImageIO does not
  range-check itself — every sibling answers an out-of-range pixel with zero
  or null — and both index their per-pixel bookkeeping vectors directly, so a
  pixel outside the image was a heap read and a heap write. The shims refuse
  it, which keeps the pair callable like their guarded siblings. Recorded for
  upstream.

  A deep image too large for the machine is an error rather than
  `std::terminate`. `DeepData::init` resizes three per-pixel vectors with no
  try/catch of its own, inside shims cxx wraps `noexcept`, on both paths that
  reach it — `ImageBuf::new` on a deep specification, and `DeepImage::new`.
  `DeepImage::new` also now applies the `i32::MAX` pixel cap `ImageBuf::new`
  already had, since `DeepData` indexes pixels with an int and a larger count
  truncated to a negative one.

  `mad` checks the channel count of all three operands. `a*b+c` reads every
  image operand to the union channel count, and the guard the second review
  added lined up only `a` and `b`: the third image operand went unchecked,
  and the variant whose `b` is a constant checked nothing at all.

  An empty string array attribute is an error rather than a silent drop.
  `"string[0]"` parses as a scalar string, so the shim declined to store it —
  correctly — and the write arm discarded the refusal, leaving the attribute
  missing from the file with nothing said: the same discarded-bool shape the
  second review closed on the `Other` arm.

- A second review, against the surface the first one did not cover, found
  forty more. All of them are closed, and each has a regression test that
  fails without its fix.

  Reading a corrupt file could abort the process. OpenImageIO quotes the
  file's own bytes back at you when a header will not parse, and every error
  shim built its string with cxx's throwing `rust::String` constructor while
  being declared `noexcept`, so an attribute name that was not valid UTF-8
  was `std::terminate` rather than an error. Thirty of the OpenEXR project's
  fuzzer fixtures did exactly that. Every one of the thirty-four sites builds
  its string with `rust::String::lossy` now.

- The image cache no longer hands out memory it has freed. `TileGuard` records
  its region and pixel format when the tile is borrowed rather than asking the
  cache afterwards, because OpenImageIO derives a tile's region from the
  *file's* current spec, which invalidation frees, and `pixels()` took the
  length of its slice from it. Reads through an `ImageHandle` validate their
  channel range: OpenImageIO does not clamp it, so asking for eight channels
  of a three channel image read 8/3 past every tile row and reported success.
  A caller-supplied `Perthread` is routed through `get_perthread_info` before
  use, which is what the header requires and where the cache acts on the purge
  flag an invalidation sets, and one belonging to a different cache is refused
  outright — a shared lifetime is not a shared identity.

- `ImageBuf` refuses what it cannot do rather than crashing or guessing.
  A deep buffer reports local storage but has no flat pixels, and its
  iterator leaves the proxy pointer null, so the contiguous pixel API read and
  wrote through null; reading a deep EXR back was enough to reach it. A region
  whose channels start at or past the end left `IBAprep`'s intersection
  inverted and reached `memcpy` with a negative length. A buffer whose read
  failed handed back the uninitialised allocation and called it success.
  `ImageBuf::new` on a specification too large for the machine died inside the
  zero-fill instead of returning the allocation failure.

- The same inverted channel range reached six `algo` operations directly.
  `zero`, `fill`, `copy`, `crop`, `premult` and `unpremult` all crashed on
  a region starting past the destination's last channel.

- Texture lookups are bounded by what the texture has. `subimageinfo` indexes
  a vector behind an assert that release builds compile out, and while the
  samplers clamp the channel count they compute texel addresses from the raw
  first channel, so a subimage or first channel the file does not have walked
  off a cached tile. Asking for more channels than exist still works and still
  fills with the fill value, but the shim supplies the padding rather than
  letting OpenImageIO recurse with an unbounded first channel.
  `TextureConfig::with_channel_count` is clamped: it reaches an `alloca` sized
  from the argument, so a large count overflowed the stack.

- `write_scanlines` requires rows in order for formats that say they need
  them. OpenEXR's scanline writer biases the caller's pointer backwards by the
  requested row and then writes at its own cursor, so starting half way down a
  1024 row image read 8 MB before the buffer.

- An attribute whose type is an array with no concrete length is refused.
  `TypeDesc::fromstring` presets the length to -1 and `size()` clamps it to
  one, so `"float[]"` measured four bytes and passed every guard; nothing
  clamps it on the way back out, where `size_t(-1)` walked off the end of the
  stored value. Building one took safe Rust and no `unsafe`.

- Results that were wrong rather than fatal are errors now: a region outside
  the data window read as zeros and was indistinguishable from a black one,
  a write outside it went nowhere and reported success, `TileGuard::format`
  named the file's format where `pixels()` requires the cache's, an `Other`
  attribute that could not be carried vanished silently, `has_color_space`
  rejected names a conversion accepts, and `deepdata_get_pointers` returned
  the caller's buffer untouched.


- Safe Rust can no longer crash the process or read memory it does not own.
  A pre-publication review found, and reproduced, several inputs that did:
  a deep `ImageBuf` handed to any of seven entry points that walk contiguous
  pixels (`fft`, `paste`, `copy`, `transpose`, `channel_sum`, and `convolve`'s
  kernel and `st_warp`'s coordinate map — the last two are third images, which
  OpenImageIO's own `IBAprep` never sees, and `fft` does not call it at all);
  `ifft` on an ordinary overscan image, whose data window is smaller than its
  display window, which returned heap contents as pixels; `pixel_hash_sha1` on
  an `ImageBuf::empty()`, which divided by zero; `paste` with a channel offset
  negative enough to reach `std::terminate`; `channel_sum` with fewer weights
  than the source has channels, which read past the caller's own slice;
  `warp`, `rotate` and an exact `fit` into a destination narrower than the
  source, which wrote past a stack buffer; a region larger than the source
  handed to any of the three OpenImageIO fast paths that take a raw pointer
  from it; and `set_deep_sample_count` with a coordinate outside the image,
  which resized a different pixel and reported success. Each is now refused or
  clamped, and `tests/soundness_test.rs` covers every one.
- `algo::compare` returns `Result`. `CompareResults` is a plain aggregate, so
  when the comparison cannot be made — one image deep and the other flat —
  OpenImageIO sets only its error flag and every measurement is left
  whatever the stack held.
- Colour operations no longer corrupt channels past the fourth. OpenImageIO's
  colour engine says in a comment that it copies leftover channels "unaltered
  from the source" and then writes `0.5 + 10 * source` into them, so any
  conversion of an image with more than four channels — a multi-AOV EXR, say —
  silently ruined every channel after the first four. This affected
  `color_convert`, which this crate already had, as much as the new
  transforms. Each colour call now restores those channels from the source,
  and a test fails without the repair. Drafted for upstream as issue 8;
  present in 3.1 and still in 3.2.
- `algo::ocio_look` cannot be made to dereference a null pointer.
  OpenImageIO's `ociolook` resolves a colour space through the `ColorConfig`
  thirteen lines before it checks whether one was supplied, so the documented
  way of asking for the source's own space crashes on the default
  configuration. The bindings always pass a real configuration. Drafted for
  upstream as issue 9.
- The measurements cannot be made to read or write out of bounds, nor to
  dereference a deep image's absent pixel pointer. OpenImageIO's
  `isConstantColor` sizes its reference buffer to the region's channel count
  but indexes it by absolute channel number; its `histogram` never clamps the
  channel range, so a region naming more channels than the image has is read
  from every pixel; and its `computePixelHashSHA1` sizes its block results
  from the region but indexes them from the image. Most of them also have no
  deep-image guard — `computePixelStats` and `nonzero_region` are the two that
  handle deep images properly. The bindings refuse or clamp each case.
  Drafted for upstream as issues 5, 6 and 7; `pixel_hash_sha1` also does not
  expose the block size, which is the only way to reach the third.
- `algo::max` cannot be made to read or write out of bounds. OpenImageIO's
  image-against-image `max` widens its channel range where `min` narrows it,
  after the range has already been clamped to what the buffers hold, so it
  indexes past the shorter input and past a destination narrower than either.
  Its own assertion — in code the widening makes unreachable — says the range
  was meant to narrow. The binding refuses those shapes rather than passing
  them on. Later filed upstream as #5645; present in 3.1 and still in 3.2.
- Three borrowed strings pointed into freed memory. `ImageBuf::name`,
  `ImageBuf::file_format_name` and `DeepData::channelname` each built a
  `rust::Str` from an OpenImageIO `string_view`, which selects the
  `std::string` constructor and leaves the result pointing at a destroyed
  temporary. `file_format_name` returned rubbish; the others survived by
  luck.
- Tiled images whose dimensions are not an exact multiple of the tile size
  could not be read at all. The bounded read went through OpenImageIO's
  `image_span` overload, which returns false for those without recording an
  error. The explicit-stride overload reads them correctly. Reported upstream
  as [OpenImageIO#5400](https://github.com/AcademySoftwareFoundation/OpenImageIO/issues/5400).
- Writing scanlines to an image with a non-zero data window origin failed for
  the same reason, and is worked around the same way.
- The minimum-version guard never fired, on any version. OpenImageIO defines
  `OIIO_VERSION_GREATER_EQUAL` without parenthesising its expression, so
  `#if !OIIO_VERSION_GREATER_EQUAL(3, 1, 4)` binds the `!` to `OIIO_VERSION`
  alone and always evaluates false.

### Changed

- Several signatures moved to `&mut self`, and one option is gone, because the
  old shapes could not be made sound. `ImageCache::invalidate`,
  `invalidate_all`, and `TextureSystem`'s invalidation and attribute setters
  are exclusive: invalidation is not made thread-safe by OpenImageIO, and it
  frees state that a live `TileGuard`, `ImageHandle` or `Perthread` still
  points into, so both hazards are compile errors now rather than reads of
  freed memory. The fourth review found statistics gathering on the same
  footing, so `ImageCache::stats`, `ImageCache::reset_stats` and
  `TextureSystem::stats` are exclusive too. `ImageCacheBuilder::shared` is removed: two Rust
  values over OpenImageIO's process-wide cache would let `&mut` on one alias
  `&` on the other, and every lifetime claim in that module is written against
  a single value. The third review removed `TextureSystem::shared` for the
  same reason — it was the one process-wide singleton still offered as
  multiple Rust values, so invalidation through one could free the subimage
  spec a lookup through another was reading, exactly the race the exclusive
  receivers exist to prevent. A private system shared through `Arc` has no
  such ambiguity.
- `TileGuard::roi` returns `Roi` rather than `Result<Roi>`, since it can no
  longer fail, and reports the region recorded when the tile was borrowed.
- `ImageOutput::spec` reports the specification the file was opened with
  rather than the caller's. `check_open` rewrites it — the origin is zeroed
  for formats that cannot carry one, the display window is filled in, a zero
  depth is raised to one — and a caller had no way to see any of it.
- The `imagebufalgo_*` declarations in `oiio-sys` are `unsafe fn`. In a cxx
  bridge, `unsafe extern "C++"` only asserts that the signatures are right, so
  they were callable from safe Rust with a hand-built `ROI`; the contract is
  stated once at the top of that module. The third review found one straggler
  in the raw-buffer read family — `imageinput_read_native_tiles`, which sizes
  the read from caller-supplied ranges — and it is `unsafe fn` now like its
  siblings, and `ImageSpec::to_sys`'s documentation now says what the code
  deliberately does: an attribute that cannot be carried faithfully fails the
  write rather than vanishing from it.

- `ImageSpec` is constructible from Rust, carries its `PixelFormat`, and
  exposes metadata; it is no longer only something a reader hands back.
- Windows CI no longer builds the test suite twice, and caches vcpkg's built
  packages between runs. The debug suite moved to Linux, where a second build
  costs seconds rather than minutes.
- `missing_docs` is warned on, and the public API is documented.
