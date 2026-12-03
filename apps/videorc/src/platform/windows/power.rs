//! Windows power requests can be created on the session runtime and cleared
//! on any thread, including the main thread at quit.

use std::collections::BTreeMap;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Power::{
    PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired,
    PowerSetRequest,
};
use windows_sys::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};

use super::OsResult;

static REQUESTS: Mutex<BTreeMap<u32, OwnedHandle>> = Mutex::new(BTreeMap::new());
static NEXT_BLOCKER: AtomicU32 = AtomicU32::new(1);

fn last_error(call: &str) -> String {
    format!("{call}: {}", io::Error::last_os_error())
}

pub(super) fn hold(reason: &str) -> OsResult<u32> {
    let mut reason: Vec<u16> = reason.encode_utf16().chain(std::iter::once(0)).collect();
    let context = REASON_CONTEXT {
        Version: 0, // POWER_REQUEST_CONTEXT_VERSION
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: reason.as_mut_ptr(),
        },
    };
    // SAFETY: the context and its NUL-terminated reason live through the call.
    let raw = unsafe { PowerCreateRequest(&context) };
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(last_error("PowerCreateRequest"));
    }
    // SAFETY: the API returned a new handle owned by this process.
    let request = unsafe { OwnedHandle::from_raw_handle(raw) };

    // SAFETY: the owned handle stays open while both requests are made.
    if unsafe { PowerSetRequest(raw, PowerRequestDisplayRequired) } == 0 {
        return Err(last_error("PowerSetRequest(display)"));
    }
    if unsafe { PowerSetRequest(raw, PowerRequestSystemRequired) } == 0 {
        let error = last_error("PowerSetRequest(system)");
        // SAFETY: the display request was set above and the handle is open.
        unsafe { PowerClearRequest(raw, PowerRequestDisplayRequired) };
        return Err(error);
    }

    let blocker = NEXT_BLOCKER.fetch_add(1, Ordering::Relaxed);
    REQUESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(blocker, request);
    Ok(blocker)
}

pub(super) fn release(blocker: u32) -> OsResult<()> {
    let request = REQUESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&blocker)
        .ok_or_else(|| format!("no display power request for blocker {blocker}"))?;
    let mut error = None;
    for kind in [PowerRequestDisplayRequired, PowerRequestSystemRequired] {
        // SAFETY: Both requests were set on this handle. It closes on return.
        if unsafe { PowerClearRequest(request.as_raw_handle(), kind) } == 0 && error.is_none() {
            error = Some(last_error("PowerClearRequest"));
        }
    }
    error.map_or(Ok(()), Err)
}
