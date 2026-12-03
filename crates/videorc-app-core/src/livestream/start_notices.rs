//! The Go Live dialog's "Overlays this time" (P834, plan 164 D13 and plan
//! 186): every overlay or banner switch pair this session can't honour, said
//! before the start. Electron's `overlayStartNotices` +
//! `lib/banner-start-notices.ts`; the backend's twin is
//! `videorc-backend/src/overlay_layout.rs` `overlay_start_notices`, and the
//! sentences are the same byte for byte. The app keeps its own copy because
//! the dialog decides before any session exists (no RPC to ask).

use serde_json::Value;
use videorc_protocol::overlay_layout::OverlayItem;

/// `OverlayAuxLeg`: what the session's second encode carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuxLeg {
    /// One shared encode for the stream and the recording.
    None,
    /// A separate stream leg: every switch pair is honoured.
    Stream,
    /// The vertical leg of a both-orientations stream.
    VerticalSimulcast,
}

/// `OverlaySessionShape`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionShape {
    pub record_enabled: bool,
    pub stream_enabled: bool,
    pub aux_leg: AuxLeg,
}

/// An item's (or a banner's) two "Appears in" switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switches {
    pub show_on_stream: bool,
    pub show_in_recording: bool,
}

/// One notice: what it is about (`highlight`, `buddy`, `chat` or
/// `banners`), its lead word in the sheet, and the sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartNotice {
    pub item: &'static str,
    /// `START_NOTICE_LABELS`: "Highlight", "Avatar", "Chat", "Banners".
    pub lead: &'static str,
    pub notice: String,
}

/// `BANNER_NOTICE_ITEM`.
pub const BANNERS: &str = "banners";
/// The banners' lead word (`START_NOTICE_LABELS.banners`).
pub const BANNERS_LEAD: &str = "Banners";
/// How a sentence names banners mid-sentence.
const BANNERS_SENTENCE_LABEL: &str = "banners";
/// "Overlays this time": the alert's title.
pub const OVERLAYS_THIS_TIME: &str = "Overlays this time";

/// `OVERLAY_SWITCHED_ITEMS`: the items whose two switches decide where they
/// show. Not the captions: Live captions and its outputs alone put them on
/// the stream, so their saved switches are never read.
const SWITCHED_ITEMS: [(&str, OverlayItem); 3] = [
    ("highlight", OverlayItem::Highlight),
    ("buddy", OverlayItem::Buddy),
    ("chat", OverlayItem::Chat),
];

/// The one sentence for a switch pair this shape can't honour.
fn sentence(shape: SessionShape, label: &str, switches: Switches) -> Option<String> {
    if !(shape.record_enabled && shape.stream_enabled)
        || switches.show_on_stream == switches.show_in_recording
    {
        return None;
    }
    match shape.aux_leg {
        AuxLeg::Stream => None,
        AuxLeg::VerticalSimulcast if switches.show_on_stream => Some(format!(
            "Recording will include {label} while streaming vertical."
        )),
        AuxLeg::VerticalSimulcast => Some(format!(
            "The horizontal stream will include {label} while streaming vertical."
        )),
        AuxLeg::None => Some(format!(
            "Both the stream and the recording will include {label}: this computer shares one encode for them."
        )),
    }
}

/// An item's switches in `overlays.layout.get`'s answer; an item the
/// answer lacks keeps the backend's default (on stream, not in recording).
pub fn layout_switches(layout: &Value, item: &str) -> Switches {
    Switches {
        show_on_stream: layout[item]["showOnStream"].as_bool().unwrap_or(true),
        show_in_recording: layout[item]["showInRecording"].as_bool().unwrap_or(false),
    }
}

/// The showing banners' switches from `banners.list`'s answer (the list, or
/// `{banners: [...]}`): a hidden banner needs no sentence.
pub fn shown_banner_switches(list: &Value) -> Vec<Switches> {
    let banners = list
        .as_array()
        .or_else(|| list.get("banners").and_then(Value::as_array));
    banners
        .map(|banners| {
            banners
                .iter()
                .filter(|banner| banner["shown"].as_bool().unwrap_or(false))
                .map(|banner| Switches {
                    show_on_stream: banner["showOnStream"].as_bool().unwrap_or(false),
                    show_in_recording: banner["showInRecording"].as_bool().unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `overlayAndBannerStartNotices`: the three items' sentences, then the
/// banners' (one item, each sentence once however many banners cause it).
/// `layout` is `overlays.layout.get`'s answer; `None` (unread) says nothing
/// about the items.
pub fn start_notices(
    shape: SessionShape,
    layout: Option<&Value>,
    banners: &[Switches],
) -> Vec<StartNotice> {
    let mut notices = Vec::new();
    if let Some(layout) = layout {
        for (key, item) in SWITCHED_ITEMS {
            if let Some(notice) = sentence(shape, item.label(), layout_switches(layout, key)) {
                notices.push(StartNotice {
                    item: key,
                    lead: crate::editor::stage_copy::overlay_item_label(key),
                    notice,
                });
            }
        }
    }
    for switches in banners {
        let Some(notice) = sentence(shape, BANNERS_SENTENCE_LABEL, *switches) else {
            continue;
        };
        if notices
            .iter()
            .any(|existing| existing.item == BANNERS && existing.notice == notice)
        {
            continue;
        }
        notices.push(StartNotice {
            item: BANNERS,
            lead: BANNERS_LEAD,
            notice,
        });
    }
    notices
}

/// The Go Live dialog's session shape (`go-live-dialog.tsx`): the auxiliary
/// leg is the topology's, never an overlay's. The vertical leg when both
/// orientations stream; a separate stream leg while recording when the
/// output check proved one (or hasn't answered), else the one shared encode.
pub fn go_live_shape(
    record_enabled: bool,
    simulcast: bool,
    output_check: Option<&Value>,
) -> SessionShape {
    let proves_stream_leg = output_check.is_none_or(|check| {
        check["outputRoles"]
            .as_array()
            .is_some_and(|roles| roles.iter().any(|role| role == "stream"))
    });
    SessionShape {
        record_enabled,
        stream_enabled: true,
        aux_leg: if simulcast {
            AuxLeg::VerticalSimulcast
        } else if record_enabled && proves_stream_leg {
            AuxLeg::Stream
        } else {
            AuxLeg::None
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn layout(chat: (bool, bool), highlight: (bool, bool)) -> Value {
        json!({
            "highlight": { "showOnStream": highlight.0, "showInRecording": highlight.1 },
            "captions": { "showOnStream": true, "showInRecording": false },
            "buddy": { "showOnStream": true, "showInRecording": true },
            "chat": { "showOnStream": chat.0, "showInRecording": chat.1 },
        })
    }

    /// P834: the sentences are the backend's, byte for byte, with the
    /// items' lead words and the banners said once.
    #[test]
    fn a_shared_encode_says_both_will_include_the_split_items() {
        let shape = go_live_shape(true, false, Some(&json!({ "outputRoles": ["shared"] })));
        assert_eq!(shape.aux_leg, AuxLeg::None);
        let banners = shown_banner_switches(&json!([
            { "shown": true, "showOnStream": true, "showInRecording": false },
            { "shown": true, "showOnStream": false, "showInRecording": true },
            { "shown": false, "showOnStream": true, "showInRecording": false },
        ]));
        assert_eq!(banners.len(), 2);
        let notices = start_notices(shape, Some(&layout((true, false), (true, true))), &banners);
        let lines: Vec<(&str, &str)> = notices
            .iter()
            .map(|n| (n.lead, n.notice.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (
                    "Chat",
                    "Both the stream and the recording will include chat: this computer shares one encode for them."
                ),
                (
                    "Banners",
                    "Both the stream and the recording will include banners: this computer shares one encode for them."
                ),
            ]
        );
    }

    #[test]
    fn the_vertical_leg_names_where_each_item_goes() {
        let shape = go_live_shape(true, true, None);
        assert_eq!(shape.aux_leg, AuxLeg::VerticalSimulcast);
        let banners = [Switches {
            show_on_stream: false,
            show_in_recording: true,
        }];
        let notices = start_notices(shape, Some(&layout((true, false), (false, true))), &banners);
        let lines: Vec<(&str, &str)> = notices
            .iter()
            .map(|n| (n.item, n.notice.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (
                    "highlight",
                    "The horizontal stream will include highlights while streaming vertical."
                ),
                (
                    "chat",
                    "Recording will include chat while streaming vertical."
                ),
                (
                    "banners",
                    "The horizontal stream will include banners while streaming vertical."
                ),
            ]
        );
    }

    #[test]
    fn a_separate_leg_or_no_recording_honours_every_switch() {
        let split = layout((true, false), (false, true));
        // A proven stream leg (or an output check that hasn't answered).
        let proven = go_live_shape(
            true,
            false,
            Some(&json!({ "outputRoles": ["recording", "stream"] })),
        );
        assert_eq!(proven.aux_leg, AuxLeg::Stream);
        assert!(start_notices(proven, Some(&split), &[]).is_empty());
        assert_eq!(go_live_shape(true, false, None).aux_leg, AuxLeg::Stream);
        // Streaming only: nothing to split.
        let stream_only = go_live_shape(false, false, Some(&json!({ "outputRoles": ["shared"] })));
        assert!(start_notices(stream_only, Some(&split), &[]).is_empty());
        // Unread layout: the items say nothing.
        let shared = go_live_shape(true, false, Some(&json!({ "outputRoles": ["shared"] })));
        assert!(start_notices(shared, None, &[]).is_empty());
    }
}
