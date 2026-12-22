//! Plan 278 F3a: one ONNX Runtime for Windows and Linux.
//!
//! - **Loaded only by an explicit path** (`ort`'s `load-dynamic`), never by
//!   name, so a copy in `System32` or `/usr/lib` is never picked up: on
//!   Linux the file the app names in [`ONNXRUNTIME_PATH_ENV`] (the package's
//!   `resources/onnxruntime/`); on Windows `onnxruntime.dll` beside the
//!   backend. A debug build also tries the checkout's pinned copy
//!   (`pnpm onnxruntime:fetch`). A relative path or a bare name is refused.
//! - **The pinned version** ([`PINNED_VERSION`], `ort` 2.0.0-rc.15's API):
//!   the library's own version string is read before `ort` loads it, and
//!   another major or minor is refused with a named reason.
//! - **Never fatal.** A missing, broken or mismatched library makes the
//!   features that need it unavailable ([`Unavailable`]); the app starts.
//!   The load is tried once per process.
//! - **One environment**, with a global intra-op pool of [`INTRA_THREADS`]
//!   threads that every session shares. Sessions are cached per model.
//!   Building one reads and optimises the model: callers do it on a worker,
//!   never on the render or audio thread.
//! - **macOS has none** (D3): every macOS user of plan 278 uses an Apple
//!   framework.
//!
//! Design rule 1: nothing here logs or returns a model's input or output
//! beyond the debug probe's identity check; reasons carry no paths.

// macOS never loads a runtime, so there only the tests use most of this.
#![cfg_attr(target_os = "macos", allow(dead_code))]

use std::path::{Path, PathBuf};

/// Where the app names the bundled library (`videorc_app_core::bundled`).
pub const ONNXRUNTIME_PATH_ENV: &str = "VIDEORC_BUNDLED_ONNXRUNTIME_PATH";

/// The ONNX Runtime release this build is made for, as
/// `vendor/onnxruntime/pin.json` pins it. A library must match its major
/// and minor.
pub const PINNED_VERSION: &str = "1.31.1";

/// The global intra-op pool every session shares.
pub const INTRA_THREADS: usize = 2;

/// The library's file name on this platform.
#[cfg(target_os = "windows")]
pub const LIBRARY_FILE: &str = "onnxruntime.dll";
#[cfg(not(target_os = "windows"))]
pub const LIBRARY_FILE: &str = "libonnxruntime.so.1.31.1";

/// Why on-device models can't run here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unavailable {
    /// macOS uses Apple's frameworks instead (D3).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    NotOnThisPlatform,
    /// No library was named or found where it belongs.
    NotBundled,
    /// A relative path or a bare name: never loaded, so the system's search
    /// path can't pick a copy.
    NotAbsolute,
    /// The named file is not there.
    Missing,
    /// It is there but would not load, or its environment would not start.
    /// The detail is for the log only (it may name a path).
    Broken(String),
    /// Another ONNX Runtime release.
    Mismatch { found: String },
}

impl Unavailable {
    /// The words the app shows. No paths.
    pub fn reason(&self) -> String {
        match self {
            Self::NotOnThisPlatform => {
                "On-device models use Apple's frameworks on this Mac.".to_string()
            }
            Self::NotBundled | Self::NotAbsolute | Self::Missing => {
                "On-device models need the ONNX Runtime that ships with Videorc, and it's missing. Reinstall Videorc.".to_string()
            }
            Self::Broken(_) => {
                "On-device models can't start: the ONNX Runtime that ships with Videorc didn't load. Reinstall Videorc.".to_string()
            }
            Self::Mismatch { found } => format!(
                "On-device models need ONNX Runtime {PINNED_VERSION}, and this copy is {found}. Reinstall Videorc."
            ),
        }
    }

    /// A short code for status and tests.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotOnThisPlatform => "not-on-this-platform",
            Self::NotBundled => "not-bundled",
            Self::NotAbsolute => "not-absolute",
            Self::Missing => "missing",
            Self::Broken(_) => "broken",
            Self::Mismatch { .. } => "mismatch",
        }
    }
}

/// Where the library is loaded from: the path the app named (absolute
/// only), else on Windows the backend's own folder, else (debug builds) the
/// checkout's pinned copy. Never a name the system resolves.
pub(crate) fn library_path(
    named: Option<&str>,
    exe_dir: Option<&Path>,
    dev_copy: Option<&Path>,
) -> Result<PathBuf, Unavailable> {
    if let Some(named) = named.map(str::trim).filter(|named| !named.is_empty()) {
        let path = PathBuf::from(named);
        return if path.is_absolute() {
            Ok(path)
        } else {
            Err(Unavailable::NotAbsolute)
        };
    }
    let beside = exe_dir
        .filter(|_| cfg!(target_os = "windows"))
        .map(|dir| dir.join(LIBRARY_FILE))
        .filter(|path| path.is_absolute() && path.is_file());
    beside
        .or_else(|| {
            dev_copy
                .filter(|path| path.is_absolute() && path.is_file())
                .map(Path::to_path_buf)
        })
        .ok_or(Unavailable::NotBundled)
}

/// The checkout's pinned copy, for a debug build (`pnpm onnxruntime:fetch`).
fn dev_copy() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let platform = if cfg!(target_os = "windows") {
        "windows-x64"
    } else {
        "linux-x64"
    };
    Some(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../vendor/onnxruntime")
            .join(platform)
            .join(LIBRARY_FILE),
    )
}

/// Whether `found` (the library's version string) is the pinned release's
/// major and minor.
pub(crate) fn version_matches(found: &str, pinned: &str) -> bool {
    let major_minor = |version: &str| {
        let mut parts = version.trim().split('.');
        match (parts.next(), parts.next()) {
            (Some(major), Some(minor))
                if major.parse::<u32>().is_ok() && minor.parse::<u32>().is_ok() =>
            {
                Some((major.to_string(), minor.to_string()))
            }
            _ => None,
        }
    };
    matches!((major_minor(found), major_minor(pinned)), (Some(a), Some(b)) if a == b)
}

/// The pinned release's major and minor, or the named mismatch.
pub(crate) fn accept_version(found: &str) -> Result<(), Unavailable> {
    if version_matches(found, PINNED_VERSION) {
        Ok(())
    } else {
        Err(Unavailable::Mismatch {
            found: found.trim().to_string(),
        })
    }
}

/// The tiny identity model the CI jobs and the debug probe run (one
/// `Identity` node, a 1×4 float tensor in and out).
pub const IDENTITY_MODEL: &[u8] = include_bytes!("../tests/fixtures/ml/identity.onnx");
/// What the probe feeds it, and so what it must answer.
pub const IDENTITY_INPUT: [f32; 4] = [0.25, -1.0, 3.5, 42.0];

#[cfg(target_os = "linux")]
pub use loaded::present;
#[cfg(not(target_os = "macos"))]
pub use loaded::runtime;

#[cfg(not(target_os = "macos"))]
mod loaded {
    use std::collections::HashMap;
    use std::ffi::CStr;
    use std::path::Path;
    use std::sync::{Arc, Mutex, OnceLock};

    use ort::environment::{Environment, GlobalThreadPoolOptions};
    use ort::session::Session;

    use super::{INTRA_THREADS, PINNED_VERSION, Unavailable};

    /// The loaded runtime: its version, the process's one environment and
    /// its sessions, one per model.
    pub struct Runtime {
        version: String,
        environment: Environment,
        /// `ml_pages` is registered with the environment.
        #[cfg(target_os = "linux")]
        own_pages: bool,
        sessions: Mutex<HashMap<&'static str, Arc<Mutex<Session>>>>,
    }

    impl std::fmt::Debug for Runtime {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Runtime")
                .field("version", &self.version)
                .finish_non_exhaustive()
        }
    }

    static RUNTIME: OnceLock<Result<Runtime, Unavailable>> = OnceLock::new();
    /// The handle the version was read through, kept for the process: the
    /// same library `ort` then loads, never unloaded under it.
    static VERSION_HANDLE: OnceLock<libloading::Library> = OnceLock::new();

    /// The process's runtime, loaded on first use, or why there is none.
    pub fn runtime() -> Result<&'static Runtime, Unavailable> {
        RUNTIME
            .get_or_init(|| {
                let named = std::env::var(super::ONNXRUNTIME_PATH_ENV).ok();
                let exe_dir = std::env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(Path::to_path_buf));
                let loaded = super::library_path(
                    named.as_deref(),
                    exe_dir.as_deref(),
                    super::dev_copy().as_deref(),
                )
                .and_then(|path| load(&path));
                match &loaded {
                    Ok(runtime) => {
                        tracing::info!(version = %runtime.version, "ONNX Runtime loaded");
                    }
                    Err(Unavailable::Broken(detail)) => {
                        tracing::warn!(%detail, "ONNX Runtime did not load");
                    }
                    Err(unavailable) => {
                        tracing::info!(code = unavailable.code(), "ONNX Runtime unavailable");
                    }
                }
                loaded
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The library's version string, read before `ort` loads it.
    pub(super) fn library_version(path: &Path) -> Result<String, Unavailable> {
        // SAFETY: loading runs the library's initialisers; the path is the
        // pinned runtime the app ships (an absolute path, never a name).
        let library = unsafe { libloading::Library::new(path) }
            .map_err(|error| Unavailable::Broken(error.to_string()))?;
        let version = {
            // SAFETY: `OrtGetApiBase` has this signature in every release.
            let get_base: libloading::Symbol<
                unsafe extern "C" fn() -> *const ort::sys::OrtApiBase,
            > = unsafe { library.get(b"OrtGetApiBase") }
                .map_err(|_| Unavailable::Broken("no OrtGetApiBase".to_string()))?;
            let base = unsafe { get_base() };
            if base.is_null() {
                return Err(Unavailable::Broken(
                    "OrtGetApiBase returned null".to_string(),
                ));
            }
            // SAFETY: a non-null base's version string is a static,
            // NUL-terminated string the library owns.
            let text = unsafe { ((*base).GetVersionString)() };
            if text.is_null() {
                return Err(Unavailable::Broken("no version string".to_string()));
            }
            unsafe { CStr::from_ptr(text) }
                .to_str()
                .map_err(|_| Unavailable::Broken("a malformed version string".to_string()))?
                .to_string()
        };
        if super::version_matches(&version, PINNED_VERSION) {
            let _ = VERSION_HANDLE.set(library);
        }
        Ok(version)
    }

    /// Check the version, then load `path` into `ort` and build the one
    /// environment. A mismatched library is never handed to `ort`.
    pub(super) fn load(path: &Path) -> Result<Runtime, Unavailable> {
        if !path.is_file() {
            return Err(Unavailable::Missing);
        }
        let version = library_version(path)?;
        super::accept_version(&version)?;
        // `init_from` first: it loads this library. Anything that touches
        // ONNX Runtime before it (even `GlobalThreadPoolOptions::default()`)
        // makes `ort` load a library by name, which we never allow.
        let builder =
            ort::init_from(path).map_err(|error| Unavailable::Broken(error.to_string()))?;
        let threads = GlobalThreadPoolOptions::default()
            .with_intra_threads(INTRA_THREADS)
            .and_then(|options| options.with_inter_threads(1))
            .map_err(|error| Unavailable::Broken(error.to_string()))?;
        let environment = builder
            .with_name("videorc")
            .with_telemetry(false)
            .with_global_thread_pool(threads)
            .build()
            .map_err(|error| Unavailable::Broken(error.to_string()))?;
        // Without it a downloaded model still runs, and holds more memory.
        #[cfg(target_os = "linux")]
        let own_pages = crate::ml_pages::register(&environment)
            .inspect_err(|why| tracing::warn!(%why, "ONNX Runtime kept its own allocator"))
            .is_ok();
        Ok(Runtime {
            version,
            environment,
            #[cfg(target_os = "linux")]
            own_pages,
            sessions: Mutex::new(HashMap::new()),
        })
    }

    /// Whether a library is where [`runtime`] would load it from, without
    /// loading it.
    #[cfg(target_os = "linux")]
    pub fn present() -> bool {
        static PRESENT: OnceLock<bool> = OnceLock::new();
        *PRESENT.get_or_init(|| {
            let named = std::env::var(super::ONNXRUNTIME_PATH_ENV).ok();
            super::library_path(named.as_deref(), None, super::dev_copy().as_deref())
                .is_ok_and(|path| path.is_file())
        })
    }

    impl Runtime {
        /// A session for a model file from the store (plan 278 F3b), owned by
        /// its one user. It has `threads` threads of its own, the caller's
        /// included, instead of the shared pool: they start with the calling
        /// thread's priority and sleep between runs. Its memory is
        /// `ml_pages`'s: the user calls `ml_pages::release` after a run, and
        /// `ml_pages::trim` after loading or dropping the session.
        #[cfg(target_os = "linux")]
        pub fn file_session(&self, model: &Path, threads: usize) -> Result<Session, String> {
            // The error may name the path: it goes no further.
            const FAILED: &str = "the model would not load";
            let cpu = ort::ep::CPU::default().with_arena_allocator(false).build();
            let mut builder = Session::builder(&self.environment)
                .map_err(|_| FAILED)?
                .with_independent_thread_pool()
                .map_err(|_| FAILED)?
                .with_intra_threads(threads)
                .map_err(|_| FAILED)?
                .with_inter_threads(1)
                .map_err(|_| FAILED)?
                .with_intra_op_spinning(false)
                .map_err(|_| FAILED)?
                .with_memory_pattern(false)
                .map_err(|_| FAILED)?
                .with_execution_providers([cpu])
                .map_err(|_| FAILED)?;
            if self.own_pages {
                builder = builder.with_env_allocators().map_err(|_| FAILED)?;
            }
            Ok(builder.commit_from_file(model).map_err(|_| FAILED)?)
        }

        pub fn version(&self) -> &str {
            &self.version
        }

        /// The session for a model the app carries (`name` names it), built
        /// once and shared. Call it on a worker: the first build reads and
        /// optimises the model. Models from F3b's store get a file twin with
        /// their first user (plan 274 S5's OCR).
        pub fn bundled_session(
            &self,
            name: &'static str,
            model: &'static [u8],
        ) -> Result<Arc<Mutex<Session>>, String> {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(session) = sessions.get(name) {
                return Ok(Arc::clone(session));
            }
            let session = Session::builder(&self.environment)
                .and_then(|mut builder| builder.commit_from_memory(model))
                .map_err(|error| format!("the model would not load: {error}"))?;
            let session = Arc::new(Mutex::new(session));
            sessions.insert(name, Arc::clone(&session));
            Ok(session)
        }

        /// Run the identity model on [`super::IDENTITY_INPUT`] and return its
        /// output.
        pub fn run_identity(&self) -> Result<Vec<f32>, String> {
            let session = self.bundled_session("identity", super::IDENTITY_MODEL)?;
            let mut session = session
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let input =
                ort::value::Tensor::from_array(([1_usize, 4], super::IDENTITY_INPUT.to_vec()))
                    .map_err(|error| error.to_string())?;
            let outputs = session
                .run(ort::inputs!["x" => input])
                .map_err(|error| error.to_string())?;
            let (_, values) = outputs["y"]
                .try_extract_tensor::<f32>()
                .map_err(|error| error.to_string())?;
            Ok(values.to_vec())
        }
    }
}

/// `test.mlRuntime.probe` (debug builds with the smoke switch only): load
/// the runtime and run the identity model, answering its version and output,
/// or why it can't.
pub async fn probe() -> crate::protocol::MlRuntimeProbeResult {
    use crate::protocol::MlRuntimeProbeResult;
    #[cfg(target_os = "macos")]
    {
        let unavailable = Unavailable::NotOnThisPlatform;
        MlRuntimeProbeResult {
            unavailable: Some(unavailable.code().to_string()),
            reason: Some(unavailable.reason()),
            ..MlRuntimeProbeResult::default()
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let probed = tokio::task::spawn_blocking(|| {
            let runtime = runtime()?;
            let output = runtime.run_identity().map_err(Unavailable::Broken)?;
            Ok::<_, Unavailable>((runtime.version().to_string(), output))
        })
        .await
        .unwrap_or_else(|_| Err(Unavailable::Broken("the probe panicked".to_string())));
        match probed {
            Ok((version, output)) => MlRuntimeProbeResult {
                version: Some(version),
                input: IDENTITY_INPUT.to_vec(),
                output,
                ..MlRuntimeProbeResult::default()
            },
            Err(unavailable) => MlRuntimeProbeResult {
                unavailable: Some(unavailable.code().to_string()),
                reason: Some(unavailable.reason()),
                ..MlRuntimeProbeResult::default()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_library_is_only_ever_an_absolute_path() {
        // A bare name or a relative path would let the system's search path
        // (System32, /usr/lib) pick a copy: refused, never resolved.
        assert_eq!(
            library_path(Some("libonnxruntime.so.1"), None, None),
            Err(Unavailable::NotAbsolute)
        );
        assert_eq!(
            library_path(Some("lib/onnxruntime.dll"), None, None),
            Err(Unavailable::NotAbsolute)
        );
        let absolute = std::env::temp_dir().join(LIBRARY_FILE);
        assert_eq!(
            library_path(Some(absolute.to_str().unwrap()), None, None),
            Ok(absolute)
        );
    }

    #[test]
    fn with_nothing_named_a_system_copy_is_never_loaded() {
        // A library in a system folder, and nothing named: no path at all,
        // so nothing is loaded by name.
        let system =
            std::env::temp_dir().join(format!("videorc-ort-system-{}", std::process::id()));
        std::fs::create_dir_all(&system).unwrap();
        std::fs::write(system.join(LIBRARY_FILE), b"not a library").unwrap();
        let elsewhere =
            std::env::temp_dir().join(format!("videorc-ort-exe-{}", std::process::id()));
        std::fs::create_dir_all(&elsewhere).unwrap();
        assert_eq!(
            library_path(None, Some(&elsewhere), None),
            Err(Unavailable::NotBundled)
        );
        assert_eq!(library_path(None, None, None), Err(Unavailable::NotBundled));
        // Windows takes the copy beside the backend; other platforms never
        // look beside the executable.
        let beside = library_path(None, Some(&system), None);
        if cfg!(target_os = "windows") {
            assert_eq!(beside, Ok(system.join(LIBRARY_FILE)));
        } else {
            assert_eq!(beside, Err(Unavailable::NotBundled));
        }
        let _ = std::fs::remove_dir_all(system);
        let _ = std::fs::remove_dir_all(elsewhere);
    }

    #[test]
    fn only_the_pinned_major_and_minor_match() {
        assert!(version_matches("1.31.1", "1.31.1"));
        assert!(version_matches("1.31.0", "1.31.1"));
        assert!(!version_matches("1.30.1", "1.31.1"));
        assert!(!version_matches("1.32.0", "1.31.1"));
        assert!(!version_matches("2.31.1", "1.31.1"));
        assert!(!version_matches("", "1.31.1"));
        assert!(!version_matches("one.two", "1.31.1"));
    }

    #[test]
    fn another_release_is_refused_with_its_version() {
        assert_eq!(accept_version(PINNED_VERSION), Ok(()));
        assert_eq!(
            accept_version("1.30.1"),
            Err(Unavailable::Mismatch {
                found: "1.30.1".to_string()
            })
        );
    }

    #[test]
    fn reasons_name_the_fix_and_never_a_path() {
        let broken = Unavailable::Broken("failed to load from `/opt/x/lib.so`".to_string());
        assert!(!broken.reason().contains('/'));
        let mismatch = Unavailable::Mismatch {
            found: "1.30.1".to_string(),
        };
        assert!(mismatch.reason().contains("1.30.1"));
        assert!(mismatch.reason().contains(PINNED_VERSION));
        assert_eq!(mismatch.code(), "mismatch");
    }

    #[cfg(not(target_os = "macos"))]
    mod loaded {
        use super::super::*;

        /// Set by the Windows and Linux CI jobs after `pnpm onnxruntime:fetch`:
        /// the runtime must load there, so a missing one fails instead of
        /// skipping.
        const REQUIRE_ENV: &str = "VIDEORC_REQUIRE_ONNXRUNTIME";

        fn required() -> bool {
            std::env::var(REQUIRE_ENV).is_ok_and(|value| value == "1")
        }

        #[test]
        fn a_missing_library_is_unavailable_not_fatal() {
            let missing = std::env::temp_dir()
                .join(format!("videorc-ort-missing-{}", std::process::id()))
                .join(LIBRARY_FILE);
            assert_eq!(
                super::super::loaded::load(&missing).map(|_| ()),
                Err(Unavailable::Missing)
            );
        }

        #[test]
        fn a_file_that_is_not_the_runtime_is_broken_not_fatal() {
            let dir = std::env::temp_dir().join(format!("videorc-ort-junk-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let junk = dir.join(LIBRARY_FILE);
            std::fs::write(&junk, b"not a library").unwrap();
            let loaded = super::super::loaded::library_version(&junk);
            assert!(matches!(loaded, Err(Unavailable::Broken(_))), "{loaded:?}");
            let _ = std::fs::remove_dir_all(dir);
        }

        /// The CI jobs' identity check: the bundled runtime loads, reports
        /// the pinned version, and runs the committed identity model to its
        /// input.
        #[test]
        fn the_bundled_runtime_runs_the_identity_model() {
            let runtime = match runtime() {
                Ok(runtime) => runtime,
                Err(unavailable) if !required() => {
                    eprintln!(
                        "skipped: no ONNX Runtime ({}); run `pnpm onnxruntime:fetch` or set {REQUIRE_ENV}=1 to require it",
                        unavailable.code()
                    );
                    return;
                }
                Err(unavailable) => {
                    panic!("the bundled ONNX Runtime did not load: {unavailable:?}")
                }
            };
            assert!(version_matches(runtime.version(), PINNED_VERSION));
            assert_eq!(
                runtime.run_identity().expect("ran"),
                IDENTITY_INPUT.to_vec()
            );
        }
    }
}
