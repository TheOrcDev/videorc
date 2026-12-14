//! The ring light's Wayland side (plan 263, "Wayland").
//!
//! The light is a GPUI layer-shell window; GPUI owns that surface. What GPUI
//! does not say is read here, on a short-lived connection of our own (one
//! registry round trip):
//!
//! - whether the compositor has `zwlr_layer_shell_v1` at all (GNOME's Mutter
//!   has not, so the control is disabled with the reason before any click);
//! - each output's name, make, model and scale (`wl_output` v4), to name the
//!   screens and to match GPUI's displays, whose uuid is a v5 UUID of the
//!   output name.

use uuid::Uuid;
use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

/// The compositor's answer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Probe {
    pub layer_shell: bool,
    pub outputs: Vec<Output>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Output {
    pub name: Option<String>,
    pub description: Option<String>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub scale: i32,
    /// The current mode, in pixels.
    pub mode: Option<(i32, i32)>,
}

impl Output {
    /// GPUI's uuid for this output (`WaylandDisplay::uuid`).
    pub fn uuid(&self) -> Option<Uuid> {
        self.name
            .as_ref()
            .map(|name| Uuid::new_v5(&Uuid::NAMESPACE_DNS, name.as_bytes()))
    }
}

impl Probe {
    pub fn output_for(&self, uuid: &Uuid) -> Option<&Output> {
        self.outputs
            .iter()
            .find(|output| output.uuid().as_ref() == Some(uuid))
    }
}

#[derive(Default)]
struct State {
    probe: Probe,
    bound: Vec<wl_output::WlOutput>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "zwlr_layer_shell_v1" => state.probe.layer_shell = true,
                "wl_output" => {
                    let index = state.probe.outputs.len();
                    state.probe.outputs.push(Output {
                        scale: 1,
                        ..Output::default()
                    });
                    let output =
                        registry.bind::<wl_output::WlOutput, _, _>(name, version.min(4), qh, index);
                    state.bound.push(output);
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.probe.outputs.get_mut(*index) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => output.name = Some(name),
            wl_output::Event::Description { description } => output.description = Some(description),
            wl_output::Event::Geometry { make, model, .. } => {
                output.make = Some(make);
                output.model = Some(model);
            }
            wl_output::Event::Scale { factor } => output.scale = factor.max(1),
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                if let WEnum::Value(flags) = flags
                    && flags.contains(wl_output::Mode::Current)
                {
                    output.mode = Some((width, height));
                }
            }
            _ => {}
        }
    }
}

/// One registry round trip (and one more for the outputs' events) on a
/// connection of our own, closed again.
pub fn probe() -> Result<Probe, String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("the Wayland connection: {e}"))?;
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut state = State::default();
    queue
        .roundtrip(&mut state)
        .map_err(|e| format!("the Wayland registry: {e}"))?;
    queue
        .roundtrip(&mut state)
        .map_err(|e| format!("the Wayland outputs: {e}"))?;
    for output in state.bound.drain(..) {
        if output.version() >= 3 {
            output.release();
        }
    }
    let _ = conn.flush();
    Ok(state.probe)
}

/// The words for a screen: its model, as the system names it, then the
/// connector ("DELL U2720Q (DP-1)"); the connector alone when the model is
/// not known.
pub fn screen_name(output: Option<&Output>, fallback: &str) -> String {
    let Some(output) = output else {
        return fallback.to_string();
    };
    let connector = output.name.clone().unwrap_or_else(|| fallback.to_string());
    let model = output
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty() && !model.eq_ignore_ascii_case("unknown"));
    match model {
        Some(model) => format!("{model} ({connector})"),
        None => connector,
    }
}

/// A laptop's own panel, by its connector's name.
pub fn builtin_connector(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    ["EDP", "LVDS", "DSI"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_uuid_is_gpuis_v5_of_the_output_name() {
        let output = Output {
            name: Some("HEADLESS-1".into()),
            ..Output::default()
        };
        assert_eq!(
            output.uuid(),
            Some(Uuid::new_v5(&Uuid::NAMESPACE_DNS, b"HEADLESS-1"))
        );
        assert_eq!(Output::default().uuid(), None);
    }

    #[test]
    fn a_screen_is_named_by_its_model_and_connector() {
        let output = Output {
            name: Some("DP-1".into()),
            model: Some("DELL U2720Q".into()),
            ..Output::default()
        };
        assert_eq!(screen_name(Some(&output), "x"), "DELL U2720Q (DP-1)");
        let headless = Output {
            name: Some("HEADLESS-1".into()),
            model: Some("Unknown".into()),
            ..Output::default()
        };
        assert_eq!(screen_name(Some(&headless), "x"), "HEADLESS-1");
        assert_eq!(screen_name(None, "Display 1"), "Display 1");
    }

    #[test]
    fn a_laptop_panel_is_built_in() {
        assert!(builtin_connector("eDP-1"));
        assert!(builtin_connector("LVDS1"));
        assert!(!builtin_connector("DP-1"));
        assert!(!builtin_connector("HDMI-A-1"));
        assert!(!builtin_connector("XWAYLAND0"));
    }
}
