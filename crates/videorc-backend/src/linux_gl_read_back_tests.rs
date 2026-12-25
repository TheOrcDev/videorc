//! One picture's way back from the graphics chip, with a chip made of plain
//! functions: no driver, no graphics chip, and it can be told to hang.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{CStr, c_void};

use super::*;

/// What the chip was asked to do, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    Draw(usize),
    /// Put the plane drawn last into this buffer.
    Read(u32),
    Wait,
    /// The processor looks into this buffer.
    Copy(u32),
}

#[derive(Default)]
struct Chip {
    asked: Vec<Asked>,
    /// What every texel of the plane drawn last is.
    drawn: u8,
    buffers: HashMap<u32, Vec<u8>>,
    names: u32,
    bound: u32,
    /// Handed over, and in no buffer before the wait for it.
    on_the_way: Vec<(u32, usize, u8)>,
    fences: HashSet<usize>,
    fences_made: usize,
    /// How the next waits end; after them, well.
    wait_ends: VecDeque<u32>,
    /// The read, counted from now, that the driver refuses.
    refuses_read: Option<usize>,
    error: u32,
    /// The next look into a buffer finds nothing there.
    maps_nothing: bool,
    /// The next buffer lost its bytes while it was looked into.
    loses_bytes: bool,
}

thread_local! {
    static CHIP: RefCell<Chip> = RefCell::default();
}

fn chip<T>(look: impl FnOnce(&mut Chip) -> T) -> T {
    CHIP.with_borrow_mut(look)
}

extern "system" fn get_string(_: u32) -> *const u8 {
    c"OpenGL ES 3.0 made of functions".as_ptr().cast()
}

unsafe extern "system" fn get_integer(_: u32, value: *mut i32) {
    unsafe { *value = 0 };
}

extern "system" fn get_error() -> u32 {
    chip(|chip| std::mem::replace(&mut chip.error, glow::NO_ERROR))
}

unsafe extern "system" fn gen_buffers(count: i32, names: *mut u32) {
    assert_eq!(count, 1);
    let name = chip(|chip| {
        chip.names += 1;
        chip.buffers.insert(chip.names, Vec::new());
        chip.names
    });
    unsafe { *names = name };
}

unsafe extern "system" fn delete_buffers(count: i32, names: *const u32) {
    assert_eq!(count, 1);
    let name = unsafe { *names };
    chip(|chip| chip.buffers.remove(&name));
}

extern "system" fn bind_buffer(_: u32, name: u32) {
    chip(|chip| chip.bound = name);
}

extern "system" fn buffer_data(_: u32, size: isize, _: *const c_void, _: u32) {
    chip(|chip| {
        let bound = chip.bound;
        chip.buffers.insert(bound, vec![0; size as usize]);
    });
}

extern "system" fn read_pixels(
    _: i32,
    _: i32,
    width: i32,
    height: i32,
    _: u32,
    _: u32,
    _: *mut c_void,
) {
    chip(|chip| {
        let (bound, bytes) = (chip.bound, (width * height * 4) as usize);
        assert_ne!(bound, 0);
        assert!(bytes <= chip.buffers[&bound].len(), "it does not fit");
        chip.asked.push(Asked::Read(bound));
        chip.on_the_way.push((bound, bytes, chip.drawn));
        chip.refuses_read = match chip.refuses_read {
            Some(0) => {
                chip.error = glow::OUT_OF_MEMORY;
                None
            }
            left => left.map(|left| left - 1),
        };
    });
}

extern "system" fn fence_sync(_: u32, _: u32) -> *const c_void {
    chip(|chip| {
        chip.fences_made += 1;
        chip.fences.insert(chip.fences_made);
        chip.fences_made as *const c_void
    })
}

extern "system" fn client_wait_sync(fence: *const c_void, flags: u32, timeout: u64) -> u32 {
    assert_eq!(flags, glow::SYNC_FLUSH_COMMANDS_BIT);
    // Too many nanoseconds for glow's `i32` would come out as centuries.
    assert!(u128::from(timeout) <= FENCE_TIMEOUT.as_nanos());
    chip(|chip| {
        assert!(chip.fences.contains(&(fence as usize)));
        chip.asked.push(Asked::Wait);
        if let Some(end) = chip.wait_ends.pop_front() {
            return end;
        }
        for (buffer, bytes, drawn) in std::mem::take(&mut chip.on_the_way) {
            if let Some(buffer) = chip.buffers.get_mut(&buffer) {
                buffer[..bytes].fill(drawn);
            }
        }
        glow::CONDITION_SATISFIED
    })
}

extern "system" fn delete_sync(fence: *const c_void) {
    chip(|chip| assert!(chip.fences.remove(&(fence as usize))));
}

extern "system" fn map_buffer_range(_: u32, _: isize, bytes: isize, _: u32) -> *mut c_void {
    chip(|chip| {
        let bound = chip.bound;
        assert_ne!(bound, 0);
        chip.asked.push(Asked::Copy(bound));
        if std::mem::take(&mut chip.maps_nothing) {
            return std::ptr::null_mut();
        }
        let buffer = chip.buffers.get_mut(&bound).unwrap();
        assert!(bytes as usize <= buffer.len());
        buffer.as_mut_ptr().cast()
    })
}

unsafe extern "system" fn unmap_buffer(_: u32) -> u8 {
    chip(|chip| u8::from(!std::mem::take(&mut chip.loses_bytes)))
}

fn made_of_functions() -> glow::Context {
    CHIP.take();
    let find = |name: &CStr| -> *const c_void {
        match name.to_bytes() {
            b"glGetString" => get_string as *const c_void,
            b"glGetIntegerv" => get_integer as *const c_void,
            b"glGetError" => get_error as *const c_void,
            b"glGenBuffers" => gen_buffers as *const c_void,
            b"glDeleteBuffers" => delete_buffers as *const c_void,
            b"glBindBuffer" => bind_buffer as *const c_void,
            b"glBufferData" => buffer_data as *const c_void,
            b"glReadPixels" => read_pixels as *const c_void,
            b"glFenceSync" => fence_sync as *const c_void,
            b"glClientWaitSync" => client_wait_sync as *const c_void,
            b"glDeleteSync" => delete_sync as *const c_void,
            b"glMapBufferRange" => map_buffer_range as *const c_void,
            // Anything else would panic when called.
            _ => std::ptr::null(),
        }
    };
    unsafe { glow::Context::from_loader_function_cstr(find) }
}

fn buffers(gl: &glow::Context) -> [PackBuffer<'_>; MAX_PLANES] {
    std::array::from_fn(|_| PackBuffer::new(gl, unmap_buffer).unwrap())
}

/// (texels a row, bytes of them that count, rows) of Y, U, V and the preview.
type Planes = [(usize, usize, usize); MAX_PLANES];
/// A canvas of 6x4: no plane's rows fill their texels.
const SMALL: Planes = [(2, 6, 4), (1, 3, 2), (1, 3, 2), (2, 8, 1)];
/// 16x8, where all of them do.
const LARGE: Planes = [(4, 16, 8), (2, 8, 4), (2, 8, 4), (8, 32, 4)];

/// What is in every byte of plane `plane` of picture `picture`.
fn mark(picture: u8, plane: usize) -> u8 {
    picture * 10 + plane as u8
}

struct Picture {
    result: Result<Duration, RenderFault>,
    i420: Vec<u8>,
    preview: Option<Vec<u8>>,
}

fn picture(
    gl: &glow::Context,
    buffers: &mut [PackBuffer<'_>; MAX_PLANES],
    picture: u8,
    planes: &Planes,
    count: usize,
) -> Picture {
    picture_that_waits(gl, buffers, picture, planes, count, &ChipWait::Shown)
}

fn picture_that_waits(
    gl: &glow::Context,
    buffers: &mut [PackBuffer<'_>; MAX_PLANES],
    picture: u8,
    planes: &Planes,
    count: usize,
    wait: &ChipWait,
) -> Picture {
    chip(|chip| chip.asked.clear());
    let (mut i420, mut preview) = (Vec::new(), (count > 3).then(Vec::new));
    let result = read_back(
        buffers,
        count,
        |plane| {
            chip(|chip| {
                chip.asked.push(Asked::Draw(plane));
                chip.drawn = mark(picture, plane);
            });
            let (texels, row, rows) = planes[plane];
            Ok(Transfer {
                row,
                stride: texels * 4,
                rows,
                preview: plane == 3,
            })
        },
        || wait_for_chip(gl, wait, Duration::ZERO),
        &mut i420,
        &mut preview,
    );
    // Whatever happened, the next command finds no buffer bound.
    assert_eq!(chip(|chip| chip.bound), 0);
    Picture {
        result,
        i420,
        preview,
    }
}

/// All of it is there, and all of it is this picture's.
#[track_caller]
fn assert_whole(got: &Picture, picture: u8, planes: &Planes) {
    assert!(got.result.is_ok(), "{:?}", got.result);
    let bytes = |plane: usize| {
        let (_, row, rows) = planes[plane];
        vec![mark(picture, plane); row * rows]
    };
    assert_eq!(got.i420, [bytes(0), bytes(1), bytes(2)].concat());
    if let Some(preview) = &got.preview {
        assert_eq!(*preview, bytes(3));
    }
}

#[test]
fn a_picture_waits_for_the_chip_once_after_its_last_plane() {
    use Asked::{Copy, Draw, Read, Wait};
    let gl = made_of_functions();
    let mut buffers = buffers(&gl);
    for number in 1..=3 {
        let got = picture(&gl, &mut buffers, number, &SMALL, 3);
        assert_whole(&got, number, &SMALL);
        assert_eq!(
            chip(|chip| chip.asked.clone()),
            [
                Draw(0),
                Read(1),
                Draw(1),
                Read(2),
                Draw(2),
                Read(3),
                Wait,
                Copy(1),
                Copy(2),
                Copy(3)
            ]
        );
    }
    // The fourth buffer has cost nothing so far.
    assert!(chip(|chip| chip.buffers[&4].is_empty()));
    let got = picture(&gl, &mut buffers, 4, &SMALL, MAX_PLANES);
    assert_whole(&got, 4, &SMALL);
    let waits = chip(|chip| chip.asked.iter().filter(|asked| **asked == Wait).count());
    assert_eq!(waits, 1);
}

#[test]
fn pictures_of_two_sizes_do_not_mix() {
    let gl = made_of_functions();
    let mut buffers = buffers(&gl);
    for (number, planes) in [(1, &SMALL), (2, &LARGE), (3, &SMALL), (4, &LARGE)] {
        let count = if number % 2 == 0 { MAX_PLANES } else { 3 };
        let got = picture(&gl, &mut buffers, number, planes, count);
        assert_whole(&got, number, planes);
    }
}

#[test]
fn a_chip_that_hangs_in_the_wait_gives_no_byte_and_leaves_no_plane_behind() {
    let gl = made_of_functions();
    let mut buffers = buffers(&gl);
    assert_whole(
        &picture(&gl, &mut buffers, 1, &SMALL, MAX_PLANES),
        1,
        &SMALL,
    );
    for (end, limit) in [
        (glow::TIMEOUT_EXPIRED, ChipLimit::Wait),
        (glow::WAIT_FAILED, ChipLimit::Error),
    ] {
        chip(|chip| chip.wait_ends = [end].into());
        let got = picture(&gl, &mut buffers, 2, &SMALL, MAX_PLANES);
        let fault = got.result.unwrap_err();
        assert_eq!(fault.reason(), GpuFallbackReason::ContextLost);
        assert_eq!(fault.into_loss().unwrap().limit, limit);
        // Not picture 1 either, which the buffers still hold.
        assert!(got.i420.is_empty());
        assert_eq!(got.preview, Some(Vec::new()));
        chip(|chip| {
            assert!(chip.fences.is_empty());
            assert_eq!(chip.asked.last(), Some(&Asked::Wait), "it is asked once");
        });
        // The worker ends here. Were it to go on, it would draw the next one,
        // with picture 2 still on the way.
        assert_whole(&picture(&gl, &mut buffers, 3, &SMALL, 3), 3, &SMALL);
    }
}

#[test]
fn an_error_in_the_second_plane_leaves_no_plane_behind() {
    let gl = made_of_functions();
    let mut buffers = buffers(&gl);
    assert_whole(&picture(&gl, &mut buffers, 1, &LARGE, 3), 1, &LARGE);
    for number in [2, 4] {
        chip(|chip| chip.refuses_read = Some(1));
        let got = picture(&gl, &mut buffers, number, &LARGE, 3);
        assert!(matches!(got.result, Err(RenderFault::Driver(_))));
        assert!(got.i420.is_empty());
        chip(|chip| {
            assert!(!chip.asked.contains(&Asked::Wait));
            assert!(chip.fences.is_empty());
        });
        // Its first plane is still on the way when the next picture starts.
        assert!(!chip(|chip| chip.on_the_way.is_empty()));
        assert_whole(
            &picture(&gl, &mut buffers, number + 1, &SMALL, 3),
            number + 1,
            &SMALL,
        );
    }
}

#[test]
fn a_buffer_that_cannot_be_read_is_an_error() {
    let gl = made_of_functions();
    let mut buffers = buffers(&gl);
    type Fault = fn(&mut Chip);
    let faults: [Fault; 2] = [
        |chip| chip.maps_nothing = true,
        |chip| chip.loses_bytes = true,
    ];
    for fault in faults {
        chip(fault);
        let got = picture(&gl, &mut buffers, 1, &SMALL, 3);
        assert!(matches!(got.result, Err(RenderFault::Driver(_))));
        assert_whole(&picture(&gl, &mut buffers, 2, &SMALL, 3), 2, &SMALL);
    }
}

fn practice(asked_at: Instant) -> ChipWait {
    ChipWait::Practice {
        asked_at,
        let_go: Arc::default(),
    }
}

#[test]
fn a_practice_picture_waits_on_and_still_for_one_fence() {
    let gl = made_of_functions();
    let mut buffers = buffers(&gl);
    // Done in the eighth slice.
    chip(|chip| chip.wait_ends = [glow::TIMEOUT_EXPIRED; 7].into());
    let wait = practice(Instant::now());
    let got = picture_that_waits(&gl, &mut buffers, 1, &SMALL, 3, &wait);
    assert_whole(&got, 1, &SMALL);
    chip(|chip| {
        let waits = chip.asked.iter().filter(|asked| **asked == Asked::Wait);
        assert_eq!((waits.count(), chip.fences_made), (8, 1));
        assert!(chip.fences.is_empty());
        chip.wait_ends = [glow::TIMEOUT_EXPIRED].into();
    });
    // Its five seconds were over before the chip had even started.
    let wait = practice(Instant::now() - PRACTICE_LIMIT);
    let got = picture_that_waits(&gl, &mut buffers, 2, &SMALL, 3, &wait);
    assert!(matches!(got.result, Err(RenderFault::Wait(_))));
    assert!(got.i420.is_empty());
    assert!(chip(|chip| chip.fences.is_empty()));
}

#[test]
fn the_stall_for_tests_is_lost_when_shown_and_only_slow_in_practice() {
    let gl = made_of_functions();
    let hold = Duration::from_millis(700);
    let shown = wait_for_chip(&gl, &ChipWait::Shown, hold);
    let Err(RenderFault::Wait(waited)) = shown else {
        panic!("it is the wait that runs out");
    };
    // Below the limit of a whole picture, so it is this one the log names.
    assert!(waited >= FENCE_TIMEOUT);
    const { assert!(FENCE_TIMEOUT.as_millis() < COMMAND_TIMEOUT.as_millis()) };
    let asked_at = Instant::now();
    wait_for_chip(&gl, &practice(asked_at), hold).unwrap();
    assert!(asked_at.elapsed() >= hold);
    assert!(chip(|chip| chip.fences.is_empty()));
}

#[test]
fn forgetting_empties_every_buffer() {
    let gl = made_of_functions();
    let mut buffers = buffers(&gl);
    assert_whole(
        &picture(&gl, &mut buffers, 1, &LARGE, MAX_PLANES),
        1,
        &LARGE,
    );
    assert!(chip(|chip| chip
        .buffers
        .values()
        .all(|held| !held.is_empty())));
    buffers.iter_mut().for_each(PackBuffer::forget);
    assert!(chip(|chip| chip.buffers.values().all(Vec::is_empty)));
    assert_whole(&picture(&gl, &mut buffers, 2, &SMALL, 3), 2, &SMALL);
    drop(buffers);
    assert!(chip(|chip| chip.buffers.is_empty()));
}
