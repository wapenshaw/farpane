//! How the C library keeps the memory that Farpane has let go of.

/// glibc keeps freed memory in pools, and gives a thread that finds its own busy another
/// one, up to eight for each processor. Pictures are large and many threads handle them, so
/// after 40 sessions Farpane held 420 to 620 MB of its own instead of 130 to 210
/// (`docs/TESTING.md`, section 4).
const POOLS: libc::c_int = 2;

/// Have every thread share the same few pools. Before any other thread starts, as a pool
/// that is there already stays.
///
/// In the program and not as `MALLOC_ARENA_MAX`, as that would reach the browser and
/// whatever else Farpane opens.
pub fn share_pools() {
    // SAFETY: It takes two numbers and keeps no pointer. No other thread runs yet that
    // could allocate meanwhile.
    let done = unsafe { libc::mallopt(libc::M_ARENA_MAX, POOLS) };
    debug_assert_eq!(done, 1, "glibc does not know the setting");
}
