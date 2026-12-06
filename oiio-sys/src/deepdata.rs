pub use ffi::*;

#[cxx::bridge(namespace = oiio)]
mod ffi {
    unsafe extern "C++" {
        include!("oiio-sys/src/ffi_deepdata.h");

        pub type DeepData;
        type ImageSpec = crate::imageio::ImageSpec;
        type TypeDesc = crate::typedesc::TypeDesc;

        pub fn deepdata_default() -> UniquePtr<DeepData>;

        pub fn deepdata_new_from_spec(spec: &ImageSpec) -> UniquePtr<DeepData>;

        pub fn deepdata_clone(src: &DeepData) -> UniquePtr<DeepData>;

        pub fn deepdata_clone_with_channeltypes(
            src: &DeepData,
            channeltypes: &[TypeDesc],
        ) -> UniquePtr<DeepData>;

        pub fn deepdata_clear(deepdata: Pin<&mut DeepData>);

        pub fn deepdata_free(deepdata: Pin<&mut DeepData>);

        pub fn deepdata_init(
            deepdata: Pin<&mut DeepData>,
            npix: i64,
            nchan: i32,
            channeltypes: &[TypeDesc],
            channelnames: &[String],
        );

        pub fn deepdata_init_from_spec(
            deepdata: Pin<&mut DeepData>,
            spec: &ImageSpec,
            error: &mut String,
        ) -> bool;

        pub fn deepdata_initialized(deepdata: &DeepData) -> bool;

        pub fn deepdata_allocated(deepdata: &DeepData) -> bool;

        pub fn deepdata_pixels(deepdata: &DeepData) -> i64;

        pub fn deepdata_channels(deepdata: &DeepData) -> i32;

        pub fn deepdata_z_channel(deepdata: &DeepData) -> i32;

        pub fn deepdata_z_back_channel(deepdata: &DeepData) -> i32;

        pub fn deepdata_a_channel(deepdata: &DeepData) -> i32;

        pub fn deepdata_ar_channel(deepdata: &DeepData) -> i32;

        pub fn deepdata_ag_channel(deepdata: &DeepData) -> i32;

        pub fn deepdata_ab_channel(deepdata: &DeepData) -> i32;

        /// Owned rather than borrowed: the name's bytes come verbatim from the
        /// file and may not be UTF-8, which a borrowed `&str` would turn into
        /// `std::terminate` inside the noexcept wrapper. The shim converts
        /// lossily instead.
        pub fn deepdata_channelname(deepdata: &DeepData, c: i32) -> String;

        pub fn deepdata_channeltype(deepdata: &DeepData, c: i32) -> TypeDesc;

        pub fn deepdata_channelsize(deepdata: &DeepData, c: i32) -> usize;

        pub fn deepdata_samplesize(deepdata: &DeepData) -> usize;

        pub fn deepdata_same_channeltypes(deepdata: &DeepData, other: &DeepData) -> bool;

        pub fn deepdata_samples(deepdata: &DeepData, pixel: i64) -> i32;

        /// The mutators below report `false` with an error message when the
        /// deferred sample allocation cannot be made; DeepData sizes its
        /// storage from the recorded sample counts on the first write or
        /// capacity change, with no try/catch of its own.
        pub fn deepdata_set_samples(
            deepdata: Pin<&mut DeepData>,
            pixel: i64,
            samps: i32,
            error: &mut String,
        ) -> bool;

        pub fn deepdata_set_all_samples(
            deepdata: Pin<&mut DeepData>,
            samples: &[u32],
            error: &mut String,
        ) -> bool;

        pub fn deepdata_set_capacity(
            deepdata: Pin<&mut DeepData>,
            pixel: i64,
            samps: i32,
            error: &mut String,
        ) -> bool;

        pub fn deepdata_capacity(deepdata: &DeepData, pixel: i64) -> i32;

        pub fn deepdata_insert_samples(
            deepdata: Pin<&mut DeepData>,
            pixel: i64,
            samplepos: i32,
            n: i32,
            error: &mut String,
        ) -> bool;

        pub fn deepdata_erase_samples(
            deepdata: Pin<&mut DeepData>,
            pixel: i64,
            samplepos: i32,
            n: i32,
        );

        pub fn deepdata_deep_value(
            deepdata: &DeepData,
            pixel: i64,
            channel: i32,
            sample: i32,
        ) -> f32;

        pub fn deepdata_deep_value_uint(
            deepdata: &DeepData,
            pixel: i64,
            channel: i32,
            sample: i32,
        ) -> u32;

        pub fn deepdata_set_deep_value(
            deepdata: Pin<&mut DeepData>,
            pixel: i64,
            channel: i32,
            sample: i32,
            value: f32,
            error: &mut String,
        ) -> bool;

        pub fn deepdata_set_deep_value_uint(
            deepdata: Pin<&mut DeepData>,
            pixel: i64,
            channel: i32,
            sample: i32,
            value: u32,
            error: &mut String,
        ) -> bool;

        pub fn deepdata_mut_data_ptr(
            deepdata: Pin<&mut DeepData>,
            pixel: i64,
            channel: i32,
            sample: i32,
        ) -> *mut u8;

        pub fn deepdata_data_ptr(
            deepdata: &DeepData,
            pixel: i64,
            channel: i32,
            sample: i32,
        ) -> *const u8;

        pub fn deepdata_all_channeltypes(deepdata: &DeepData) -> &[TypeDesc];

        pub fn deepdata_all_samples(deepdata: &DeepData) -> &[u32];

        pub fn deepdata_all_data(deepdata: &DeepData) -> &[c_char];

        pub fn deepdata_get_pointers(deepdata: &DeepData, pointers: &mut [*mut u8]) -> usize;

        pub fn deepdata_copy_deep_sample(
            deepdata: Pin<&mut DeepData>,
            pixel: i64,
            sample: i32,
            src: &DeepData,
            srcpixel: i64,
            srcsample: i32,
        ) -> bool;

        pub fn deepdata_copy_deep_pixel(
            deepdata: Pin<&mut DeepData>,
            pixel: i64,
            src: &DeepData,
            srcpixel: i64,
        ) -> bool;

        pub fn deepdata_split(deepdata: Pin<&mut DeepData>, pixel: i64, depth: f32) -> bool;

        pub fn deepdata_sort(deepdata: Pin<&mut DeepData>, pixel: i64);

        pub fn deepdata_merge_overlaps(deepdata: Pin<&mut DeepData>, pixel: i64);

        /// Reports `false` with a message when the merge did not happen: the
        /// source's deferred sample storage or the grown destination pixel
        /// could not be allocated, or, on the 3.2 series, OpenImageIO could
        /// not copy the source's samples.
        pub fn deepdata_merge_deep_pixels(
            deepdata: Pin<&mut DeepData>,
            pixel: i64,
            src: &DeepData,
            srcpixel: i32,
            error: &mut String,
        ) -> bool;

        pub fn deepdata_opaque_z(deepdata: &DeepData, pixel: i64) -> f32;

        pub fn deepdata_occlusion_cull(deepdata: Pin<&mut DeepData>, pixel: i64);

        /// Whether `deepdata_opaque_z` would answer differently for the pixel
        /// once sorted by depth.
        pub fn deepdata_opaque_z_depends_on_order(deepdata: &DeepData, pixel: i64) -> bool;

        /// Whether `deepdata_occlusion_cull` would keep different samples of
        /// the pixel once sorted by depth.
        pub fn deepdata_occlusion_cull_depends_on_order(deepdata: &DeepData, pixel: i64) -> bool;

        /// Why `deepdata_merge_deep_pixels` would scale a layer's colour by
        /// another layer's alpha; empty when it would not.
        pub fn deepdata_merge_layer_alpha_conflict(
            deepdata: &DeepData,
            pixel: i64,
            src: &DeepData,
            srcpixel: i64,
        ) -> String;

        /// Why splitting or merging one pixel of `values`, read through
        /// `layout`'s channel table, would scale a layer's colour by another
        /// layer's alpha; empty when it would not. `touched` is 0 for the
        /// samples spanning `depth` (a split) and 1 for exactly overlapping
        /// samples (merging overlaps).
        pub fn deepdata_layer_alpha_conflict(
            layout: &DeepData,
            values: &DeepData,
            pixel: i64,
            touched: i32,
            depth: f32,
        ) -> String;
    }
}
