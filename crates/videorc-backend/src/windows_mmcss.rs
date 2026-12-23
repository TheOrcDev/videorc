//! MMCSS "Audio" scheduling for the threads that keep audio moving.

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};
use windows::core::w;

/// The calling thread's "Audio" registration, reverted on drop. Best effort: a
/// refusal is logged, and the thread keeps its ordinary priority.
pub(crate) struct MmcssTask(Option<HANDLE>);

impl MmcssTask {
    pub(crate) fn join() -> Self {
        let mut task_index = 0u32;
        // SAFETY: a static task name and a valid out pointer.
        match unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut task_index) } {
            Ok(handle) => Self(Some(handle)),
            Err(error) => {
                tracing::warn!(
                    thread = std::thread::current().name().unwrap_or("unnamed"),
                    error = %error,
                    "Windows refused audio scheduling for a thread"
                );
                Self(None)
            }
        }
    }
}

impl Drop for MmcssTask {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            // SAFETY: reverts the registration made by `join` on this thread.
            let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
        }
    }
}
