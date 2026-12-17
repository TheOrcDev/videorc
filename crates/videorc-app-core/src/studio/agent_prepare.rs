//! Prepare (plan 209 S14, Electron's `lib/studio-actions/prepare.ts`):
//! `update_stream_info` and `set_destinations`, through the Studio's own
//! validation, save, and entitlement-gate paths.

use serde_json::{Value, json};

use super::agent::AgentIntentOutcome;
use super::{Studio, StudioBackend};
use crate::account::entitlements::streaming_destination_enable_gate;
use crate::livestream::accounts::{destination_label, metadata_platform_label};
use crate::livestream::details::{MetadataDraft, Privacy, TargetDraft, Validation};
use crate::livestream::lifecycle::start_ready;
use crate::livestream::methods;
use crate::livestream::targets::{TargetPatch, targets as stream_targets};

pub mod copy {
    pub const LOCKED: &str = "Destinations, stream quality and stream details are locked while you're recording or live.";
    /// Plan 266 M6.
    pub const QUALITY_UNKNOWN: &str =
        "That quality isn't one of Videorc's stream presets. Use null for the stream's own.";
    pub const UNAVAILABLE: &str = "Stream details aren't available in this Studio.";
    pub const LOADING: &str = "Stream details are still loading. Try again in a moment.";
    pub const INFO_EMPTY: &str =
        "Say what to change: title, description, privacy, category or destinations.";
    pub const CATEGORY_PLATFORMS: &str = "Only Twitch and Kick take a category.";
    pub const DESTINATIONS_EMPTY: &str = "Say which destinations to turn on or off: destinations.";
    pub const LIVE_TITLE_MISSING: &str = "Say the new title.";
    pub const NO_X: &str =
        "X isn't one of this stream's destinations, so there's no live title to change there.";
    pub const X_NOT_LIVE: &str =
        "X isn't live yet. Change the next stream's title with update_stream_info.";
}

fn parse_privacy(value: Option<&Value>) -> Option<Privacy> {
    match value?.as_str()? {
        "public" => Some(Privacy::Public),
        "unlisted" => Some(Privacy::Unlisted),
        "private" => Some(Privacy::Private),
        _ => None,
    }
}

fn privacy_wire(privacy: Privacy) -> &'static str {
    match privacy {
        Privacy::Public => "public",
        Privacy::Unlisted => "unlisted",
        Privacy::Private => "private",
    }
}

fn category_of(override_entry: &TargetDraft) -> Option<&str> {
    let name = if override_entry.platform == "kick" {
        override_entry.kick_category_name.as_deref()
    } else {
        override_entry.twitch_category_name.as_deref()
    };
    name.map(str::trim).filter(|s| !s.is_empty())
}

pub fn draft_projection(draft: &MetadataDraft) -> Value {
    let destinations: Vec<Value> = draft
        .target_overrides
        .iter()
        .map(|entry| {
            let mut obj = json!({
                "platform": entry.platform,
                "title": if entry.customize { &entry.title } else { &draft.title },
                "privacy": privacy_wire(if entry.customize { entry.privacy } else { draft.default_privacy }),
                "ownTitle": entry.customize,
            });
            if let Some(category) = category_of(entry) {
                obj["category"] = json!(category);
            }
            obj
        })
        .collect();
    json!({
        "title": draft.title,
        "description": draft.description,
        "privacy": privacy_wire(draft.default_privacy),
        "destinations": destinations,
    })
}

fn with_category(mut entry: TargetDraft, id: &Value, name: String) -> TargetDraft {
    if entry.platform == "kick" {
        entry.kick_category_id = id
            .as_u64()
            .or_else(|| id.as_str().and_then(|s| s.parse::<u64>().ok()));
        entry.kick_category_name = Some(name);
    } else {
        entry.twitch_category_id = Some(
            id.as_str()
                .map(str::to_string)
                .unwrap_or_else(|| id.to_string()),
        );
        entry.twitch_category_name = Some(name);
    }
    entry
}

impl<B: StudioBackend> Studio<B> {
    async fn resolve_category(
        &self,
        platform: &str,
        query: &str,
    ) -> Result<(Value, String), String> {
        let wanted = query.trim();
        let method = if platform == "kick" {
            methods::KICK_SEARCH_CATEGORIES
        } else {
            methods::TWITCH_SEARCH_CATEGORIES
        };
        let answer = self
            .backend
            .livestream_request(method, json!({ "query": wanted }))
            .await
            .map_err(|error| error.message)?;
        let list = answer
            .get("categories")
            .and_then(Value::as_array)
            .or_else(|| answer.as_array())
            .cloned()
            .unwrap_or_default();
        let wanted_lower = wanted.to_lowercase();
        let exact = list.iter().find(|entry| {
            entry
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| name.to_lowercase() == wanted_lower)
        });
        let chosen = exact.or_else(|| list.first());
        let Some(chosen) = chosen else {
            return Err(format!(
                "{} has no category called \"{wanted}\".",
                metadata_platform_label(platform)
            ));
        };
        let id = chosen.get("id").cloned().unwrap_or(Value::Null);
        let name = chosen
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(wanted)
            .to_string();
        Ok((id, name))
    }

    pub(super) async fn agent_update_stream_info(&self, args: &Value) -> AgentIntentOutcome {
        if !self.is_connected() {
            return AgentIntentOutcome::refused(copy::UNAVAILABLE);
        }
        if self.session_owns_transport() || self.go_live_now().pending {
            return AgentIntentOutcome::refused(copy::LOCKED);
        }
        let Some(draft) = self.details_now().draft else {
            return AgentIntentOutcome::refused(copy::LOADING);
        };

        let title = args.get("title").and_then(Value::as_str);
        let description = args.get("description").and_then(Value::as_str);
        let privacy = parse_privacy(args.get("privacy"));
        let category = args
            .get("category")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let destinations = args
            .get("destinations")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        // Plan 266 M6: YouTube's made for kids, Twitch's language, X's
        // announce post.
        let made_for_kids = args
            .pointer("/youtube/madeForKids")
            .and_then(Value::as_bool);
        let twitch_language = args
            .pointer("/twitch/language")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|language| !language.is_empty());
        let x_announce = args.pointer("/x/announce").and_then(Value::as_bool);
        if title.is_none()
            && description.is_none()
            && privacy.is_none()
            && category.is_none()
            && destinations.is_empty()
            && made_for_kids.is_none()
            && twitch_language.is_none()
            && x_announce.is_none()
        {
            return AgentIntentOutcome::refused(copy::INFO_EMPTY);
        }

        let mut next = draft;
        if let Some(title) = title {
            next.title = title.to_string();
        }
        if let Some(description) = description {
            next.description = description.to_string();
        }
        if let Some(privacy) = privacy {
            next.default_privacy = privacy;
        }

        if let Some(category) = category {
            let platforms: Vec<String> = next
                .target_overrides
                .iter()
                .filter(|o| o.platform == "twitch" || o.platform == "kick")
                .map(|o| o.platform.clone())
                .collect();
            if platforms.is_empty() {
                return AgentIntentOutcome::refused(copy::CATEGORY_PLATFORMS);
            }
            for platform in platforms {
                let (id, name) = match self.resolve_category(&platform, category).await {
                    Ok(found) => found,
                    Err(message) => return AgentIntentOutcome::refused(message),
                };
                if let Some(entry) = next
                    .target_overrides
                    .iter_mut()
                    .find(|o| o.platform == platform)
                {
                    *entry = with_category(entry.clone(), &id, name);
                }
            }
        }

        for raw in destinations {
            let Some(obj) = raw.as_object() else {
                return AgentIntentOutcome::refused("Each destination needs its platform.");
            };
            let Some(platform) = obj.get("platform").and_then(Value::as_str) else {
                return AgentIntentOutcome::refused("Each destination needs its platform.");
            };
            let label = metadata_platform_label(platform);
            let Some(index) = next
                .target_overrides
                .iter()
                .position(|o| o.platform == platform)
            else {
                return AgentIntentOutcome::refused(format!(
                    "{label} has no stream details in Videorc."
                ));
            };
            let mut entry = next.target_overrides[index].clone();
            let entry_title = obj.get("title").and_then(Value::as_str);
            let entry_desc = obj.get("description").and_then(Value::as_str);
            let entry_privacy = parse_privacy(obj.get("privacy"));
            let entry_category = obj
                .get("category")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());

            if entry_title.is_some() || entry_desc.is_some() || entry_privacy.is_some() {
                if !entry.customize {
                    entry.customize = true;
                    entry.title = next.title.clone();
                    entry.description = next.description.clone();
                    entry.privacy = next.default_privacy;
                }
                if let Some(t) = entry_title {
                    entry.title = t.to_string();
                }
                if let Some(d) = entry_desc {
                    entry.description = d.to_string();
                }
                if let Some(p) = entry_privacy {
                    entry.privacy = p;
                }
            }
            if let Some(cat) = entry_category {
                if platform != "twitch" && platform != "kick" {
                    return AgentIntentOutcome::refused(format!(
                        "{label} has no category in Videorc. {}",
                        copy::CATEGORY_PLATFORMS
                    ));
                }
                let (id, name) = match self.resolve_category(platform, cat).await {
                    Ok(found) => found,
                    Err(message) => return AgentIntentOutcome::refused(message),
                };
                entry = with_category(entry, &id, name);
            }
            next.target_overrides[index] = entry;
        }

        for platform in ["youtube", "twitch", "x"] {
            let wanted = match platform {
                "youtube" => made_for_kids.is_some(),
                "twitch" => twitch_language.is_some(),
                _ => x_announce.is_some(),
            };
            if !wanted {
                continue;
            }
            let Some(entry) = next
                .target_overrides
                .iter_mut()
                .find(|entry| entry.platform == platform)
            else {
                return AgentIntentOutcome::refused(format!(
                    "{} has no stream details in Videorc.",
                    metadata_platform_label(platform)
                ));
            };
            match platform {
                "youtube" => entry.youtube_made_for_kids = made_for_kids,
                "twitch" => entry.twitch_language = twitch_language.map(str::to_string),
                _ => entry.x_announce = x_announce,
            }
        }

        let payload = serde_json::to_value(&next).unwrap_or(Value::Null);
        let validation_raw = match self
            .backend
            .livestream_request(methods::METADATA_VALIDATE, payload.clone())
            .await
        {
            Ok(v) => v,
            Err(error) => return AgentIntentOutcome::refused(error.message),
        };
        let validation: Validation = match serde_json::from_value(validation_raw) {
            Ok(v) => v,
            Err(_) => {
                return AgentIntentOutcome::refused("Couldn't validate the stream details.");
            }
        };
        if !validation.valid {
            let message = validation
                .issues
                .iter()
                .map(|issue| match &issue.platform {
                    Some(platform) => {
                        format!("{}: {}", metadata_platform_label(platform), issue.message)
                    }
                    None => issue.message.clone(),
                })
                .collect::<Vec<_>>()
                .join(" ");
            return AgentIntentOutcome::refused(message);
        }

        let saved_raw = match self
            .backend
            .livestream_request(methods::METADATA_UPDATE, payload)
            .await
        {
            Ok(v) => v,
            Err(error) => return AgentIntentOutcome::refused(error.message),
        };
        let saved: MetadataDraft = serde_json::from_value(saved_raw).unwrap_or(next);
        self.apply_saved_metadata_draft(saved.clone(), Some(validation));
        AgentIntentOutcome::ok("Stream details saved.", draft_projection(&saved))
    }

    pub(super) async fn agent_set_destinations(&self, args: &Value) -> AgentIntentOutcome {
        if !self.is_connected() {
            return AgentIntentOutcome::refused(copy::UNAVAILABLE);
        }
        let asked = args
            .get("destinations")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if asked.is_empty() {
            return AgentIntentOutcome::refused(copy::DESTINATIONS_EMPTY);
        }
        if self.session_owns_transport() || self.go_live_now().pending {
            return AgentIntentOutcome::refused(copy::LOCKED);
        }

        let snapshot = self.snapshot();
        let entitlements = snapshot.entitlements.as_ref();
        let mut targets = stream_targets(&snapshot.settings.capture_doc);
        let mut enabled_ids: Vec<String> = targets
            .iter()
            .filter(|t| t.enabled)
            .map(|t| t.id.clone())
            .collect();

        let mut changes: Vec<(String, bool)> = Vec::new();
        let mut outputs: Vec<(String, TargetPatch)> = Vec::new();
        for entry in asked {
            let id = entry.get("id").and_then(Value::as_str);
            let on = entry.get("on").and_then(Value::as_bool);
            // Plan 266 M6: the destination's quality (its output preset, or
            // null for the stream's own) and its orientation (vertical makes
            // it the vertical stream's leg).
            let quality = entry.get("quality");
            let orientation = entry.get("orientation").and_then(Value::as_str);
            let Some(id) = id else {
                return AgentIntentOutcome::refused("Each destination needs its id.");
            };
            if on.is_none() && quality.is_none() && orientation.is_none() {
                return AgentIntentOutcome::refused(
                    "Say what to change for each destination: on, quality or orientation.",
                );
            }
            let Some(pos) = targets.iter().position(|t| t.id == id) else {
                return AgentIntentOutcome::refused(format!(
                    "No destination has the id \"{id}\". list_destinations gives the ids."
                ));
            };
            match destination_output(quality, orientation) {
                Ok(Some(output)) => outputs.push((id.to_string(), output)),
                Ok(None) => {}
                Err(reason) => return AgentIntentOutcome::refused(reason),
            }
            let Some(on) = on else {
                continue;
            };
            if on && !targets[pos].enabled {
                let gate = streaming_destination_enable_gate(entitlements, &enabled_ids, id);
                if !gate.allowed() {
                    return AgentIntentOutcome::refused(
                        gate.reason()
                            .unwrap_or("Multistreaming requires Videorc Premium.")
                            .to_string(),
                    );
                }
            }
            targets[pos].enabled = on;
            if on {
                if !enabled_ids.iter().any(|existing| existing == id) {
                    enabled_ids.push(id.to_string());
                }
            } else {
                enabled_ids.retain(|existing| existing != id);
            }
            changes.push((id.to_string(), on));
        }

        for (id, on) in changes {
            self.patch_stream_target(&id, TargetPatch::default().set("enabled", json!(on)))
                .await;
        }
        for (id, patch) in outputs {
            self.patch_stream_target(&id, patch).await;
        }

        let destinations: Vec<Value> = targets
            .iter()
            .map(|target| {
                json!({
                    "id": target.id,
                    "platform": target.platform,
                    "label": destination_label(&target.label),
                    "on": target.enabled,
                    "ready": start_ready(target),
                })
            })
            .collect();
        let on_labels: Vec<String> = targets
            .iter()
            .filter(|t| t.enabled)
            .map(|t| destination_label(&t.label))
            .collect();
        let message = if on_labels.is_empty() {
            "No destination is on for the next stream.".to_string()
        } else {
            format!("On for the next stream: {}.", on_labels.join(", "))
        };
        AgentIntentOutcome::ok(message, json!({ "destinations": destinations }))
    }

    /// Plan 266 M6: "Check this computer" on the Output page: the check
    /// runs at the selected output (the agent has no window, so no display
    /// size). Its result comes in `get_settings`; applying it stays the
    /// streamer's on the Output page.
    pub(super) async fn agent_run_performance_check(&self) -> AgentIntentOutcome {
        if self.session_owns_transport() {
            return AgentIntentOutcome::refused(copy::LOCKED);
        }
        let snapshot = self.snapshot();
        let separate = snapshot
            .settings
            .capture_doc
            .get("separateSourceRecordings")
            .and_then(|settings| settings.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let params =
            super::performance_check::ceiling(&snapshot.settings.capture.video, None, separate);
        let ceiling = json!({
            "width": params.ceiling_width,
            "height": params.ceiling_height,
            "fps": params.ceiling_fps,
        });
        match self.run_performance_check(params).await {
            Ok(()) => AgentIntentOutcome::ok(
                "The performance check is running. It takes about a minute; Videorc shows the result on the Output page.",
                json!({ "running": true, "ceiling": ceiling }),
            ),
            Err(message) => AgentIntentOutcome::refused(message),
        }
    }

    /// Plan 266 M6: the X live title while live (always asks first): the X
    /// destination's broadcast, as Go Live prepared it.
    pub(super) async fn agent_set_live_title(&self, args: &Value) -> AgentIntentOutcome {
        let Some(title) = args
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|title| !title.is_empty())
        else {
            return AgentIntentOutcome::refused(copy::LIVE_TITLE_MISSING);
        };
        let snapshot = self.snapshot();
        let targets = stream_targets(&snapshot.settings.capture_doc);
        if !targets
            .iter()
            .any(|target| target.platform == "x" && target.enabled)
        {
            return AgentIntentOutcome::refused(copy::NO_X);
        }
        // The Destinations panel's `liveXTarget`: on air (its status or the
        // session's runtime row) with a broadcast id. Go Live's id outlives
        // the stream, so an id alone is not enough.
        let runtimes =
            crate::livestream::setup::Runtime::read(&self.telemetry_now().stream_targets);
        let Some(x) = crate::livestream::x_live_edit::live_x_target(&targets, &runtimes) else {
            return AgentIntentOutcome::refused(copy::X_NOT_LIVE);
        };
        let broadcast_id = x.platform_broadcast_id.clone().unwrap_or_default();
        let mut params = json!({ "broadcastId": broadcast_id, "title": title });
        if let Some(account) = &x.account_id {
            params["accountId"] = json!(account);
        }
        match self
            .backend
            .livestream_request("streamTargets.x.updateBroadcast", params)
            .await
        {
            Ok(_) => AgentIntentOutcome::ok(
                "The title on X is updated.",
                json!({ "title": title, "destinations": ["x"] }),
            ),
            Err(error) => AgentIntentOutcome::refused(error.message),
        }
    }
}

/// `set_destinations`' quality and orientation as the destination's patch.
/// A quality is `TargetPatch::quality`'s: the preset with its bitrate, so a
/// new size never streams at the old rate. An orientation is written out
/// either way: a null falls back to the base target's, vertical for TikTok,
/// Instagram and YouTube Vertical.
fn destination_output(
    quality: Option<&Value>,
    orientation: Option<&str>,
) -> Result<Option<TargetPatch>, &'static str> {
    if quality.is_none() && orientation.is_none() {
        return Ok(None);
    }
    let mut output = TargetPatch::default();
    match quality {
        None => {}
        Some(Value::Null) => {
            output = output
                .set("outputPreset", Value::Null)
                .set("outputBitrateKbps", Value::Null);
        }
        Some(Value::String(preset)) => {
            let Some(spec) = super::capture_config::video_preset(preset) else {
                return Err(copy::QUALITY_UNKNOWN);
            };
            let kbps = crate::livestream::targets::preset_spec(preset)
                .map(|(.., kbps)| json!(kbps))
                .unwrap_or_else(|| spec["bitrateKbps"].clone());
            output = output
                .set("outputPreset", json!(preset))
                .set("outputBitrateKbps", kbps);
        }
        Some(_) => return Err(copy::QUALITY_UNKNOWN),
    }
    if let Some(orientation) = orientation {
        output = output.set(
            "outputOrientation",
            json!(if orientation == "vertical" {
                "vertical"
            } else {
                "horizontal"
            }),
        );
    }
    Ok(Some(output))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::livestream::targets::patch_target;

    /// Review #3155 (4, 5): a new quality brings its bitrate, and horizontal
    /// sticks on a destination whose base is vertical.
    #[test]
    fn a_destination_quality_brings_its_bitrate_and_horizontal_sticks() {
        let mut config = json!({ "streaming": { "targets": [{
            "id": "tiktok", "platform": "tiktok", "label": "TikTok", "enabled": true,
            "authMode": "manual-rtmp", "outputPreset": "tutorial-720p30",
            "outputBitrateKbps": 3000, "outputOrientation": "vertical"
        }] } });
        let patch = destination_output(Some(&json!("stream-1080p60")), Some("horizontal"))
            .unwrap()
            .unwrap();
        patch_target(&mut config, "tiktok", &patch, "2026-12-17T00:00:00Z");
        let target = &stream_targets(&config)[0];
        assert_eq!(target.output_preset.as_deref(), Some("stream-1080p60"));
        let (.., kbps) = crate::livestream::targets::preset_spec("stream-1080p60").unwrap();
        assert_eq!(target.output_bitrate_kbps, Some(kbps));
        assert_ne!(Some(kbps), Some(3000));
        assert_eq!(target.output_orientation.as_deref(), Some("horizontal"));
        assert_eq!(destination_output(None, None).unwrap().map(|_| ()), None);
        assert!(destination_output(Some(&json!("nope")), None).is_err());
    }
}
