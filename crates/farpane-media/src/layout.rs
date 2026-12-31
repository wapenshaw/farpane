//! Where FFmpeg keeps the fields of `AVCodecContext` that decoding on a graphics
//! device needs and that no function sets: the device, and on Linux `get_format`.
//! The offsets were measured with `offsetof` against the headers of the FFmpeg version
//! the program ships, compiled by MSVC and by GCC on Linux. They are in
//! `layout/offsets.c`, which prints them.
//!
//! A version that is not listed here gets no Direct3D 11 or VA-API, and the next route
//! is used.

/// Offsets in `AVCodecContext` for one major version of libavcodec, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextLayout {
    /// `hw_device_ctx`, a pointer to the graphics device.
    pub hw_device_ctx: usize,
    /// `hwaccel_flags`, which FFmpeg's option table names. Its offset is checked
    /// against the loaded library, which shows whether the layout is the one here.
    pub hwaccel_flags: usize,
    /// `get_format`, the callback that picks the kind of picture. A new context holds
    /// FFmpeg's own there, which shows whether this is the place.
    #[cfg(target_os = "linux")]
    pub get_format: usize,
}

/// The layout of this major version of libavcodec, if it is known here.
pub const fn context(major: u32) -> Option<ContextLayout> {
    match major {
        63 => Some(ContextLayout {
            hw_device_ctx: 560,
            hwaccel_flags: 568,
            #[cfg(target_os = "linux")]
            get_format: 192,
        }),
        _ => None,
    }
}

// FFmpeg puts `hwaccel_flags` straight after `hw_device_ctx`, a pointer then an int.
const _: () = {
    let Some(layout) = context(63) else {
        panic!("libavcodec 63 has a layout")
    };
    assert!(layout.hwaccel_flags == layout.hw_device_ctx + 8);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_versions_that_were_measured_have_a_layout() {
        assert!(context(63).is_some());
        for major in [0, 62, 64] {
            assert_eq!(context(major), None, "{major}");
        }
    }
}
