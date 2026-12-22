//! The PipeWire half of Linux portal screen capture (Plan 0006): reads the
//! node the portal granted on the capture thread's own PipeWire main loop,
//! negotiates a packed RGB layout, and hands each buffer to the caller as
//! tightly packed BGRA for the shared screen frame store. Memcpy frames
//! only; DMA-BUF import is a follow-up.
#![cfg(target_os = "linux")]

use std::os::fd::{OwnedFd, RawFd};
use std::rc::Rc;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use pipewire as pw;
use pw::spa;
use pw::spa::param::video::VideoFormat;
use pw::spa::pod::Pod;

use crate::linux_portal_capture::{
    FrameChunk, FrameRefusal, PortalPixelLayout, copy_to_bgra, frame_span,
};

/// One negotiated frame, already converted to packed BGRA.
///
/// `bgra` is the stream's own conversion buffer, lent for the call. Plan 191:
/// the consumer publishes it as is and leaves a frame-store buffer in its
/// place, instead of copying the frame a second time; the next conversion
/// resizes and overwrites whatever buffer it finds there.
pub struct PipewireFrame<'a> {
    pub width: u32,
    pub height: u32,
    pub bgra: &'a mut Vec<u8>,
    /// When the buffer was dequeued, before its conversion: the latest the
    /// frame can have been taken.
    pub dequeued_at: Instant,
    /// When the producer says it took the frame: its `SPA_META_Header` pts
    /// on `Instant`'s clock (W79), or `None` when the producer sends no
    /// header or a pts that can't be the capture time. Hide screen's Show
    /// edge (plan 210 D8) holds a frame taken before the Show by this time,
    /// and only an undated one by `dequeued_at`.
    pub captured_at: Option<Instant>,
}

#[derive(Default)]
struct StreamUserData {
    format: spa::param::video::VideoInfoRaw,
    layout: Option<PortalPixelLayout>,
    scratch: Vec<u8>,
    frames: u64,
    /// Frames dated by their pts, and the first frame's capture-to-dequeue
    /// time, for the one diagnostic line per stream.
    dated_frames: u64,
    first_dated_latency: Option<Duration>,
    dating_logged: bool,
    /// The refusals already logged: one line per reason and stream.
    refusals_logged: Vec<FrameRefusal>,
}

impl StreamUserData {
    fn log_refusal(&mut self, refusal: FrameRefusal) {
        if self.refusals_logged.contains(&refusal) {
            return;
        }
        self.refusals_logged.push(refusal);
        let reason = refusal.reason();
        if refusal.is_routine() {
            tracing::info!(reason, "portal PipeWire stream: frame skipped");
        } else {
            tracing::warn!(reason, "portal PipeWire stream: frame refused");
        }
    }
}

/// Makes a new buffer's shared memory readable. libpipewire 1.6 maps a buffer
/// with the access its flags name, and xdg-desktop-portal-hyprland up to
/// 1.3.11 and xdg-desktop-portal-wlr up to 0.8.1 name none, so the first read
/// of their picture was a segfault. Earlier libpipewire always mapped for
/// reading. The READABLE flag, on this client's own copy of the `spa_data`,
/// then says that `mapped_frame` may read it.
///
/// # Safety
/// `data` is a buffer's `spa_data` as libpipewire handed it to `add_buffer`:
/// its `data`, when set, is a live mapping of `maxsize` bytes.
unsafe fn make_readable(data: &mut spa::sys::spa_data) {
    if data.type_ != spa::sys::SPA_DATA_MemFd
        || data.flags & spa::sys::SPA_DATA_FLAG_READABLE != 0
        || data.data.is_null()
        || data.maxsize == 0
    {
        return;
    }
    // The mapping starts at the page that holds `mapoffset`.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as usize;
    let into_page = data.data as usize % page;
    let start = data.data.wrapping_byte_sub(into_page);
    let len = into_page + data.maxsize as usize;
    // Write access the flags did name is kept.
    let mut access = libc::PROT_READ;
    if data.flags & spa::sys::SPA_DATA_FLAG_WRITABLE != 0 {
        access |= libc::PROT_WRITE;
    }
    // SAFETY: only pages of this buffer's own mapping. The kernel refuses it
    // for a file not opened to read.
    if unsafe { libc::mprotect(start, len, access) } == 0 {
        data.flags |= spa::sys::SPA_DATA_FLAG_READABLE;
    } else {
        tracing::warn!(
            error = %std::io::Error::last_os_error(),
            "portal PipeWire stream: a buffer could not be made readable"
        );
    }
}

/// The bytes and stride of the `width`x`height` picture in one buffer, or why
/// it can't be read.
///
/// # Safety
/// `data` comes from a dequeued buffer, so its non-null pointers are live for
/// as long as the buffer is held.
unsafe fn mapped_frame(
    data: &spa::sys::spa_data,
    header_corrupted: bool,
    width: u32,
    height: u32,
) -> Result<(&[u8], usize), FrameRefusal> {
    if data.chunk.is_null() {
        return Err(FrameRefusal::NoChunk);
    }
    // SAFETY: not null, and read once: it is shared with the producer.
    let chunk = unsafe { data.chunk.read_volatile() };
    let (range, stride) = frame_span(
        FrameChunk {
            offset: chunk.offset,
            size: chunk.size,
            stride: chunk.stride,
            corrupted: header_corrupted
                || chunk.flags & spa::sys::SPA_CHUNK_FLAG_CORRUPTED as i32 != 0,
        },
        data.maxsize as usize,
        width,
        height,
    )?;
    if data.data.is_null() {
        return Err(FrameRefusal::NotMapped);
    }
    // MemPtr lies in libpipewire's own mapping, which it checked and mapped
    // for reading; every other type is mapped with the access its flags name.
    if data.type_ != spa::sys::SPA_DATA_MemPtr && data.flags & spa::sys::SPA_DATA_FLAG_READABLE == 0
    {
        return Err(FrameRefusal::NotReadable);
    }
    // Pages past a file's end map fine and raise SIGBUS when read. The kernel
    // checks a DMA-BUF's size itself when it is mapped.
    if data.type_ == spa::sys::SPA_DATA_MemFd {
        let needed = u64::from(data.mapoffset) + range.end as u64;
        let file_len = RawFd::try_from(data.fd).ok().and_then(file_len);
        if file_len.is_none_or(|len| len < needed) {
            return Err(FrameRefusal::FileTooShort);
        }
    }
    // SAFETY: mapped, readable, and `range` lies within its `maxsize` bytes.
    let bytes =
        unsafe { std::slice::from_raw_parts(data.data.cast::<u8>().add(range.start), range.len()) };
    Ok((bytes, stride))
}

fn file_len(fd: RawFd) -> Option<u64> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat only fills `stat`, which is read only when it did.
    (unsafe { libc::fstat(fd, stat.as_mut_ptr()) } == 0)
        .then(|| unsafe { stat.assume_init() }.st_size)
        .and_then(|len| u64::try_from(len).ok())
}

/// The `SPA_PARAM_Meta` param asking the producer for a `SPA_META_Header` on
/// every buffer (its pts is the frame's capture time, W79).
fn header_meta_param() -> Result<Vec<u8>, String> {
    let object = spa::pod::Object {
        type_: spa::sys::SPA_TYPE_OBJECT_ParamMeta,
        id: spa::sys::SPA_PARAM_Meta,
        properties: vec![
            spa::pod::Property {
                key: spa::sys::SPA_PARAM_META_type,
                flags: spa::pod::PropertyFlags::empty(),
                value: spa::pod::Value::Id(spa::utils::Id(spa::sys::SPA_META_Header)),
            },
            spa::pod::Property {
                key: spa::sys::SPA_PARAM_META_size,
                flags: spa::pod::PropertyFlags::empty(),
                value: spa::pod::Value::Int(std::mem::size_of::<spa::sys::spa_meta_header>() as i32),
            },
        ],
    };
    Ok(spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(object),
    )
    .map_err(|e| format!("PipeWire meta pod: {e:?}"))?
    .0
    .into_inner())
}

fn layout_for(format: VideoFormat) -> Option<PortalPixelLayout> {
    match format {
        VideoFormat::BGRx => Some(PortalPixelLayout::Bgrx),
        VideoFormat::BGRA => Some(PortalPixelLayout::Bgra),
        VideoFormat::RGBx => Some(PortalPixelLayout::Rgbx),
        VideoFormat::RGBA => Some(PortalPixelLayout::Rgba),
        _ => None,
    }
}

/// Runs the stream until `stop_rx` fires (or its sender drops), calling
/// `on_frame` for each complete frame. Damage-driven producers may send
/// nothing until the screen changes again, so every update must reach the caller.
/// `on_revoked` is polled so a portal `Closed` signal ends the read within
/// one tick. The portal stream cannot swap its target in place, so every
/// preview screen command ends the stream.
pub fn run_pipewire_capture<T: 'static>(
    fd: OwnedFd,
    node_id: u32,
    target_fps: u32,
    stop_rx: std_mpsc::Receiver<T>,
    on_revoked: impl FnMut() -> bool + 'static,
    mut on_frame: impl FnMut(PipewireFrame<'_>) + 'static,
) -> Result<(), String> {
    pw::init();
    let mainloop =
        pw::main_loop::MainLoopRc::new(None).map_err(|e| format!("PipeWire main loop: {e}"))?;
    let context = pw::context::ContextRc::new(&mainloop, None)
        .map_err(|e| format!("PipeWire context: {e}"))?;
    let core = context
        .connect_fd_rc(fd, None)
        .map_err(|e| format!("PipeWire connect over the portal fd: {e}"))?;

    let stream = pw::stream::StreamBox::new(
        &core,
        "videorc-portal-screen",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(|e| format!("PipeWire stream: {e}"))?;

    let _listener = stream
        .add_local_listener_with_user_data(StreamUserData::default())
        .param_changed(|stream, user_data, id, param| {
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            // Whatever this says, the old format no longer describes the
            // buffers: none is read until a format this stream knows is set.
            user_data.layout = None;
            let Some(param) = param else { return };
            let Ok((media_type, media_subtype)) = spa::param::format_utils::parse_format(param)
            else {
                return;
            };
            if media_type != spa::param::format::MediaType::Video
                || media_subtype != spa::param::format::MediaSubtype::Raw
            {
                return;
            }
            if user_data.format.parse(param).is_err() {
                return;
            }
            user_data.layout = layout_for(user_data.format.format());
            tracing::info!(
                format = ?user_data.format.format(),
                width = user_data.format.size().width,
                height = user_data.format.size().height,
                "portal PipeWire stream negotiated"
            );
            // W79: ask for a header on every buffer, so each frame carries
            // its capture time. A producer that can't send one leaves the
            // frames undated and the Show edge falls back to the dequeue.
            match header_meta_param() {
                Ok(bytes) => match Pod::from_bytes(&bytes) {
                    Some(pod) => {
                        if let Err(e) = stream.update_params(&mut [pod]) {
                            tracing::warn!("portal PipeWire stream: header meta refused: {e}");
                        }
                    }
                    None => tracing::warn!("portal PipeWire stream: header meta is not a pod"),
                },
                Err(e) => tracing::warn!("portal PipeWire stream: {e}"),
            }
        })
        .add_buffer(|_stream, _user_data, buffer| {
            // SAFETY: libpipewire's own new buffer, on its loop's thread and
            // before any frame is delivered in it.
            unsafe {
                let Some(buffer) = buffer.as_ref().and_then(|b| b.buffer.as_ref()) else {
                    return;
                };
                if buffer.n_datas > 0
                    && let Some(data) = buffer.datas.as_mut()
                {
                    make_readable(data);
                }
            }
        })
        .process(move |stream, user_data| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let dequeued_at = Instant::now();
            let header = buffer.find_meta::<spa::buffer::meta::MetaHeader>();
            let captured_at = header.and_then(|header| {
                crate::screen_privacy::linux_clock::instant_for_pts(header.pts(), dequeued_at)
            });
            let header_corrupted = header.is_some_and(|header| {
                header.as_raw().flags & spa::sys::SPA_META_HEADER_FLAG_CORRUPTED != 0
            });
            let Some(layout) = user_data.layout else {
                return;
            };
            let width = user_data.format.size().width;
            let height = user_data.format.size().height;
            let Some(data) = buffer.datas_mut().first() else {
                user_data.log_refusal(FrameRefusal::NotMapped);
                return;
            };
            // SAFETY: `buffer` is dequeued and held until this callback ends.
            let (src, stride) =
                match unsafe { mapped_frame(data.as_raw(), header_corrupted, width, height) } {
                    Ok(frame) => frame,
                    Err(refusal) => {
                        user_data.log_refusal(refusal);
                        return;
                    }
                };
            let mut scratch = std::mem::take(&mut user_data.scratch);
            if copy_to_bgra(
                layout,
                src,
                stride,
                width as usize,
                height as usize,
                &mut scratch,
            ) {
                user_data.frames = user_data.frames.saturating_add(1);
                if let Some(captured_at) = captured_at {
                    user_data.dated_frames = user_data.dated_frames.saturating_add(1);
                    user_data
                        .first_dated_latency
                        .get_or_insert(dequeued_at.saturating_duration_since(captured_at));
                }
                // One line per stream, after a few frames: whether the
                // producer dates its frames, so a field report says which
                // Show edge this capture had.
                if !user_data.dating_logged && user_data.frames >= 30 {
                    user_data.dating_logged = true;
                    tracing::info!(
                        frames = user_data.frames,
                        dated = user_data.dated_frames,
                        first_capture_to_dequeue_ms = user_data
                            .first_dated_latency
                            .map(|latency| latency.as_secs_f64() * 1000.0),
                        "portal PipeWire stream: frames dated by their SPA_META_Header pts"
                    );
                }
                on_frame(PipewireFrame {
                    width,
                    height,
                    bgra: &mut scratch,
                    dequeued_at,
                    captured_at,
                });
            }
            user_data.scratch = scratch;
        })
        .register()
        .map_err(|e| format!("PipeWire stream listener: {e}"))?;

    let fps = target_fps.clamp(1, 240);
    let obj = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(
            spa::param::format::FormatProperties::MediaType,
            Id,
            spa::param::format::MediaType::Video
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::MediaSubtype,
            Id,
            spa::param::format::MediaSubtype::Raw
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            spa::utils::Rectangle {
                width: 1920,
                height: 1080
            },
            spa::utils::Rectangle {
                width: 1,
                height: 1
            },
            spa::utils::Rectangle {
                width: 8192,
                height: 8192
            }
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction { num: fps, denom: 1 },
            spa::utils::Fraction { num: 0, denom: 1 },
            spa::utils::Fraction {
                num: 1000,
                denom: 1
            }
        ),
    );
    let values: Vec<u8> = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(obj),
    )
    .map_err(|e| format!("PipeWire format pod: {e:?}"))?
    .0
    .into_inner();
    let mut params = [Pod::from_bytes(&values).ok_or("PipeWire format pod is not a pod")?];
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(node_id),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(|e| format!("PipeWire stream connect to node {node_id}: {e}"))?;

    // Bounded stop: poll the stop channel and the portal's Closed flag from
    // the loop itself, so the thread never blocks on a foreign wakeup.
    let on_revoked = Rc::new(std::cell::RefCell::new(on_revoked));
    let timer = {
        let quit_loop = mainloop.clone();
        mainloop.loop_().add_timer(move |_| {
            let stop = matches!(
                stop_rx.try_recv(),
                Ok(_) | Err(std_mpsc::TryRecvError::Disconnected)
            );
            if stop || (on_revoked.borrow_mut())() {
                quit_loop.quit();
            }
        })
    };
    timer
        .update_timer(
            Some(Duration::from_millis(50)),
            Some(Duration::from_millis(50)),
        )
        .into_result()
        .map_err(|e| format!("PipeWire stop timer: {e}"))?;

    mainloop.run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::fd::{AsRawFd, FromRawFd};

    use super::*;

    const W: u32 = 4;
    const H: u32 = 2;
    const LEN: usize = 32;
    const MEM_FD: u32 = spa::sys::SPA_DATA_MemFd;
    const READABLE: u32 = spa::sys::SPA_DATA_FLAG_READABLE;

    /// One buffer as libpipewire hands it over: a picture of bytes 0..32 at
    /// `into_page` in a memfd, mapped with the access `prot` names.
    struct TestBuffer {
        file: OwnedFd,
        map: *mut libc::c_void,
        map_len: usize,
        chunk: Box<spa::sys::spa_chunk>,
        data: spa::sys::spa_data,
    }

    impl TestBuffer {
        fn new(prot: libc::c_int, flags: u32, into_page: usize) -> Self {
            let map_len = into_page + LEN;
            let bytes: Vec<u8> = std::iter::repeat_n(0xee, into_page)
                .chain(0..LEN as u8)
                .collect();
            let (file, map) = unsafe {
                let fd = libc::memfd_create(c"videorc-frame-test".as_ptr(), libc::MFD_CLOEXEC);
                assert!(fd >= 0);
                let file = OwnedFd::from_raw_fd(fd);
                assert_eq!(
                    libc::write(fd, bytes.as_ptr().cast(), map_len),
                    map_len as isize
                );
                let map = libc::mmap(std::ptr::null_mut(), map_len, prot, libc::MAP_SHARED, fd, 0);
                assert_ne!(map, libc::MAP_FAILED);
                (file, map)
            };
            let mut chunk = Box::new(spa::sys::spa_chunk {
                offset: 0,
                size: LEN as u32,
                stride: 16,
                flags: 0,
            });
            let data = spa::sys::spa_data {
                type_: MEM_FD,
                flags,
                fd: i64::from(file.as_raw_fd()),
                mapoffset: into_page as u32,
                maxsize: LEN as u32,
                data: map.wrapping_byte_add(into_page),
                chunk: &mut *chunk,
            };
            Self {
                file,
                map,
                map_len,
                chunk,
                data,
            }
        }

        fn readable() -> Self {
            Self::new(libc::PROT_READ, READABLE, 0)
        }

        fn read(&self) -> Result<(Vec<u8>, usize), FrameRefusal> {
            unsafe { mapped_frame(&self.data, false, W, H) }
                .map(|(bytes, stride)| (bytes.to_vec(), stride))
        }
    }

    impl Drop for TestBuffer {
        fn drop(&mut self) {
            unsafe { libc::munmap(self.map, self.map_len) };
        }
    }

    fn picture() -> Result<(Vec<u8>, usize), FrameRefusal> {
        Ok(((0..LEN as u8).collect(), 16))
    }

    /// The Hyprland and wlroots portals' buffers under libpipewire 1.6: no
    /// READABLE flag, so mapped with no access at all. Reading one was the
    /// segfault.
    #[test]
    fn a_buffer_mapped_without_read_access_is_opened_before_it_is_read() {
        for into_page in [0, 64] {
            let mut buffer = TestBuffer::new(libc::PROT_NONE, 0, into_page);
            assert_eq!(buffer.read(), Err(FrameRefusal::NotReadable));
            unsafe { make_readable(&mut buffer.data) };
            assert_eq!(buffer.read(), picture());
        }
    }

    #[test]
    fn a_readable_buffer_is_read_as_it_is() {
        let mut buffer = TestBuffer::readable();
        unsafe { make_readable(&mut buffer.data) };
        assert_eq!(buffer.data.flags, READABLE);
        assert_eq!(buffer.read(), picture());
        // libpipewire maps MemPtr memory itself, whatever its flags say.
        buffer.data.type_ = spa::sys::SPA_DATA_MemPtr;
        buffer.data.flags = 0;
        assert_eq!(buffer.read(), picture());
    }

    #[test]
    fn memory_that_cannot_be_opened_stays_refused() {
        let mut buffer = TestBuffer::new(libc::PROT_NONE, 0, 0);
        // Nothing is mapped at the first page, so the kernel refuses it.
        buffer.data.data = std::ptr::without_provenance_mut(16);
        unsafe { make_readable(&mut buffer.data) };
        assert_eq!(buffer.read(), Err(FrameRefusal::NotReadable));
        // Only shared memory files are opened: a GPU buffer is left alone.
        let mut buffer = TestBuffer::new(libc::PROT_NONE, 0, 0);
        buffer.data.type_ = spa::sys::SPA_DATA_DmaBuf;
        unsafe { make_readable(&mut buffer.data) };
        assert_eq!(buffer.read(), Err(FrameRefusal::NotReadable));
    }

    #[test]
    fn a_buffer_without_memory_or_chunk_is_refused() {
        let mut buffer = TestBuffer::readable();
        buffer.data.data = std::ptr::null_mut();
        unsafe { make_readable(&mut buffer.data) };
        assert_eq!(buffer.read(), Err(FrameRefusal::NotMapped));
        let mut buffer = TestBuffer::readable();
        buffer.data.chunk = std::ptr::null_mut();
        assert_eq!(buffer.read(), Err(FrameRefusal::NoChunk));
    }

    #[test]
    fn a_frame_marked_corrupted_is_refused() {
        let mut buffer = TestBuffer::readable();
        assert_eq!(
            unsafe { mapped_frame(&buffer.data, true, W, H) },
            Err(FrameRefusal::Corrupted)
        );
        buffer.chunk.flags = spa::sys::SPA_CHUNK_FLAG_CORRUPTED as i32;
        assert_eq!(buffer.read(), Err(FrameRefusal::Corrupted));
    }

    /// Reading past a file's end raises SIGBUS, however large the mapping.
    #[test]
    fn a_file_shorter_than_its_buffer_is_refused() {
        let buffer = TestBuffer::readable();
        assert_eq!(
            unsafe { libc::ftruncate(buffer.file.as_raw_fd(), LEN as i64 - 1) },
            0
        );
        assert_eq!(buffer.read(), Err(FrameRefusal::FileTooShort));
        let mut buffer = TestBuffer::readable();
        buffer.data.fd = -1;
        assert_eq!(buffer.read(), Err(FrameRefusal::FileTooShort));
    }

    #[test]
    fn each_refusal_is_logged_once_per_stream() {
        let mut user_data = StreamUserData::default();
        user_data.log_refusal(FrameRefusal::Corrupted);
        user_data.log_refusal(FrameRefusal::Corrupted);
        user_data.log_refusal(FrameRefusal::TooShort);
        assert_eq!(
            user_data.refusals_logged,
            [FrameRefusal::Corrupted, FrameRefusal::TooShort]
        );
    }
}
