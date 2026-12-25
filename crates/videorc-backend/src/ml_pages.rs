//! Memory for the sessions of a downloaded model on Linux (plan 274 S5),
//! which can be given back.
//!
//! ONNX Runtime takes and frees many blocks of megabytes in every run. From
//! `malloc` they stay with the process: glibc keeps freed blocks once a few
//! large ones have come and gone. Point's word reader then held 270 to 350
//! MB with names on, and 240 to 350 after they were turned off. Here:
//!
//! - A large block has pages of its own. A freed one is kept for the next
//!   request, since mapping anew each time made a read half as slow again.
//! - [`release`] gives the kept ones back. The reader calls it after every
//!   read, so between two names only the model itself is held.
//! - Small blocks come from `malloc`; [`trim`] returns what loading and
//!   dropping a model leaves there.
//!
//! Only sessions that ask for the environment's allocators use this
//! (`ml_runtime::Runtime::file_session`); nothing else in the app does.

use std::ffi::{CStr, c_void};
use std::sync::Mutex;

use ort::AsPointer;
use ort::environment::Environment;
use ort::sys;

/// In front of each block: the length of its pages, or 0 for `malloc`'s. As
/// long as the alignment ONNX Runtime needs.
const HEAD: usize = 64;
/// From this size on, a block has its own pages.
const LARGE: usize = 64 * 1024;

/// Freed blocks: length and address.
static KEPT: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

fn kept() -> std::sync::MutexGuard<'static, Vec<(usize, usize)>> {
    KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whole pages for `bytes`, rounded so that blocks of nearly the same size
/// can stand in for each other.
fn rounded(bytes: usize) -> Option<usize> {
    let step = (bytes.checked_next_power_of_two()? / 8).max(4096);
    bytes.checked_next_multiple_of(step)
}

/// The kept block that fits `length` best, unless it is over twice as long.
fn take_kept(length: usize) -> Option<(usize, usize)> {
    let mut kept = kept();
    let best = kept
        .iter()
        .enumerate()
        .filter(|(_, (kept, _))| (length..=length.saturating_mul(2)).contains(kept))
        .min_by_key(|(_, (kept, _))| *kept)
        .map(|(at, _)| at)?;
    Some(kept.swap_remove(best))
}

fn block(size: usize) -> *mut c_void {
    let null = std::ptr::null_mut();
    let Some(bytes) = size.checked_add(HEAD).filter(|_| size > 0) else {
        return null;
    };
    let (start, pages) = if bytes < LARGE {
        let mut start = null;
        // SAFETY: `HEAD` is a power of two and a multiple of a pointer's size.
        if unsafe { libc::posix_memalign(&mut start, HEAD, bytes) } != 0 {
            return null;
        }
        (start, 0)
    } else {
        let Some(length) = rounded(bytes) else {
            return null;
        };
        if let Some((length, start)) = take_kept(length) {
            (start as *mut c_void, length)
        } else {
            // SAFETY: a new private mapping; nothing else refers to it.
            let start = unsafe {
                libc::mmap(
                    null,
                    length,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                )
            };
            if start == libc::MAP_FAILED {
                return null;
            }
            (start, length)
        }
    };
    // SAFETY: the block holds `HEAD` more bytes than were asked for, and its
    // start is aligned to at least `HEAD`.
    unsafe {
        start.cast::<usize>().write(pages);
        start.cast::<u8>().add(HEAD).cast()
    }
}

unsafe extern "system" fn alloc(_: *mut sys::OrtAllocator, size: usize) -> *mut c_void {
    block(size)
}

unsafe extern "system" fn reserve(_: *const sys::OrtAllocator, size: usize) -> *mut c_void {
    block(size)
}

unsafe extern "system" fn free(_: *mut sys::OrtAllocator, at: *mut c_void) {
    if at.is_null() {
        return;
    }
    // SAFETY: `at` came from `block`, `HEAD` bytes after its start.
    unsafe {
        let start = at.cast::<u8>().sub(HEAD);
        match start.cast::<usize>().read() {
            0 => libc::free(start.cast()),
            pages => kept().push((pages, start as usize)),
        }
    }
}

/// What ONNX Runtime calls: its table first, then what `info` answers.
#[repr(C)]
struct Pages {
    table: sys::OrtAllocator,
    info: *const sys::OrtMemoryInfo,
}

unsafe extern "system" fn info(this: *const sys::OrtAllocator) -> *const sys::OrtMemoryInfo {
    // SAFETY: ONNX Runtime passes the pointer `register` gave it, to the
    // first field of a `Pages` that is never freed.
    unsafe { (*this.cast::<Pages>()).info }
}

/// Offer this memory to the sessions of `environment` that ask for its
/// allocators. Once per environment, which lives as long as the process.
pub fn register(environment: &Environment) -> Result<(), String> {
    let api = ort::api();
    let check = |status: sys::OrtStatusPtr| {
        if status.0.is_null() {
            return Ok(());
        }
        // SAFETY: a non-null status is ONNX Runtime's, freed once, here.
        unsafe {
            let why = CStr::from_ptr((api.GetErrorMessage)(status.0))
                .to_string_lossy()
                .into_owned();
            (api.ReleaseStatus)(status.0);
            Err(why)
        }
    };
    let mut memory = std::ptr::null_mut();
    // SAFETY: `memory` is written on success, and kept for good.
    check(unsafe {
        (api.CreateCpuMemoryInfo)(
            sys::OrtAllocatorType::OrtDeviceAllocator,
            sys::OrtMemType::OrtMemTypeDefault,
            &mut memory,
        )
    })?;
    // SAFETY: an empty table, filled in below.
    let mut table = unsafe { sys::OrtAllocator::default() };
    table.Alloc = Some(alloc);
    table.Free = Some(free);
    table.Info = Some(info);
    table.Reserve = Some(reserve);
    // For good: the environment never lets go of it.
    let pages = Box::leak(Box::new(Pages {
        table,
        info: memory,
    }));
    // SAFETY: the environment is alive and the table outlives it.
    check(unsafe { (api.RegisterAllocator)(environment.ptr().cast_mut(), &mut pages.table) })
}

/// Give the kept blocks back to the system. Blocks in use stay.
pub fn release() {
    for (length, start) in std::mem::take(&mut *kept()) {
        // SAFETY: a whole mapping of `block`'s that was freed and is no
        // longer listed, so nothing uses it.
        unsafe { libc::munmap(start as *mut c_void, length) };
    }
}

/// Give back what `malloc` holds free, after a model was loaded or dropped or
/// a camera or session ended (`linux_memory`).
/// It takes a millisecond or two on its caller's thread. Other threads can
/// go on: with 3 GB of freed memory in twelve busy threads, none of their
/// allocations waited longer than half a millisecond.
pub fn trim() {
    // glibc's own; another C library keeps what it wants.
    #[cfg(target_env = "gnu")]
    // SAFETY: only returns memory that `malloc` has free.
    unsafe {
        libc::malloc_trim(0)
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one test here, because what is kept is the whole process's (the
    /// word reader's own tests keep and release blocks beside it).
    #[test]
    fn blocks_are_aligned_whole_and_come_back() {
        let table = std::ptr::null_mut();
        for size in [1, 64, LARGE - HEAD - 1, LARGE, 5_000_000] {
            let at = block(size);
            assert!(
                !at.is_null() && (at as usize).is_multiple_of(HEAD),
                "{size}"
            );
            // SAFETY: the block is `size` bytes long and ours until freed.
            unsafe {
                std::slice::from_raw_parts_mut(at.cast::<u8>(), size).fill(0xA5);
                free(table, at);
            }
        }
        assert!(block(0).is_null());
        assert!(block(usize::MAX).is_null() && block(usize::MAX / 2).is_null());
        // SAFETY: nothing to free.
        unsafe { free(table, std::ptr::null_mut()) };
        release();
    }

    #[test]
    fn nearly_equal_sizes_round_to_the_same_pages() {
        assert_eq!(rounded(1_000_000), rounded(1_040_000));
        assert_eq!(rounded(65_536), Some(65_536));
        assert!(rounded(5_000_000).is_some_and(|it| it >= 5_000_000 && it % 4096 == 0));
        assert_eq!(rounded(usize::MAX), None);
    }
}
