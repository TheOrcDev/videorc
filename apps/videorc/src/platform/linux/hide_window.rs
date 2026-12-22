//! Hides one of this process's windows from screen capture on KDE Plasma and
//! Hyprland: the IO under `desktop::linux::capture_exclusion`, whose
//! module text says how each desktop does it and what counts as hidden.
//!
//! Each hidden window has one thread of its own ("videorc-hide"), which may
//! wait on the desktop. Nothing here waits on the UI thread. Dropping
//! [`HiddenWindow`] ends the thread, and it takes back what it put on the
//! desktop. Hyprland's sockets are spoken directly; the user's config files
//! are never read or written.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ashpd::zbus;
use tokio::sync::watch;
use videorc_app_core::desktop::linux::capture_exclusion::{
    Desktop, Exclusion, InItsPlace, OwnWindow, Said, Wake, hyprland, kwin, run,
};

use super::bus::Bus;

/// How long the desktop may take to answer one request.
const ANSWER: Duration = Duration::from_secs(1);
/// Between looks while waiting for the desktop.
const POLL: Duration = Duration::from_millis(5);

/// One at a time: a window opened again right after it closed waits until the
/// last one's rule or script is gone, or that clean-up would take the new one.
static TURN: Mutex<()> = Mutex::new(());

/// The app quits: nothing here may take long any more.
static QUITTING: AtomicBool = AtomicBool::new(false);

/// How long a window that closed before the desktop had it may still come up.
/// Its first frame is on the way then, and what covers it has to stay.
fn still_coming() -> Duration {
    Duration::from_millis(if QUITTING.load(Ordering::Relaxed) {
        100
    } else {
        500
    })
}

/// A window being kept out of capture. Dropping it stops that and cleans up.
pub struct HiddenWindow {
    state: watch::Receiver<Exclusion>,
    wakes: Sender<Wake>,
    /// Told to stop, for a thread that is still getting ready.
    stopped: Arc<AtomicBool>,
}

impl Drop for HiddenWindow {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = self.wakes.send(Wake::Stop);
    }
}

impl HiddenWindow {
    /// Starts getting ready for `window`, before it opens. Follow
    /// [`HiddenWindow::state`]: it can open at [`Exclusion::Ready`], and no
    /// later than [`Exclusion::Exposed`].
    pub fn prepare(window: OwnWindow) -> Self {
        let (state, receiver) = watch::channel(Exclusion::Preparing);
        let (wakes, wake) = channel();
        let own_wakes = wakes.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let spawned = std::thread::Builder::new()
            .name("videorc-hide".into())
            .spawn({
                let state = state.clone();
                let stopped = stopped.clone();
                move || {
                    let _turn = TURN.lock().unwrap_or_else(|lost| lost.into_inner());
                    if stopped.load(Ordering::Relaxed) {
                        return;
                    }
                    let say = |now: Exclusion, reason: Option<&str>| {
                        let why = reason.map_or(String::new(), |reason| format!(": {reason}"));
                        eprintln!("[videorc-hide] {}: {now:?}{why}", window.title);
                        state.send_replace(now);
                    };
                    match desktop(&window, own_wakes, stopped) {
                        Ok(mut desktop) => run(desktop.as_mut(), &wake, say),
                        Err(reason) => say(Exclusion::Exposed, Some(&reason)),
                    }
                }
            });
        if spawned.is_err() {
            state.send_replace(Exclusion::Exposed);
        }
        drop(state);
        Self {
            state: receiver,
            wakes,
            stopped,
        }
    }

    pub fn state(&self) -> watch::Receiver<Exclusion> {
        self.state.clone()
    }
}

/// The app quits: stops, and blocks until the desktop is as it was, also for
/// a window that closed just before.
pub fn finish(hiding: Option<HiddenWindow>) {
    QUITTING.store(true, Ordering::Relaxed);
    drop(hiding);
    // One that hasn't had its turn yet sees that it was stopped.
    drop(TURN.lock());
}

/// The desktop this session runs on, if it is one that can.
fn desktop(
    window: &OwnWindow,
    wakes: Sender<Wake>,
    stopped: Arc<AtomicBool>,
) -> Result<Box<dyn Desktop>, String> {
    if !super::wayland() {
        return Err("this session isn't Wayland".to_string());
    }
    if let Some(folder) = hyprland_folder(|name| std::env::var_os(name).map(PathBuf::from)) {
        return Ok(Box::new(Hyprland::new(folder, window.clone(), wakes)));
    }
    Ok(Box::new(KWin::new(window.clone(), wakes, stopped)?))
}

/// The running Hyprland's socket folder.
fn hyprland_folder(env: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    let folder = env("XDG_RUNTIME_DIR")?
        .join("hypr")
        .join(env("HYPRLAND_INSTANCE_SIGNATURE")?);
    folder.join(".socket.sock").exists().then_some(folder)
}

/// One request to Hyprland, which answers and hangs up.
fn ask(folder: &Path, request: &str) -> Result<String, String> {
    let failed = |error: std::io::Error| format!("Hyprland didn't answer: {error}");
    let mut stream = UnixStream::connect(folder.join(".socket.sock")).map_err(failed)?;
    stream.set_read_timeout(Some(ANSWER)).map_err(failed)?;
    stream.set_write_timeout(Some(ANSWER)).map_err(failed)?;
    stream.write_all(request.as_bytes()).map_err(failed)?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).map_err(failed)?;
    Ok(answer)
}

struct Hyprland {
    folder: PathBuf,
    window: OwnWindow,
    wakes: Sender<Wake>,
    dialect: Option<hyprland::Dialect>,
    /// The rule for the first frames is in place.
    rule: bool,
    /// The window may open, or has.
    ready: bool,
    /// Our end of the event socket; closing it ends its thread.
    events: Option<UnixStream>,
}

impl Hyprland {
    fn new(folder: PathBuf, window: OwnWindow, wakes: Sender<Wake>) -> Self {
        Self {
            folder,
            window,
            wakes,
            dialect: None,
            rule: false,
            ready: false,
            events: None,
        }
    }

    fn dialect(&self) -> Result<hyprland::Dialect, String> {
        self.dialect
            .ok_or_else(|| "Hyprland isn't ready".to_string())
    }

    fn address(&self) -> Result<Option<String>, String> {
        hyprland::address(&ask(&self.folder, hyprland::CLIENTS)?, &self.window)
    }

    /// Follows the event socket on a thread, for config reloads.
    fn follow_events(&mut self) -> Result<(), String> {
        let failed = |error: std::io::Error| format!("no events from Hyprland: {error}");
        let stream = UnixStream::connect(self.folder.join(".socket2.sock")).map_err(failed)?;
        self.events = Some(stream.try_clone().map_err(failed)?);
        let wakes = self.wakes.clone();
        std::thread::Builder::new()
            .name("videorc-hide-ev".into())
            .spawn(move || {
                let mut lines = BufReader::new(stream);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    // Titles come by here too: never kept, never logged.
                    match lines.read_until(b'\n', &mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) if hyprland::is_reload(&String::from_utf8_lossy(&line)) => {
                            if wakes.send(Wake::Reloaded).is_err() {
                                break;
                            }
                        }
                        Ok(_) => {}
                    }
                }
                // The desktop went away, or this is the clean-up.
                let _ = wakes.send(Wake::Check);
            })
            .map(|_| ())
            .map_err(failed)
    }

    fn take_rule_back(&mut self) -> Result<(), String> {
        if self.rule {
            for request in hyprland::rule_off(self.dialect()?, &self.window) {
                hyprland::accepted(&ask(&self.folder, &request)?)?;
            }
            // Only now: a refusal is tried again.
            self.rule = false;
        }
        Ok(())
    }
}

impl Desktop for Hyprland {
    fn in_its_place(&self) -> InItsPlace {
        InItsPlace::BlackBox
    }

    fn prepare(&mut self) -> Result<(), String> {
        let version = ask(&self.folder, hyprland::VERSION)?;
        let probe = ask(&self.folder, hyprland::LUA_PROBE)?;
        let dialect = hyprland::dialect(&version, &probe)?;
        self.dialect = Some(dialect);
        self.follow_events()?;
        self.rule = true;
        for request in hyprland::rule_on(dialect, &self.window) {
            hyprland::accepted(&ask(&self.folder, &request)?)?;
        }
        // The last one, just closed, would pass for the one to come. One that
        // stays is this one, opened without waiting any longer.
        let started = Instant::now();
        while self.address()?.is_some() && started.elapsed() < still_coming() {
            std::thread::sleep(POLL);
        }
        self.ready = true;
        Ok(())
    }

    fn hide(&mut self) -> Result<(), String> {
        let dialect = self.dialect()?;
        let address = self
            .address()?
            .ok_or("Notes isn't among Hyprland's windows")?;
        for request in hyprland::hide(dialect, &address) {
            hyprland::accepted(&ask(&self.folder, &request)?)?;
        }
        // The window has it now: no rule is left for another window to meet.
        self.take_rule_back()
    }

    fn check(&mut self) -> Result<Said, String> {
        let dialect = self.dialect()?;
        let Some(address) = self.address()? else {
            return Ok(Said::NotOpen);
        };
        let [mask, still] = hyprland::check(dialect, &address);
        hyprland::said(
            dialect,
            &[ask(&self.folder, &mask)?, ask(&self.folder, &still)?],
        )
    }

    fn clean_up(&mut self) {
        // Closed before it was hidden itself: only the rule covers it.
        let started = Instant::now();
        while self.ready && self.rule && started.elapsed() < still_coming() {
            if self.hide().is_err() {
                std::thread::sleep(POLL);
            }
        }
        if let Err(reason) = self.take_rule_back() {
            eprintln!("[videorc-hide] the rule may stay until Hyprland reloads: {reason}");
        }
        if let Some(events) = self.events.take() {
            let _ = events.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// What KWin's script said last, and when.
#[derive(Default)]
struct Heard {
    report: Option<(kwin::Report, Instant)>,
    /// The window came up: the script has covered it.
    came: bool,
}

/// The object KWin's script calls. Only KWin itself is listened to.
struct Listener {
    kwin: zbus::names::OwnedUniqueName,
    heard: Arc<Mutex<Heard>>,
    wakes: Sender<Wake>,
}

#[zbus::interface(name = "dev.theorcdev.videorc.WindowHiding", crate = "ashpd::zbus")]
impl Listener {
    fn report(&self, payload: String, #[zbus(header)] header: zbus::message::Header<'_>) {
        if header.sender() != Some(&self.kwin) {
            return;
        }
        let Ok(report) = kwin::report(&payload) else {
            return;
        };
        let mut heard = self.heard.lock().unwrap_or_else(|lost| lost.into_inner());
        let changed = heard.report.as_ref().map(|(before, _)| before) != Some(&report);
        heard.came |= report.window.is_some();
        heard.report = Some((report, Instant::now()));
        drop(heard);
        if changed {
            let _ = self.wakes.send(Wake::Check);
        }
    }
}

/// Silent for this long, the script is gone.
const SILENCE: Duration = Duration::from_millis(3 * kwin::HEARTBEAT_MS as u64);
/// Names to try: KWin numbers scripts by how many there are, so after one is
/// unloaded a new one can get a taken number and never run. The next one up
/// has a free number.
const ATTEMPTS: u32 = 4;
/// Counts the names this process gave its scripts.
static NAMES: AtomicU32 = AtomicU32::new(0);

struct KWin {
    bus: Bus,
    window: OwnWindow,
    wakes: Sender<Wake>,
    stopped: Arc<AtomicBool>,
    heard: Arc<Mutex<Heard>>,
    /// The scripts in KWin that are ours.
    plugins: Vec<String>,
    /// The window may open, or has.
    ready: bool,
}

impl KWin {
    fn new(
        window: OwnWindow,
        wakes: Sender<Wake>,
        stopped: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        Ok(Self {
            bus: Bus::new()?,
            window,
            wakes,
            stopped,
            heard: Arc::default(),
            plugins: Vec::new(),
            ready: false,
        })
    }

    fn call<B, R>(
        &self,
        path: String,
        interface: &'static str,
        method: &'static str,
        body: B,
    ) -> Result<R, String>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType + Send + Sync + 'static,
        R: for<'a> zbus::zvariant::DynamicDeserialize<'a> + Send + 'static,
    {
        let connection = self.bus.connection();
        self.bus.call(ANSWER, async move {
            let said = |error: zbus::Error| format!("KWin ({method}): {error}");
            let connection = connection.await?;
            let reply = connection
                .call_method(Some(kwin::SERVICE), path, Some(interface), method, &body)
                .await
                .map_err(said)?;
            reply.body().deserialize::<R>().map_err(said)
        })
    }

    /// Puts the listener on the bus, for the KWin that runs now. Answers the
    /// name the script calls.
    fn listen(&self) -> Result<String, String> {
        let connection = self.bus.connection();
        let (heard, wakes) = (self.heard.clone(), self.wakes.clone());
        self.bus.call(ANSWER, async move {
            let connection = connection.await?;
            let service =
                zbus::names::BusName::try_from(kwin::SERVICE).map_err(|error| error.to_string())?;
            let kwin = zbus::fdo::DBusProxy::new(&connection)
                .await
                .map_err(|error| error.to_string())?
                .get_name_owner(service)
                .await
                .map_err(|_| "this desktop can't hide a window from screen capture".to_string())?;
            let own = connection
                .unique_name()
                .ok_or("no name on the session bus")?;
            let server = connection.object_server();
            let _ = server.remove::<Listener, _>(kwin::REPORT_PATH).await;
            server
                .at(kwin::REPORT_PATH, Listener { kwin, heard, wakes })
                .await
                .map_err(|error| error.to_string())?;
            Ok(own.to_string())
        })
    }

    fn last_report(&self) -> Option<kwin::Report> {
        let heard = self.heard.lock().unwrap_or_else(|lost| lost.into_inner());
        heard
            .report
            .as_ref()
            .filter(|(_, when)| when.elapsed() < SILENCE)
            .map(|(report, _)| report.clone())
    }

    fn came(&self) -> bool {
        self.heard
            .lock()
            .unwrap_or_else(|lost| lost.into_inner())
            .came
    }

    /// Loads the script and waits for its first word.
    fn load(&mut self, reply_to: &str) -> Result<(), String> {
        self.heard
            .lock()
            .unwrap_or_else(|lost| lost.into_inner())
            .report = None;
        for _ in 0..ATTEMPTS {
            if self.stopped.load(Ordering::Relaxed) {
                return Err("closed before it was ready".to_string());
            }
            let number = NAMES.fetch_add(1, Ordering::Relaxed) + 1;
            let plugin = kwin::plugin(&self.window, number);
            let file = ScriptFile::write(&plugin, &kwin::script(&self.window, reply_to, &plugin))?;
            // Left from a run that had this process number.
            let _: Result<bool, _> = self.unload(&plugin);
            let id: i32 = self.call(
                kwin::SCRIPTING_PATH.into(),
                kwin::SCRIPTING,
                "loadScript",
                (file.path()?, plugin.clone()),
            )?;
            if id < 0 {
                continue;
            }
            self.plugins.push(plugin);
            // Answers once the script has run; KWin has read the file then.
            let path = format!("{}/Script{id}", kwin::SCRIPTING_PATH);
            self.call::<_, ()>(path, kwin::SCRIPT, "run", ())?;
            let until = Instant::now() + Duration::from_millis(300);
            while Instant::now() < until {
                if self.last_report().is_some() {
                    // Those that never ran can't take themselves out.
                    let runs = self.plugins.pop();
                    self.unload_all();
                    self.plugins.extend(runs);
                    return Ok(());
                }
                std::thread::sleep(POLL);
            }
        }
        Err("KWin didn't run Videorc's script".to_string())
    }

    fn unload(&self, plugin: &str) -> Result<bool, String> {
        self.call(
            kwin::SCRIPTING_PATH.into(),
            kwin::SCRIPTING,
            "unloadScript",
            (plugin.to_string(),),
        )
    }

    fn unload_all(&mut self) {
        for plugin in std::mem::take(&mut self.plugins) {
            if let Err(reason) = self.unload(&plugin) {
                eprintln!("[videorc-hide] {plugin} may stay in KWin until Videorc quits: {reason}");
            }
        }
    }
}

impl Desktop for KWin {
    fn in_its_place(&self) -> InItsPlace {
        InItsPlace::Nothing
    }

    fn prepare(&mut self) -> Result<(), String> {
        let name = self.listen()?;
        self.load(&name)?;
        if self.last_report().and_then(|report| report.supported) == Some(false) {
            return Err(
                "this KWin can't hide a window from screen capture (Plasma 6.6 can)".into(),
            );
        }
        // The last one, just closed, isn't the one to come (see Hyprland's).
        let listed = |report: Option<kwin::Report>| report.is_some_and(|it| it.window.is_some());
        let started = Instant::now();
        while listed(self.last_report()) && started.elapsed() < still_coming() {
            std::thread::sleep(POLL);
        }
        if let Ok(mut heard) = self.heard.lock() {
            heard.came = listed(heard.report.clone().map(|(report, _)| report));
        }
        self.ready = true;
        Ok(())
    }

    /// The script hid the window as it opened. Only a script that went silent
    /// needs anything: a new one.
    fn hide(&mut self) -> Result<(), String> {
        if self.last_report().is_none() {
            self.unload_all();
            let name = self.listen()?;
            self.load(&name)?;
        }
        Ok(())
    }

    fn check(&mut self) -> Result<Said, String> {
        let report = self.last_report().ok_or("KWin's script went silent")?;
        if report.supported == Some(false) {
            return Err(
                "this KWin can't hide a window from screen capture (Plasma 6.6 can)".into(),
            );
        }
        let Some(id) = report.window else {
            return Ok(Said::NotOpen);
        };
        if !report.hidden {
            return Ok(Said::Shown);
        }
        // Plasma 6.7 and later name it here too, and have to agree.
        let info: std::collections::HashMap<String, zbus::zvariant::OwnedValue> =
            self.call("/KWin".into(), kwin::SERVICE, "getWindowInfo", (id,))?;
        if info.is_empty() {
            return Ok(Said::NotOpen);
        }
        match info.get("excludeFromCapture").map(bool::try_from) {
            Some(Ok(true)) | None => Ok(Said::Hidden),
            Some(_) => Ok(Said::Shown),
        }
    }

    fn clean_up(&mut self) {
        // Closed before KWin had it: the script still has to cover it.
        let started = Instant::now();
        while self.ready && !self.came() && started.elapsed() < still_coming() {
            std::thread::sleep(POLL);
        }
        self.unload_all();
    }
}

/// The script on disk for as long as KWin reads it. Only this user can read
/// or write it.
struct ScriptFile(PathBuf);

impl ScriptFile {
    fn write(name: &str, text: &str) -> Result<Self, String> {
        use std::os::unix::fs::OpenOptionsExt;
        let folder = std::env::var_os("XDG_RUNTIME_DIR").ok_or("no XDG_RUNTIME_DIR")?;
        let path = PathBuf::from(folder).join(format!("{name}.js"));
        let _ = std::fs::remove_file(&path);
        let failed = |error: std::io::Error| format!("the KWin script can't be written: {error}");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .map_err(failed)?;
        Ok(Self(path))
    }

    fn path(&self) -> Result<String, String> {
        Ok(self
            .0
            .to_str()
            .ok_or("the runtime folder has no plain name")?
            .to_string())
    }
}

impl Drop for ScriptFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
