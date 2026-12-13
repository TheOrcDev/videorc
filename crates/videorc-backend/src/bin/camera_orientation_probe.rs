//! Portrait camera plan, Slice 0: what does a Continuity Camera actually send?
//!
//! A macOS-only probe the owner runs by hand with the iPhone as a Continuity
//! Camera, once held landscape and once mounted upright. It records the
//! device's formats, the RotationCoordinator's capture angle, which
//! connection rotation angles are supported, and two short capture sessions
//! (connection angle 0, then 90 when supported) with the delivered
//! `CVPixelBuffer` size and three PNG frames each. Everything lands in
//! `~/Desktop/videorc-camera-probe-<time>/`.
//!
//! It opens a real camera, so it refuses to run unless
//! `VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1` is set (AGENTS.md real-device rule).
//! Automated runs never set it. `--list` enumerates cameras only: it reads
//! device metadata and never creates a capture input or session.
//!
//! The report types and every computation on them live in `report`, which
//! builds and is tested without AVFoundation.

#[cfg(any(target_os = "macos", test))]
mod cli {
    use std::path::PathBuf;

    pub const REAL_DEVICES_ENV: &str = "VIDEORC_SMOKE_ALLOW_REAL_DEVICES";

    pub const HELP: &str = "\
camera_orientation_probe: records what a camera (an iPhone Continuity Camera by
default) actually sends, for the Videorc portrait camera plan (Slice 0).

USAGE:
    VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1 camera_orientation_probe [OPTIONS]

OPTIONS:
    --list                 List cameras and exit. Opens no camera.
    --camera <name or id>  Probe this camera instead of the Continuity Camera.
    --format <WxH>         Capture with this device format (for example
                           1920x1440). Default: the camera's current format.
    --position <text>      A note saved in the report, for example
                           landscape or upright.
    --out-dir <path>       Write here instead of
                           ~/Desktop/videorc-camera-probe-<time>.
    -h, --help             Show this help.

It opens a real camera, so it refuses to run unless
VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1 is set. --help works without it.

It writes report.json and frame-angle0-1.png ... frame-angle90-3.png, then
prints the folder path. Send that whole folder back.
";

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Command {
        Help,
        List,
        Probe(ProbeOptions),
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct ProbeOptions {
        pub camera: Option<String>,
        pub format: Option<(u32, u32)>,
        pub position: Option<String>,
        pub out_dir: Option<PathBuf>,
    }

    pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Command, String> {
        let mut options = ProbeOptions::default();
        let mut list = false;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut value = |flag: &str| {
                args.next()
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| format!("{flag} needs a value."))
            };
            match arg.as_str() {
                "-h" | "--help" => return Ok(Command::Help),
                "--list" => list = true,
                "--camera" => options.camera = Some(value("--camera")?),
                "--format" => options.format = Some(parse_size(&value("--format")?)?),
                "--position" => options.position = Some(value("--position")?),
                "--out-dir" => options.out_dir = Some(PathBuf::from(value("--out-dir")?)),
                other => return Err(format!("Unknown option `{other}`. Try --help.")),
            }
        }
        Ok(if list {
            Command::List
        } else {
            Command::Probe(options)
        })
    }

    pub fn parse_size(text: &str) -> Result<(u32, u32), String> {
        let invalid =
            || format!("--format wants WIDTHxHEIGHT, for example 1920x1440, not `{text}`.");
        let (width, height) = text.trim().split_once(['x', 'X']).ok_or_else(invalid)?;
        let width = width.trim().parse::<u32>().map_err(|_| invalid())?;
        let height = height.trim().parse::<u32>().map_err(|_| invalid())?;
        if width == 0 || height == 0 {
            return Err(invalid());
        }
        Ok((width, height))
    }

    /// Only the exact value `1` allows real devices, as everywhere else in Videorc.
    pub fn real_devices_allowed(value: Option<&str>) -> bool {
        value == Some("1")
    }

    pub fn refusal_message() -> String {
        format!(
            "camera_orientation_probe opens a real camera, so it only runs when {REAL_DEVICES_ENV}=1 is set.\n\
             Run it like this:\n    {REAL_DEVICES_ENV}=1 camera_orientation_probe\n\
             (--help works without it.)"
        )
    }

    /// `videorc-camera-probe-20261213-184501`
    pub fn default_folder_name(local_time: &str) -> String {
        format!("videorc-camera-probe-{local_time}")
    }
}

#[cfg(any(target_os = "macos", test))]
mod report {
    use serde::Serialize;
    use std::time::Duration;

    pub const SCHEMA: &str = "videorc.camera-orientation-probe.v1";
    pub const CONNECTION_ANGLES: [f64; 4] = [0.0, 90.0, 180.0, 270.0];
    pub const COORDINATOR_INTERVAL: Duration = Duration::from_millis(250);
    pub const COORDINATOR_DURATION: Duration = Duration::from_secs(5);
    /// Frames saved per session.
    pub const FRAMES_PER_SESSION: usize = 3;
    /// The first frame is saved this long after the first delivered buffer,
    /// so auto exposure and Center Stage have settled a little.
    pub const FRAME_WARMUP: Duration = Duration::from_millis(1000);
    pub const FRAME_SPACING: Duration = Duration::from_millis(500);
    pub const SESSION_MIN: Duration = Duration::from_secs(3);
    /// A Continuity Camera can take a few seconds to start delivering.
    pub const SESSION_MAX: Duration = Duration::from_secs(12);

    // ---------- inputs: raw facts the macOS side collects ----------

    #[derive(Debug, Clone, PartialEq)]
    pub struct ReportInput {
        pub created_at: String,
        pub position: Option<String>,
        pub macos: MacosInfo,
        pub device: DeviceInput,
        pub formats: Vec<FormatInput>,
        pub coordinator: CoordinatorInput,
        pub connection_rotation: ConnectionRotationInput,
        pub sessions: Vec<SessionInput>,
        pub warnings: Vec<String>,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub struct DeviceInput {
        pub name: String,
        pub unique_id: String,
        pub model_id: String,
        pub manufacturer: String,
        pub device_type: String,
        /// `None` before macOS 13, where the property does not exist.
        pub is_continuity_camera: Option<bool>,
        pub transport_type: i32,
        /// `None` before macOS 12.3.
        pub is_center_stage_active: Option<bool>,
        /// The system-wide `AVCaptureDevice.centerStageEnabled`.
        pub center_stage_enabled: Option<bool>,
        pub active_format: Option<(u32, u32)>,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub struct FormatInput {
        pub width: u32,
        pub height: u32,
        pub media_subtype: u32,
        pub fps_ranges: Vec<(f64, f64)>,
        pub is_center_stage_supported: Option<bool>,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub enum CoordinatorInput {
        Unavailable(String),
        /// `(milliseconds since the first sample, angle in degrees)`.
        Sampled(Vec<(u64, f64)>),
    }

    #[derive(Debug, Clone, PartialEq)]
    pub enum ConnectionRotationInput {
        Unavailable(String),
        Checked(Vec<(f64, bool)>),
    }

    #[derive(Debug, Clone, PartialEq)]
    pub struct SessionInput {
        pub name: String,
        pub requested_angle: f64,
        pub outcome: SessionOutcome,
        pub connection_angle: Option<f64>,
        pub active_format: Option<(u32, u32)>,
        pub frames_delivered: u64,
        pub delivered: SizeTally,
        pub saved_frames: Vec<String>,
        pub coordinator_angle_at_start: Option<f64>,
        /// Every `COORDINATOR_INTERVAL` while frames flow: a Continuity
        /// Camera may only report its angle while it streams.
        pub coordinator_angles_while_running: Vec<f64>,
        pub coordinator_angle_at_end: Option<f64>,
        /// `isCenterStageActive` read just before the session stops.
        pub center_stage_active_while_running: Option<bool>,
        pub wall: Duration,
        pub cpu: Duration,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub enum SessionOutcome {
        Ran,
        Skipped(String),
        Failed(String),
    }

    impl SessionInput {
        pub fn not_run(name: &str, requested_angle: f64, outcome: SessionOutcome) -> Self {
            Self {
                name: name.to_string(),
                requested_angle,
                outcome,
                connection_angle: None,
                active_format: None,
                frames_delivered: 0,
                delivered: SizeTally::default(),
                saved_frames: Vec::new(),
                coordinator_angle_at_start: None,
                coordinator_angles_while_running: Vec::new(),
                coordinator_angle_at_end: None,
                center_stage_active_while_running: None,
                wall: Duration::ZERO,
                cpu: Duration::ZERO,
            }
        }
    }

    /// Delivered buffer sizes in first-seen order, so a size change mid-session
    /// (Center Stage, a phone turning) shows up.
    #[derive(Debug, Clone, Default, PartialEq)]
    pub struct SizeTally {
        entries: Vec<(u32, u32, u32, u64)>,
    }

    impl SizeTally {
        pub fn record(&mut self, width: u32, height: u32, pixel_format: u32) {
            match self
                .entries
                .iter_mut()
                .find(|(w, h, f, _)| (*w, *h, *f) == (width, height, pixel_format))
            {
                Some(entry) => entry.3 += 1,
                None => self.entries.push((width, height, pixel_format, 1)),
            }
        }

        pub fn first(&self) -> Option<(u32, u32, u32)> {
            self.entries.first().map(|(w, h, f, _)| (*w, *h, *f))
        }
    }

    // ---------- the report: what report.json holds ----------

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ProbeReport {
        pub schema: &'static str,
        pub probe_version: &'static str,
        pub created_at: String,
        pub phone_position: Option<String>,
        pub macos: MacosInfo,
        pub device: DeviceReport,
        pub formats: Vec<FormatReport>,
        pub rotation_coordinator: CoordinatorReport,
        pub connection_rotation: ConnectionRotationReport,
        pub sessions: Vec<SessionReport>,
        pub summary: Summary,
        pub warnings: Vec<String>,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct MacosInfo {
        pub product_version: Option<String>,
        pub build_version: Option<String>,
        pub hardware_model: Option<String>,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct DeviceReport {
        pub name: String,
        pub unique_id: String,
        pub model_id: String,
        pub manufacturer: String,
        pub device_type: String,
        pub is_continuity_camera: Option<bool>,
        pub transport_type: String,
        pub is_center_stage_active: Option<bool>,
        pub center_stage_enabled: Option<bool>,
        pub active_format: Option<SizeReport>,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct SizeReport {
        pub width: u32,
        pub height: u32,
        pub shape: String,
        pub orientation: &'static str,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct FormatReport {
        pub index: usize,
        pub width: u32,
        pub height: u32,
        pub shape: String,
        pub orientation: &'static str,
        pub pixel_format: String,
        pub fps_ranges: Vec<FpsRange>,
        pub is_center_stage_supported: Option<bool>,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct FpsRange {
        pub min_fps: f64,
        pub max_fps: f64,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct CoordinatorReport {
        /// `AVCaptureDeviceRotationCoordinator.videoRotationAngleForHorizonLevelCapture`.
        pub property: &'static str,
        /// `sampled` or `unavailable`.
        pub status: &'static str,
        pub reason: Option<String>,
        pub interval_ms: u64,
        pub samples: Vec<AngleSample>,
        pub distinct_angles: Vec<f64>,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct AngleSample {
        pub t_ms: u64,
        pub degrees: f64,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ConnectionRotationReport {
        /// `AVCaptureConnection.isVideoRotationAngleSupported:` on the video
        /// data output's connection.
        pub property: &'static str,
        /// `checked` or `unavailable`.
        pub status: &'static str,
        pub reason: Option<String>,
        pub angles: Vec<AngleSupport>,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct AngleSupport {
        pub degrees: f64,
        pub supported: bool,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct SessionReport {
        pub name: String,
        pub requested_angle: f64,
        /// `ran`, `skipped` or `failed`.
        pub status: &'static str,
        pub reason: Option<String>,
        /// The connection's `videoRotationAngle`, read back after setting it.
        pub connection_angle: Option<f64>,
        pub active_format: Option<SizeReport>,
        pub frames_delivered: u64,
        pub first_buffer: Option<BufferReport>,
        pub delivered_sizes: Vec<DeliveredSize>,
        pub saved_frames: Vec<String>,
        pub coordinator_angle_at_start: Option<f64>,
        /// The distinct angles seen while the session ran.
        pub coordinator_angles_while_running: Vec<f64>,
        pub coordinator_angle_at_end: Option<f64>,
        pub is_center_stage_active_while_running: Option<bool>,
        pub wall_ms: u64,
        /// The probe's own user + system CPU time during the session.
        pub cpu_ms: u64,
        pub cpu_percent_of_one_core: f64,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct BufferReport {
        pub width: u32,
        pub height: u32,
        pub shape: String,
        pub orientation: &'static str,
        pub pixel_format: String,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct DeliveredSize {
        pub width: u32,
        pub height: u32,
        pub pixel_format: String,
        pub frames: u64,
    }

    #[derive(Debug, Clone, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Summary {
        /// `1920x1080 landscape (16:9)` per session, `None` when it delivered nothing.
        pub angle0_buffer: Option<String>,
        pub angle90_buffer: Option<String>,
        pub coordinator_angles: Vec<f64>,
        pub look_at: &'static str,
    }

    pub const LOOK_AT: &str = "Open frame-angle0-1.png and frame-angle90-1.png: is the person upright or sideways in each, and how much of the scene's height is in the picture?";

    pub fn build_report(input: ReportInput) -> ProbeReport {
        let formats = input
            .formats
            .iter()
            .enumerate()
            .map(|(index, format)| FormatReport {
                index,
                width: format.width,
                height: format.height,
                shape: aspect_shape(format.width, format.height),
                orientation: orientation(format.width, format.height),
                pixel_format: fourcc(format.media_subtype),
                fps_ranges: format
                    .fps_ranges
                    .iter()
                    .map(|&(min_fps, max_fps)| FpsRange {
                        min_fps: round2(min_fps),
                        max_fps: round2(max_fps),
                    })
                    .collect(),
                is_center_stage_supported: format.is_center_stage_supported,
            })
            .collect();
        let rotation_coordinator = coordinator_report(&input.coordinator);
        let sessions: Vec<SessionReport> = input.sessions.iter().map(session_report).collect();
        let summary = Summary {
            angle0_buffer: session_buffer_label(&sessions, "angle0"),
            angle90_buffer: session_buffer_label(&sessions, "angle90"),
            coordinator_angles: rotation_coordinator.distinct_angles.clone(),
            look_at: LOOK_AT,
        };
        ProbeReport {
            schema: SCHEMA,
            probe_version: env!("CARGO_PKG_VERSION"),
            created_at: input.created_at,
            phone_position: input.position,
            macos: input.macos,
            device: DeviceReport {
                name: input.device.name,
                unique_id: input.device.unique_id,
                model_id: input.device.model_id,
                manufacturer: input.device.manufacturer,
                device_type: input.device.device_type,
                is_continuity_camera: input.device.is_continuity_camera,
                transport_type: transport_label(input.device.transport_type),
                is_center_stage_active: input.device.is_center_stage_active,
                center_stage_enabled: input.device.center_stage_enabled,
                active_format: input.device.active_format.map(size_report),
            },
            formats,
            rotation_coordinator,
            connection_rotation: connection_rotation_report(&input.connection_rotation),
            sessions,
            summary,
            warnings: input.warnings,
        }
    }

    fn coordinator_report(input: &CoordinatorInput) -> CoordinatorReport {
        let property = "videoRotationAngleForHorizonLevelCapture";
        let interval_ms = COORDINATOR_INTERVAL.as_millis() as u64;
        match input {
            CoordinatorInput::Unavailable(reason) => CoordinatorReport {
                property,
                status: "unavailable",
                reason: Some(reason.clone()),
                interval_ms,
                samples: Vec::new(),
                distinct_angles: Vec::new(),
            },
            CoordinatorInput::Sampled(samples) => CoordinatorReport {
                property,
                status: "sampled",
                reason: None,
                interval_ms,
                samples: samples
                    .iter()
                    .map(|&(t_ms, degrees)| AngleSample {
                        t_ms,
                        degrees: round2(degrees),
                    })
                    .collect(),
                distinct_angles: distinct_angles(samples.iter().map(|(_, degrees)| *degrees)),
            },
        }
    }

    fn connection_rotation_report(input: &ConnectionRotationInput) -> ConnectionRotationReport {
        let property = "isVideoRotationAngleSupported";
        match input {
            ConnectionRotationInput::Unavailable(reason) => ConnectionRotationReport {
                property,
                status: "unavailable",
                reason: Some(reason.clone()),
                angles: Vec::new(),
            },
            ConnectionRotationInput::Checked(angles) => ConnectionRotationReport {
                property,
                status: "checked",
                reason: None,
                angles: angles
                    .iter()
                    .map(|&(degrees, supported)| AngleSupport { degrees, supported })
                    .collect(),
            },
        }
    }

    fn session_report(input: &SessionInput) -> SessionReport {
        let (status, reason) = match &input.outcome {
            SessionOutcome::Ran => ("ran", None),
            SessionOutcome::Skipped(reason) => ("skipped", Some(reason.clone())),
            SessionOutcome::Failed(reason) => ("failed", Some(reason.clone())),
        };
        let wall_ms = input.wall.as_millis() as u64;
        let cpu_ms = input.cpu.as_millis() as u64;
        SessionReport {
            name: input.name.clone(),
            requested_angle: input.requested_angle,
            status,
            reason,
            connection_angle: input.connection_angle.map(round2),
            active_format: input.active_format.map(size_report),
            frames_delivered: input.frames_delivered,
            first_buffer: input
                .delivered
                .first()
                .map(|(width, height, pixel_format)| BufferReport {
                    width,
                    height,
                    shape: aspect_shape(width, height),
                    orientation: orientation(width, height),
                    pixel_format: fourcc(pixel_format),
                }),
            delivered_sizes: input
                .delivered
                .entries
                .iter()
                .map(|&(width, height, pixel_format, frames)| DeliveredSize {
                    width,
                    height,
                    pixel_format: fourcc(pixel_format),
                    frames,
                })
                .collect(),
            saved_frames: input.saved_frames.clone(),
            coordinator_angle_at_start: input.coordinator_angle_at_start.map(round2),
            coordinator_angles_while_running: distinct_angles(
                input.coordinator_angles_while_running.iter().copied(),
            ),
            coordinator_angle_at_end: input.coordinator_angle_at_end.map(round2),
            is_center_stage_active_while_running: input.center_stage_active_while_running,
            wall_ms,
            cpu_ms,
            cpu_percent_of_one_core: cpu_percent(cpu_ms, wall_ms),
        }
    }

    fn session_buffer_label(sessions: &[SessionReport], name: &str) -> Option<String> {
        let buffer = sessions
            .iter()
            .find(|session| session.name == name)?
            .first_buffer
            .as_ref()?;
        Some(format!(
            "{}x{} {} ({})",
            buffer.width, buffer.height, buffer.orientation, buffer.shape
        ))
    }

    fn size_report((width, height): (u32, u32)) -> SizeReport {
        SizeReport {
            width,
            height,
            shape: aspect_shape(width, height),
            orientation: orientation(width, height),
        }
    }

    /// The named shape of a size, long side first ("16:9", "4:3"), or the
    /// long:short ratio when it has no common name.
    pub fn aspect_shape(width: u32, height: u32) -> String {
        if width == 0 || height == 0 {
            return "unknown".to_string();
        }
        let (long, short) = (width.max(height) as f64, width.min(height) as f64);
        let ratio = long / short;
        const NAMED: [(&str, f64); 6] = [
            ("1:1", 1.0),
            ("5:4", 5.0 / 4.0),
            ("4:3", 4.0 / 3.0),
            ("3:2", 3.0 / 2.0),
            ("16:10", 16.0 / 10.0),
            ("16:9", 16.0 / 9.0),
        ];
        NAMED
            .iter()
            .find(|(_, named)| (ratio - named).abs() < 0.01)
            .map(|(name, _)| (*name).to_string())
            .unwrap_or_else(|| format!("{ratio:.3}:1"))
    }

    pub fn orientation(width: u32, height: u32) -> &'static str {
        match width.cmp(&height) {
            std::cmp::Ordering::Greater => "landscape",
            std::cmp::Ordering::Less => "portrait",
            std::cmp::Ordering::Equal => "square",
        }
    }

    /// `420v`, `BGRA`; hex when the code is not printable.
    pub fn fourcc(code: u32) -> String {
        let bytes = code.to_be_bytes();
        if bytes.iter().all(|byte| (0x20..0x7f).contains(byte)) {
            bytes.iter().map(|&byte| byte as char).collect()
        } else {
            format!("0x{code:08x}")
        }
    }

    fn transport_label(code: i32) -> String {
        format!("{} (0x{:08x})", fourcc(code as u32), code as u32)
    }

    pub fn distinct_angles(angles: impl IntoIterator<Item = f64>) -> Vec<f64> {
        let mut distinct: Vec<f64> = Vec::new();
        for angle in angles.into_iter().map(round2) {
            if !distinct.contains(&angle) {
                distinct.push(angle);
            }
        }
        distinct
    }

    pub fn cpu_percent(cpu_ms: u64, wall_ms: u64) -> f64 {
        if wall_ms == 0 {
            return 0.0;
        }
        (cpu_ms as f64 * 1000.0 / wall_ms as f64).round() / 10.0
    }

    fn round2(value: f64) -> f64 {
        (value * 100.0).round() / 100.0
    }

    /// Whether the next PNG is due: the first `FRAME_WARMUP` after the first
    /// buffer, then every `FRAME_SPACING`, up to `FRAMES_PER_SESSION`.
    pub fn frame_due(saved: usize, since_first_buffer: Duration) -> bool {
        saved < FRAMES_PER_SESSION
            && since_first_buffer >= FRAME_WARMUP + FRAME_SPACING * saved as u32
    }

    pub fn session_done(saved: usize, elapsed: Duration) -> bool {
        (saved >= FRAMES_PER_SESSION && elapsed >= SESSION_MIN) || elapsed >= SESSION_MAX
    }

    pub fn frame_file_name(session: &str, number: usize) -> String {
        format!("frame-{session}-{number}.png")
    }

    /// Tightly packed RGBA from BGRA rows that may carry row padding.
    pub fn bgra_to_rgba(bgra: &[u8], width: usize, height: usize, bytes_per_row: usize) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(width * height * 4);
        for row in bgra.chunks(bytes_per_row).take(height) {
            for &[blue, green, red, _] in row[..width * 4].as_chunks::<4>().0 {
                rgba.extend_from_slice(&[red, green, blue, 255]);
            }
        }
        rgba
    }

    // ---------- camera choice and --list ----------

    #[derive(Debug, Clone, PartialEq)]
    pub struct CameraIdentity {
        pub name: String,
        pub unique_id: String,
        pub model_id: String,
        pub device_type: String,
        pub is_continuity_camera: Option<bool>,
    }

    impl CameraIdentity {
        fn is_desk_view(&self) -> bool {
            self.device_type == "AVCaptureDeviceTypeDeskViewCamera"
        }

        fn is_continuity(&self) -> bool {
            self.device_type == "AVCaptureDeviceTypeContinuityCamera"
                || self.is_continuity_camera == Some(true)
        }

        pub fn list_line(&self) -> String {
            let continuity = match self.is_continuity_camera {
                Some(true) => "yes",
                Some(false) => "no",
                None => "unknown",
            };
            format!(
                "{}\n    id: {}\n    type: {} · model: {} · Continuity Camera: {continuity}",
                self.name, self.unique_id, self.device_type, self.model_id
            )
        }
    }

    /// With `--camera`: an exact id, then an exact name, then a single name
    /// match ignoring case. Without it: the Continuity Camera (never its
    /// Desk View twin).
    pub fn pick_camera(cameras: &[CameraIdentity], query: Option<&str>) -> Result<usize, String> {
        let names = || {
            cameras
                .iter()
                .map(|camera| format!("`{}`", camera.name))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if cameras.is_empty() {
            return Err("macOS lists no cameras.".to_string());
        }
        let Some(query) = query.map(str::trim) else {
            return cameras
                .iter()
                .position(|camera| camera.is_continuity() && !camera.is_desk_view())
                .ok_or_else(|| {
                    format!(
                        "No Continuity Camera found. Put the iPhone near the Mac (same Apple ID, Wi-Fi and Bluetooth on), or name a camera with --camera. Cameras: {}",
                        names()
                    )
                });
        };
        if let Some(index) = cameras.iter().position(|camera| camera.unique_id == query) {
            return Ok(index);
        }
        if let Some(index) = cameras.iter().position(|camera| camera.name == query) {
            return Ok(index);
        }
        let lowered = query.to_lowercase();
        let matches: Vec<usize> = cameras
            .iter()
            .enumerate()
            .filter(|(_, camera)| camera.name.to_lowercase().contains(&lowered))
            .map(|(index, _)| index)
            .collect();
        match matches.as_slice() {
            [index] => Ok(*index),
            [] => Err(format!("No camera matches `{query}`. Cameras: {}", names())),
            _ => Err(format!(
                "`{query}` matches more than one camera; use the full name or the id from --list. Cameras: {}",
                names()
            )),
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::cli::{self, Command, ProbeOptions};
    use super::report::{self, *};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use dispatch2::DispatchQueue;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyObject, Bool, ProtocolObject};
    use objc2::{AnyThread, ClassType, DefinedClass, define_class, msg_send};
    #[allow(deprecated)]
    use objc2_av_foundation::AVCaptureDeviceTypeExternalUnknown;
    use objc2_av_foundation::{
        AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice,
        AVCaptureDeviceDiscoverySession, AVCaptureDeviceFormat, AVCaptureDeviceInput,
        AVCaptureDevicePosition, AVCaptureDeviceRotationCoordinator,
        AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureOutput, AVCaptureSession,
        AVCaptureSessionPresetInputPriority, AVCaptureVideoDataOutput,
        AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaType, AVMediaTypeVideo,
    };
    use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
    use objc2_core_media::{CMSampleBuffer, CMVideoFormatDescriptionGetDimensions};
    use objc2_core_video::{
        CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
        CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
        CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey,
        kCVPixelFormatType_32BGRA,
    };
    use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString};

    pub fn run(command: Command) -> Result<(), String> {
        autoreleasepool(|_| match command {
            Command::Help => {
                print!("{}", cli::HELP);
                Ok(())
            }
            Command::List => list(),
            Command::Probe(options) => probe(options),
        })
    }

    // ---------- discovery (metadata only) ----------

    fn video() -> Result<&'static AVMediaType, String> {
        unsafe { AVMediaTypeVideo }.ok_or_else(|| "AVFoundation has no video media type.".into())
    }

    /// Lists video devices through a discovery session. Reads metadata only:
    /// no capture input, no session.
    fn discover() -> Result<Vec<Retained<AVCaptureDevice>>, String> {
        let video = video()?;
        let external = NSString::from_str("AVCaptureDeviceTypeExternal");
        let continuity = NSString::from_str("AVCaptureDeviceTypeContinuityCamera");
        let desk_view = NSString::from_str("AVCaptureDeviceTypeDeskViewCamera");
        let mut types = vec![unsafe { AVCaptureDeviceTypeBuiltInWideAngleCamera }];
        if objc2::available!(macos = 14.0) {
            types.extend([&*external, &*continuity, &*desk_view]);
        } else {
            #[allow(deprecated)]
            types.push(unsafe { AVCaptureDeviceTypeExternalUnknown });
            if objc2::available!(macos = 13.0) {
                types.push(&*desk_view);
            }
        }
        let discovery = unsafe {
            AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
                &NSArray::from_slice(&types),
                Some(video),
                AVCaptureDevicePosition::Unspecified,
            )
        };
        let devices = unsafe { discovery.devices() };
        Ok((0..devices.count())
            .map(|index| devices.objectAtIndex(index))
            .collect())
    }

    fn identity(device: &AVCaptureDevice) -> CameraIdentity {
        CameraIdentity {
            name: unsafe { device.localizedName() }.to_string(),
            unique_id: unsafe { device.uniqueID() }.to_string(),
            model_id: unsafe { device.modelID() }.to_string(),
            device_type: unsafe { device.deviceType() }.to_string(),
            is_continuity_camera: objc2::available!(macos = 13.0)
                .then(|| unsafe { device.isContinuityCamera() }),
        }
    }

    fn list() -> Result<(), String> {
        let devices = discover()?;
        if devices.is_empty() {
            println!("macOS lists no cameras.");
        }
        for device in &devices {
            println!("{}", identity(device).list_line());
        }
        Ok(())
    }

    // ---------- the probe ----------

    fn probe(options: ProbeOptions) -> Result<(), String> {
        let devices = discover()?;
        let identities: Vec<CameraIdentity> = devices.iter().map(|d| identity(d)).collect();
        let index = pick_camera(&identities, options.camera.as_deref())?;
        let device = &devices[index];
        let out_dir = match &options.out_dir {
            Some(dir) => dir.clone(),
            None => default_out_dir()?,
        };
        std::fs::create_dir_all(&out_dir)
            .map_err(|error| format!("Could not create {}: {error}", out_dir.display()))?;
        println!(
            "Probing `{}` into {}",
            identities[index].name,
            out_dir.display()
        );

        let mut warnings = Vec::new();
        let device_input = device_input(device);
        let formats = formats(device);

        // Ask for Camera access first, so the coordinator is read with it.
        let permission = ensure_permission();
        println!("Reading the rotation coordinator for 5 s. Keep the phone still...");
        let (coordinator, coordinator_input) = sample_coordinator(device, &mut warnings);

        let mut sessions = Vec::new();
        let mut connection_rotation = ConnectionRotationInput::Unavailable(
            "the angle-0 session did not reach a video connection".to_string(),
        );
        match permission {
            Err(reason) => {
                warnings.push(reason.clone());
                for (name, angle) in [("angle0", 0.0), ("angle90", 90.0)] {
                    sessions.push(SessionInput::not_run(
                        name,
                        angle,
                        SessionOutcome::Skipped(reason.clone()),
                    ));
                }
            }
            Ok(()) => {
                println!("Session 1 of 2: connection angle 0...");
                let first = run_session(
                    device,
                    "angle0",
                    0.0,
                    options.format,
                    coordinator.as_deref(),
                    &out_dir,
                    Some(&mut connection_rotation),
                );
                sessions.push(first);
                let supports_90 = matches!(
                    &connection_rotation,
                    ConnectionRotationInput::Checked(angles)
                        if angles.iter().any(|&(angle, supported)| angle == 90.0 && supported)
                );
                if supports_90 {
                    println!("Session 2 of 2: connection angle 90...");
                    sessions.push(run_session(
                        device,
                        "angle90",
                        90.0,
                        options.format,
                        coordinator.as_deref(),
                        &out_dir,
                        None,
                    ));
                } else {
                    sessions.push(SessionInput::not_run(
                        "angle90",
                        90.0,
                        SessionOutcome::Skipped(
                            "the video connection does not support a 90 degree rotation angle"
                                .to_string(),
                        ),
                    ));
                }
            }
        }

        let report = build_report(ReportInput {
            created_at: chrono::Local::now().to_rfc3339(),
            position: options.position.clone(),
            macos: macos_info(),
            device: device_input,
            formats,
            coordinator: coordinator_input,
            connection_rotation,
            sessions,
            warnings,
        });
        let json = serde_json::to_string_pretty(&report)
            .map_err(|error| format!("Could not encode the report: {error}"))?;
        let report_path = out_dir.join("report.json");
        std::fs::write(&report_path, json + "\n")
            .map_err(|error| format!("Could not write {}: {error}", report_path.display()))?;

        for session in &report.sessions {
            let buffer = session
                .first_buffer
                .as_ref()
                .map(|b| format!("{}x{} {}", b.width, b.height, b.orientation))
                .unwrap_or_else(|| "no frames".to_string());
            println!(
                "  {}: {} · {} · {} PNG(s){}",
                session.name,
                session.status,
                buffer,
                session.saved_frames.len(),
                session
                    .reason
                    .as_deref()
                    .map(|reason| format!(" · {reason}"))
                    .unwrap_or_default()
            );
        }
        println!();
        println!("Done. Send this whole folder back:");
        println!("{}", out_dir.display());
        Ok(())
    }

    fn default_out_dir() -> Result<PathBuf, String> {
        let home = std::env::var_os("HOME").ok_or("HOME is not set.")?;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        Ok(PathBuf::from(home)
            .join("Desktop")
            .join(cli::default_folder_name(&stamp)))
    }

    fn device_input(device: &AVCaptureDevice) -> DeviceInput {
        let center_stage_known = objc2::available!(macos = 12.3);
        let active = unsafe { device.activeFormat() };
        DeviceInput {
            name: unsafe { device.localizedName() }.to_string(),
            unique_id: unsafe { device.uniqueID() }.to_string(),
            model_id: unsafe { device.modelID() }.to_string(),
            manufacturer: unsafe { device.manufacturer() }.to_string(),
            device_type: unsafe { device.deviceType() }.to_string(),
            is_continuity_camera: objc2::available!(macos = 13.0)
                .then(|| unsafe { device.isContinuityCamera() }),
            transport_type: unsafe { device.transportType() },
            is_center_stage_active: center_stage_known
                .then(|| unsafe { device.isCenterStageActive() }),
            center_stage_enabled: center_stage_known
                .then(|| unsafe { AVCaptureDevice::isCenterStageEnabled() }),
            active_format: Some(format_size(&active)),
        }
    }

    fn format_size(format: &AVCaptureDeviceFormat) -> (u32, u32) {
        let description = unsafe { format.formatDescription() };
        let dimensions = unsafe { CMVideoFormatDescriptionGetDimensions(&description) };
        (
            dimensions.width.max(0) as u32,
            dimensions.height.max(0) as u32,
        )
    }

    fn formats(device: &AVCaptureDevice) -> Vec<FormatInput> {
        let center_stage_known = objc2::available!(macos = 12.3);
        let formats = unsafe { device.formats() };
        (0..formats.count())
            .map(|index| {
                let format = formats.objectAtIndex(index);
                let (width, height) = format_size(&format);
                let description = unsafe { format.formatDescription() };
                let ranges = unsafe { format.videoSupportedFrameRateRanges() };
                FormatInput {
                    width,
                    height,
                    media_subtype: unsafe { description.media_sub_type() },
                    fps_ranges: (0..ranges.count())
                        .map(|range_index| {
                            let range = ranges.objectAtIndex(range_index);
                            unsafe { (range.minFrameRate(), range.maxFrameRate()) }
                        })
                        .collect(),
                    is_center_stage_supported: center_stage_known
                        .then(|| unsafe { format.isCenterStageSupported() }),
                }
            })
            .collect()
    }

    /// Runs the main run loop for `duration`: the coordinator delivers its
    /// key-value updates on the main queue, which only drains while it runs.
    fn pump(duration: Duration) {
        let started = Instant::now();
        let mode = unsafe { kCFRunLoopDefaultMode };
        let _ = CFRunLoop::run_in_mode(mode, duration.as_secs_f64(), false);
        // An empty run loop returns at once; keep the cadence anyway.
        if let Some(rest) = duration.checked_sub(started.elapsed()) {
            std::thread::sleep(rest);
        }
    }

    fn sample_coordinator(
        device: &AVCaptureDevice,
        warnings: &mut Vec<String>,
    ) -> (
        Option<Retained<AVCaptureDeviceRotationCoordinator>>,
        CoordinatorInput,
    ) {
        if !objc2::available!(macos = 14.0) {
            return (
                None,
                CoordinatorInput::Unavailable(
                    "AVCaptureDeviceRotationCoordinator needs macOS 14 or newer".to_string(),
                ),
            );
        }
        let created = unsafe {
            objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
                AVCaptureDeviceRotationCoordinator::initWithDevice_previewLayer(
                    AVCaptureDeviceRotationCoordinator::alloc(),
                    device,
                    None,
                )
            }))
        };
        let coordinator = match created {
            Ok(coordinator) => coordinator,
            Err(exception) => {
                let reason = format!("creating the coordinator raised {exception:?}");
                warnings.push(reason.clone());
                return (None, CoordinatorInput::Unavailable(reason));
            }
        };
        let started = Instant::now();
        let mut samples = Vec::new();
        let steps = (COORDINATOR_DURATION.as_millis() / COORDINATOR_INTERVAL.as_millis()) as u32;
        for step in 0..=steps {
            let due = COORDINATOR_INTERVAL * step;
            if let Some(wait) = due.checked_sub(started.elapsed()) {
                pump(wait);
            }
            let angle = unsafe { coordinator.videoRotationAngleForHorizonLevelCapture() };
            samples.push((started.elapsed().as_millis() as u64, angle));
        }
        (Some(coordinator), CoordinatorInput::Sampled(samples))
    }

    fn coordinator_angle(coordinator: Option<&AVCaptureDeviceRotationCoordinator>) -> Option<f64> {
        coordinator.map(|c| unsafe { c.videoRotationAngleForHorizonLevelCapture() })
    }

    fn ensure_permission() -> Result<(), String> {
        let video = video()?;
        let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(video) };
        if status == AVAuthorizationStatus::Authorized {
            return Ok(());
        }
        let blocked = "Camera access is off for the app running this probe. Turn it on in System Settings > Privacy & Security > Camera (for Terminal, or whichever app you ran it from), then run the probe again.";
        if status != AVAuthorizationStatus::NotDetermined {
            return Err(blocked.to_string());
        }
        println!("macOS will ask for Camera access. Allow it to continue.");
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        let handler = block2::RcBlock::new(move |granted: Bool| {
            let _ = tx.send(granted.as_bool());
        });
        // objc2-av-foundation gates the typed binding behind its `block2`
        // feature; one message send keeps the feature list as it is.
        let handler: &block2::Block<dyn Fn(Bool)> = &handler;
        let _: () = unsafe {
            msg_send![
                AVCaptureDevice::class(),
                requestAccessForMediaType: video,
                completionHandler: handler
            ]
        };
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(120) {
            match rx.try_recv() {
                Ok(true) => return Ok(()),
                Ok(false) => return Err(blocked.to_string()),
                Err(_) => pump(Duration::from_millis(100)),
            }
        }
        Err("No answer to the Camera access prompt within 2 minutes.".to_string())
    }

    // ---------- one capture session ----------

    /// A raw BGRA copy; the PNG conversion runs after the session, outside
    /// the CPU measurement.
    struct SavedFrame {
        width: usize,
        height: usize,
        bytes_per_row: usize,
        bgra: Vec<u8>,
    }

    #[derive(Default)]
    struct CaptureState {
        first_buffer_at: Option<Instant>,
        frames: u64,
        delivered: SizeTally,
        saved: Vec<SavedFrame>,
    }

    struct DelegateIvars {
        state: Arc<Mutex<CaptureState>>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = AnyThread]
        #[name = "VideorcCameraOrientationProbeDelegate"]
        #[ivars = DelegateIvars]
        struct ProbeDelegate;

        unsafe impl NSObjectProtocol for ProbeDelegate {}

        unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for ProbeDelegate {
            #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
            fn capture_output(
                &self,
                _output: &AVCaptureOutput,
                sample_buffer: &CMSampleBuffer,
                _connection: &AVCaptureConnection,
            ) {
                on_sample(&self.ivars().state, sample_buffer);
            }
        }
    );

    impl ProbeDelegate {
        fn new(state: Arc<Mutex<CaptureState>>) -> Retained<Self> {
            let delegate = Self::alloc().set_ivars(DelegateIvars { state });
            unsafe { msg_send![super(delegate), init] }
        }
    }

    fn on_sample(state: &Mutex<CaptureState>, sample_buffer: &CMSampleBuffer) {
        let Some(pixel_buffer) = (unsafe { sample_buffer.image_buffer() }) else {
            return;
        };
        let width = CVPixelBufferGetWidth(&pixel_buffer);
        let height = CVPixelBufferGetHeight(&pixel_buffer);
        let pixel_format = CVPixelBufferGetPixelFormatType(&pixel_buffer);
        let now = Instant::now();
        let mut state = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let first = *state.first_buffer_at.get_or_insert(now);
        state.frames += 1;
        state
            .delivered
            .record(width as u32, height as u32, pixel_format);
        if pixel_format != kCVPixelFormatType_32BGRA
            || width == 0
            || height == 0
            || !frame_due(state.saved.len(), now - first)
        {
            return;
        }
        if unsafe { CVPixelBufferLockBaseAddress(&pixel_buffer, CVPixelBufferLockFlags::ReadOnly) }
            != 0
        {
            return;
        }
        let base = CVPixelBufferGetBaseAddress(&pixel_buffer).cast::<u8>();
        let bytes_per_row = CVPixelBufferGetBytesPerRow(&pixel_buffer);
        if !base.is_null() && bytes_per_row >= width * 4 {
            // SAFETY: the buffer is locked for reading and spans
            // `bytes_per_row * height` bytes from its base address.
            let bytes = unsafe { std::slice::from_raw_parts(base, bytes_per_row * height) };
            state.saved.push(SavedFrame {
                width,
                height,
                bytes_per_row,
                bgra: bytes.to_vec(),
            });
        }
        unsafe { CVPixelBufferUnlockBaseAddress(&pixel_buffer, CVPixelBufferLockFlags::ReadOnly) };
    }

    fn rusage_cpu() -> Duration {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
        // SAFETY: getrusage fills the struct it is given.
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
            return Duration::ZERO;
        }
        let usage = unsafe { usage.assume_init() };
        let time = |t: libc::timeval| {
            Duration::from_secs(t.tv_sec.max(0) as u64)
                + Duration::from_micros(t.tv_usec.max(0) as u64)
        };
        time(usage.ru_utime) + time(usage.ru_stime)
    }

    fn set_bgra_output(output: &AVCaptureVideoDataOutput) {
        // Only the pixel format: no width or height, so the buffers keep the
        // size the camera (and the connection's rotation) produce.
        let key: &NSString =
            unsafe { &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString) };
        let value = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
        let settings = NSDictionary::<NSString, NSNumber>::from_slices(&[key], &[&value]);
        let settings = unsafe { settings.cast_unchecked::<NSString, AnyObject>() };
        unsafe { output.setVideoSettings(Some(settings)) };
    }

    fn select_format(device: &AVCaptureDevice, (width, height): (u32, u32)) -> Result<(), String> {
        let formats = unsafe { device.formats() };
        let format = (0..formats.count())
            .map(|index| formats.objectAtIndex(index))
            .find(|format| format_size(format) == (width, height))
            .ok_or_else(|| format!("the camera has no {width}x{height} format"))?;
        unsafe { device.lockForConfiguration() }
            .map_err(|error| format!("could not configure the camera: {error}"))?;
        let set = unsafe {
            objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
                device.setActiveFormat(&format)
            }))
        };
        unsafe { device.unlockForConfiguration() };
        set.map_err(|exception| format!("the camera refused {width}x{height}: {exception:?}"))
    }

    fn run_session(
        device: &AVCaptureDevice,
        name: &str,
        angle: f64,
        format: Option<(u32, u32)>,
        coordinator: Option<&AVCaptureDeviceRotationCoordinator>,
        out_dir: &Path,
        connection_rotation: Option<&mut ConnectionRotationInput>,
    ) -> SessionInput {
        autoreleasepool(|_| {
            run_session_inner(
                device,
                name,
                angle,
                format,
                coordinator,
                out_dir,
                connection_rotation,
            )
        })
    }

    fn run_session_inner(
        device: &AVCaptureDevice,
        name: &str,
        angle: f64,
        format: Option<(u32, u32)>,
        coordinator: Option<&AVCaptureDeviceRotationCoordinator>,
        out_dir: &Path,
        connection_rotation: Option<&mut ConnectionRotationInput>,
    ) -> SessionInput {
        let failed =
            |reason: String| SessionInput::not_run(name, angle, SessionOutcome::Failed(reason));
        if let Some(size) = format
            && let Err(reason) = select_format(device, size)
        {
            return failed(reason);
        }
        let video = match video() {
            Ok(video) => video,
            Err(reason) => return failed(reason),
        };
        let input = match unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(device) } {
            Ok(input) => input,
            Err(error) => return failed(format!("could not open the camera: {error}")),
        };
        let session = unsafe { AVCaptureSession::new() };
        let output = unsafe { AVCaptureVideoDataOutput::new() };
        let state = Arc::new(Mutex::new(CaptureState::default()));
        let delegate = ProbeDelegate::new(Arc::clone(&state));
        let queue = DispatchQueue::new("com.videorc.camera-orientation-probe", None);

        let configured = unsafe {
            objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
                session.beginConfiguration();
                if session.canSetSessionPreset(AVCaptureSessionPresetInputPriority) {
                    session.setSessionPreset(AVCaptureSessionPresetInputPriority);
                }
                set_bgra_output(&output);
                output.setAlwaysDiscardsLateVideoFrames(true);
                output.setSampleBufferDelegate_queue(
                    Some(ProtocolObject::from_ref(&*delegate)),
                    Some(&queue),
                );
                if !session.canAddInput(&input) {
                    session.commitConfiguration();
                    return Err("AVFoundation refused the camera input".to_string());
                }
                session.addInput(&input);
                if !session.canAddOutput(&output) {
                    session.commitConfiguration();
                    return Err("AVFoundation refused the video data output".to_string());
                }
                session.addOutput(&output);
                session.commitConfiguration();
                Ok(output.connectionWithMediaType(video))
            }))
        };
        let connection = match configured {
            Err(exception) => {
                return failed(format!("the session setup raised {exception:?}"));
            }
            Ok(Err(reason)) => return failed(reason),
            Ok(Ok(connection)) => connection,
        };

        let rotation_known = objc2::available!(macos = 14.0);
        if let Some(slot) = connection_rotation {
            *slot = match (&connection, rotation_known) {
                (_, false) => ConnectionRotationInput::Unavailable(
                    "videoRotationAngle needs macOS 14 or newer".to_string(),
                ),
                (None, true) => ConnectionRotationInput::Unavailable(
                    "the video data output has no video connection".to_string(),
                ),
                (Some(connection), true) => ConnectionRotationInput::Checked(
                    CONNECTION_ANGLES
                        .iter()
                        .map(|&a| (a, unsafe { connection.isVideoRotationAngleSupported(a) }))
                        .collect(),
                ),
            };
        }
        let mut connection_angle = None;
        if rotation_known && let Some(connection) = &connection {
            if angle != 0.0 {
                let set = unsafe {
                    objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
                        connection.setVideoRotationAngle(angle)
                    }))
                };
                if let Err(exception) = set {
                    unsafe { output.setSampleBufferDelegate_queue(None, None) };
                    return failed(format!(
                        "setting videoRotationAngle {angle} raised {exception:?}"
                    ));
                }
            }
            connection_angle = Some(unsafe { connection.videoRotationAngle() });
        }

        let coordinator_angle_at_start = coordinator_angle(coordinator);
        let cpu_before = rusage_cpu();
        let started = Instant::now();
        let running = unsafe {
            objc2::exception::catch(std::panic::AssertUnwindSafe(|| session.startRunning()))
        };
        let mut outcome = SessionOutcome::Ran;
        let mut coordinator_angles_while_running = Vec::new();
        let mut center_stage_active_while_running = None;
        if let Err(exception) = running {
            outcome = SessionOutcome::Failed(format!("startRunning raised {exception:?}"));
        } else {
            let mut next_sample = started;
            loop {
                let (saved, flowing) = {
                    let state = state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    (state.saved.len(), state.frames > 0)
                };
                if session_done(saved, started.elapsed()) {
                    break;
                }
                if flowing
                    && Instant::now() >= next_sample
                    && let Some(angle) = coordinator_angle(coordinator)
                {
                    coordinator_angles_while_running.push(angle);
                    next_sample += COORDINATOR_INTERVAL;
                }
                pump(Duration::from_millis(50));
            }
            center_stage_active_while_running =
                objc2::available!(macos = 12.3).then(|| unsafe { device.isCenterStageActive() });
            unsafe { session.stopRunning() };
        }
        unsafe { output.setSampleBufferDelegate_queue(None, None) };
        let wall = started.elapsed();
        let cpu = rusage_cpu().saturating_sub(cpu_before);
        let coordinator_angle_at_end = coordinator_angle(coordinator);
        let active = unsafe { device.activeFormat() };
        let active_format = Some(format_size(&active));

        let state = std::mem::take(
            &mut *state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        if matches!(outcome, SessionOutcome::Ran) && state.frames == 0 {
            outcome = SessionOutcome::Failed(format!(
                "the camera delivered no frames in {} s",
                wall.as_secs()
            ));
        }
        let mut saved_frames = Vec::new();
        for (number, frame) in state.saved.into_iter().enumerate() {
            let file = report::frame_file_name(name, number + 1);
            let rgba = bgra_to_rgba(&frame.bgra, frame.width, frame.height, frame.bytes_per_row);
            let written = image::RgbaImage::from_raw(frame.width as u32, frame.height as u32, rgba)
                .ok_or_else(|| "frame buffer size mismatch".to_string())
                .and_then(|image| {
                    image
                        .save(out_dir.join(&file))
                        .map_err(|error| error.to_string())
                });
            match written {
                Ok(()) => saved_frames.push(file),
                Err(error) => eprintln!("Could not save {file}: {error}"),
            }
        }

        SessionInput {
            name: name.to_string(),
            requested_angle: angle,
            outcome,
            connection_angle,
            active_format,
            frames_delivered: state.frames,
            delivered: state.delivered,
            saved_frames,
            coordinator_angle_at_start,
            coordinator_angles_while_running,
            coordinator_angle_at_end,
            center_stage_active_while_running,
            wall,
            cpu,
        }
    }

    // ---------- the Mac ----------

    fn sysctl_string(name: &str) -> Option<String> {
        let name = std::ffi::CString::new(name).ok()?;
        let mut size = 0usize;
        // SAFETY: a null buffer asks sysctlbyname for the needed size.
        if unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } != 0
            || size == 0
        {
            return None;
        }
        let mut buffer = vec![0u8; size];
        // SAFETY: `buffer` holds `size` bytes, as sysctlbyname asked.
        if unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                buffer.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } != 0
        {
            return None;
        }
        buffer.truncate(size);
        let text = String::from_utf8_lossy(&buffer)
            .trim_end_matches('\0')
            .trim()
            .to_string();
        (!text.is_empty()).then_some(text)
    }

    fn macos_info() -> MacosInfo {
        MacosInfo {
            product_version: sysctl_string("kern.osproductversion"),
            build_version: sysctl_string("kern.osversion"),
            hardware_model: sysctl_string("hw.model"),
        }
    }
}

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    let command = match cli::parse_args(std::env::args().skip(1)) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    if command != cli::Command::Help
        && !cli::real_devices_allowed(std::env::var(cli::REAL_DEVICES_ENV).ok().as_deref())
    {
        eprintln!("{}", cli::refusal_message());
        return ExitCode::from(2);
    }
    match macos::run(command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("camera_orientation_probe: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("camera_orientation_probe is only available on macOS");
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::cli::*;
    use super::report::*;
    use std::path::PathBuf;
    use std::time::Duration;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn parses_help_list_and_probe_options() {
        assert_eq!(parse_args(args(&["--help"])), Ok(Command::Help));
        assert_eq!(parse_args(args(&["--list", "-h"])), Ok(Command::Help));
        assert_eq!(parse_args(args(&["--list"])), Ok(Command::List));
        assert_eq!(
            parse_args(args(&[])),
            Ok(Command::Probe(ProbeOptions::default()))
        );
        assert_eq!(
            parse_args(args(&[
                "--camera",
                "iPhone Camera",
                "--format",
                "1920x1440",
                "--position",
                "upright",
                "--out-dir",
                "/tmp/x",
            ])),
            Ok(Command::Probe(ProbeOptions {
                camera: Some("iPhone Camera".to_string()),
                format: Some((1920, 1440)),
                position: Some("upright".to_string()),
                out_dir: Some(PathBuf::from("/tmp/x")),
            }))
        );
        assert!(parse_args(args(&["--camera"])).is_err());
        assert!(parse_args(args(&["--format", "wide"])).is_err());
        assert!(parse_args(args(&["--format", "0x1080"])).is_err());
        assert!(parse_args(args(&["--bogus"])).is_err());
    }

    #[test]
    fn real_devices_need_exactly_one() {
        assert!(real_devices_allowed(Some("1")));
        for value in [None, Some(""), Some("0"), Some("true"), Some(" 1")] {
            assert!(!real_devices_allowed(value), "{value:?}");
        }
        assert!(refusal_message().contains("VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1"));
        assert_eq!(
            default_folder_name("20261213-184501"),
            "videorc-camera-probe-20261213-184501"
        );
    }

    #[test]
    fn names_shapes_and_orientations() {
        assert_eq!(aspect_shape(1920, 1080), "16:9");
        assert_eq!(aspect_shape(1080, 1920), "16:9");
        assert_eq!(aspect_shape(1920, 1440), "4:3");
        assert_eq!(aspect_shape(1280, 720), "16:9");
        assert_eq!(aspect_shape(1552, 1552), "1:1");
        assert_eq!(aspect_shape(1920, 1200), "16:10");
        assert_eq!(aspect_shape(1920, 820), "2.341:1");
        assert_eq!(aspect_shape(0, 1080), "unknown");
        assert_eq!(orientation(1920, 1080), "landscape");
        assert_eq!(orientation(1080, 1920), "portrait");
        assert_eq!(orientation(10, 10), "square");
        assert_eq!(fourcc(u32::from_be_bytes(*b"420v")), "420v");
        assert_eq!(fourcc(u32::from_be_bytes(*b"BGRA")), "BGRA");
        assert_eq!(fourcc(1), "0x00000001");
    }

    #[test]
    fn frame_schedule_and_session_end() {
        assert!(!frame_due(0, Duration::from_millis(999)));
        assert!(frame_due(0, Duration::from_millis(1000)));
        assert!(!frame_due(1, Duration::from_millis(1499)));
        assert!(frame_due(1, Duration::from_millis(1500)));
        assert!(frame_due(2, Duration::from_millis(2000)));
        assert!(!frame_due(3, Duration::from_secs(10)));
        assert!(!session_done(3, Duration::from_millis(2999)));
        assert!(session_done(3, Duration::from_secs(3)));
        assert!(!session_done(1, Duration::from_secs(11)));
        assert!(session_done(0, Duration::from_secs(12)));
        assert_eq!(frame_file_name("angle90", 2), "frame-angle90-2.png");
    }

    #[test]
    fn bgra_rows_with_padding_become_packed_rgba() {
        // 2x2 BGRA, 12 bytes per row (4 bytes of padding).
        let bgra = [
            1, 2, 3, 0, 4, 5, 6, 0, 99, 99, 99, 99, //
            7, 8, 9, 0, 10, 11, 12, 0, 99, 99, 99, 99,
        ];
        assert_eq!(
            bgra_to_rgba(&bgra, 2, 2, 12),
            vec![3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]
        );
    }

    fn camera(name: &str, id: &str, kind: &str, continuity: Option<bool>) -> CameraIdentity {
        CameraIdentity {
            name: name.to_string(),
            unique_id: id.to_string(),
            model_id: "model".to_string(),
            device_type: kind.to_string(),
            is_continuity_camera: continuity,
        }
    }

    #[test]
    fn picks_the_continuity_camera_or_the_named_one() {
        let cameras = vec![
            camera(
                "MacBook Pro Camera",
                "builtin",
                "AVCaptureDeviceTypeBuiltInWideAngleCamera",
                Some(false),
            ),
            camera(
                "iPhone Desk View Camera",
                "desk",
                "AVCaptureDeviceTypeDeskViewCamera",
                Some(true),
            ),
            camera(
                "iPhone Camera",
                "phone",
                "AVCaptureDeviceTypeContinuityCamera",
                Some(true),
            ),
        ];
        assert_eq!(pick_camera(&cameras, None), Ok(2));
        assert_eq!(pick_camera(&cameras, Some("builtin")), Ok(0));
        assert_eq!(pick_camera(&cameras, Some("iPhone Camera")), Ok(2));
        assert_eq!(pick_camera(&cameras, Some("macbook")), Ok(0));
        assert!(pick_camera(&cameras, Some("iphone")).is_err());
        assert!(pick_camera(&cameras, Some("Logitech")).is_err());
        assert!(pick_camera(&cameras[..1], None).is_err());
        assert!(pick_camera(&[], None).is_err());
    }

    /// Pins report.json's schema on canned values: a change to any key,
    /// shape or computed value fails here.
    #[test]
    fn report_json_schema_is_pinned() {
        let mut delivered = SizeTally::default();
        let bgra = u32::from_be_bytes(*b"BGRA");
        for _ in 0..80 {
            delivered.record(1920, 1440, bgra);
        }
        delivered.record(1440, 1920, bgra);
        let mut rotated = SizeTally::default();
        rotated.record(1440, 1920, bgra);
        let input = ReportInput {
            created_at: "2026-12-13T18:45:01+01:00".to_string(),
            position: Some("upright".to_string()),
            macos: MacosInfo {
                product_version: Some("26.1".to_string()),
                build_version: Some("25B78".to_string()),
                hardware_model: Some("Mac15,9".to_string()),
            },
            device: DeviceInput {
                name: "iPhone Camera".to_string(),
                unique_id: "ABC-123".to_string(),
                model_id: "iPhone17,1".to_string(),
                manufacturer: "Apple Inc.".to_string(),
                device_type: "AVCaptureDeviceTypeContinuityCamera".to_string(),
                is_continuity_camera: Some(true),
                transport_type: i32::from_be_bytes(*b"cont"),
                is_center_stage_active: Some(false),
                center_stage_enabled: Some(false),
                active_format: Some((1920, 1440)),
            },
            formats: vec![
                FormatInput {
                    width: 1920,
                    height: 1080,
                    media_subtype: u32::from_be_bytes(*b"420v"),
                    fps_ranges: vec![(1.0, 30.0)],
                    is_center_stage_supported: Some(true),
                },
                FormatInput {
                    width: 1920,
                    height: 1440,
                    media_subtype: u32::from_be_bytes(*b"420v"),
                    fps_ranges: vec![(1.0, 29.97002997)],
                    is_center_stage_supported: Some(false),
                },
            ],
            coordinator: CoordinatorInput::Sampled(vec![(0, 90.0), (250, 90.0), (500, 0.0)]),
            connection_rotation: ConnectionRotationInput::Checked(vec![
                (0.0, true),
                (90.0, true),
                (180.0, true),
                (270.0, false),
            ]),
            sessions: vec![
                SessionInput {
                    name: "angle0".to_string(),
                    requested_angle: 0.0,
                    outcome: SessionOutcome::Ran,
                    connection_angle: Some(0.0),
                    active_format: Some((1920, 1440)),
                    frames_delivered: 81,
                    delivered,
                    saved_frames: vec![
                        "frame-angle0-1.png".to_string(),
                        "frame-angle0-2.png".to_string(),
                        "frame-angle0-3.png".to_string(),
                    ],
                    coordinator_angle_at_start: Some(90.0),
                    coordinator_angles_while_running: vec![90.0, 90.0, 270.0],
                    coordinator_angle_at_end: Some(90.0),
                    center_stage_active_while_running: Some(false),
                    wall: Duration::from_millis(3100),
                    cpu: Duration::from_millis(155),
                },
                SessionInput {
                    connection_angle: Some(90.0),
                    frames_delivered: 1,
                    delivered: rotated,
                    saved_frames: vec![],
                    wall: Duration::from_millis(12000),
                    cpu: Duration::from_millis(60),
                    ..SessionInput::not_run(
                        "angle90",
                        90.0,
                        SessionOutcome::Failed("canned".to_string()),
                    )
                },
            ],
            warnings: vec!["canned warning".to_string()],
        };

        let json = serde_json::to_value(build_report(input)).unwrap();
        let expected = serde_json::json!({
            "schema": "videorc.camera-orientation-probe.v1",
            "probeVersion": env!("CARGO_PKG_VERSION"),
            "createdAt": "2026-12-13T18:45:01+01:00",
            "phonePosition": "upright",
            "macos": {
                "productVersion": "26.1",
                "buildVersion": "25B78",
                "hardwareModel": "Mac15,9"
            },
            "device": {
                "name": "iPhone Camera",
                "uniqueId": "ABC-123",
                "modelId": "iPhone17,1",
                "manufacturer": "Apple Inc.",
                "deviceType": "AVCaptureDeviceTypeContinuityCamera",
                "isContinuityCamera": true,
                "transportType": "cont (0x636f6e74)",
                "isCenterStageActive": false,
                "centerStageEnabled": false,
                "activeFormat": {"width": 1920, "height": 1440, "shape": "4:3", "orientation": "landscape"}
            },
            "formats": [
                {
                    "index": 0, "width": 1920, "height": 1080, "shape": "16:9",
                    "orientation": "landscape", "pixelFormat": "420v",
                    "fpsRanges": [{"minFps": 1.0, "maxFps": 30.0}],
                    "isCenterStageSupported": true
                },
                {
                    "index": 1, "width": 1920, "height": 1440, "shape": "4:3",
                    "orientation": "landscape", "pixelFormat": "420v",
                    "fpsRanges": [{"minFps": 1.0, "maxFps": 29.97}],
                    "isCenterStageSupported": false
                }
            ],
            "rotationCoordinator": {
                "property": "videoRotationAngleForHorizonLevelCapture",
                "status": "sampled",
                "reason": null,
                "intervalMs": 250,
                "samples": [
                    {"tMs": 0, "degrees": 90.0},
                    {"tMs": 250, "degrees": 90.0},
                    {"tMs": 500, "degrees": 0.0}
                ],
                "distinctAngles": [90.0, 0.0]
            },
            "connectionRotation": {
                "property": "isVideoRotationAngleSupported",
                "status": "checked",
                "reason": null,
                "angles": [
                    {"degrees": 0.0, "supported": true},
                    {"degrees": 90.0, "supported": true},
                    {"degrees": 180.0, "supported": true},
                    {"degrees": 270.0, "supported": false}
                ]
            },
            "sessions": [
                {
                    "name": "angle0",
                    "requestedAngle": 0.0,
                    "status": "ran",
                    "reason": null,
                    "connectionAngle": 0.0,
                    "activeFormat": {"width": 1920, "height": 1440, "shape": "4:3", "orientation": "landscape"},
                    "framesDelivered": 81,
                    "firstBuffer": {"width": 1920, "height": 1440, "shape": "4:3", "orientation": "landscape", "pixelFormat": "BGRA"},
                    "deliveredSizes": [
                        {"width": 1920, "height": 1440, "pixelFormat": "BGRA", "frames": 80},
                        {"width": 1440, "height": 1920, "pixelFormat": "BGRA", "frames": 1}
                    ],
                    "savedFrames": ["frame-angle0-1.png", "frame-angle0-2.png", "frame-angle0-3.png"],
                    "coordinatorAngleAtStart": 90.0,
                    "coordinatorAnglesWhileRunning": [90.0, 270.0],
                    "coordinatorAngleAtEnd": 90.0,
                    "isCenterStageActiveWhileRunning": false,
                    "wallMs": 3100,
                    "cpuMs": 155,
                    "cpuPercentOfOneCore": 5.0
                },
                {
                    "name": "angle90",
                    "requestedAngle": 90.0,
                    "status": "failed",
                    "reason": "canned",
                    "connectionAngle": 90.0,
                    "activeFormat": null,
                    "framesDelivered": 1,
                    "firstBuffer": {"width": 1440, "height": 1920, "shape": "4:3", "orientation": "portrait", "pixelFormat": "BGRA"},
                    "deliveredSizes": [
                        {"width": 1440, "height": 1920, "pixelFormat": "BGRA", "frames": 1}
                    ],
                    "savedFrames": [],
                    "coordinatorAngleAtStart": null,
                    "coordinatorAnglesWhileRunning": [],
                    "coordinatorAngleAtEnd": null,
                    "isCenterStageActiveWhileRunning": null,
                    "wallMs": 12000,
                    "cpuMs": 60,
                    "cpuPercentOfOneCore": 0.5
                }
            ],
            "summary": {
                "angle0Buffer": "1920x1440 landscape (4:3)",
                "angle90Buffer": "1440x1920 portrait (4:3)",
                "coordinatorAngles": [90.0, 0.0],
                "lookAt": LOOK_AT
            },
            "warnings": ["canned warning"]
        });
        assert_eq!(json, expected);
    }

    #[test]
    fn unavailable_coordinator_and_rotation_say_so() {
        let report = build_report(ReportInput {
            created_at: "t".to_string(),
            position: None,
            macos: MacosInfo {
                product_version: Some("13.6".to_string()),
                build_version: None,
                hardware_model: None,
            },
            device: DeviceInput {
                name: "Cam".to_string(),
                unique_id: "id".to_string(),
                model_id: "m".to_string(),
                manufacturer: "x".to_string(),
                device_type: "AVCaptureDeviceTypeExternalUnknown".to_string(),
                is_continuity_camera: None,
                transport_type: 0,
                is_center_stage_active: None,
                center_stage_enabled: None,
                active_format: None,
            },
            formats: vec![],
            coordinator: CoordinatorInput::Unavailable("needs macOS 14".to_string()),
            connection_rotation: ConnectionRotationInput::Unavailable("needs macOS 14".to_string()),
            sessions: vec![SessionInput::not_run(
                "angle90",
                90.0,
                SessionOutcome::Skipped("unsupported".to_string()),
            )],
            warnings: vec![],
        });
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["rotationCoordinator"]["status"], "unavailable");
        assert_eq!(json["rotationCoordinator"]["reason"], "needs macOS 14");
        assert_eq!(
            json["rotationCoordinator"]["samples"],
            serde_json::json!([])
        );
        assert_eq!(json["connectionRotation"]["status"], "unavailable");
        assert_eq!(json["device"]["transportType"], "0x00000000 (0x00000000)");
        assert_eq!(json["sessions"][0]["status"], "skipped");
        assert_eq!(json["sessions"][0]["cpuPercentOfOneCore"], 0.0);
        assert_eq!(json["summary"]["angle0Buffer"], serde_json::Value::Null);
        assert_eq!(json["summary"]["angle90Buffer"], serde_json::Value::Null);
    }
}
