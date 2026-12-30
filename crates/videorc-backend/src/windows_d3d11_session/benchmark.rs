//! Issue #3117: the performance check's rung on the unified D3D11 path.
//!
//! The check's CPU rung records a test pattern with no screen, so on Windows
//! it always measures the CPU compositor, while a real take with a monitor
//! composes on the GPU and hands NV12 textures to the Media Foundation
//! encoder. An Iris Xe laptop passed 720p30 on the CPU rung and recorded
//! 13 fps at 1080p30 on the D3D11 path: GPU compose p95 36 ms, and Quick Sync
//! held each NV12 input 266 ms, which emptied the pool.
//!
//! This rung drives the same media thread, compositor, NV12 pool and encoder
//! a take uses, through the media client, at the rung's size and frame rate,
//! with the load a take puts beside them:
//!
//! - It captures the monitor a take would (Desktop Duplication, or WGC where
//!   a take falls back to it) at the take's poll cadence. The first version
//!   captured nothing, and an Iris Xe laptop passed 1080p30 here (compose
//!   p95 2.2 ms) and then recorded 11 to 12 fps at 1080p30 (#3117).
//! - Each tick also composes the Preview and reads it back to the CPU, as
//!   the GPUI Preview reads a take's (`windows_d3d11_cpu_readback.rs`).
//!
//! What differs from a take, on purpose:
//!
//! - The program is the benchmark scene's noise (the CPU rung's pixels,
//!   plan 212 S3), uploaded where the captured screen would be: the hardest
//!   picture for the encoder. A captured frame stays on the GPU and is
//!   released unused, so no screen content is read, encoded or kept, and
//!   Hide screen has nothing to cover.
//! - It never touches the shared compositor, the source authority or the
//!   Preview the user sees: the read-back goes to staging of the rung's own
//!   media thread and is counted and dropped, never the CPU preview ring
//!   (`keep_preview_read_back_private`). No presenter, no suspension of the
//!   CPU Preview's compositor. The check's Preview hold covers the whole
//!   ladder anyway (plan 212 S2).
//! - The encoded frames are counted and dropped: no FFmpeg, no file.
//! - The app's own drawing of the Preview is not in it: the check holds the
//!   Preview still while it runs.
//!
//! The writer half mirrors `encoder_bridge`'s D3D11 writer: one slot per
//! output frame, the newest composed frame per slot, and a refused submit
//! retried for one frame interval before the slot counts as skipped (#1075).
//! As a take's frame store does, the mailbox keeps the newest frame and the
//! writer leases copies of its ticket, so a retry after a refusal finds it
//! again (#3117 review).
//!
//! The rung runs on a media coordinator of its own, never the Studio's: a
//! Record pressed while the check winds down acquires the Studio's media
//! thread and creates its own encoder, whatever state the rung's is in
//! (#3117 review).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::performance_check::D3d11RungMeasurement;
use crate::protocol::VideoSettings;
use crate::state::{WindowsD3d11MediaCoordinatorSlot, acquire_windows_d3d11_media};
use crate::windows_d3d11_capture::{WindowsD3d11CapturePlan, WindowsD3d11WgcCursorExclusionProbe};
use crate::windows_d3d11_compositor::{WindowsD3d11OutputDimensions, WindowsD3d11UploadPixelOrder};
use crate::windows_d3d11_device::{
    WindowsD3d11BgraTextureDescriptor, WindowsD3d11CapturePoll, WindowsD3d11ComposedTextureKind,
    WindowsD3d11CompositionConsumers, WindowsD3d11CompositionSource, WindowsD3d11ErrorCode,
    WindowsD3d11MediaClient, WindowsD3d11MediaRole, WindowsD3d11Nv12TextureDescriptor,
    WindowsD3d11TextureFormat, WindowsD3d11TextureLeaseTicket, WindowsD3d11TexturePoolConfig,
    WindowsD3d11UploadPixels, WindowsDxgiOutputSelection,
};

use super::runtime::{
    CAPTURE_SOURCE_ID, benchmark_scene_plan, encoder_config, is_transient_pressure, ticket_for_role,
};
use super::{
    WINDOWS_D3D11_CAPTURE_POLL_WAIT_MS, WINDOWS_D3D11_RENDER_POOL_SLOTS, WindowsD3d11SessionPlan,
    WindowsD3d11VideoPlan, take_capture_answer, windows_d3d11_primary_encoder_plan,
};

/// How long the drain after the last slot may take before the rung fails it
/// (`MAX_DRAIN_AFTER_STOP_MS` scores it; this only bounds the wait).
const DRAIN_TIMEOUT_MS: u32 = 5_000;
const SHUTDOWN_TIMEOUT_MS: u32 = 2_000;
/// The writer's wait between polls while the encoder has no input credit,
/// as `WINDOWS_D3D11_ENCODER_DRAIN_POLL_INTERVAL` in the bridge.
const RETRY_POLL: Duration = Duration::from_millis(1);

/// What a D3D11 rung needs to run: the DXGI monitor a take would capture
/// (it picks the adapter too) and its size, the rung's output, and its
/// timing.
pub(crate) struct D3d11RungRequest {
    pub(crate) screen_id: String,
    pub(crate) screen_size: (u32, u32),
    pub(crate) video: VideoSettings,
    pub(crate) warmup: Duration,
    pub(crate) measure: Duration,
}

/// The benchmark's newest composed frame, as a take's frame store holds it
/// for the bridge: publishing a newer one releases the older texture, and
/// the writer leases copies (`latest_ticket` in the session), so a refused
/// submit leaves the frame here for the retry.
struct FrameMailbox<T> {
    slot: StdMutex<Option<(u64, T)>>,
}

impl<T: Clone> FrameMailbox<T> {
    const fn new() -> Self {
        Self {
            slot: StdMutex::new(None),
        }
    }

    fn publish(&self, sequence: u64, frame: T) {
        if let Ok(mut slot) = self.slot.lock() {
            *slot = Some((sequence, frame));
        }
    }

    /// The newest frame when it is newer than `last_submitted`.
    fn newer_than(&self, last_submitted: Option<u64>) -> Option<(u64, T)> {
        let slot = self.slot.lock().ok()?;
        slot.as_ref()
            .filter(|(sequence, _)| last_submitted.is_none_or(|last| *sequence > last))
            .cloned()
    }

    fn clear(&self) {
        if let Ok(mut slot) = self.slot.lock() {
            slot.take();
        }
    }
}

type LatestFrame = Arc<FrameMailbox<WindowsD3d11TextureLeaseTicket>>;

#[derive(Default)]
struct ComposeCounters {
    composed: AtomicU64,
    /// Ticks with no NV12 texture to compose into, or a full command queue.
    pressure_skips: AtomicU64,
    error: StdMutex<Option<String>>,
    compose_times_ms: StdMutex<Vec<f64>>,
    measuring: AtomicBool,
    /// Display frames captured while measuring.
    captured: AtomicU64,
}

/// Runs one rung on the D3D11 path and returns what it measured. Blocking:
/// call it from `spawn_blocking`. `cancelled` is polled every slot.
pub(crate) fn measure_d3d11_rung(
    coordinator: &WindowsD3d11MediaCoordinatorSlot,
    request: &D3d11RungRequest,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> D3d11RungMeasurement {
    let mut measurement = D3d11RungMeasurement {
        target_fps: request.video.fps,
        ..D3d11RungMeasurement::default()
    };
    let started = match start(coordinator, request) {
        Ok(started) => started,
        Err(error) => {
            measurement.start_error = Some(error);
            return measurement;
        }
    };
    measurement.started = true;
    run(started, request, cancelled, &mut measurement);
    measurement
}

struct Started {
    /// Held for the rung: dropping them gives the roles back.
    _roles: Vec<crate::state::WindowsD3d11MediaRoleHandle>,
    client: WindowsD3d11MediaClient,
    plan: WindowsD3d11SessionPlan,
    generation: u64,
}

fn start(
    coordinator: &WindowsD3d11MediaCoordinatorSlot,
    request: &D3d11RungRequest,
) -> Result<Started, String> {
    let video = &request.video;
    let primary = WindowsD3d11VideoPlan {
        width: video.width,
        height: video.height,
        fps: video.fps,
        bitrate_kbps: video.bitrate_kbps,
    };
    // The scene's source is the noise at the output size; the capture pool
    // is sized for the monitor, as a take's (the noise is uploaded through
    // the compositor's own texture, not the pool).
    let (_, source_width, source_height) =
        crate::compositor::benchmark_noise_bgra(0, video.width, video.height);
    let (screen_width, screen_height) = request.screen_size;
    let plan = WindowsD3d11SessionPlan {
        screen_id: request.screen_id.clone(),
        source_width,
        source_height,
        primary,
        auxiliary: None,
        camera_required: false,
        preview_required_at_startup: false,
        primary_role: WindowsD3d11MediaRole::Record,
        roles: [
            WindowsD3d11MediaRole::Compositor,
            WindowsD3d11MediaRole::Preview,
            WindowsD3d11MediaRole::Record,
        ]
        .into_iter()
        .collect(),
    };
    // The pool a recording at this output gets (`WindowsD3d11SessionPump::
    // start`): its NV12 slots are the encoder's in-flight budget plus two.
    let encoder_plan = windows_d3d11_primary_encoder_plan(true, false, video.fps);
    let pool = WindowsD3d11TexturePoolConfig::dimension_keyed(
        WindowsD3d11BgraTextureDescriptor::new(screen_width, screen_height)
            .map_err(|error| error.to_string())?,
        WINDOWS_D3D11_RENDER_POOL_SLOTS,
        WindowsD3d11BgraTextureDescriptor::new(video.width, video.height)
            .map_err(|error| error.to_string())?,
        3,
        WindowsD3d11Nv12TextureDescriptor::new(video.width, video.height)
            .map_err(|error| error.to_string())?,
        encoder_plan.nv12_slots,
        None,
    )
    .map_err(|error| error.to_string())?;
    let selection =
        WindowsDxgiOutputSelection::resolve(&plan.screen_id).map_err(|error| error.to_string())?;
    let mut roles = Vec::with_capacity(plan.roles.len());
    for role in &plan.roles {
        roles.push(
            acquire_windows_d3d11_media(coordinator, selection, *role, pool)
                .map_err(|error| format!("could not acquire D3D11 {role:?} authority: {error}"))?,
        );
    }
    let client = roles
        .first()
        .ok_or_else(|| "the D3D11 rung acquired no roles".to_string())?
        .client();
    let status = client.status().map_err(|error| error.to_string())?;
    if status.generation == 0
        || status.adapter_luid != selection.adapter_luid
        || !status.compositor_ready
    {
        return Err(format!(
            "the D3D11 media authority did not confirm its compositor for {}",
            plan.screen_id
        ));
    }
    let encoder = client
        .create_encoder(
            WindowsD3d11MediaRole::Record,
            encoder_config(primary, encoder_plan.low_latency),
            encoder_plan.in_flight,
        )
        .map_err(|error| format!("could not attach the Media Foundation encoder: {error}"))?;
    if !encoder.diagnostics.d3d11_aware
        || !encoder.diagnostics.dxgi_manager_bound
        || encoder.diagnostics.adapter_luid != status.adapter_luid.as_u64()
    {
        let _ = client.shutdown_encoder(WindowsD3d11MediaRole::Record, SHUTDOWN_TIMEOUT_MS);
        return Err(
            "the Media Foundation encoder did not confirm the D3D11/DXGI authority".to_string(),
        );
    }
    // The capture a take opens (`WindowsD3d11SessionPump::start`). If it
    // cannot open, the rung does not start and the CPU rung's verdict
    // stands: a D3D11 verdict without it over-promised (#3117).
    let capture = WindowsD3d11CapturePlan::for_selection(
        selection,
        true,
        status.adapter_luid,
        status.generation,
        WindowsD3d11WgcCursorExclusionProbe::default(),
    )
    .map_err(|error| error.to_string())
    .and_then(|capture_plan| {
        client
            .start_capture(capture_plan)
            .map_err(|error| format!("could not start the display capture: {error}"))
    });
    match capture {
        Ok(capture) if capture.diagnostics.adapter_luid == status.adapter_luid.as_u64() => {}
        Ok(capture) => {
            shutdown(&client);
            return Err(format!(
                "the display capture's adapter {:016x} is not the compositor's {:016x}",
                capture.diagnostics.adapter_luid,
                status.adapter_luid.as_u64()
            ));
        }
        Err(error) => {
            let _ = client.shutdown_encoder(WindowsD3d11MediaRole::Record, SHUTDOWN_TIMEOUT_MS);
            return Err(error);
        }
    }
    client.keep_preview_read_back_private();
    Ok(Started {
        _roles: roles,
        client,
        plan,
        generation: status.generation,
    })
}

fn run(
    started: Started,
    request: &D3d11RungRequest,
    cancelled: &(dyn Fn() -> bool + Sync),
    measurement: &mut D3d11RungMeasurement,
) {
    let fps = request.video.fps.max(1);
    let frame_interval = Duration::from_secs_f64(1.0 / f64::from(fps));
    let latest: LatestFrame = Arc::new(FrameMailbox::new());
    let counters = Arc::new(ComposeCounters::default());
    let stop = Arc::new(AtomicBool::new(false));
    let composer = {
        let client = started.client.clone();
        let plan = started.plan.clone();
        let generation = started.generation;
        let latest = Arc::clone(&latest);
        let counters = Arc::clone(&counters);
        let stop = Arc::clone(&stop);
        thread::Builder::new()
            .name("videorc-d3d11-check-compose".to_string())
            .spawn(move || {
                compose_loop(
                    &client,
                    &plan,
                    generation,
                    frame_interval,
                    &latest,
                    &counters,
                    &stop,
                )
            })
    };
    let composer = match composer {
        Ok(composer) => composer,
        Err(error) => {
            measurement.start_error = Some(format!("could not start the compose thread: {error}"));
            measurement.started = false;
            shutdown(&started.client);
            return;
        }
    };

    let client = &started.client;
    let role = WindowsD3d11MediaRole::Record;
    let rung_started = Instant::now();
    let measure_from = rung_started + request.warmup;
    let measure_until = measure_from + request.measure;
    let mut next_slot = rung_started;
    let mut slot_index: u64 = 0;
    let mut last_submitted = None;
    let mut encoded: u64 = 0;
    let mut skipped: u64 = 0;
    let mut window_start: Option<(Instant, u64, u64)> = None;
    let mut window_end: Option<(Instant, u64, u64)> = None;
    let mut read_back_from = 0;
    let mut failure: Option<String> = None;
    while !cancelled() && window_end.is_none() {
        let wait = next_slot.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            thread::sleep(wait);
        }
        let now = Instant::now();
        if window_start.is_none() && now >= measure_from {
            counters.measuring.store(true, Ordering::Release);
            window_start = Some((now, encoded, skipped));
            read_back_from = client.private_preview_read_back_frames();
        }
        if now >= measure_until {
            window_end = Some((now, encoded, skipped));
            counters.measuring.store(false, Ordering::Release);
            measurement.preview_read_back_frames = client
                .private_preview_read_back_frames()
                .saturating_sub(read_back_from);
            break;
        }
        next_slot += frame_interval;
        slot_index += 1;
        if let Some(error) = counters.error.lock().ok().and_then(|error| error.clone()) {
            failure = Some(error);
            break;
        }
        match client.poll_encoder(role) {
            Ok(progress) => encoded += progress.encoded_frames.len() as u64,
            Err(error) => {
                failure = Some(format!("polling the encoder failed: {error}"));
                break;
            }
        }
        let pts = scheduled_time_100ns(slot_index - 1, fps);
        let duration = scheduled_time_100ns(slot_index, fps)
            .saturating_sub(pts)
            .max(1);
        // The newest composed frame this slot has not sent; the bridge waits
        // inside the slot for one landing late (#1042), so this does too.
        let slot_deadline = now + frame_interval / 2;
        let mut frame = latest.newer_than(last_submitted);
        while frame.is_none() && Instant::now() < slot_deadline {
            thread::sleep(RETRY_POLL);
            frame = latest.newer_than(last_submitted);
        }
        let Some((mut sequence, mut ticket)) = frame else {
            skipped += 1;
            continue;
        };
        let refused_from = Instant::now();
        loop {
            match client.submit_encoder_texture(ticket, pts, duration, micros_since(rung_started)) {
                Ok(progress) => {
                    encoded += progress.encoded_frames.len() as u64;
                    last_submitted = Some(sequence);
                    break;
                }
                Err(refusal) => {
                    if let Some(progress) = refusal.progress {
                        encoded += progress.encoded_frames.len() as u64;
                    }
                    let backpressure = matches!(
                        refusal.error.code,
                        WindowsD3d11ErrorCode::CommandQueueFull
                            | WindowsD3d11ErrorCode::EncoderBackpressure
                    );
                    if !backpressure {
                        failure = Some(format!("the encoder refused a frame: {}", refusal.error));
                        break;
                    }
                    if refused_from.elapsed() >= frame_interval || cancelled() {
                        skipped += 1;
                        break;
                    }
                    thread::sleep(RETRY_POLL);
                    match client.poll_encoder(role) {
                        Ok(progress) => encoded += progress.encoded_frames.len() as u64,
                        Err(_) => {
                            skipped += 1;
                            break;
                        }
                    }
                    // The refused copy went back; lease the newest frame
                    // again (the one refused, or a newer one).
                    match latest.newer_than(None) {
                        Some((newer, newer_ticket)) => {
                            sequence = newer;
                            ticket = newer_ticket;
                        }
                        None => {
                            skipped += 1;
                            break;
                        }
                    }
                }
            }
        }
        if failure.is_some() {
            break;
        }
    }
    stop.store(true, Ordering::Release);
    let _ = composer.join();
    latest.clear();

    let compose_skips = counters.pressure_skips.load(Ordering::Acquire);
    if let (Some((from, encoded_from, skipped_from)), Some((until, encoded_until, skipped_until))) =
        (window_start, window_end)
    {
        let seconds = until.duration_since(from).as_secs_f64();
        if seconds > 0.0 {
            measurement.encoded_fps = Some((encoded_until - encoded_from) as f64 / seconds);
        }
        // Each output slot counts once: a tick the compositor gave up to
        // pool pressure leaves the writer's slot with nothing newer, and
        // that slot is the miss (#3117 review).
        measurement.skipped_frames = skipped_until - skipped_from;
    }
    measurement.compose_pressure_skips = compose_skips;
    measurement.captured_frames = counters.captured.load(Ordering::Acquire);
    measurement.compose_p95_ms = counters
        .compose_times_ms
        .lock()
        .ok()
        .and_then(|times| p95(&times));
    measurement.error = failure.or_else(|| counters.error.lock().ok().and_then(|e| e.clone()));

    if cancelled() {
        shutdown(client);
        return;
    }
    // The drain a take's Stop waits for: every accepted input encoded.
    let drain_started = Instant::now();
    let drained = client.drain_encoder(role, DRAIN_TIMEOUT_MS);
    measurement.drain_after_stop_ms = Some(drain_started.elapsed().as_millis() as u64);
    let shut = client.shutdown_encoder(role, SHUTDOWN_TIMEOUT_MS);
    let _ = client.stop_capture();
    measurement.finalized_cleanly = measurement.error.is_none() && drained.is_ok() && shut.is_ok();
}

fn compose_loop(
    client: &WindowsD3d11MediaClient,
    plan: &WindowsD3d11SessionPlan,
    generation: u64,
    frame_interval: Duration,
    latest: &LatestFrame,
    counters: &ComposeCounters,
    stop: &AtomicBool,
) {
    let mut sequence: u64 = 0;
    let mut next_tick = Instant::now();
    let mut pending_capture: Option<WindowsD3d11CapturePoll> = None;
    while !stop.load(Ordering::Acquire) {
        let wait = next_tick.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            thread::sleep(wait);
        }
        next_tick += frame_interval;
        sequence += 1;
        if let Err(error) = poll_capture(client, &mut pending_capture, counters) {
            fail(counters, error);
            return;
        }
        let (bytes, width, height) = crate::compositor::benchmark_noise_bgra(
            sequence,
            plan.primary.width,
            plan.primary.height,
        );
        let scene = match benchmark_scene_plan(
            plan,
            client.adapter_luid(),
            sequence,
            generation,
            (width, height),
        ) {
            Ok(scene) => scene,
            Err(error) => {
                fail(
                    counters,
                    format!("the benchmark scene was refused: {error}"),
                );
                return;
            }
        };
        let dimensions = match WindowsD3d11OutputDimensions::new(width, height) {
            Ok(dimensions) => dimensions,
            Err(error) => {
                fail(counters, error.to_string());
                return;
            }
        };
        let sources = vec![WindowsD3d11CompositionSource::BgraUpload {
            source_id: CAPTURE_SOURCE_ID,
            pixels: WindowsD3d11UploadPixels::from(Arc::new(bytes)),
            dimensions,
            row_pitch: width * 4,
            pixel_order: WindowsD3d11UploadPixelOrder::Bgra,
            content_revision: sequence,
            immutable: true,
        }];
        let consumers = WindowsD3d11CompositionConsumers {
            preview: vec![WindowsD3d11MediaRole::Preview],
            primary: vec![WindowsD3d11MediaRole::Record],
            auxiliary: Vec::new(),
        };
        let compose_started = Instant::now();
        let composition = match client.compose_scene(scene, sources, consumers) {
            Ok(composition) => composition,
            Err(error) if is_transient_pressure(&error) => {
                if counters.measuring.load(Ordering::Acquire) {
                    counters.pressure_skips.fetch_add(1, Ordering::AcqRel);
                }
                continue;
            }
            Err(error) => {
                fail(counters, format!("the D3D11 composition stopped: {error}"));
                return;
            }
        };
        if counters.measuring.load(Ordering::Acquire)
            && let Ok(mut times) = counters.compose_times_ms.lock()
        {
            times.push(compose_started.elapsed().as_secs_f64() * 1000.0);
        }
        let mut textures = composition.textures;
        // The Preview goes to the rung's private read-back, as a take's goes
        // to the CPU preview ring (`offer_preview` in the session pump).
        if let Some(index) = textures
            .iter()
            .position(|texture| texture.kind == WindowsD3d11ComposedTextureKind::PreviewBgra)
        {
            let offered = ticket_for_role(
                textures.swap_remove(index),
                WindowsD3d11MediaRole::Preview,
                WindowsD3d11ComposedTextureKind::PreviewBgra,
                WindowsD3d11TextureFormat::Bgra8Unorm,
            )
            .and_then(|ticket| {
                client
                    .offer_preview(ticket, 0, true, None)
                    .map_err(|error| error.to_string())
            });
            if let Err(error) = offered {
                fail(
                    counters,
                    format!("the Preview read-back was refused: {error}"),
                );
                return;
            }
        }
        let Some(texture) = textures
            .into_iter()
            .find(|texture| texture.kind == WindowsD3d11ComposedTextureKind::PrimaryNv12)
        else {
            fail(
                counters,
                "the composition returned no NV12 output".to_string(),
            );
            return;
        };
        match ticket_for_role(
            texture,
            WindowsD3d11MediaRole::Record,
            WindowsD3d11ComposedTextureKind::PrimaryNv12,
            WindowsD3d11TextureFormat::Nv12,
        ) {
            Ok(ticket) => {
                counters.composed.fetch_add(1, Ordering::AcqRel);
                latest.publish(sequence, ticket);
            }
            Err(error) => {
                fail(counters, error);
                return;
            }
        }
    }
}

/// One tick of the take's capture poll, in the take's order: the answer is
/// taken and used, then the next picture is asked for with the take's wait.
/// Asking only on a tick that began with no request captured on every second
/// one, half the load of a take (#3615). A captured frame is counted and its
/// lease released: the copy into the pool is the load the rung wants.
fn poll_capture(
    client: &WindowsD3d11MediaClient,
    pending: &mut Option<WindowsD3d11CapturePoll>,
    counters: &ComposeCounters,
) -> Result<(), String> {
    let (answer, turn) = take_capture_answer(pending, WindowsD3d11CapturePoll::poll);
    match answer.unwrap_or(Ok(None)) {
        Ok(Some(frame)) => {
            drop(frame);
            if counters.measuring.load(Ordering::Acquire) {
                counters.captured.fetch_add(1, Ordering::AcqRel);
            }
        }
        Ok(None) => {}
        Err(error) if is_transient_pressure(&error) => {}
        Err(error) => return Err(format!("the display capture stopped: {error}")),
    }
    match turn.ask_next(pending, true, || {
        client.begin_capture_poll(
            WINDOWS_D3D11_CAPTURE_POLL_WAIT_MS,
            vec![WindowsD3d11MediaRole::Compositor],
        )
    }) {
        Ok(()) => Ok(()),
        Err(error) if is_transient_pressure(&error) => Ok(()),
        Err(error) => Err(format!("the display capture stopped: {error}")),
    }
}

fn fail(counters: &ComposeCounters, error: String) {
    if let Ok(mut slot) = counters.error.lock() {
        slot.get_or_insert(error);
    }
}

fn shutdown(client: &WindowsD3d11MediaClient) {
    let _ = client.shutdown_encoder(WindowsD3d11MediaRole::Record, SHUTDOWN_TIMEOUT_MS);
    let _ = client.stop_capture();
}

fn scheduled_time_100ns(frame_index: u64, fps: u32) -> i64 {
    let value = u128::from(frame_index)
        .saturating_mul(10_000_000)
        .checked_div(u128::from(fps.max(1)))
        .unwrap_or_default();
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn micros_since(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}

fn p95(times: &[f64]) -> Option<f64> {
    if times.is_empty() {
        return None;
    }
    let mut sorted = times.to_vec();
    sorted.sort_by(f64::total_cmp);
    let index = ((sorted.len() as f64) * 0.95).ceil() as usize;
    sorted
        .get(index.saturating_sub(1).min(sorted.len() - 1))
        .copied()
}

#[cfg(test)]
mod tests {
    use super::FrameMailbox;

    /// #3117 review: a refused submit used to take the only frame out of
    /// the mailbox, so a retry a few milliseconds later found it empty and
    /// skipped the slot. The mailbox keeps the frame and lends copies.
    #[test]
    fn a_refused_frame_stays_for_the_retry() {
        let mailbox = FrameMailbox::new();
        assert_eq!(mailbox.newer_than(None), None);
        mailbox.publish(1, "frame 1");
        // The slot leases it; the encoder refuses and drops the copy.
        assert_eq!(mailbox.newer_than(None), Some((1, "frame 1")));
        // The retry finds the same frame.
        assert_eq!(mailbox.newer_than(None), Some((1, "frame 1")));
        // Once sent, the next slot waits for a newer one.
        assert_eq!(mailbox.newer_than(Some(1)), None);
        mailbox.publish(2, "frame 2");
        assert_eq!(mailbox.newer_than(Some(1)), Some((2, "frame 2")));
        mailbox.clear();
        assert_eq!(mailbox.newer_than(None), None);
    }
}
