//! Debug-only local RPC mock for Stream Manager Co-host pane parity proofs
//! (`P1256`-`P1280`). Intercepts Co-host, entitlements, overlay layout,
//! highlight, and moderation RPCs in memory with zero cloud AI spend and
//! records every mutation call for verification.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Map, Value, json};
use videorc_protocol::{EntitlementState, EntitlementTier, FeatureId};

use super::RpcError;
use crate::account::entitlements::default_basic_entitlements;
use crate::chat::model::LiveChatSnapshotWire;

/// Parameters accepted by debug-only `studio-cohost-parity-seed`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SmokeCohostParitySeed {
    pub clear: bool,
    pub premium: Option<bool>,
    pub on_air: Option<bool>,
    pub ai_consent: Option<bool>,
    pub posting_consent: Option<bool>,
    pub nudge_dismissed: Option<bool>,
    pub listen_prompt_dismissed: Option<bool>,
    pub chat: Option<LiveChatSnapshotWire>,
    pub settings: Option<Value>,
    pub state: Option<Value>,
    pub packs: Option<Value>,
    pub buddy: Option<Value>,
    pub overlay_layout: Option<Value>,
    pub highlight: Option<Value>,
    pub recap_draft_text: Option<String>,
    /// Optional community people returned by `cohost.community.person` / `list`.
    pub community_people: Option<Vec<Value>>,
    /// When true, clears previously recorded RPC mutation calls.
    pub reset_calls: bool,
}

/// Intercepted RPC response paired with synthetic backend events to broadcast.
pub type MockRpcResponse = (Result<Value, RpcError>, Vec<(String, Value)>);

#[derive(Debug, Clone)]
pub struct CohostParityMock {
    pub entitlements: Value,
    pub settings: Value,
    pub state: Value,
    pub packs: Value,
    pub buddy: Value,
    pub overlay_layout: Value,
    pub highlight: Value,
    pub recap_draft_text: String,
    pub community_people: Vec<Value>,
    pub max_tick_seq: u64,
    pub calls: Vec<Value>,
}

impl Default for CohostParityMock {
    fn default() -> Self {
        Self {
            entitlements: entitlements_json(true),
            settings: json!({
                "enabled": true,
                "sensitivity": "balanced",
                "listen": false,
                "autoChat": {
                    "talk": "bubble",
                    "answers": { "enabled": true, "cooldownSeconds": 20 },
                    "banter": { "enabled": true, "cooldownSeconds": 240 },
                    "greetings": { "enabled": true, "ai": true }
                }
            }),
            state: json!({
                "enabled": true,
                "status": "active",
                "tickSeq": 1,
                "questions": [],
                "flags": [],
                "alerts": [],
                "promises": [],
                "sayHi": [],
                "welcomeBack": [],
                "recentlyResolved": [],
                "utterances": []
            }),
            packs: json!([]),
            buddy: json!({
                "state": "idle",
                "bubble": null
            }),
            overlay_layout: json!({
                "buddy": {
                    "showOnStream": true,
                    "showInRecording": true
                }
            }),
            highlight: json!({ "phase": "idle" }),
            recap_draft_text:
                "Quick recap: we're walking through the Stream Manager Sidekick triage tools."
                    .to_string(),
            community_people: Vec::new(),
            max_tick_seq: 1,
            calls: Vec::new(),
        }
    }
}

pub fn entitlements_json(premium: bool) -> Value {
    let mut snapshot = default_basic_entitlements();
    if premium {
        snapshot.tier = EntitlementTier::Premium;
        for cap in &mut snapshot.capabilities {
            if matches!(
                cap.feature_id,
                FeatureId::CloudAi | FeatureId::NoiseCleanup | FeatureId::LiveCohost
            ) {
                cap.state = EntitlementState::Enabled;
                cap.reason = None;
            }
        }
    }
    serde_json::to_value(snapshot).unwrap_or(Value::Null)
}

fn iso_offset(seconds_from_now: u64) -> String {
    let target = SystemTime::now() + Duration::from_secs(seconds_from_now);
    let secs = target
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(|| "2099-01-01T00:00:00.000Z".to_string())
}

fn substitute_time_tokens(value: &mut Value) {
    match value {
        Value::String(s) if s == "__NOW__" => *s = iso_offset(0),
        Value::String(s) if s == "__FUTURE__" => *s = iso_offset(600),
        Value::Array(arr) => {
            for item in arr {
                substitute_time_tokens(item);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                substitute_time_tokens(item);
            }
        }
        _ => {}
    }
}

/// The `cohost.settings.set` blocks the backend replaces whole
/// (`CohostSettingsPatch`: "the whole persona", "the whole automatic chat
/// block", "the whole community block"); the mock must not deep-merge them,
/// or a partial patch that wipes a block for real passes here.
const WHOLE_SETTINGS_BLOCKS: [&str; 3] = ["autoChat", "persona", "community"];

/// `cohost.settings.set` as the backend applies it: top-level fields merge,
/// the [`WHOLE_SETTINGS_BLOCKS`] replace.
fn apply_settings_patch(settings: &mut Value, patch: &Value) {
    let (Some(dst), Some(src)) = (settings.as_object_mut(), patch.as_object()) else {
        return;
    };
    for (key, value) in src {
        if WHOLE_SETTINGS_BLOCKS.contains(&key.as_str()) {
            dst.insert(key.clone(), value.clone());
        } else if let (Some(existing), Some(_)) = (dst.get_mut(key), value.as_object())
            && existing.is_object()
        {
            merge_json_object(existing, value);
        } else {
            dst.insert(key.clone(), value.clone());
        }
    }
}

fn merge_json_object(target: &mut Value, patch: &Value) {
    let (Some(dst), Some(src)) = (target.as_object_mut(), patch.as_object()) else {
        return;
    };
    for (k, v) in src {
        if let (Some(existing), Some(_)) = (dst.get_mut(k), v.as_object())
            && existing.is_object()
        {
            merge_json_object(existing, v);
        } else {
            dst.insert(k.clone(), v.clone());
        }
    }
}

impl CohostParityMock {
    pub fn apply_seed(&mut self, seed: &SmokeCohostParitySeed) -> Vec<(String, Value)> {
        if seed.reset_calls {
            self.calls.clear();
        }
        if let Some(premium) = seed.premium {
            self.entitlements = entitlements_json(premium);
        }
        if let Some(settings) = &seed.settings {
            self.settings = settings.clone();
        }
        if let Some(state) = &seed.state {
            self.state = state.clone();
            substitute_time_tokens(&mut self.state);
            self.bump_tick();
        }
        if let Some(packs) = &seed.packs {
            self.packs = packs.clone();
        }
        if let Some(buddy) = &seed.buddy {
            self.buddy = buddy.clone();
            substitute_time_tokens(&mut self.buddy);
        }
        if let Some(layout) = &seed.overlay_layout {
            self.overlay_layout = layout.clone();
        }
        if let Some(highlight) = &seed.highlight {
            self.highlight = highlight.clone();
        }
        if let Some(recap) = &seed.recap_draft_text {
            self.recap_draft_text = recap.clone();
        }
        if let Some(people) = &seed.community_people {
            self.community_people = people.clone();
        }
        vec![
            ("account.changed".to_string(), json!({})),
            ("cohost.settings.changed".to_string(), self.settings.clone()),
            ("cohost.state".to_string(), self.state.clone()),
            ("cohost.buddy.state".to_string(), self.buddy.clone()),
            ("overlays.layout".to_string(), self.overlay_layout.clone()),
            (
                "comments.highlight.status".to_string(),
                self.highlight.clone(),
            ),
        ]
    }

    fn record(&mut self, method: &str, params: &Value) {
        self.calls.push(json!({
            "method": method,
            "params": params,
        }));
    }

    fn bump_tick(&mut self) {
        if let Some(obj) = self.state.as_object_mut() {
            let cur = obj.get("tickSeq").and_then(Value::as_u64).unwrap_or(0);
            self.max_tick_seq = self.max_tick_seq.max(cur).saturating_add(1);
            obj.insert("tickSeq".to_string(), json!(self.max_tick_seq));
        }
    }

    /// Returns `Some((result, events))` for intercepted Co-host / overlay /
    /// highlight / entitlements methods, or `None` to fall through to the real
    /// backend socket.
    pub fn handle_request(&mut self, method: &str, params: &Value) -> Option<MockRpcResponse> {
        match method {
            "entitlements.get" => Some((Ok(self.entitlements.clone()), Vec::new())),
            "cohost.settings.get" => Some((Ok(self.settings.clone()), Vec::new())),
            "cohost.settings.set" => {
                self.record(method, params);
                apply_settings_patch(&mut self.settings, params);
                if let Some(enabled) = params.get("enabled").and_then(Value::as_bool)
                    && let Some(obj) = self.state.as_object_mut()
                {
                    obj.insert("enabled".to_string(), json!(enabled));
                    obj.insert(
                        "status".to_string(),
                        json!(if enabled { "active" } else { "off" }),
                    );
                }
                let settings = self.settings.clone();
                let state = self.state.clone();
                Some((
                    Ok(settings.clone()),
                    vec![
                        ("cohost.settings.changed".to_string(), settings),
                        ("cohost.state".to_string(), state),
                    ],
                ))
            }
            "cohost.pet.list" => Some((Ok(self.packs.clone()), Vec::new())),
            "cohost.buddy.status" => Some((Ok(self.buddy.clone()), Vec::new())),
            "overlays.layout.get" => Some((Ok(self.overlay_layout.clone()), Vec::new())),
            "overlays.layout.set" => {
                self.record(method, params);
                if params.is_object() {
                    self.overlay_layout = params.clone();
                }
                let layout = self.overlay_layout.clone();
                Some((
                    Ok(layout.clone()),
                    vec![("overlays.layout".to_string(), layout)],
                ))
            }
            "comments.highlight.status" => Some((Ok(self.highlight.clone()), Vec::new())),
            "comments.highlight.set" => {
                self.record(method, params);
                let message_id = params
                    .get("messageId")
                    .and_then(Value::as_str)
                    .or_else(|| {
                        params
                            .get("comment")
                            .and_then(|c| c.get("messageId"))
                            .and_then(Value::as_str)
                    })
                    .unwrap_or("msg-1")
                    .to_string();
                let mut next = Map::new();
                next.insert("phase".to_string(), json!("live"));
                next.insert("messageId".to_string(), json!(message_id));
                self.highlight = Value::Object(next);
                let hl = self.highlight.clone();
                Some((
                    Ok(hl.clone()),
                    vec![("comments.highlight.status".to_string(), hl)],
                ))
            }
            "comments.highlight.clear" => {
                self.record(method, params);
                self.highlight = json!({ "phase": "idle" });
                let hl = self.highlight.clone();
                Some((
                    Ok(hl.clone()),
                    vec![("comments.highlight.status".to_string(), hl)],
                ))
            }
            "cohost.question.answered" => {
                self.record(method, params);
                let qid = params
                    .get("questionId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let mut removed = None;
                if let Some(list) = self
                    .state
                    .get_mut("questions")
                    .and_then(Value::as_array_mut)
                    && let Some(pos) = list
                        .iter()
                        .position(|q| q.get("id").and_then(Value::as_str) == Some(qid))
                {
                    removed = Some(list.remove(pos));
                }
                if let Some(q) = removed {
                    let resolved = json!({
                        "question": q,
                        "resolvedAt": iso_offset(0),
                    });
                    if let Some(rr) = self
                        .state
                        .get_mut("recentlyResolved")
                        .and_then(Value::as_array_mut)
                    {
                        rr.insert(0, resolved);
                    }
                }
                self.bump_tick();
                let state = self.state.clone();
                Some((Ok(state.clone()), vec![("cohost.state".to_string(), state)]))
            }
            "cohost.question.dismiss" => {
                self.record(method, params);
                let qid = params
                    .get("questionId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let Some(list) = self
                    .state
                    .get_mut("questions")
                    .and_then(Value::as_array_mut)
                {
                    list.retain(|q| q.get("id").and_then(Value::as_str) != Some(qid));
                }
                self.bump_tick();
                let state = self.state.clone();
                Some((Ok(state.clone()), vec![("cohost.state".to_string(), state)]))
            }
            "cohost.question.restore" => {
                self.record(method, params);
                let qid = params
                    .get("questionId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let mut restored = None;
                if let Some(rr) = self
                    .state
                    .get_mut("recentlyResolved")
                    .and_then(Value::as_array_mut)
                    && let Some(pos) = rr.iter().position(|entry| {
                        entry
                            .get("question")
                            .and_then(|q| q.get("id"))
                            .and_then(Value::as_str)
                            == Some(qid)
                    })
                {
                    restored = Some(rr.remove(pos));
                }
                if let Some(item) = restored
                    && let Some(list) = self
                        .state
                        .get_mut("questions")
                        .and_then(Value::as_array_mut)
                {
                    let question = item.get("question").cloned().unwrap_or_else(|| {
                        json!({
                            "id": qid,
                            "text": "Restored question",
                            "priority": "high",
                            "askers": ["Viewer"],
                            "platforms": ["twitch"],
                            "messageIds": ["msg-restored"],
                            "suggestedReply": "Happy to clarify that!"
                        })
                    });
                    list.insert(0, question);
                }
                self.bump_tick();
                let state = self.state.clone();
                Some((Ok(state.clone()), vec![("cohost.state".to_string(), state)]))
            }
            "cohost.flag.dismiss" => {
                self.record(method, params);
                let mid = params
                    .get("messageId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let Some(list) = self.state.get_mut("flags").and_then(Value::as_array_mut) {
                    list.retain(|f| f.get("messageId").and_then(Value::as_str) != Some(mid));
                }
                self.bump_tick();
                let state = self.state.clone();
                Some((Ok(state.clone()), vec![("cohost.state".to_string(), state)]))
            }
            "cohost.promise.done" | "cohost.promise.dismiss" => {
                self.record(method, params);
                let pid = params
                    .get("promiseId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let Some(list) = self.state.get_mut("promises").and_then(Value::as_array_mut) {
                    list.retain(|p| p.get("id").and_then(Value::as_str) != Some(pid));
                }
                self.bump_tick();
                let state = self.state.clone();
                Some((Ok(state.clone()), vec![("cohost.state".to_string(), state)]))
            }
            "cohost.recap.draft" => {
                self.record(method, params);
                let recap = json!({
                    "text": self.recap_draft_text,
                    "at": iso_offset(0),
                    "expiresAt": iso_offset(600),
                });
                if let Some(obj) = self.state.as_object_mut() {
                    obj.insert("recap".to_string(), recap);
                }
                self.bump_tick();
                let state = self.state.clone();
                Some((Ok(state.clone()), vec![("cohost.state".to_string(), state)]))
            }
            "cohost.recap.dismiss" => {
                self.record(method, params);
                if let Some(obj) = self.state.as_object_mut() {
                    obj.remove("recap");
                }
                self.bump_tick();
                let state = self.state.clone();
                Some((Ok(state.clone()), vec![("cohost.state".to_string(), state)]))
            }
            "cohost.author.greeted" => {
                self.record(method, params);
                let author_key = params
                    .get("authorKey")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let Some(list) = self.state.get_mut("sayHi").and_then(Value::as_array_mut) {
                    list.retain(|a| a.get("authorKey").and_then(Value::as_str) != Some(author_key));
                }
                self.bump_tick();
                let state = self.state.clone();
                Some((Ok(state.clone()), vec![("cohost.state".to_string(), state)]))
            }
            "cohost.community.wave" => {
                self.record(method, params);
                let person_id = params
                    .get("personId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let Some(list) = self
                    .state
                    .get_mut("welcomeBack")
                    .and_then(Value::as_array_mut)
                {
                    list.retain(|p| p.get("personId").and_then(Value::as_str) != Some(person_id));
                }
                let state = self.state.clone();
                Some((
                    Ok(json!({ "ok": true })),
                    vec![("cohost.state".to_string(), state)],
                ))
            }
            "cohost.pet.react" => {
                self.record(method, params);
                let reaction = params
                    .get("reaction")
                    .and_then(Value::as_str)
                    .unwrap_or("laugh");
                if let Some(obj) = self.buddy.as_object_mut() {
                    obj.insert("state".to_string(), json!(reaction));
                }
                let buddy = self.buddy.clone();
                Some((
                    Ok(json!({ "ok": true })),
                    vec![("cohost.buddy.state".to_string(), buddy)],
                ))
            }
            "cohost.utterance.say" => {
                self.record(method, params);
                let text = params
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let state_name = params
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("talk");
                if let Some(obj) = self.buddy.as_object_mut() {
                    obj.insert("state".to_string(), json!(state_name));
                    obj.insert(
                        "bubble".to_string(),
                        json!({ "text": text, "until": iso_offset(300) }),
                    );
                }
                let buddy = self.buddy.clone();
                Some((
                    Ok(json!({ "ok": true })),
                    vec![("cohost.buddy.state".to_string(), buddy)],
                ))
            }
            "cohost.community.person" => {
                self.record(method, params);
                let person_id = params.get("personId").and_then(Value::as_str);
                let platform = params.get("platform").and_then(Value::as_str);
                let author_id = params.get("authorId").and_then(Value::as_str);
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Viewer");
                let account_key = match (platform, author_id) {
                    (Some(p), Some(a)) => Some(format!("{p}:{a}")),
                    _ => None,
                };
                let found = self.community_people.iter().find(|person| {
                    if let Some(pid) = person_id
                        && person.get("id").and_then(Value::as_str) == Some(pid)
                    {
                        return true;
                    }
                    if let Some(key) = account_key.as_deref()
                        && person
                            .get("accounts")
                            .and_then(Value::as_array)
                            .is_some_and(|accounts| {
                                accounts.iter().any(|acc| {
                                    acc.get("accountKey").and_then(Value::as_str) == Some(key)
                                })
                            })
                    {
                        return true;
                    }
                    false
                });
                let response = found.cloned().unwrap_or_else(|| {
                    json!({
                        "id": "",
                        "name": name,
                        "accounts": [],
                        "streams": 0,
                        "messages": 0,
                        "inARow": 0,
                        "bestInARow": 0,
                        "regular": false,
                        "support": {
                            "bits": 0,
                            "kicks": 0,
                            "giftedSubs": 0,
                            "subMonths": 0,
                            "tips": {}
                        },
                        "note": "",
                        "status": "normal",
                        "platforms": platform.map(|p| vec![p]).unwrap_or_default(),
                        "memories": [],
                        "youtube": platform == Some("youtube"),
                    })
                });
                Some((Ok(response), Vec::new()))
            }
            "cohost.community.update" => {
                self.record(method, params);
                let person_id = params
                    .get("personId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let mut updated = None;
                for person in &mut self.community_people {
                    if person.get("id").and_then(Value::as_str) == Some(person_id) {
                        if let Some(obj) = person.as_object_mut() {
                            if let Some(status) = params.get("status").and_then(Value::as_str) {
                                obj.insert("status".to_string(), json!(status));
                            }
                            if let Some(note) = params.get("note").and_then(Value::as_str) {
                                obj.insert("note".to_string(), json!(note));
                            }
                        }
                        updated = Some(person.clone());
                        break;
                    }
                }
                let result = updated.unwrap_or_else(|| {
                    json!({
                        "id": person_id,
                        "status": params.get("status").and_then(Value::as_str).unwrap_or("normal"),
                    })
                });
                Some((Ok(result), Vec::new()))
            }
            "cohost.community.list" => {
                // `CommunityListParams` reads `query` only; an unknown key
                // (the card's old `search`) filters nothing for real.
                let query = params
                    .get("query")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase();
                let people: Vec<Value> = self
                    .community_people
                    .iter()
                    .filter(|person| {
                        query.is_empty()
                            || person
                                .get("name")
                                .and_then(Value::as_str)
                                .is_some_and(|n| n.to_lowercase().contains(&query))
                    })
                    .cloned()
                    .collect();
                Some((Ok(json!({ "people": people })), Vec::new()))
            }
            "cohost.community.link" => {
                self.record(method, params);
                Some((Ok(json!({ "ok": true })), Vec::new()))
            }
            "liveChat.moderation.request" => {
                self.record(method, params);
                let mid = params
                    .get("messageId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let Some(list) = self.state.get_mut("flags").and_then(Value::as_array_mut) {
                    list.retain(|f| f.get("messageId").and_then(Value::as_str) != Some(mid));
                }
                let state = self.state.clone();
                Some((
                    Ok(json!({ "ok": true })),
                    vec![("cohost.state".to_string(), state)],
                ))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bug hunt 2026-12-19 2.1: the mock deep-merged `autoChat`, so a
    /// partial `{ talk }` patch that wipes Greetings, Answers and Banter on
    /// the real backend kept them here. It replaces the block, as the
    /// backend's `CohostSettings::apply` does; other fields still merge.
    #[test]
    fn settings_set_replaces_the_whole_blocks_like_the_backend() {
        let mut mock = CohostParityMock::default();
        mock.handle_request(
            "cohost.settings.set",
            &json!({ "autoChat": { "talk": "suggest" }, "listen": true }),
        )
        .unwrap()
        .0
        .unwrap();
        let auto_chat = &mock.settings["autoChat"];
        assert_eq!(auto_chat["talk"], "suggest");
        assert!(
            auto_chat.get("answers").is_none() && auto_chat.get("banter").is_none(),
            "a partial block replaces the stored one: {auto_chat}"
        );
        assert_eq!(mock.settings["listen"], true);
        assert_eq!(mock.settings["sensitivity"], "balanced", "untouched");
    }

    /// Bug hunt 2026-12-19 3.3: `cohost.community.list` filters on `query`;
    /// the mock also read `search`, hiding the card's wrong key.
    #[test]
    fn community_list_filters_on_query_only() {
        let mut mock = CohostParityMock {
            community_people: vec![
                json!({ "id": "p1", "name": "Casey" }),
                json!({ "id": "p2", "name": "Robin" }),
            ],
            ..CohostParityMock::default()
        };
        let count = |mock: &mut CohostParityMock, params: Value| {
            mock.handle_request("cohost.community.list", &params)
                .unwrap()
                .0
                .unwrap()["people"]
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!(count(&mut mock, json!({ "query": "cas" })), 1);
        assert_eq!(count(&mut mock, json!({ "search": "cas" })), 2);
    }
}
