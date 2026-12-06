# Publishing to crates.io

**Done: both crates were published at 0.1.0 on 2026-08-15**, then `oiio`
0.1.1, both at 0.2.0, `oiio` 0.2.1, both at 0.2.2, `oiio` 0.2.3 with
`oiio-sys` 0.3.0, `oiio` 0.3.0, `oiio` 0.3.1 with `oiio-sys` 0.4.0, and
`oiio` 0.3.2 with `oiio-sys` 0.4.1. The checklists further down are kept for
their reasoning; the current release is immediately below.

Remember that publishing is irreversible: a published version can be yanked,
but never replaced or deleted.

## Published: `oiio` 0.3.2 and `oiio-sys` 0.4.1

Prepared 2026-11-06. **Both are patches.** No signature moved and nothing was
removed; the content is ten operations that returned a wrong answer now
returning an error. `oiio-sys` moves because the change is in its C++ shims.

Gates, all run on 2026-11-06 at these versions, against the vcpkg 3.1.12, with
the three corpus variables set and `OIIO_BIND_REQUIRE_CORPUS=1`:

- [x] `cargo fmt --all --check`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`
- [x] `DOCS_RS=1 cargo doc --workspace --no-deps`
- [x] `cargo test --workspace --all-targets`: **472 pass**
- [x] `cargo test --workspace --doc`: **26 pass**, so 498 in total
- [x] The new `wide_destination_test`, plus `algo_test`,
      `algo_pixelmath_test`, `algo_geometry_test`, `algo_rotate_test` and
      `guard_coverage_test`, also green against the 3.3.0.0dev build in
      `F:/dev/dist/OIIO-verify-base`. Worth doing for this release because
      every change in it is a refusal, and a refusal that fires on a newer
      library than it was written for is the failure mode to watch.
- [x] `cargo package -p oiio-sys`: see below.

**Note on the ten refusals.** Each is a workaround for an OpenImageIO defect,
and upstream
[PR #5664](https://github.com/AcademySoftwareFoundation/OpenImageIO/pull/5664)
now fixes the whole class rather than the two operations it started with: it
passes `IBAprep_CLAMP_MUTUAL_NCHANNELS` at fourteen call sites and rewrites
`resize_`'s channel loops. When that lands, these guards become stricter than
the library and should be revisited together, except for two that become
divergences rather than strictness, because the fixed library defines what they
refuse. The version-gating mechanism now exists, in `oiio-sys/src/ffi_version.h`
with the predicates wired in at the call sites; read its header comment before
moving a threshold, since a fix that first ships in a tweak release cannot be
expressed as one.

## Published: `oiio` 0.3.1 and `oiio-sys` 0.4.0

Prepared 2026-11-06, commit `4a0acae`. Versions are bumped, the changelog
section is dated, and the tree is clean.

**`oiio-sys` takes a minor bump** because `TextureLookupOptions` in the cxx
bridge gained two fields and is constructible, which `cargo-semver-checks`
reports as `constructible_struct_adds_field`. **`oiio` is a patch**: its
additions sit on `#[non_exhaustive]` structs, and its one behavioural change
is `premult` and `unpremult` refusing a destination wider than the source
where they previously returned success with values read past the source's
pixel. No signature moved, and the call whose result changes was returning
garbage.

Gates, all run on 2026-11-06 at these versions, against the vcpkg 3.1.12 on
this machine, with the three corpus variables set and
`OIIO_BIND_REQUIRE_CORPUS=1` so the corpus suites run rather than skipping:

- [x] `cargo fmt --all --check`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`
- [x] `DOCS_RS=1 cargo doc --workspace --no-deps`
- [x] `cargo test --workspace --all-targets`: **470 pass**
- [x] `cargo test --workspace --doc`: **26 pass**. The two together are the
      496 a `cargo test --all` reports, which is the arithmetic that shows
      `--all-targets` leaves 26 doctests unrun on its own.
- [x] `cargo package -p oiio-sys`: packages **and verifies**, 38 files,
      490.0 KiB raw and 87.1 KiB compressed, compiling from its own directory
- [x] README checked: `oiio = "0.3"` in the usage block still covers 0.3.1,
      the crates.io links are present, and the CI paragraph still matches the
      workflow. No change needed.
- [ ] `cargo package -p oiio` cannot verify until `oiio-sys` 0.4.0 is on the
      index. Confirmed failing with the expected "location searched:
      crates.io index". Expected, not a fault, see **Order** below.

**Ordering trap, fixed in this release rather than worked around.** Running
`DOCS_RS=1 cargo doc` used to leave the target directory in docs mode, so
every later build failed at the link step with MSVC 1120 until a `cargo
clean`. `build.rs` returned early before emitting any rerun directives, so
cargo never re-ran it when `DOCS_RS` went away. It now emits
`rerun-if-env-changed=DOCS_RS` before that return, verified by running the
docs gate and then a test build with no clean in between. The gates above can
be run in any order.

Note for anyone clearing `DOCS_RS` by hand: `$env:DOCS_RS = ""` does **not**
work, because `std::env::var("DOCS_RS").is_ok()` is true for an empty value.
Remove the variable rather than blanking it, or just use a fresh shell.

Then, in order:

```bash
cargo publish -p oiio-sys
```

Wait for the index, then:

```bash
cargo publish -p oiio
```

Then tag `v0.3.1` and push the tag.

## Published: `oiio` 0.2.3 and `oiio-sys` 0.3.0

Prepared 2026-11-02. **`oiio-sys` takes a MINOR bump, not a patch.** Three
shims gained a required parameter when the exception boundary landed, so
0.2.1 -> 0.2.2 would promise a compatibility this release does not keep and
would break anyone pinned to `oiio-sys = "0.2"`. `oiio` itself is purely
additive, so it is a patch: 0.2.2 -> 0.2.3.

This was decided by reading the diff, because `cargo-semver-checks` is not
installed. **Installing it in CI is the gate this project still lacks** and
is the cheapest remaining release-engineering fix: nothing today can tell a
maintainer a change is breaking except a human reading a 103 KB `algo.rs`.

Gates, all run on 2026-11-02 at these versions:

- [x] `cargo fmt --all --check`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`
- [x] `DOCS_RS=1 cargo doc --workspace --no-deps` -- the one that proves
      docs.rs can build without linking OpenImageIO
- [x] `cargo test --workspace --all-targets` AND `cargo test --workspace
      --doc`. **`--all-targets` does NOT include doctests**, so running
      only that leaves every documented example unverified. CI's
      `cargo test --workspace` does include them; a local gate using
      `--all-targets` is weaker than CI, which is the wrong way round.
      At 0.2.3 this was **400 pass**, debug and
      release, against the vcpkg 3.1.12.0 on this machine, with
      `OIIO_BIND_TEST_IMAGES` and `OIIO_BIND_TEST_EXR_IMAGES` set so the
      corpus suites actually run rather than skipping
- [x] `cargo package -p oiio-sys`: packages **and verifies**, 38 files,
      84.0 KiB compressed, compiling from its own directory
- [x] README checked for staleness before publishing, since crates.io
      renders the packaged copy immutably. Its CI paragraph claimed 3.1.14
      on all three platforms; corrected to say Linux and macOS run both
      lines and Windows runs 3.1.14 only.
- [ ] `cargo package -p oiio` cannot verify until `oiio-sys` 0.3.0 is on the
      index. Confirmed failing with the expected "location searched:
      crates.io index". Expected, not a fault -- see **Order** below.

Then, in order:

```bash
cargo publish -p oiio-sys
```

Wait for the index, then:

```bash
cargo publish -p oiio
```

Then tag `v0.2.3` and push the tag.

**If `cargo publish` returns 403**, the token has expired. Run `cargo login`
and paste a new one from crates.io with the `publish-update` scope covering
both crates. Never paste a token into a chat.
## A recurring cost: `TextureLookupOptions`

`TextureLookupOptions` is a shared struct in the cxx bridge, so it is public
and constructible, and cxx generates it rather than letting it be marked
`#[non_exhaustive]`. Every texture option this crate adds therefore breaks
`oiio-sys` and costs it a minor bump, even when the `oiio` change is purely
additive. Adding anisotropy and conservative filtering on 2026-11-02 is the
first instance: `oiio-sys` needs 0.4.0 while `oiio` needs nothing.

`cargo-semver-checks` does catch this one, reporting
`constructible_struct_adds_field`, so it does not need watching for by hand.
Worth knowing when planning a release, not worth restructuring the bridge
over.
## What the semver gate does not catch

`cargo-semver-checks` runs in CI as of 2026-11-02 and is a floor, not a
proof. Measured against the 0.3.0 batch: it caught the `#[non_exhaustive]`
additions, and it did NOT catch `channel_count` changing from `i32` and
`usize` to `u32`.

Of its 261 lints at v0.51.0, the return-type ones are
`inherent_method_now_returns_unit`, `function_now_returns_unit` and the
`*_return_value_added` family: they cover `-> T` becoming `-> ()` and the
reverse, and nothing else. **A return type changing from one concrete type
to another passes silently.** So does a parameter type changing, as opposed
to the parameter count, which `function_parameter_count_changed` does catch.

Read the diff for signature changes. The gate is good at structural breaks:
items removed, arity changed, a struct closed, a trait impl dropped.
## Order

`oiio-sys` first, then `oiio`. The safe crate depends on the sys crate by
version as well as by path, so `cargo package -p oiio` fails until `oiio-sys`
is on the index:

```
no matching package named `oiio-sys` found
location searched: crates.io index
```

That is expected before the first publish, not a fault in the manifest.

## Before publishing

- [x] Both manifests carry the same version, 0.1.0.
- [x] `cargo package -p oiio-sys` packages and **verifies**: the packaged crate
      compiles from its own directory, so the C++ sources and headers are all
      included. 36 files, 54 KiB compressed.
- [x] `anyhow` moved to `[dev-dependencies]`. It was only ever used by the
      integration tests, and a published crate should not impose it.
- [x] `DOCS_RS=1 cargo doc` succeeds. `oiio-sys/build.rs` skips discovery and
      linking when `DOCS_RS` is set, which is what lets docs.rs build a crate
      it cannot link OpenImageIO for.
- [x] `cargo fmt --check`, `cargo clippy -- -D warnings` and
      `RUSTDOCFLAGS="-D warnings" cargo doc` are all clean.
- [x] The full suite passes in debug and release, and against the OpenImageIO
      and OpenEXR image corpora.

## Publishing

```bash
cargo publish -p oiio-sys
```

Wait for the index to update — usually under a minute — then:

```bash
cargo publish -p oiio
```

## Afterwards

- The README says in two places that the crates are not on crates.io yet, and
  points at the repository for dependency instructions. Both need updating once
  they are.
- Tag the release and push the tag.
- Upstream `vfx-rs/oiio-bind` has not had a code push since May 2024. A
  courtesy issue there, saying this fork is published and under these names,
  was suggested earlier and has not been done.

## What a dependent needs

Publishing does not make this crate build anywhere: it needs OpenImageIO 3.1.4
or newer installed, found through vcpkg on Windows or `pkg-config` on Unix.
The README's Usage and Troubleshooting sections cover that, and are the first
thing someone arriving from crates.io will read.

## Publishing gate (agreed with Kim, 2026-08-14)

Hold 0.1.0 until the runs come back boring: several consecutive CI runs
across a few days with zero new findings and zero API movement. Each CI run
re-rolls the property tests against the 3.1.14 builds this machine cannot
reproduce, so quiet runs are the evidence that the IBAprep
uninitialised-destination class is exhausted. The known members are refused
by construction as of this date.

**Correction, 2026-10-31.** The reasoning in that last sentence does not
hold, and should not be reused for a future release. Two faults. The class
was misdiagnosed: it is not uninitialised destination memory but an unchecked
read past a narrower *source*. And quiet runs cannot evidence exhaustion,
because the binding
now refuses those shapes and `check_result` returns early on `Err`, so the
property test never reaches them — and its criterion is plausibility
(`is_finite() && abs() < 1e30`), not correctness, so an over-read landing on
real neighbouring data passes silently either way. The refusals stand; the
argument for them is the source, not the quiet runs.
