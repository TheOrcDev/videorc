//! Keeping one of Videorc's own windows (Notes) out of screen capture on the
//! two Linux desktops that let an app ask: KDE Plasma 6.6 and later, and
//! Hyprland 0.52 and later. No Wayland protocol does it yet
//! (wayland-protocols !450 and !554 are open), so each has its own way:
//!
//! - **KWin** runs a small script (`org.kde.kwin.Scripting`) that sets the
//!   window's `excludeFromCapture`. The window is missing from the picture,
//!   and what is behind it shows. The script also reports the property as
//!   KWin has it: Plasma 6.6's `getWindowInfo` doesn't name it yet (6.7's
//!   does), so the script's word is the check everywhere, and `getWindowInfo`
//!   has to agree where it can.
//! - **Hyprland** takes `no_screen_share` over its own socket and draws a
//!   black box in the window's place. A rule put there before the window opens
//!   covers its first frames; then the property goes on the window itself,
//!   which a config reload leaves alone, and the rule is switched off again.
//!   `no_anim` goes with it and counts as much: the fade of a closing window is
//!   a picture of it that some versions draw without the box, and the box can
//!   miss an edge of a window that is still growing.
//!   Hyprland 0.50 has the property and no way to read it back, and 0.51 can't
//!   take one rule away without taking every rule for the same window, so
//!   neither counts.
//!
//! The window counts as hidden only while the desktop says it is
//! ([`Exclusion::Hidden`]). [`run`] is the whole life of one window: get
//! ready, let it open, hide it, check, keep checking, and take everything back
//! at the end. It blocks, so it runs on a thread of its own; the IO is the
//! app's (`platform/linux/hide_window.rs`), behind [`Desktop`].

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// The window to hide: this process's, by app id and title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnWindow {
    pub pid: u32,
    pub app_id: String,
    pub title: String,
}

/// What a capture shows where the window is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InItsPlace {
    /// What is behind it (KWin).
    Nothing,
    /// A black box (Hyprland).
    BlackBox,
}

/// Where the window stands with the desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exclusion {
    /// Asking the desktop; the window isn't open yet.
    Preparing,
    /// Ready: the window can open now.
    Ready,
    /// The desktop said the window is out of capture.
    Hidden(InItsPlace),
    /// It can show in a recording.
    Exposed,
}

/// What the desktop says about the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    NotOpen,
    Hidden,
    Shown,
}

/// What wakes [`run`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    /// Something about windows changed: check now.
    Check,
    /// The desktop read its config again: what was set may be gone.
    Reloaded,
    /// The window closed, or the app quits.
    Stop,
}

/// One desktop's way to hide the window.
pub trait Desktop {
    fn in_its_place(&self) -> InItsPlace;
    /// Before the window opens. An error means this desktop can't hide it.
    fn prepare(&mut self) -> Result<(), String>;
    /// Hides the open window itself: once when it is first seen, whatever
    /// already covers its first frames, and again after a reload.
    fn hide(&mut self) -> Result<(), String>;
    /// Asks the desktop. An error counts as shown.
    fn check(&mut self) -> Result<Said, String>;
    /// Takes back what [`Desktop::prepare`] put there.
    fn clean_up(&mut self);
}

/// How long the window may take to open and be hidden before the red note
/// says so. It keeps trying after that.
pub const SETTLE: Duration = Duration::from_secs(2);
/// Between checks until the window is hidden the first time.
pub const FIRST_CHECKS: Duration = Duration::from_millis(20);
/// Between checks from then on, for a change nobody announced.
pub const LATER_CHECKS: Duration = Duration::from_secs(2);

/// The whole life of one window. `say` hears every change; it returns when
/// told to [`Wake::Stop`] or when nobody can tell it anything any more.
pub fn run(
    desktop: &mut dyn Desktop,
    wakes: &Receiver<Wake>,
    mut say: impl FnMut(Exclusion, Option<&str>),
) {
    if let Err(reason) = desktop.prepare() {
        desktop.clean_up();
        say(Exclusion::Exposed, Some(&reason));
        return;
    }
    say(Exclusion::Ready, None);
    let started = Instant::now();
    let hidden = Exclusion::Hidden(desktop.in_its_place());
    let mut said = Exclusion::Ready;
    // Hidden once: a later "shown" without a reload is the streamer's own
    // choice in the desktop's menu. It is said, not fought.
    let mut was_hidden = false;
    let mut hide_now = true;
    loop {
        let settling = !was_hidden && started.elapsed() < SETTLE;
        let mut answer = desktop.check();
        let open = matches!(answer, Ok(Said::Hidden | Said::Shown));
        // Lost: the red note first, then the repair.
        let lost = said == hidden && answer != Ok(Said::Hidden);
        if lost {
            said = Exclusion::Exposed;
            say(said, answer.as_ref().err().map(String::as_str));
        }
        // What answered for it is gone (KWin's script): one new try.
        let silent = lost && answer.is_err();
        if silent || open && (hide_now || (!was_hidden && answer == Ok(Said::Shown))) {
            let done = desktop.hide();
            // Refused: what covers its first frames isn't enough. Again next time.
            hide_now = done.is_err() && !silent;
            answer = done.and_then(|()| desktop.check());
        }
        let (now, reason) = match &answer {
            Ok(Said::Hidden) => (hidden, None),
            // Not open yet, or being hidden: nothing is claimed either way.
            _ if settling => (said, None),
            Ok(_) => (Exclusion::Exposed, None),
            Err(reason) => (Exclusion::Exposed, Some(reason.as_str())),
        };
        was_hidden |= now == hidden;
        if now != said {
            said = now;
            say(said, reason);
        }
        let wait = if settling && !was_hidden {
            FIRST_CHECKS
        } else {
            LATER_CHECKS
        };
        match wakes.recv_timeout(wait) {
            Ok(Wake::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Wake::Reloaded) => hide_now = true,
            Ok(Wake::Check) | Err(RecvTimeoutError::Timeout) => {}
        }
    }
    desktop.clean_up();
}

/// A regular expression that matches exactly `text` (RE2 and std::regex).
fn exactly(text: &str) -> String {
    let mut pattern = String::from("^");
    for character in text.chars() {
        if !character.is_alphanumeric() && !" -_".contains(character) {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern.push('$');
    pattern
}

/// Hyprland, over its request socket (`.socket.sock`).
pub mod hyprland {
    use super::{OwnWindow, Said, exactly};

    /// How this Hyprland takes a rule. It depends on the version, and from
    /// 0.55 to 0.56 also on which kind of config the streamer has.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Dialect {
        /// `eval`, with a Lua config (0.55 and later; all of 0.57).
        Lua,
        /// `keyword windowrule[name]:…` (0.53 to 0.56 with a classic config).
        Named,
        /// `keyword windowrule noscreenshare, …` (0.52).
        Old,
    }

    /// Asks whether Lua is there without doing anything.
    pub const LUA_PROBE: &str = "eval return true";
    pub const VERSION: &str = "j/version";
    pub const CLIENTS: &str = "j/clients";
    const OK: &str = "ok";

    /// `version` answers [`VERSION`], `probe` answers [`LUA_PROBE`].
    pub fn dialect(version: &str, probe: &str) -> Result<Dialect, String> {
        if probe.trim() == OK {
            return Ok(Dialect::Lua);
        }
        let said: serde_json::Value =
            serde_json::from_str(version).map_err(|_| "Hyprland didn't say its version")?;
        let text = ["version", "tag"]
            .iter()
            .filter_map(|key| said.get(*key)?.as_str())
            .find(|text| text.contains('.'))
            .ok_or("Hyprland didn't say its version")?;
        let mut numbers = text
            .trim_start_matches('v')
            .split(['.', '-'])
            .map(str::parse::<u32>);
        match (numbers.next(), numbers.next()) {
            (Some(Ok(0)), Some(Ok(52))) => Ok(Dialect::Old),
            (Some(Ok(0)), Some(Ok(53..=56))) => Ok(Dialect::Named),
            _ => Err(format!("Hyprland {text} has no way Videorc can use")),
        }
    }

    impl Dialect {
        /// The black box, and no animation that would show past it.
        fn properties(self) -> [&'static str; 2] {
            match self {
                Dialect::Old => ["noscreenshare", "noanim"],
                Dialect::Lua | Dialect::Named => ["no_screen_share", "no_anim"],
            }
        }
    }

    fn rule_name(window: &OwnWindow) -> String {
        format!("videorc-hide-{}", window.pid)
    }

    /// A Lua string of `text`.
    fn lua(text: &str) -> String {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    }

    /// The rule that covers the window's first frames, as requests in order.
    pub fn rule_on(dialect: Dialect, window: &OwnWindow) -> Vec<String> {
        let (class, title) = (exactly(&window.app_id), exactly(&window.title));
        let name = rule_name(window);
        match dialect {
            Dialect::Lua => vec![format!(
                "eval hl.window_rule({{ name = {}, enabled = true, match = {{ class = {}, title = {} }}, no_screen_share = true, no_anim = true }})",
                lua(&name),
                lua(&class),
                lua(&title)
            )],
            Dialect::Named => vec![
                format!("keyword windowrule[{name}]:match:class {class}"),
                format!("keyword windowrule[{name}]:match:title {title}"),
                format!("keyword windowrule[{name}]:no_screen_share on"),
                format!("keyword windowrule[{name}]:no_anim on"),
                format!("keyword windowrule[{name}]:enable true"),
            ],
            Dialect::Old => dialect
                .properties()
                .map(|it| format!("keyword windowrule {it}, class:{class}, title:{title}"))
                .into(),
        }
    }

    /// Takes the rule away. Hyprland keeps an emptied, switched-off entry of
    /// a named rule until its next reload; it matches nothing.
    pub fn rule_off(dialect: Dialect, window: &OwnWindow) -> Vec<String> {
        let name = rule_name(window);
        match dialect {
            Dialect::Lua => vec![format!(
                "eval hl.window_rule({{ name = {}, enabled = false }})",
                lua(&name)
            )],
            Dialect::Named => vec![format!("keyword windowrule[{name}]:enable false")],
            Dialect::Old => {
                let (class, title) = (exactly(&window.app_id), exactly(&window.title));
                dialect
                    .properties()
                    .map(|it| {
                        format!("keyword windowrule unset {it}, class:{class}, title:{title}")
                    })
                    .into()
            }
        }
    }

    /// Puts the properties on the open window itself.
    pub fn hide(dialect: Dialect, address: &str) -> [String; 2] {
        dialect.properties().map(|it| match dialect {
            Dialect::Lua => format!(
                "eval hl.dispatch(hl.dsp.window.set_prop({{ prop = \"{it}\", value = \"1\", window = \"address:{address}\" }}))"
            ),
            Dialect::Named | Dialect::Old => format!("dispatch setprop address:{address} {it} 1"),
        })
    }

    /// One question for each property; [`said`] reads the answers in order.
    pub fn check(dialect: Dialect, address: &str) -> [String; 2] {
        dialect
            .properties()
            .map(|it| format!("j/getprop address:{address} {it}"))
    }

    /// Hyprland answers `ok`, or says what is wrong.
    pub fn accepted(answer: &str) -> Result<(), String> {
        match answer.trim() {
            OK => Ok(()),
            other => Err(format!(
                "Hyprland said: {}",
                other.chars().take(200).collect::<String>()
            )),
        }
    }

    /// The window's address in the answer to [`CLIENTS`]: this process's, with
    /// this app id and title, or none.
    pub fn address(clients: &str, window: &OwnWindow) -> Result<Option<String>, String> {
        let clients: Vec<serde_json::Value> = serde_json::from_str(clients)
            .map_err(|_| "Hyprland's list of windows can't be read".to_string())?;
        let text = |client: &serde_json::Value, key: &str| {
            client
                .get(key)
                .and_then(|value| value.as_str())
                .map(str::to_string)
        };
        Ok(clients
            .iter()
            .find(|client| {
                client.get("pid").and_then(serde_json::Value::as_u64) == Some(window.pid.into())
                    && text(client, "class").as_deref() == Some(&window.app_id)
                    && text(client, "title").as_deref() == Some(&window.title)
            })
            .and_then(|client| text(client, "address"))
            .filter(|address| {
                address.strip_prefix("0x").is_some_and(|hex| {
                    !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit())
                })
            }))
    }

    /// Reads the answers to [`check`]: hidden only when both say so.
    pub fn said(dialect: Dialect, answers: &[String; 2]) -> Result<Said, String> {
        let mut said = Said::Hidden;
        for (property, answer) in dialect.properties().iter().zip(answers) {
            if answer.trim() == "window not found" {
                return Ok(Said::NotOpen);
            }
            let value: Option<serde_json::Value> = serde_json::from_str(answer).ok();
            match value.as_ref().and_then(|value| value.get(property)) {
                Some(serde_json::Value::Bool(true)) => {}
                Some(serde_json::Value::Bool(false)) => said = Said::Shown,
                _ => return Err("Hyprland didn't say whether the window is hidden".to_string()),
            }
        }
        Ok(said)
    }

    /// Whether a line of the event socket says the config was read again.
    pub fn is_reload(line: &str) -> bool {
        line.starts_with("configreloaded>>")
    }
}

/// KWin, through its scripting interface.
pub mod kwin {
    use super::OwnWindow;

    pub const SERVICE: &str = "org.kde.KWin";
    pub const SCRIPTING_PATH: &str = "/Scripting";
    pub const SCRIPTING: &str = "org.kde.kwin.Scripting";
    pub const SCRIPT: &str = "org.kde.kwin.Script";
    /// The app's own object the script talks to.
    pub const REPORT_PATH: &str = "/dev/theorcdev/videorc/WindowHiding";
    pub const REPORT: &str = "dev.theorcdev.videorc.WindowHiding";
    /// The script says how things are at least this often.
    pub const HEARTBEAT_MS: u32 = 1000;

    /// What the script says.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Report {
        /// This KWin has `excludeFromCapture` (Plasma 6.6). Unknown until it
        /// has seen a window.
        pub supported: Option<bool>,
        /// The window, once it is open.
        pub window: Option<String>,
        /// Its `excludeFromCapture`, as KWin has it.
        #[serde(default)]
        pub hidden: bool,
    }

    /// The script's name in KWin, the `number`th this process gives it: never
    /// one twice, so taking an old one out can't take a new one with it.
    pub fn plugin(window: &OwnWindow, number: u32) -> String {
        format!("videorc-hide-{}-{number}", window.pid)
    }

    /// The script: hides the window as it is added, before KWin draws it, says
    /// so to `reply_to` (the app's own bus name), says every change at once,
    /// and takes itself out of KWin when this process has no window left, so a
    /// crash leaves nothing behind.
    pub fn script(window: &OwnWindow, reply_to: &str, plugin: &str) -> String {
        let quoted = |text: &str| serde_json::Value::from(text).to_string();
        format!(
            r#"(function () {{
  var pid = {pid}, appId = {app_id}, title = {title}, target = null, supported = null;
  function tell() {{
    callDBus({reply_to}, "{REPORT_PATH}", "{REPORT}", "Report", JSON.stringify({{
      supported: supported,
      window: target ? String(target.internalId) : null,
      hidden: target ? target.excludeFromCapture === true : false
    }}));
  }}
  function look(window) {{
    if (!window) return;
    if (supported === null) supported = "excludeFromCapture" in window;
    if (!supported || window.pid !== pid || String(window.resourceClass) !== appId) return;
    if (String(window.captionNormal) !== title) return;
    target = window;
    window.excludeFromCapture = true;
    window.excludeFromCaptureChanged.connect(tell);
    tell();
  }}
  workspace.windowAdded.connect(look);
  workspace.windowRemoved.connect(function (window) {{
    if (target === window) {{ target = null; tell(); }}
    var left = workspace.windowList().some(function (other) {{
      return other !== window && other.pid === pid;
    }});
    if (window.pid === pid && !left)
      callDBus("{SERVICE}", "{SCRIPTING_PATH}", "{SCRIPTING}", "unloadScript", {plugin});
  }});
  workspace.windowList().forEach(look);
  var beat = new QTimer();
  beat.interval = {HEARTBEAT_MS};
  beat.timeout.connect(tell);
  beat.start();
  tell();
}})();
"#,
            pid = window.pid,
            app_id = quoted(&window.app_id),
            title = quoted(&window.title),
            reply_to = quoted(reply_to),
            plugin = quoted(plugin),
        )
    }

    pub fn report(payload: &str) -> Result<Report, String> {
        serde_json::from_str(payload).map_err(|_| "KWin's answer can't be read".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn notes() -> OwnWindow {
        OwnWindow {
            pid: 4120,
            app_id: "dev.theorcdev.videorc".into(),
            title: "Notes".into(),
        }
    }

    /// A desktop that answers from a list, and remembers what was asked.
    #[derive(Default)]
    struct Fake {
        prepare_fails: bool,
        /// Hides that work before one is refused.
        hides: Option<usize>,
        answers: Vec<Result<Said, String>>,
        hidden_by_hide: bool,
        asked: Vec<&'static str>,
    }

    impl Desktop for Fake {
        fn in_its_place(&self) -> InItsPlace {
            InItsPlace::BlackBox
        }
        fn prepare(&mut self) -> Result<(), String> {
            self.asked.push("prepare");
            if self.prepare_fails {
                Err("no".into())
            } else {
                Ok(())
            }
        }
        fn hide(&mut self) -> Result<(), String> {
            self.asked.push("hide");
            if let Some(left) = &mut self.hides {
                *left = left.checked_sub(1).ok_or("refused")?;
            }
            self.hidden_by_hide = true;
            Ok(())
        }
        fn check(&mut self) -> Result<Said, String> {
            if std::mem::take(&mut self.hidden_by_hide) {
                return Ok(Said::Hidden);
            }
            if self.answers.is_empty() {
                return Ok(Said::Hidden);
            }
            self.answers.remove(0)
        }
        fn clean_up(&mut self) {
            self.asked.push("clean up");
        }
    }

    const HIDDEN: Exclusion = Exclusion::Hidden(InItsPlace::BlackBox);

    fn told(fake: &mut Fake, wakes: &[Wake]) -> Vec<Exclusion> {
        let (sender, receiver) = channel();
        for wake in wakes {
            sender.send(*wake).unwrap();
        }
        drop(sender);
        let mut heard = Vec::new();
        run(fake, &receiver, |state, _| heard.push(state));
        heard
    }

    #[test]
    fn hidden_only_once_the_desktop_says_so_and_cleaned_up_after() {
        let mut fake = Fake {
            answers: vec![Ok(Said::NotOpen), Ok(Said::Shown)],
            ..Fake::default()
        };
        let heard = told(&mut fake, &[Wake::Check, Wake::Stop]);
        assert_eq!(heard, [Exclusion::Ready, HIDDEN]);
        assert_eq!(fake.asked, ["prepare", "hide", "clean up"]);
    }

    #[test]
    fn a_desktop_that_cannot_is_exposed_at_once_and_left_clean() {
        let mut fake = Fake {
            prepare_fails: true,
            ..Fake::default()
        };
        assert_eq!(told(&mut fake, &[]), [Exclusion::Exposed]);
        assert_eq!(fake.asked, ["prepare", "clean up"]);
    }

    #[test]
    fn a_reload_that_drops_it_is_said_first_then_repaired() {
        let mut fake = Fake {
            answers: vec![Ok(Said::Hidden), Ok(Said::Shown)],
            ..Fake::default()
        };
        let heard = told(&mut fake, &[Wake::Reloaded, Wake::Stop]);
        assert_eq!(
            heard,
            [Exclusion::Ready, HIDDEN, Exclusion::Exposed, HIDDEN]
        );
    }

    #[test]
    fn a_reload_that_cannot_be_repaired_stays_exposed() {
        let mut fake = Fake {
            answers: vec![Ok(Said::Hidden), Ok(Said::Shown)],
            hides: Some(1),
            ..Fake::default()
        };
        let heard = told(&mut fake, &[Wake::Reloaded, Wake::Stop]);
        assert_eq!(heard, [Exclusion::Ready, HIDDEN, Exclusion::Exposed]);
    }

    #[test]
    fn a_refused_hide_is_tried_again_and_never_counts_as_hidden() {
        // The rule for the first frames makes every check say hidden.
        let mut fake = Fake {
            hides: Some(0),
            ..Fake::default()
        };
        assert_eq!(
            told(&mut fake, &[Wake::Check, Wake::Stop]),
            [Exclusion::Ready]
        );
        assert_eq!(fake.asked, ["prepare", "hide", "hide", "clean up"]);
    }

    #[test]
    fn shown_again_from_the_desktops_own_menu_is_said_and_not_fought() {
        let mut fake = Fake {
            answers: vec![Ok(Said::Hidden), Ok(Said::Shown), Ok(Said::Hidden)],
            ..Fake::default()
        };
        let heard = told(&mut fake, &[Wake::Check, Wake::Check, Wake::Stop]);
        assert_eq!(
            heard,
            [Exclusion::Ready, HIDDEN, Exclusion::Exposed, HIDDEN]
        );
        assert_eq!(
            fake.asked,
            ["prepare", "hide", "clean up"],
            "once, at the start"
        );
    }

    #[test]
    fn no_answer_after_hidden_is_exposed_at_once_and_repaired_once() {
        let gone = || Err("gone".to_string());
        let mut fake = Fake {
            answers: vec![Ok(Said::Hidden), gone()],
            ..Fake::default()
        };
        assert_eq!(
            told(&mut fake, &[Wake::Check, Wake::Stop]),
            [Exclusion::Ready, HIDDEN, Exclusion::Exposed, HIDDEN]
        );
        let mut fake = Fake {
            answers: vec![Ok(Said::Hidden), gone(), gone(), gone()],
            hides: Some(1),
            ..Fake::default()
        };
        assert_eq!(
            told(
                &mut fake,
                &[Wake::Check, Wake::Check, Wake::Check, Wake::Stop]
            ),
            [Exclusion::Ready, HIDDEN, Exclusion::Exposed]
        );
        assert_eq!(fake.asked, ["prepare", "hide", "hide", "clean up"]);
    }

    mod on_hyprland {
        use super::super::hyprland::*;
        use super::*;

        #[test]
        fn the_dialect_follows_lua_first_then_the_version() {
            let version = |text: &str| format!(r#"{{"tag":"v{text}","version":"{text}"}}"#);
            assert_eq!(dialect(&version("0.57.2"), "ok"), Ok(Dialect::Lua));
            assert_eq!(dialect(&version("0.55.0"), "ok"), Ok(Dialect::Lua));
            let no_lua = "eval is only supported with the lua config manager";
            assert_eq!(dialect(&version("0.55.4"), no_lua), Ok(Dialect::Named));
            assert_eq!(
                dialect(&version("0.53.0"), "unknown request"),
                Ok(Dialect::Named)
            );
            assert_eq!(
                dialect(&version("0.52.1"), "unknown request"),
                Ok(Dialect::Old)
            );
            // 0.50 can't be asked whether the window is hidden, and 0.51 can't
            // take back only our rule.
            for unusable in ["0.51.1", "0.50.0", "0.41.2", "0.57.0", "1.0.0", "main"] {
                assert!(
                    dialect(&version(unusable), "unknown request").is_err(),
                    "{unusable}"
                );
            }
            assert!(dialect("", "").is_err());
        }

        #[test]
        fn a_rule_names_exactly_our_window_and_is_taken_back() {
            assert_eq!(
                rule_on(Dialect::Lua, &notes()),
                [
                    r#"eval hl.window_rule({ name = "videorc-hide-4120", enabled = true, match = { class = "^dev\\.theorcdev\\.videorc$", title = "^Notes$" }, no_screen_share = true, no_anim = true })"#
                ]
            );
            assert_eq!(
                rule_off(Dialect::Lua, &notes()),
                [r#"eval hl.window_rule({ name = "videorc-hide-4120", enabled = false })"#]
            );
            assert_eq!(
                rule_on(Dialect::Old, &notes()),
                [
                    r"keyword windowrule noscreenshare, class:^dev\.theorcdev\.videorc$, title:^Notes$",
                    r"keyword windowrule noanim, class:^dev\.theorcdev\.videorc$, title:^Notes$"
                ]
            );
            assert_eq!(
                rule_off(Dialect::Old, &notes()),
                [
                    r"keyword windowrule unset noscreenshare, class:^dev\.theorcdev\.videorc$, title:^Notes$",
                    r"keyword windowrule unset noanim, class:^dev\.theorcdev\.videorc$, title:^Notes$"
                ]
            );
            assert_eq!(rule_on(Dialect::Named, &notes()).len(), 5);
        }

        #[test]
        fn only_this_processs_window_with_our_id_and_title_is_found() {
            let client = |address: &str, pid: u32, class: &str, title: &str| {
                format!(
                    r#"{{"address":"{address}","pid":{pid},"class":"{class}","title":"{title}"}}"#
                )
            };
            let ours = "dev.theorcdev.videorc";
            let others = [
                client("0x1", 9, ours, "Notes"),
                client("0x2", 4120, "org.gnome.Notes", "Notes"),
                client("0x3", 4120, ours, "Videorc"),
            ];
            let list =
                |more: &[String]| format!("[{}]", [others.as_slice(), more].concat().join(","));
            assert_eq!(address(&list(&[]), &notes()), Ok(None));
            let mine = client("0x55d0c0", 4120, ours, "Notes");
            assert_eq!(
                address(&list(&[mine]), &notes()),
                Ok(Some("0x55d0c0".into()))
            );
            let odd = client("0x1 noscreenshare 0", 4120, ours, "Notes");
            assert_eq!(
                address(&list(&[odd]), &notes()),
                Ok(None),
                "never into a request"
            );
            assert!(address("unknown request", &notes()).is_err());
        }

        #[test]
        fn hidden_only_when_both_answers_are_true() {
            let read =
                |dialect, mask: &str, still: &str| said(dialect, &[mask.into(), still.into()]);
            let (lua, old) = (Dialect::Lua, Dialect::Old);
            let (mask, still) = (r#"{"no_screen_share": true}"#, r#"{"no_anim": true}"#);
            assert_eq!(read(lua, mask, still), Ok(Said::Hidden));
            assert_eq!(
                read(lua, r#"{"no_screen_share": false}"#, still),
                Ok(Said::Shown)
            );
            // Its closing fade would show it.
            assert_eq!(read(lua, mask, r#"{"no_anim": false}"#), Ok(Said::Shown));
            assert_eq!(
                read(old, r#"{"noscreenshare": true}"#, r#"{"noanim": true}"#),
                Ok(Said::Hidden)
            );
            let gone = "window not found";
            assert_eq!(read(lua, gone, gone), Ok(Said::NotOpen));
            for unclear in ["prop not found", "unknown request", "", "true", still] {
                assert!(read(lua, unclear, still).is_err(), "{unclear}");
                assert!(
                    read(lua, mask, unclear).is_err() || unclear == still,
                    "{unclear}"
                );
            }
        }
    }

    mod on_kwin {
        use super::super::kwin::*;
        use super::*;

        #[test]
        fn the_script_names_our_window_and_quotes_what_it_is_given() {
            let mut window = notes();
            window.title = "No\"tes\\".into();
            let text = script(&window, ":1.42", &plugin(&window, 1));
            assert!(
                text.contains(
                    r#"pid = 4120, appId = "dev.theorcdev.videorc", title = "No\"tes\\""#
                )
            );
            assert!(text.contains(r#"callDBus(":1.42", "#));
            assert!(text.contains(r#""unloadScript", "videorc-hide-4120-1""#));
        }

        #[test]
        fn a_report_is_hidden_only_when_it_says_so() {
            let read = |text: &str| report(text).map(|report| (report.supported, report.hidden));
            assert_eq!(
                read(r#"{"supported":true,"window":"{a-b}","hidden":true}"#),
                Ok((Some(true), true))
            );
            assert_eq!(
                read(r#"{"supported":null,"window":null}"#),
                Ok((None, false))
            );
            assert!(read("true").is_err());
        }
    }
}
