//! Large freed blocks go back to the system at once (plan 280).
//!
//! glibc serves large blocks with `mmap` and returns them when freed, but it
//! raises its own bar as it goes: the first decoded picture that is freed
//! (6 MB for a gallery background) teaches it to keep blocks up to that size,
//! then 32 MB, inside its heaps, one heap a thread. GPUI decodes pictures on
//! as many threads as the machine has, so after a walk through the pages
//! about 80 MB of freed picture memory stayed with the app.

/// Blocks from this size up are mapped on their own and returned when freed.
/// Fixing the bar turns off glibc's raising of it.
///
/// Every full-size background (6 MB) and avatar sheet is above it. The frames
/// some views copy on every draw are below it (a docked Preview on the CPU
/// route, a 720p talk-show feed, Quick settings' camera: 1.7 to 3.7 MB), so
/// they don't map and unmap memory each time. Only a CPU-route Preview of
/// 1080p or more is larger.
const LARGE_BLOCK_BYTES: libc::c_int = 4 << 20;

/// Call first in `main`, before any thread allocates.
pub fn return_large_blocks() {
    // SAFETY: mallopt only sets a parameter of glibc's allocator.
    let set = unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, LARGE_BLOCK_BYTES) };
    if set != 1 {
        eprintln!("[videorc-app] glibc kept its own threshold for large blocks");
    }
}
