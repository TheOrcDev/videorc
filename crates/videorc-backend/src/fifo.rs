//! FIFO transport between native capture threads and the ffmpeg readers.
//!
//! Unix uses filesystem FIFOs (`mkfifo`); Windows uses named pipes in the
//! `\\.\pipe\` namespace. Both arms share one contract, pinned by the tests
//! at the bottom of this file: `transport_path` → `create` →
//! `open_writer(retry/stop)` → blocking writes once a reader attaches →
//! `cleanup`. Platforms without either primitive get `Unsupported` stubs so
//! callers fail with a clear runtime message instead of the crate failing to
//! compile.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Where a FIFO transport endpoint lives for `file_name` on this platform:
/// a temp-dir path on Unix (`mkfifo` target), a named-pipe name on Windows.
/// Callers pass the returned path verbatim to ffmpeg (`-i <path>` / output
/// path) and to `create`/`open_writer`/`cleanup`.
pub fn transport_path(file_name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(format!(r"\\.\pipe\{file_name}"))
    }
    #[cfg(not(windows))]
    {
        std::env::temp_dir().join(file_name)
    }
}

/// Session PCM has its own small transport budget. Video keeps its existing
/// 16 MiB quota; applying that quota to audio would retain about 43 seconds.
#[cfg(any(test, windows, target_os = "linux"))]
pub(crate) const AUDIO_PIPE_BUFFER_BYTES: u32 = 8 * 1024;

pub fn create_audio(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        create_with_capacity(path, AUDIO_PIPE_BUFFER_BYTES)
    }
    #[cfg(not(windows))]
    {
        create(path)
    }
}

/// Creates an endpoint only if no owner has reserved this path. ISO startup
/// uses this instead of the legacy recreation contract.
pub(crate) fn create_new(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        create_with_capacity_policy(path, PIPE_OUT_BUFFER_BYTES, false)
    }
    #[cfg(not(windows))]
    {
        create(path)
    }
}

pub(crate) fn create_audio_new(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        create_with_capacity_policy(path, AUDIO_PIPE_BUFFER_BYTES, false)
    }
    #[cfg(not(windows))]
    {
        create(path)
    }
}

/// The write end of a media FIFO, as every `open_*` here returns it. On macOS it
/// closes [`END_HELD`] after it is dropped, on a thread of its own: whoever
/// drops it goes on at once, and several ends wait side by side. Elsewhere it
/// closes when it is dropped.
#[derive(Debug)]
pub struct WriteEnd(Option<File>);

/// macOS: a reader that goes to sleep in `read()` at the moment the last writer
/// leaves can miss that end and wait for ever. Right after the last bytes that
/// was seen once in 102,000 rounds with a small test reader, never with FFmpeg.
/// This long after them the reader is asleep already, and the end wakes it.
/// Never open and close a second time instead: that made such misses more
/// frequent.
#[cfg(target_os = "macos")]
const END_HELD: Duration = Duration::from_millis(20);

impl WriteEnd {
    fn file(&self) -> &File {
        self.0.as_ref().expect("the file leaves only in drop")
    }
}

impl From<File> for WriteEnd {
    fn from(file: File) -> Self {
        Self(Some(file))
    }
}

impl std::ops::Deref for WriteEnd {
    type Target = File;

    fn deref(&self) -> &File {
        self.file()
    }
}

impl io::Write for WriteEnd {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        io::Write::write(&mut self.file(), bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        io::Write::flush(&mut self.file())
    }
}

#[cfg(target_os = "macos")]
impl Drop for WriteEnd {
    fn drop(&mut self) {
        let file = self.0.take();
        // Without a thread the closure is dropped, and the file closes now.
        let _ = std::thread::Builder::new()
            .name("fifo-end".into())
            .spawn(move || {
                std::thread::sleep(END_HELD);
                drop(file);
            });
    }
}

pub fn open_audio_writer(
    path: &Path,
    stop: &AtomicBool,
    retry: Duration,
    stopped_message: &str,
) -> io::Result<WriteEnd> {
    let file = open_writer(path, stop, retry, false, stopped_message)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // Linux permits an explicit quota. Darwin's small-write pipe uses the
        // OS default; do not claim the Windows quota applies to that transport.
        if unsafe {
            libc::fcntl(
                file.as_raw_fd(),
                libc::F_SETPIPE_SZ,
                AUDIO_PIPE_BUFFER_BYTES as libc::c_int,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(file)
}

/// Removes a stale transport endpoint (or the live one during session
/// teardown). Missing endpoints are not an error: teardown paths call this
/// unconditionally.
#[cfg(unix)]
pub fn cleanup(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
pub fn create(path: &Path) -> io::Result<()> {
    use std::ffi::CString;

    let c_path = CString::new(path.display().to_string()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "FIFO path contained an interior NUL byte",
        )
    })?;
    let status = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// macOS: a child that is still starting holds a copy of every open file, the
/// O_CLOEXEC ones too, until its program has passed the system's checks. One
/// stuck there keeps the write end open after we close it, and FFmpeg waits for
/// an end that does not come. With O_CLOFORK the child never gets the copy.
/// Apple's kernel source has the flag since macOS 12, its headers do not name
/// it; measured on macOS 15: a reader waited 2 s for a held child, 0.02 ms with
/// the flag.
#[cfg(target_os = "macos")]
const NOT_COPIED_TO_CHILDREN: libc::c_int = 0x0800_0000;
#[cfg(all(unix, not(target_os = "macos")))]
const NOT_COPIED_TO_CHILDREN: libc::c_int = 0;

/// `open(flag)`, and without the flag on a system that refuses it.
#[cfg(unix)]
fn open_with_optional_flag(
    flag: libc::c_int,
    open: impl Fn(libc::c_int) -> io::Result<File>,
) -> io::Result<File> {
    match open(flag) {
        Err(error) if flag != 0 && error.raw_os_error() == Some(libc::EINVAL) => open(0),
        result => result,
    }
}

/// Every write end of a media FIFO opens here, never blocking and never left to
/// a child (std adds O_CLOEXEC). `read` opens both ends, which works without a
/// reader and counts as a writer.
#[cfg(unix)]
pub(crate) fn open_write_end(path: &Path, read: bool) -> io::Result<WriteEnd> {
    use std::os::unix::fs::OpenOptionsExt;

    open_with_optional_flag(NOT_COPIED_TO_CHILDREN, |flag| {
        std::fs::OpenOptions::new()
            .read(read)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | flag)
            .open(path)
    })
    .map(WriteEnd::from)
}

/// Opens the FIFO for writing without blocking on a reader, retrying every
/// `retry` until one attaches or `stop` flips. `clear_nonblock` restores
/// blocking writes once the reader is attached.
#[cfg(unix)]
pub fn open_writer(
    path: &Path,
    stop: &AtomicBool,
    retry: Duration,
    clear_nonblock: bool,
    stopped_message: &str,
) -> io::Result<WriteEnd> {
    use std::os::fd::AsRawFd;
    use std::sync::atomic::Ordering;

    while !stop.load(Ordering::Relaxed) {
        // O_CLOEXEC: every child the backend spawns while a session runs
        // (a camera FFmpeg restarted mid-take, a quality check) would
        // otherwise inherit this write end and keep the FIFO open after the
        // bridge closes it. FFmpeg then never reads EOF, ignores the graceful
        // stop, and is SIGKILLed with an unfinalized file (Linux plans
        // 0017/0026: ogre's camera FFmpeg held a dead session's FIFO).
        match open_write_end(path, false) {
            Ok(file) => {
                if clear_nonblock {
                    let _ = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, 0) };
                }
                return Ok(file);
            }
            Err(error) if error.raw_os_error() == Some(libc::ENXIO) => std::thread::sleep(retry),
            Err(error) => return Err(error),
        }
    }

    release_unattached_reader(path);
    Err(io::Error::new(io::ErrorKind::Interrupted, stopped_message))
}

/// Ends a reader's wait on a FIFO whose writer stopped before it attached.
/// FFmpeg opens its inputs in order and blocks in `open()` until each FIFO
/// has a writer; SIGTERM does not end that wait (FFmpeg's handler returns and
/// the open restarts). A Stop that landed after FFmpeg opened the video FIFO
/// but before it opened the audio one left it there until the stop ladder's
/// SIGKILL six seconds later, with an unfinalized file.
///
/// Opening the FIFO read-write never blocks (Linux defines it; the encoder
/// bridge's bootstrap reader relies on it on macOS) and counts as a writer,
/// so a reader blocked in `open()` wakes up attached. An empty file then
/// takes the FIFO's path, so a reader that opens later reads EOF at once.
/// Closing the read-write end leaves the attached reader without a writer:
/// it reads EOF too. FFmpeg ends that input as an empty one and finishes the
/// take normally instead of failing on a missing input.
#[cfg(unix)]
fn release_unattached_reader(path: &Path) {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};

    let Ok(held) = open_write_end(path, true) else {
        // Teardown already removed it: no reader can open it any more.
        return;
    };
    let Ok(fifo) = held.metadata() else {
        return;
    };
    if !fifo.file_type().is_fifo() {
        return;
    }
    let mut placeholder = path.as_os_str().to_owned();
    placeholder.push(".released");
    let placeholder = PathBuf::from(placeholder);
    let swapped = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&placeholder)
        .and_then(|_| {
            // Only replace the FIFO this writer was given; a path teardown
            // removed (or a new session recreated) stays as it is.
            match std::fs::symlink_metadata(path) {
                Ok(current) if current.dev() == fifo.dev() && current.ino() == fifo.ino() => {
                    std::fs::rename(&placeholder, path)
                }
                _ => Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "the FIFO left its path before it was released",
                )),
            }
        });
    if let Err(error) = swapped {
        let _ = std::fs::remove_file(&placeholder);
        tracing::debug!(
            "FIFO {} was released without an empty stand-in: {error}",
            path.display()
        );
    }
    drop(held);
}

/// Named-pipe server instances created by `create`, waiting for `open_writer`
/// to claim them. A named pipe's server end IS the handle returned at
/// creation — unlike a filesystem FIFO it cannot be reopened by path later —
/// so the handle parks here between the two calls. Entries are removed by
/// `open_writer` (claimed) or `cleanup` (session teardown / stale path);
/// dropping the handle closes the pipe.
#[cfg(windows)]
fn pipe_registry()
-> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, std::os::windows::io::OwnedHandle>>
{
    use std::collections::HashMap;
    use std::os::windows::io::OwnedHandle;
    use std::sync::{Mutex, OnceLock};

    static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, OwnedHandle>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Direct test-only visibility into the Windows server-handle registry.
/// Recreating a named pipe is not cleanup evidence because `create` first
/// removes any stale entry itself.
#[cfg(all(test, windows))]
pub(crate) fn test_pipe_registry_contains(path: &Path) -> io::Result<bool> {
    let registry = pipe_registry()
        .lock()
        .map_err(|_| io::Error::other("named-pipe registry lock poisoned"))?;
    Ok(registry.contains_key(path))
}

/// Byte-type pipe buffer sized to hold one 1080p BGRA overlay frame (~8.3 MiB)
/// with headroom. A 4K RGBA frame is ~33 MiB and intentionally exceeds this
/// advisory quota, so bounded media writers must finish frames across partial
/// and transient zero-byte writes instead of assuming one write is atomic.
#[cfg(any(test, windows))]
pub(crate) const PIPE_OUT_BUFFER_BYTES: u32 = 16 * 1024 * 1024;

#[cfg(windows)]
pub fn create(path: &Path) -> io::Result<()> {
    create_with_capacity(path, PIPE_OUT_BUFFER_BYTES)
}

#[cfg(windows)]
fn create_with_capacity(path: &Path, output_buffer_bytes: u32) -> io::Result<()> {
    create_with_capacity_policy(path, output_buffer_bytes, true)
}

#[cfg(windows)]
fn create_with_capacity_policy(
    path: &Path,
    output_buffer_bytes: u32,
    replace_stale: bool,
) -> io::Result<()> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_OUTBOUND,
    };
    use windows::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_NOWAIT, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    };
    use windows::core::HSTRING;

    let name = path.display().to_string();
    if !name.starts_with(r"\\.\pipe\") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Windows FIFO paths must live in the named-pipe namespace (\\\\.\\pipe\\...); got {name}"
            ),
        ));
    }

    let mut registry = pipe_registry()
        .lock()
        .map_err(|_| io::Error::other("named-pipe registry lock poisoned"))?;
    if !replace_stale && registry.contains_key(path) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "FIFO endpoint already has an owner",
        ));
    }
    // Legacy callers explicitly recreate stale parked servers. ISO callers
    // retain the existing handle on collision. Keep the reservation lock until
    // the OS handle is inserted so another creator cannot cross this boundary.
    if replace_stale {
        drop(registry.remove(path));
    }

    // PIPE_NOWAIT so `open_writer` can poll ConnectNamedPipe against the
    // stop flag; it flips the handle back to blocking once a reader attaches.
    let handle = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(name.as_str()),
            PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_NOWAIT,
            1,
            output_buffer_bytes,
            0,
            0,
            None,
        )
    };
    if handle.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    let owned = unsafe { OwnedHandle::from_raw_handle(handle.0 as _) };

    registry.insert(path.to_path_buf(), owned);
    Ok(())
}

#[cfg(windows)]
pub fn open_writer(
    path: &Path,
    stop: &AtomicBool,
    retry: Duration,
    clear_nonblock: bool,
    stopped_message: &str,
) -> io::Result<WriteEnd> {
    use std::os::windows::io::AsRawHandle;
    use std::sync::atomic::Ordering;
    use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, HANDLE};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, PIPE_NOWAIT, PIPE_READMODE_BYTE, PIPE_WAIT,
    };

    let owned = {
        let mut registry = pipe_registry()
            .lock()
            .map_err(|_| io::Error::other("named-pipe registry lock poisoned"))?;
        registry.remove(path)
    }
    .ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "named pipe {} was not created before opening its writer",
                path.display()
            ),
        )
    })?;
    let handle = HANDLE(owned.as_raw_handle());

    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, stopped_message));
        }
        match unsafe { ConnectNamedPipe(handle, None) } {
            Ok(()) => break,
            Err(error) if error.code() == ERROR_PIPE_CONNECTED.to_hresult() => break,
            Err(error) if error.code() == ERROR_PIPE_LISTENING.to_hresult() => {
                std::thread::sleep(retry);
            }
            Err(error) => return Err(io::Error::other(error)),
        }
    }

    // Bounded media writers keep PIPE_NOWAIT so cancellation/deadline checks
    // remain observable when FFmpeg stops draining. Windows reports a full
    // byte pipe as a zero-byte write; their write loop treats that as transient
    // pressure until its explicit deadline. Other FIFO users retain blocking
    // behavior through `clear_nonblock = true`.
    let wait_mode = if clear_nonblock {
        PIPE_WAIT
    } else {
        PIPE_NOWAIT
    };
    let mode = PIPE_READMODE_BYTE | wait_mode;
    unsafe { SetNamedPipeHandleStateChecked(handle, mode) }?;

    Ok(File::from(owned).into())
}

/// Thin wrapper so the mode switch reads as one fallible step above.
///
/// # Safety
/// `handle` must be a valid named-pipe handle owned by the caller.
#[cfg(windows)]
#[allow(non_snake_case)]
unsafe fn SetNamedPipeHandleStateChecked(
    handle: windows::Win32::Foundation::HANDLE,
    mode: windows::Win32::System::Pipes::NAMED_PIPE_MODE,
) -> io::Result<()> {
    use windows::Win32::System::Pipes::SetNamedPipeHandleState;

    unsafe { SetNamedPipeHandleState(handle, Some(&mode), None, None) }.map_err(io::Error::other)
}

#[cfg(windows)]
pub fn cleanup(path: &Path) -> io::Result<()> {
    let mut registry = pipe_registry()
        .lock()
        .map_err(|_| io::Error::other("named-pipe registry lock poisoned"))?;
    registry.remove(path);
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub fn create(path: &Path) -> io::Result<()> {
    let _ = path;
    Err(unsupported())
}

#[cfg(not(any(unix, windows)))]
pub fn open_writer(
    path: &Path,
    stop: &AtomicBool,
    retry: Duration,
    clear_nonblock: bool,
    stopped_message: &str,
) -> io::Result<WriteEnd> {
    let _ = (path, stop, retry, clear_nonblock, stopped_message);
    Err(unsupported())
}

#[cfg(not(any(unix, windows)))]
pub fn cleanup(path: &Path) -> io::Result<()> {
    let _ = path;
    Err(unsupported())
}

#[cfg(not(any(unix, windows)))]
fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "FIFO transport is not implemented on this platform",
    )
}

#[cfg(test)]
mod transport_path_tests {
    use super::*;

    #[test]
    fn audio_pipe_capacity_is_separate_from_video_and_bounded_in_pcm_time() {
        assert_eq!(PIPE_OUT_BUFFER_BYTES, 16 * 1024 * 1024);
        assert!(u64::from(AUDIO_PIPE_BUFFER_BYTES) * 1000 / (48_000 * 2 * 4) <= 22);
        const { assert!(AUDIO_PIPE_BUFFER_BYTES < PIPE_OUT_BUFFER_BYTES) };
    }

    #[test]
    fn transport_path_keeps_the_file_name() {
        let path = transport_path("videorc-fifo-naming-probe.yuv");
        assert!(
            path.display()
                .to_string()
                .ends_with("videorc-fifo-naming-probe.yuv"),
            "endpoint must be addressable by its file name: {}",
            path.display()
        );
    }

    #[cfg(windows)]
    #[test]
    fn transport_path_lives_in_the_pipe_namespace_on_windows() {
        let path = transport_path("videorc-fifo-naming-probe.yuv");
        assert_eq!(
            path.display().to_string(),
            r"\\.\pipe\videorc-fifo-naming-probe.yuv"
        );
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_tolerates_missing_paths() {
        let path = transport_path("videorc-fifo-cleanup-missing-probe");
        let _ = std::fs::remove_file(&path);
        cleanup(&path).expect("cleanup of a missing endpoint must be a no-op");
    }
}

// These cases define the behavioral contract both platform arms must match:
// create → open_writer(retry/stop) → blocking writes once a reader attaches.
#[cfg(all(test, unix))]
mod tests {
    use std::io::Read;
    use std::io::Write;
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    use super::*;

    fn temp_fifo_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("videorc-fifo-test-{name}-{}", std::process::id()))
    }

    #[test]
    fn create_makes_a_fifo_with_owner_only_mode() {
        let path = temp_fifo_path("create");
        let _ = std::fs::remove_file(&path);

        create(&path).expect("create should succeed on a fresh path");

        let metadata = std::fs::metadata(&path).expect("fifo metadata");
        assert!(metadata.file_type().is_fifo(), "path must be a FIFO");
        assert_eq!(
            metadata.permissions().mode() & 0o777,
            0o600,
            "FIFO must be owner-only"
        );

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn create_fails_on_existing_path() {
        let path = temp_fifo_path("create-existing");
        let _ = std::fs::remove_file(&path);

        create(&path).expect("first create succeeds");
        assert!(
            create(&path).is_err(),
            "second create on the same path must fail (callers remove stale FIFOs themselves)"
        );

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn open_writer_returns_interrupted_when_stopped() {
        let path = temp_fifo_path("stopped");
        let _ = std::fs::remove_file(&path);
        let stop = AtomicBool::new(true);

        let error = open_writer(
            &path,
            &stop,
            Duration::from_millis(1),
            true,
            "writer stopped before FIFO opened",
        )
        .expect_err("a pre-stopped writer must not open");

        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(error.to_string(), "writer stopped before FIFO opened");
        assert!(
            std::fs::symlink_metadata(&path).is_err(),
            "a stopped writer must not create a missing endpoint"
        );
    }

    /// Linux only: waits (bounded) until the thread sits in the kernel's FIFO
    /// open wait, so the release is proven against a reader that is already
    /// blocked. Where that cannot be observed the test still covers a reader
    /// that opens after the release.
    fn wait_until_blocked_in_fifo_open(tid: libc::c_long) {
        #[cfg(target_os = "linux")]
        {
            let wchan = format!("/proc/self/task/{tid}/wchan");
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while std::time::Instant::now() < deadline {
                if std::fs::read_to_string(&wchan)
                    .is_ok_and(|channel| channel.trim() == "wait_for_partner")
                {
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = tid;
    }

    #[test]
    fn a_stopped_writer_releases_a_reader_waiting_in_open() {
        // A Stop between FFmpeg opening the video FIFO and the audio one left
        // FFmpeg blocked in the audio open, deaf to SIGTERM, until SIGKILL.
        let path = temp_fifo_path("release-waiting");
        let _ = std::fs::remove_file(&path);
        create(&path).expect("create fifo");

        let (tid_tx, tid_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let reader_path = path.clone();
        std::thread::spawn(move || {
            #[cfg(target_os = "linux")]
            let _ = tid_tx.send(unsafe { libc::syscall(libc::SYS_gettid) });
            #[cfg(not(target_os = "linux"))]
            let _ = tid_tx.send(0);
            let result = std::fs::File::open(reader_path).and_then(|mut file| {
                let mut contents = Vec::new();
                file.read_to_end(&mut contents).map(|_| contents)
            });
            let _ = done_tx.send(result);
        });
        wait_until_blocked_in_fifo_open(tid_rx.recv().expect("reader thread id"));

        let stop = AtomicBool::new(true);
        let error = open_writer(
            &path,
            &stop,
            Duration::from_millis(1),
            false,
            "writer stopped before FIFO opened",
        )
        .expect_err("a stopped writer must not open");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);

        let contents = done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the reader stayed blocked in open() after the writer stopped")
            .expect("the released reader reads to EOF");
        assert!(contents.is_empty(), "nothing was written");

        cleanup(&path).expect("cleanup removes the stand-in");
        assert!(std::fs::symlink_metadata(&path).is_err());
    }

    #[test]
    fn a_stopped_writer_leaves_an_empty_file_for_a_later_reader() {
        let path = temp_fifo_path("release-later");
        let _ = std::fs::remove_file(&path);
        create(&path).expect("create fifo");

        let stop = AtomicBool::new(true);
        open_writer(
            &path,
            &stop,
            Duration::from_millis(1),
            false,
            "writer stopped before FIFO opened",
        )
        .expect_err("a stopped writer must not open");

        let metadata = std::fs::symlink_metadata(&path).expect("the path still exists");
        assert!(
            metadata.file_type().is_file(),
            "an empty file stands in for the FIFO"
        );
        assert_eq!(metadata.len(), 0);
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        let mut placeholder = path.as_os_str().to_owned();
        placeholder.push(".released");
        assert!(std::fs::symlink_metadata(PathBuf::from(placeholder)).is_err());

        // A reader that reaches its open after the stop reads EOF at once
        // instead of waiting for a writer that will never come.
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let reader_path = path.clone();
        std::thread::spawn(move || {
            let result = std::fs::File::open(reader_path).and_then(|mut file| {
                let mut contents = Vec::new();
                file.read_to_end(&mut contents).map(|_| contents)
            });
            let _ = done_tx.send(result);
        });
        let contents = done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("a later reader blocked on the released path")
            .expect("a later reader reads to EOF");
        assert!(contents.is_empty());

        cleanup(&path).expect("cleanup removes the stand-in");
        assert!(std::fs::symlink_metadata(&path).is_err());
    }

    #[test]
    fn open_writer_connects_once_a_reader_attaches() {
        let path = temp_fifo_path("connect");
        let _ = std::fs::remove_file(&path);
        create(&path).expect("create fifo");

        let reader_path = path.clone();
        let reader = std::thread::spawn(move || {
            let mut file = std::fs::File::open(reader_path).expect("reader open");
            let mut buffer = [0u8; 4];
            file.read_exact(&mut buffer).expect("reader read");
            buffer
        });

        let stop = AtomicBool::new(false);
        let mut writer = open_writer(
            &path,
            &stop,
            Duration::from_millis(5),
            true,
            "writer stopped before FIFO opened",
        )
        .expect("writer opens once the reader is attached");
        writer.write_all(b"ping").expect("write to fifo");
        drop(writer);

        assert_eq!(&reader.join().expect("reader thread"), b"ping");
        stop.store(true, Ordering::Relaxed);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_child_spawned_while_writing_never_holds_the_fifo_open() {
        // Linux plans 0017/0026: a process spawned during a session inherited
        // the writer, so the reader (FFmpeg) never saw EOF after Stop.
        let path = temp_fifo_path("cloexec");
        let _ = std::fs::remove_file(&path);
        create(&path).expect("create fifo");

        let reader_path = path.clone();
        let reader = std::thread::spawn(move || {
            let mut file = std::fs::File::open(reader_path).expect("reader open");
            let mut contents = Vec::new();
            file.read_to_end(&mut contents).expect("reader reaches EOF");
            contents
        });

        let stop = AtomicBool::new(false);
        let mut writer = open_writer(
            &path,
            &stop,
            Duration::from_millis(5),
            true,
            "writer stopped before FIFO opened",
        )
        .expect("writer opens once the reader is attached");
        {
            use std::os::fd::AsRawFd;
            let flags = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_GETFD) };
            assert!(
                flags & libc::FD_CLOEXEC != 0,
                "FIFO writer must be close-on-exec"
            );
        }
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .expect("spawn a child while the writer is open");
        writer.write_all(b"frame").expect("write to fifo");
        drop(writer);

        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = done_tx.send(reader.join().expect("reader thread"));
        });
        let contents = done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the reader never saw EOF while a child was alive");
        assert_eq!(contents, b"frame");
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_flag_the_system_refuses_is_left_out_and_other_errors_stay() {
        let tried = std::cell::RefCell::new(Vec::new());
        let open = |refusal: i32| {
            tried.borrow_mut().clear();
            open_with_optional_flag(8, |flag| {
                tried.borrow_mut().push(flag);
                if flag == 0 {
                    File::open("/dev/null")
                } else {
                    Err(io::Error::from_raw_os_error(refusal))
                }
            })
        };
        assert!(open(libc::EINVAL).is_ok());
        assert_eq!(*tried.borrow(), [8, 0]);
        // No reader yet: the caller waits for one, with the flag.
        let error = open(libc::ENXIO).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ENXIO));
        assert_eq!(*tried.borrow(), [8]);
    }

    /// A reader that is on its way to sleep when the last bytes are read misses
    /// an end that comes at once.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_end_comes_a_moment_after_the_last_bytes() {
        for (both_ends, bytes) in [(false, "sound"), (false, ""), (true, "")] {
            let path = temp_fifo_path("held-end");
            let _ = std::fs::remove_file(&path);
            create(&path).expect("create fifo");
            let reader_path = path.clone();
            let (attached_tx, attached_rx) = std::sync::mpsc::channel();
            let reader = std::thread::spawn(move || {
                let mut file = std::fs::File::open(reader_path).expect("reader open");
                attached_tx.send(()).unwrap();
                let mut contents = Vec::new();
                file.read_to_end(&mut contents).expect("reader ends");
                (contents, std::time::Instant::now())
            });
            let mut writer = if both_ends {
                open_write_end(&path, true).expect("both ends open")
            } else {
                let stop = AtomicBool::new(false);
                open_writer(&path, &stop, Duration::from_millis(1), true, "stopped")
                    .expect("writer opens")
            };
            attached_rx.recv().expect("the reader has the FIFO open");
            writer.write_all(bytes.as_bytes()).expect("write to fifo");
            let dropped = std::time::Instant::now();
            drop(writer);
            let (contents, ended) = reader.join().expect("reader thread");
            let _ = std::fs::remove_file(&path);
            assert_eq!(contents, bytes.as_bytes());
            let held = ended.duration_since(dropped);
            assert!(held >= END_HELD, "the end came after {held:?}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn many_ends_wait_side_by_side_and_hold_nobody_up() {
        let path = temp_fifo_path("held-ends");
        let _ = std::fs::remove_file(&path);
        create(&path).expect("create fifo");
        let ends: Vec<_> = (0..50)
            .map(|_| open_write_end(&path, true).expect("both ends open"))
            .collect();
        let started = std::time::Instant::now();
        drop(ends);
        let took = started.elapsed();
        let _ = std::fs::remove_file(&path);
        assert!(took < END_HELD * 25, "dropping 50 ends took {took:?}");
    }

    /// The child is held in the middle of its start: it opens a gate that stays
    /// shut until the reader has seen its end, or two seconds have passed.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_child_stuck_in_its_start_never_holds_the_fifo_open() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        for both_ends in [false, true] {
            let [path, ready, gate] = ["stuck", "stuck-ready", "stuck-gate"].map(temp_fifo_path);
            for fifo in [&path, &ready, &gate] {
                let _ = std::fs::remove_file(fifo);
                create(fifo).expect("create fifo");
            }
            let reader_path = path.clone();
            let (attached_tx, attached_rx) = std::sync::mpsc::channel();
            let (ended_tx, ended_rx) = std::sync::mpsc::channel();
            let reader = std::thread::spawn(move || {
                let mut file = std::fs::File::open(reader_path).expect("reader open");
                attached_tx.send(()).unwrap();
                file.read_to_end(&mut Vec::new()).expect("reader ends");
                let _ = ended_tx.send(());
            });
            let writer = if both_ends {
                open_write_end(&path, true).expect("both ends open")
            } else {
                let stop = AtomicBool::new(false);
                open_writer(&path, &stop, Duration::from_millis(1), true, "stopped")
                    .expect("writer opens")
            };
            attached_rx.recv().expect("the reader has the FIFO open");

            let c_path = |path: &Path| CString::new(path.as_os_str().as_bytes()).unwrap();
            let (child_ready, child_gate) = (c_path(&ready), c_path(&gate));
            let child = std::thread::spawn(move || unsafe {
                let program = c"/usr/bin/true".as_ptr();
                let mut steps: libc::posix_spawn_file_actions_t = std::mem::zeroed();
                libc::posix_spawn_file_actions_init(&mut steps);
                for (fd, fifo, mode) in [
                    (1, &child_ready, libc::O_WRONLY),
                    (0, &child_gate, libc::O_RDONLY),
                ] {
                    libc::posix_spawn_file_actions_addopen(&mut steps, fd, fifo.as_ptr(), mode, 0);
                }
                let arguments = [program.cast_mut(), std::ptr::null_mut()];
                let environment = [std::ptr::null_mut()];
                let mut pid = 0;
                let started = libc::posix_spawn(
                    &mut pid,
                    program,
                    &steps,
                    std::ptr::null(),
                    arguments.as_ptr(),
                    environment.as_ptr(),
                );
                libc::posix_spawn_file_actions_destroy(&mut steps);
                if started == 0 {
                    libc::waitpid(pid, std::ptr::null_mut(), 0);
                } else {
                    // Take the child's steps, or the test waits for ever.
                    libc::open(child_ready.as_ptr(), libc::O_WRONLY);
                    libc::open(child_gate.as_ptr(), libc::O_RDONLY);
                }
                started
            });
            // Returns when the child opens its end: it exists, and has its copies.
            let _ready = std::fs::File::open(&ready).expect("the child is starting");

            drop(writer);
            let ended = ended_rx.recv_timeout(Duration::from_secs(2));
            let still_starting = !child.is_finished();
            // Let the child go before any check can fail.
            let _gate = std::fs::OpenOptions::new().write(true).open(&gate);
            assert_eq!(child.join().unwrap(), 0, "the child starts in the end");
            reader.join().unwrap();
            for fifo in [&path, &ready, &gate] {
                let _ = std::fs::remove_file(fifo);
            }
            assert!(still_starting, "the child was held while the reader waited");
            ended.expect("the reader never saw its end while a child was starting");
        }
    }
}

// The Windows twin of the contract above. These run on a Windows host (or
// under `cargo xwin test`); on macOS/Linux they are compiled out. The reader
// side opens the pipe by name exactly the way ffmpeg's file protocol does
// (CreateFile on `\\.\pipe\...`).
#[cfg(all(test, windows))]
mod windows_tests {
    use std::io::Read;
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    use super::*;

    fn test_pipe_path(name: &str) -> PathBuf {
        transport_path(&format!("videorc-fifo-test-{name}-{}", std::process::id()))
    }

    #[test]
    fn session_audio_pipe_has_a_small_kernel_quota_and_releases_its_handle() {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Pipes::GetNamedPipeInfo;
        let path = test_pipe_path("audio-quota");
        create_audio(&path).unwrap();
        // A read-side client has FILE_READ_ATTRIBUTES; the production server
        // remains write-only. CreateFile attaches to this exact existing pipe
        // or fails immediately (no WaitNamedPipe/unbounded lifecycle worker).
        let observed = (|| -> io::Result<u32> {
            let reader = std::fs::File::open(&path)?;
            let mut quota = 0;
            unsafe {
                GetNamedPipeInfo(
                    HANDLE(reader.as_raw_handle()),
                    None,
                    Some(&mut quota),
                    None,
                    None,
                )
            }
            .map_err(io::Error::other)?;
            Ok(quota)
        })();
        // Cleanup precedes every assertion and no registry mutex is held while
        // querying Win32 or panicking, so failure cannot poison other tests.
        let cleaned = cleanup(&path);
        cleaned.unwrap();
        let quota = observed.unwrap();
        assert!(!test_pipe_registry_contains(&path).unwrap());
        assert!(
            quota > 0 && quota <= AUDIO_PIPE_BUFFER_BYTES,
            "actual audio pipe quota was {quota}"
        );
    }

    #[test]
    fn open_writer_returns_interrupted_when_stopped() {
        let path = test_pipe_path("stopped");
        create(&path).expect("create pipe");
        let stop = AtomicBool::new(true);

        let error = open_writer(
            &path,
            &stop,
            Duration::from_millis(1),
            true,
            "writer stopped before FIFO opened",
        )
        .expect_err("a pre-stopped writer must not open");

        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(error.to_string(), "writer stopped before FIFO opened");
        cleanup(&path).expect("cleanup");
    }

    #[test]
    fn open_writer_requires_create_first() {
        let path = test_pipe_path("uncreated");
        let stop = AtomicBool::new(false);

        let error = open_writer(
            &path,
            &stop,
            Duration::from_millis(1),
            true,
            "writer stopped before FIFO opened",
        )
        .expect_err("a writer without a created pipe must not open");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn open_writer_connects_once_a_reader_attaches() {
        let path = test_pipe_path("connect");
        create(&path).expect("create pipe");

        let reader_path = path.clone();
        let reader = std::thread::spawn(move || {
            // Retry: the reader may race ahead of ConnectNamedPipe polling.
            let mut file = loop {
                match std::fs::File::open(&reader_path) {
                    Ok(file) => break file,
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            };
            let mut buffer = [0u8; 4];
            file.read_exact(&mut buffer).expect("reader read");
            buffer
        });

        let stop = AtomicBool::new(false);
        let mut writer = open_writer(
            &path,
            &stop,
            Duration::from_millis(5),
            false,
            "writer stopped before FIFO opened",
        )
        .expect("writer opens once the reader is attached");
        writer.write_all(b"ping").expect("write to pipe");
        drop(writer);

        assert_eq!(&reader.join().expect("reader thread"), b"ping");
        stop.store(true, Ordering::Relaxed);
        cleanup(&path).expect("cleanup");
    }

    #[test]
    fn source_iso_create_new_preserves_parked_pipe_ownership() {
        use std::os::windows::io::AsRawHandle;
        let path = transport_path(&format!("source-iso-collision-{}", uuid::Uuid::new_v4()));
        create(&path).unwrap();
        let original = pipe_registry()
            .lock()
            .unwrap()
            .get(&path)
            .unwrap()
            .as_raw_handle() as usize;
        for create_new_endpoint in [create_new as fn(&Path) -> io::Result<()>, create_audio_new] {
            assert_eq!(
                create_new_endpoint(&path).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            assert_eq!(
                pipe_registry()
                    .lock()
                    .unwrap()
                    .get(&path)
                    .unwrap()
                    .as_raw_handle() as usize,
                original
            );
        }
        cleanup(&path).unwrap();
    }

    #[test]
    fn create_replaces_a_stale_pipe_for_the_same_path() {
        let path = test_pipe_path("stale");
        create(&path).expect("first create");
        create(&path).expect("re-create must replace the stale server instance");
        cleanup(&path).expect("cleanup");
    }
}
