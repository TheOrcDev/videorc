//! The agent tool catalog (plan 209 S1): what AI agents may ask Videorc to
//! do, read from `protocol-fixtures/agent-tools.json` at compile time.
//!
//! One catalog names every tool, its schemas, its MCP hints, where it runs
//! (`backend` or `studio`), whether Buddy may use it (D15), whether it earns a
//! Studio notice (D11) and its rate family (Security table). The backend's
//! `/mcp` endpoint, the `videorc-mcp` bridge, the renderer and the Buddy
//! planner request all read it; `apps/desktop/src/shared/agent-tools.ts` is
//! its TypeScript twin and a test on each side pins them to the same file.
//!
//! This module depends on `serde` and `serde_json` only: the bridge binary
//! includes it by `#[path]` and must stay free of the backend's other
//! modules.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The catalog as shipped, byte for byte.
pub const CATALOG_JSON: &str = include_str!("../../../protocol-fixtures/agent-tools.json");

/// Plan 266 Q4: about 86 tools, listed per agent's tool sets (D3), never
/// two hundred eighty (plan 209 D10).
pub const MAX_TOOLS: usize = 90;
pub const MAX_TOOL_NAME_CHARS: usize = 40;
/// Every description says when to use the tool and what the streamer sees,
/// in one to three sentences.
pub const MIN_DESCRIPTION_CHARS: usize = 40;
pub const MAX_DESCRIPTION_CHARS: usize = 400;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentToolCatalog {
    pub version: u32,
    /// The server name agent apps show (`mcp__videorc__…`), D21.
    pub server_name: String,
    pub server_title: String,
    /// The `initialize` result's instructions.
    pub instructions: String,
    pub tools: Vec<AgentTool>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTool {
    pub name: String,
    pub title: String,
    pub description: String,
    /// JSON Schema 2020-12, the subset `compile_schema` accepts.
    pub input_schema: Value,
    pub output_schema: Value,
    pub annotations: AgentToolAnnotations,
    pub runs_in: AgentToolRunsIn,
    /// D15: Buddy's planner may return this tool.
    pub buddy: bool,
    /// D11: the Studio shows a notice naming the agent when it runs.
    pub on_air: bool,
    pub rate_family: AgentRateFamily,
    /// The notice sentence, with `{agent}` and `{field}` placeholders filled
    /// from the call's arguments, then its structured result (`fill_notice`).
    pub notice: Option<String>,
    /// Plan 266 D3: the tool set it belongs to. `tools/list` lists only the
    /// calling agent's sets; a call outside them is refused (`not-allowed`).
    pub set: AgentToolSet,
    /// Plan 266 D5: the Studio apps that can run it. While an Electron
    /// Studio is attached a GPUI-only tool is hidden and refused
    /// (`not-in-this-app`).
    pub apps: Vec<AgentApp>,
    /// Plan 266 R7: argument paths (`microphone.noiseReduction`) an Electron
    /// Studio can't run. Stripped from Electron's `tools/list` and refused
    /// there with `not-in-this-app`, never ignored.
    pub gpui_only: Vec<String>,
    /// Plan 266 R5: the plan that added the tool (209 or 266). Agents saved
    /// before plan 266 keep exactly the `since: 209` tools.
    pub since: u32,
    /// Plan 266 D2: whether the streamer is asked first, in the Studio.
    pub confirm: AgentToolConfirm,
    /// Plan 266 D2: ask only when one of these arguments holds one of the
    /// listed values (`true` matches any value given). `None`: every call
    /// that `confirm` covers asks.
    pub ask_when: Option<serde_json::Map<String, Value>>,
    /// Plan 266 R3: these argument values ask too, but only for agents with
    /// the switch on (a chat command's reply is public; its delete always
    /// asks through `confirm` and `askWhen`).
    pub switch_when: Option<serde_json::Map<String, Value>>,
    /// The ask card's sentence ("{agent} wants to delete a scene."), filled
    /// like the notice. Present exactly when `confirm` is not `never`.
    pub ask: Option<String>,
}

/// Plan 266 D3: the tool sets a streamer turns on per agent.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum AgentToolSet {
    Look,
    RunTheShow,
    Arrange,
    ChatAndSidekick,
    GoLive,
    Library,
    Setup,
    CloudRoom,
}

impl AgentToolSet {
    pub const ALL: [AgentToolSet; 8] = [
        AgentToolSet::Look,
        AgentToolSet::RunTheShow,
        AgentToolSet::Arrange,
        AgentToolSet::ChatAndSidekick,
        AgentToolSet::GoLive,
        AgentToolSet::Library,
        AgentToolSet::Setup,
        AgentToolSet::CloudRoom,
    ];

    /// The sets that hold the 44 tools agents had before plan 266: agents
    /// connected before it (and clients that don't name sets) keep every
    /// tool they could call.
    pub const LEGACY: [AgentToolSet; 7] = [
        AgentToolSet::Look,
        AgentToolSet::RunTheShow,
        AgentToolSet::Arrange,
        AgentToolSet::ChatAndSidekick,
        AgentToolSet::GoLive,
        AgentToolSet::Library,
        AgentToolSet::Setup,
    ];

    /// The set's name in Settings and in refusal sentences.
    pub fn label(self) -> &'static str {
        match self {
            AgentToolSet::Look => "Look",
            AgentToolSet::RunTheShow => "Run the show",
            AgentToolSet::Arrange => "Arrange",
            AgentToolSet::ChatAndSidekick => "Chat and Sidekick",
            AgentToolSet::GoLive => "Go live",
            AgentToolSet::Library => "Library",
            AgentToolSet::Setup => "Setup",
            AgentToolSet::CloudRoom => "Cloud room",
        }
    }
}

/// Plan 266 D5: which Studio app runs a tool.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum AgentApp {
    Gpui,
    Electron,
}

/// Plan 266 D2: when the streamer is asked first.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AgentToolConfirm {
    /// Runs when called (plan 209 D2).
    Never,
    /// Always asks (narrowed by `askWhen`).
    Ask,
    /// Asks only for agents with "Ask before public or hard-to-undo
    /// actions" on (Q1), narrowed by `askWhen`; `stop` asks only while live.
    Switch,
}

/// MCP tool annotations. All hints, honest ones (D2).
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentToolAnnotations {
    pub read_only_hint: bool,
    pub destructive_hint: bool,
    pub idempotent_hint: bool,
    pub open_world_hint: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AgentToolRunsIn {
    /// The same Rust function its RPC calls.
    Backend,
    /// Relayed to the renderer's Studio action executor.
    Studio,
}

/// The per-agent rate families from the plan's Security table. The limits
/// themselves live beside the limiter in `agent_mcp.rs`.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum AgentRateFamily {
    Read,
    /// `get_picture`: a read that encodes a JPEG (review fix 11).
    Picture,
    Action,
    /// `stop`: never held back by `go_live`'s budget (review fix 4).
    Stop,
    Chat,
    Removal,
    Session,
}

/// The compiled-in catalog. The fixture is validated by `parse_catalog` on
/// first use; a broken fixture cannot ship because both test suites parse it.
pub fn catalog() -> &'static AgentToolCatalog {
    static CATALOG: OnceLock<AgentToolCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        parse_catalog(CATALOG_JSON).expect("protocol-fixtures/agent-tools.json is valid")
    })
}

/// Parse and check a catalog: unique snake_case names, at most `MAX_TOOLS`,
/// and every schema compiles.
pub fn parse_catalog(json: &str) -> Result<AgentToolCatalog, String> {
    let catalog: AgentToolCatalog =
        serde_json::from_str(json).map_err(|error| format!("agent-tools.json: {error}"))?;
    if catalog.tools.len() > MAX_TOOLS {
        return Err(format!(
            "agent-tools.json lists {} tools; the catalog holds at most {MAX_TOOLS}.",
            catalog.tools.len()
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for tool in &catalog.tools {
        if !is_snake_case_name(&tool.name) {
            return Err(format!(
                "Tool name `{}` must be snake_case (a to z, 0 to 9, underscores), 1 to {MAX_TOOL_NAME_CHARS} characters.",
                tool.name
            ));
        }
        if !seen.insert(tool.name.as_str()) {
            return Err(format!("Tool name `{}` is listed twice.", tool.name));
        }
        if tool.title.trim().is_empty() {
            return Err(format!("Tool `{}` needs a title.", tool.name));
        }
        let description_chars = tool.description.chars().count();
        if !(MIN_DESCRIPTION_CHARS..=MAX_DESCRIPTION_CHARS).contains(&description_chars) {
            return Err(format!(
                "Tool `{}` description is {description_chars} characters; it must be {MIN_DESCRIPTION_CHARS} to {MAX_DESCRIPTION_CHARS}.",
                tool.name
            ));
        }
        compile_schema(&tool.input_schema)
            .map_err(|error| format!("Tool `{}` inputSchema: {error}", tool.name))?;
        compile_schema(&tool.output_schema)
            .map_err(|error| format!("Tool `{}` outputSchema: {error}", tool.name))?;
        if tool.input_schema.get("type") != Some(&Value::String("object".to_string())) {
            return Err(format!(
                "Tool `{}` inputSchema must be an object schema.",
                tool.name
            ));
        }
        if tool.on_air != tool.notice.is_some() {
            return Err(format!(
                "Tool `{}`: onAir tools carry a notice sentence and only they do.",
                tool.name
            ));
        }
        check_plan_266_fields(tool)?;
    }
    Ok(catalog)
}

/// The object schema under a list schema's `items`, or the schema itself.
fn through_items(schema: &Value) -> &Value {
    schema.get("items").unwrap_or(schema)
}

/// `a.b` names `properties.a.properties.b` in an object schema; a list on
/// the way is stepped through (`destinations.quality`: each item's).
fn schema_has_path(schema: &Value, path: &str) -> bool {
    // `a.b=value`: one value of an enum argument is GPUI only (R7).
    if let Some((path, value)) = path.split_once('=') {
        return schema_at(schema, path).is_some_and(|at| {
            at.get("enum")
                .and_then(Value::as_array)
                .is_some_and(|values| values.iter().any(|v| v.as_str() == Some(value)))
        });
    }
    schema_at(schema, path).is_some()
}

fn schema_at<'a>(schema: &'a Value, path: &str) -> Option<&'a Value> {
    let mut at = schema;
    for part in path.split('.') {
        at = through_items(at).get("properties")?.get(part)?;
    }
    Some(at)
}

/// Remove `a.b` from an object schema (and from its `required`), stepping
/// through lists.
fn strip_schema_path(schema: &mut Value, path: &str) {
    if let Some((path, value)) = path.split_once('=') {
        strip_enum_value(schema, path, value);
        return;
    }
    let mut parts: Vec<&str> = path.split('.').collect();
    let Some(last) = parts.pop() else {
        return;
    };
    let mut at = schema;
    for part in parts {
        if at.get("items").is_some() {
            at = &mut at["items"];
        }
        match at
            .get_mut("properties")
            .and_then(|properties| properties.get_mut(part))
        {
            Some(next) => at = next,
            None => return,
        }
    }
    if at.get("items").is_some() {
        at = &mut at["items"];
    }
    if let Some(properties) = at.get_mut("properties").and_then(Value::as_object_mut) {
        properties.remove(last);
    }
    if let Some(required) = at.get_mut("required").and_then(Value::as_array_mut) {
        required.retain(|name| name.as_str() != Some(last));
    }
}

/// Whether `a.b` is present (and not null) in a call's arguments; through
/// a list, in any of its items.
/// Remove one value from the enum at `a.b`, stepping through lists.
fn strip_enum_value(schema: &mut Value, path: &str, value: &str) {
    let mut at = schema;
    for part in path.split('.') {
        if at.get("items").is_some() {
            at = &mut at["items"];
        }
        match at
            .get_mut("properties")
            .and_then(|properties| properties.get_mut(part))
        {
            Some(next) => at = next,
            None => return,
        }
    }
    if let Some(values) = at.get_mut("enum").and_then(Value::as_array_mut) {
        values.retain(|v| v.as_str() != Some(value));
    }
}

fn arguments_have_path(arguments: &Value, path: &str) -> bool {
    if let Some((path, value)) = path.split_once('=') {
        return arguments_have_value(arguments, path, value);
    }
    if let Some(items) = arguments.as_array() {
        return items.iter().any(|item| arguments_have_path(item, path));
    }
    match path.split_once('.') {
        None => arguments.get(path).is_some_and(|value| !value.is_null()),
        Some((first, rest)) => arguments
            .get(first)
            .is_some_and(|next| arguments_have_path(next, rest)),
    }
}

fn arguments_have_value(arguments: &Value, path: &str, value: &str) -> bool {
    if let Some(items) = arguments.as_array() {
        return items
            .iter()
            .any(|item| arguments_have_value(item, path, value));
    }
    match path.split_once('.') {
        None => arguments.get(path).and_then(Value::as_str) == Some(value),
        Some((first, rest)) => arguments
            .get(first)
            .is_some_and(|next| arguments_have_value(next, rest, value)),
    }
}

/// Plan 266: `apps`, `confirm`, `askWhen` and `ask` agree with each other
/// and with the input schema.
fn check_plan_266_fields(tool: &AgentTool) -> Result<(), String> {
    let name = &tool.name;
    if tool.apps.is_empty() {
        return Err(format!("Tool `{name}` must name at least one app."));
    }
    if tool.apps.len() == 2 && tool.apps[0] == tool.apps[1] {
        return Err(format!("Tool `{name}` names an app twice."));
    }
    if tool.since != 209 && tool.since != 266 {
        return Err(format!("Tool `{name}`: since is 209 or 266."));
    }
    if tool.since == 209 && !tool.apps.contains(&AgentApp::Electron) {
        return Err(format!(
            "Tool `{name}`: a plan 209 tool still runs in the Electron Studio."
        ));
    }
    for path in &tool.gpui_only {
        if !schema_has_path(&tool.input_schema, path) {
            return Err(format!(
                "Tool `{name}`: gpuiOnly names `{path}`, which is not an argument."
            ));
        }
    }
    let asks = tool.confirm != AgentToolConfirm::Never || tool.switch_when.is_some();
    if asks != tool.ask.is_some() {
        return Err(format!(
            "Tool `{name}`: a tool that can ask carries an ask sentence and only it does."
        ));
    }
    if tool
        .ask
        .as_deref()
        .is_some_and(|text| !text.contains("{agent}"))
    {
        return Err(format!("Tool `{name}`: the ask sentence names the agent."));
    }
    for (label, when) in [("switchWhen", &tool.switch_when)] {
        let Some(when) = when else {
            continue;
        };
        let properties = tool
            .input_schema
            .get("properties")
            .and_then(Value::as_object);
        for (field, values) in when {
            if !properties.is_some_and(|properties| properties.contains_key(field))
                || !values.as_array().is_some_and(|values| !values.is_empty())
            {
                return Err(format!(
                    "Tool `{name}`: {label}.{field} must be an argument with the values that ask."
                ));
            }
        }
    }
    if let Some(when) = &tool.ask_when {
        if tool.confirm == AgentToolConfirm::Never {
            return Err(format!(
                "Tool `{name}`: askWhen needs confirm ask or switch."
            ));
        }
        if when.is_empty() {
            return Err(format!(
                "Tool `{name}`: askWhen names at least one argument."
            ));
        }
        let properties = tool
            .input_schema
            .get("properties")
            .and_then(Value::as_object);
        for (field, values) in when {
            if !properties.is_some_and(|properties| properties.contains_key(field)) {
                return Err(format!(
                    "Tool `{name}`: askWhen names `{field}`, which is not an argument."
                ));
            }
            if !values.as_array().is_some_and(|values| !values.is_empty()) {
                return Err(format!(
                    "Tool `{name}`: askWhen.{field} must list the values that ask."
                ));
            }
        }
    }
    // The read tools never ask, and every read is in Look.
    let read = tool.annotations.read_only_hint;
    if read && asks {
        return Err(format!("Tool `{name}`: a read never asks first."));
    }
    if read != (tool.set == AgentToolSet::Look) {
        return Err(format!(
            "Tool `{name}`: every read tool is in Look, and only reads are."
        ));
    }
    Ok(())
}

pub fn is_snake_case_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_TOOL_NAME_CHARS
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        && !name.starts_with('_')
        && !name.ends_with('_')
        && !name.contains("__")
}

impl AgentToolCatalog {
    pub fn tool(&self, name: &str) -> Option<&AgentTool> {
        self.tools.iter().find(|tool| tool.name == name)
    }

    /// The whole catalog's `tools/list` array (tests and the MCPB manifest
    /// read the fixture itself).
    #[cfg(test)]
    pub fn mcp_tools(&self) -> Vec<Value> {
        self.tools.iter().map(AgentTool::mcp_tool).collect()
    }

    /// Plan 266 D3 and D5: the `tools/list` an agent with these sets gets
    /// while `attached` is the Studio app (`None`: no Studio attached, the
    /// whole catalog filtered by sets).
    pub fn mcp_tools_for(&self, grant: &AgentGrant, attached: Option<AgentApp>) -> Vec<Value> {
        self.tools
            .iter()
            .filter(|tool| tool.granted(grant) && tool.runs_in_app(attached))
            .map(|tool| tool.mcp_tool_for(attached))
            .collect()
    }
}

/// What one agent may call (plan 266 D3, R5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentGrant {
    pub sets: Vec<AgentToolSet>,
    /// R5: an agent saved before plan 266 keeps exactly the `since: 209`
    /// tools until the streamer changes its sets.
    pub plan_209_only: bool,
}

impl AgentGrant {
    pub fn sets(sets: &[AgentToolSet]) -> Self {
        Self {
            sets: sets.to_vec(),
            plan_209_only: false,
        }
    }

    /// The grant of an agent saved before plan 266.
    #[cfg(test)]
    pub fn plan_209() -> Self {
        Self {
            sets: AgentToolSet::LEGACY.to_vec(),
            plan_209_only: true,
        }
    }
}

/// Plan 266 M10 (R1): the tools that always ask while a Cloud room is open.
pub const ROOM_ALWAYS_ASKS: [&str; 2] = ["go_live", "stop"];

impl AgentTool {
    /// Plan 266 D3, R5: whether an agent with this grant may call it.
    pub fn granted(&self, grant: &AgentGrant) -> bool {
        grant.sets.contains(&self.set) && (!grant.plan_209_only || self.since == 209)
    }

    /// The MCP `Tool` for the attached Studio app: on Electron, without the
    /// arguments only the GPUI Studio runs (R7).
    pub fn mcp_tool_for(&self, attached: Option<AgentApp>) -> Value {
        let mut tool = self.mcp_tool();
        if attached == Some(AgentApp::Electron) {
            for path in &self.gpui_only {
                strip_schema_path(&mut tool["inputSchema"], path);
            }
        }
        tool
    }

    /// R7: the first GPUI-only argument this call gives, if any.
    pub fn gpui_only_argument(&self, arguments: &Value) -> Option<&str> {
        self.gpui_only
            .iter()
            .find(|path| arguments_have_path(arguments, path))
            .map(String::as_str)
    }

    /// Plan 266 D5: whether `attached` (the Studio app, if any) can run it.
    pub fn runs_in_app(&self, attached: Option<AgentApp>) -> bool {
        attached.is_none_or(|app| self.apps.contains(&app))
    }

    /// Plan 266 D2: whether this call waits for the streamer's Allow.
    /// `ask_first` is the agent's "Ask before public or hard-to-undo
    /// actions" switch; `live` says a livestream runs (only `stop` reads it).
    #[cfg(test)]
    pub fn asks_for(&self, arguments: &Value, ask_first: bool, live: bool) -> bool {
        self.asks_for_in(arguments, ask_first, live, false)
    }

    /// `asks_for` with the Cloud room's state: M10 (R1) — with a room open,
    /// `go_live` and `stop` always ask, switch or not.
    pub fn asks_for_in(
        &self,
        arguments: &Value,
        ask_first: bool,
        live: bool,
        in_room: bool,
    ) -> bool {
        if in_room && ROOM_ALWAYS_ASKS.contains(&self.name.as_str()) {
            return true;
        }
        let covered = match self.confirm {
            AgentToolConfirm::Never => false,
            AgentToolConfirm::Ask => true,
            AgentToolConfirm::Switch => ask_first && (self.name != "stop" || live),
        };
        let always = covered
            && self
                .ask_when
                .as_ref()
                .is_none_or(|when| when_matches(when, arguments));
        let switched = ask_first
            && self
                .switch_when
                .as_ref()
                .is_some_and(|when| when_matches(when, arguments));
        always || switched
    }

    /// The ask card's sentence, filled like the notice (`fill_notice`).
    #[cfg(test)]
    pub fn fill_ask(&self, agent: &str, arguments: &Value) -> Option<String> {
        let text = self.ask.as_ref()?;
        Some(fill_placeholders(text, agent, arguments, None))
    }

    /// `fill_ask` with the facts the card reads from Videorc's state
    /// (`agent_confirm::ask_facts`): the arguments first, then the facts.
    pub fn fill_ask_with(&self, agent: &str, arguments: &Value, facts: &Value) -> Option<String> {
        let text = self.ask.as_ref()?;
        Some(fill_placeholders(text, agent, arguments, Some(facts)))
    }

    /// The MCP `Tool` wire shape: name, title, description, both schemas and
    /// the annotations. The catalog's own fields (`runsIn`, `buddy`, …) stay
    /// inside Videorc.
    pub fn mcp_tool(&self) -> Value {
        serde_json::json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "inputSchema": self.input_schema,
            "outputSchema": self.output_schema,
            "annotations": self.annotations,
        })
    }

    /// Check a call's arguments against the input schema. The sentence names
    /// the argument so an agent can fix the call.
    pub fn validate_arguments(&self, arguments: &Value) -> Result<(), String> {
        validate_value(&self.input_schema, arguments, "arguments")
    }

    /// D11: the notice sentence with `{agent}` and every `{field}` filled,
    /// fields from the call's arguments first, then its structured result
    /// (`stop` names what it stopped). `None` for a tool without a notice.
    /// The TypeScript twin is `agentToolNotice`.
    pub fn fill_notice(
        &self,
        agent: &str,
        arguments: &Value,
        result: Option<&Value>,
    ) -> Option<String> {
        let text = self.notice.as_ref()?;
        Some(fill_placeholders(text, agent, arguments, result))
    }
}

/// Any listed argument holds one of its values (`true`: any value given).
fn when_matches(when: &serde_json::Map<String, Value>, arguments: &Value) -> bool {
    when.iter().any(|(field, values)| {
        let Some(given) = arguments.get(field) else {
            return false;
        };
        values.as_array().is_some_and(|values| {
            values.iter().any(|value| {
                value == given
                    || (value == &Value::Bool(true)
                        && !matches!(given, Value::Null | Value::Bool(false)))
            })
        })
    })
}

fn fill_placeholders(text: &str, agent: &str, arguments: &Value, result: Option<&Value>) -> String {
    let mut text = text.replace("{agent}", agent);
    for fields in [Some(arguments), result].into_iter().flatten() {
        let Some(fields) = fields.as_object() else {
            continue;
        };
        for (key, value) in fields {
            let placeholder = format!("{{{key}}}");
            if !text.contains(&placeholder) {
                continue;
            }
            let shown = match value {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            text = text.replace(&placeholder, &shown);
        }
    }
    text
}

// ---------------------------------------------------------------------------
// JSON Schema (2020-12) subset
// ---------------------------------------------------------------------------

/// The keywords the catalog may use. Anything else fails to compile so a typo
/// (`"type": "strnig"`, `"require"`) cannot ship as a silently ignored key.
const SCHEMA_KEYWORDS: &[&str] = &[
    "type",
    "title",
    "description",
    "default",
    "properties",
    "required",
    "additionalProperties",
    "enum",
    "const",
    "minLength",
    "maxLength",
    "minimum",
    "maximum",
    "minItems",
    "maxItems",
    "items",
    "oneOf",
    "anyOf",
];

const SCHEMA_TYPES: &[&str] = &[
    "object", "string", "number", "integer", "boolean", "array", "null",
];

/// Check that a schema uses only the supported subset, with well-formed
/// values. Returns a sentence naming the first problem.
pub fn compile_schema(schema: &Value) -> Result<(), String> {
    compile_schema_at(schema, "#")
}

fn compile_schema_at(schema: &Value, path: &str) -> Result<(), String> {
    let Some(object) = schema.as_object() else {
        return Err(format!("{path} must be a schema object."));
    };
    for key in object.keys() {
        if !SCHEMA_KEYWORDS.contains(&key.as_str()) {
            return Err(format!("{path} uses the unsupported keyword `{key}`."));
        }
    }
    let has_type = object.contains_key("type");
    let has_alternatives = object.contains_key("oneOf") || object.contains_key("anyOf");
    if !has_type
        && !has_alternatives
        && !object.contains_key("enum")
        && !object.contains_key("const")
    {
        return Err(format!(
            "{path} needs a `type`, an `enum`, a `const`, a `oneOf` or an `anyOf`."
        ));
    }
    if let Some(kind) = object.get("type") {
        let names: Vec<&str> = match kind {
            Value::String(name) => vec![name.as_str()],
            Value::Array(items) => items
                .iter()
                .map(|item| item.as_str().unwrap_or(""))
                .collect(),
            _ => {
                return Err(format!(
                    "{path}.type must be a type name or a list of them."
                ));
            }
        };
        for name in &names {
            if !SCHEMA_TYPES.contains(name) {
                return Err(format!("{path}.type `{name}` is not a JSON Schema type."));
            }
        }
    }
    for (key, expected) in [("title", "text"), ("description", "text")] {
        if let Some(value) = object.get(key)
            && !value.is_string()
        {
            return Err(format!("{path}.{key} must be {expected}."));
        }
    }
    if let Some(properties) = object.get("properties") {
        let Some(properties) = properties.as_object() else {
            return Err(format!("{path}.properties must be an object."));
        };
        for (name, child) in properties {
            compile_schema_at(child, &format!("{path}.properties.{name}"))?;
        }
    }
    if let Some(required) = object.get("required") {
        let Some(required) = required.as_array() else {
            return Err(format!("{path}.required must be a list of field names."));
        };
        let properties = object.get("properties").and_then(Value::as_object);
        for name in required {
            let Some(name) = name.as_str() else {
                return Err(format!("{path}.required must hold field names."));
            };
            if !properties.is_some_and(|properties| properties.contains_key(name)) {
                return Err(format!(
                    "{path}.required names `{name}`, which is not in properties."
                ));
            }
        }
    }
    if let Some(additional) = object.get("additionalProperties")
        && !additional.is_boolean()
    {
        return Err(format!(
            "{path}.additionalProperties must be true or false."
        ));
    }
    if let Some(choices) = object.get("enum") {
        let Some(choices) = choices.as_array() else {
            return Err(format!("{path}.enum must be a list."));
        };
        if choices.is_empty() {
            return Err(format!("{path}.enum must list at least one value."));
        }
    }
    for key in ["minLength", "maxLength", "minItems", "maxItems"] {
        if let Some(value) = object.get(key)
            && !value.is_u64()
        {
            return Err(format!("{path}.{key} must be a whole number."));
        }
    }
    for key in ["minimum", "maximum"] {
        if let Some(value) = object.get(key)
            && !value.is_number()
        {
            return Err(format!("{path}.{key} must be a number."));
        }
    }
    if let Some(items) = object.get("items") {
        compile_schema_at(items, &format!("{path}.items"))?;
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(alternatives) = object.get(key) {
            let Some(alternatives) = alternatives.as_array() else {
                return Err(format!("{path}.{key} must be a list of schemas."));
            };
            if alternatives.is_empty() {
                return Err(format!("{path}.{key} must list at least one schema."));
            }
            for (index, alternative) in alternatives.iter().enumerate() {
                compile_schema_at(alternative, &format!("{path}.{key}[{index}]"))?;
            }
        }
    }
    Ok(())
}

fn type_matches(name: &str, value: &Value) -> bool {
    match name {
        "object" => value.is_object(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64(),
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "null" => value.is_null(),
        _ => false,
    }
}

fn type_sentence(name: &str) -> &'static str {
    match name {
        "object" => "an object",
        "string" => "text",
        "number" => "a number",
        "integer" => "a whole number",
        "boolean" => "true or false",
        "array" => "a list",
        "null" => "null",
        _ => "another type",
    }
}

/// Validate a value against a compiled schema. `path` names the value in the
/// sentence (`arguments`, `arguments.title`).
pub fn validate_value(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let Some(object) = schema.as_object() else {
        return Err(format!("{path} has no schema."));
    };
    if let Some(expected) = object.get("const")
        && value != expected
    {
        return Err(format!("{path} must be {expected}."));
    }
    if let Some(choices) = object.get("enum").and_then(Value::as_array)
        && !choices.contains(value)
    {
        let shown: Vec<String> = choices.iter().map(Value::to_string).collect();
        return Err(format!("{path} must be one of {}.", shown.join(", ")));
    }
    if let Some(kind) = object.get("type") {
        let names: Vec<&str> = match kind {
            Value::String(name) => vec![name.as_str()],
            Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        if !names.iter().any(|name| type_matches(name, value)) {
            let wanted: Vec<&str> = names.iter().map(|name| type_sentence(name)).collect();
            return Err(format!("{path} must be {}.", wanted.join(" or ")));
        }
    }
    if let Some(text) = value.as_str() {
        let chars = text.chars().count();
        if let Some(min) = object.get("minLength").and_then(Value::as_u64)
            && (chars as u64) < min
        {
            return Err(if min == 1 {
                format!("{path} must not be empty.")
            } else {
                format!("{path} must be at least {min} characters.")
            });
        }
        if let Some(max) = object.get("maxLength").and_then(Value::as_u64)
            && (chars as u64) > max
        {
            return Err(format!("{path} must be at most {max} characters."));
        }
    }
    if let Some(number) = value.as_f64() {
        if let Some(min) = object.get("minimum").and_then(Value::as_f64)
            && number < min
        {
            return Err(format!("{path} must be at least {min}."));
        }
        if let Some(max) = object.get("maximum").and_then(Value::as_f64)
            && number > max
        {
            return Err(format!("{path} must be at most {max}."));
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(min) = object.get("minItems").and_then(Value::as_u64)
            && (items.len() as u64) < min
        {
            return Err(format!("{path} must list at least {min} items."));
        }
        if let Some(max) = object.get("maxItems").and_then(Value::as_u64)
            && (items.len() as u64) > max
        {
            return Err(format!("{path} must list at most {max} items."));
        }
        if let Some(item_schema) = object.get("items") {
            for (index, item) in items.iter().enumerate() {
                validate_value(item_schema, item, &format!("{path}[{index}]"))?;
            }
        }
    }
    if let Some(fields) = value.as_object() {
        let properties = object.get("properties").and_then(Value::as_object);
        if let Some(required) = object.get("required").and_then(Value::as_array) {
            for name in required.iter().filter_map(Value::as_str) {
                if !fields.contains_key(name) {
                    return Err(format!("{path}.{name} is required."));
                }
            }
        }
        let additional_allowed = object
            .get("additionalProperties")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        for (name, field) in fields {
            match properties.and_then(|properties| properties.get(name)) {
                Some(child) => validate_value(child, field, &format!("{path}.{name}"))?,
                None if additional_allowed => {}
                None => return Err(format!("{path} has no field `{name}`.")),
            }
        }
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(alternatives) = object.get(key).and_then(Value::as_array) {
            let matches = alternatives
                .iter()
                .filter(|alternative| validate_value(alternative, value, path).is_ok())
                .count();
            let wanted = if key == "oneOf" {
                matches == 1
            } else {
                matches >= 1
            };
            if !wanted {
                return Err(format!("{path} does not match any of its allowed shapes."));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RPC method namespaces that must never appear in agent-facing text:
    /// methods are not tools (D10), and an agent reading a method name would
    /// try to call it.
    const METHOD_NAMESPACES: &[&str] = &[
        "session.",
        "sessions.",
        "banners.",
        "remote.",
        "cohost.",
        "liveChat.",
        "scene.",
        "sounds.",
        "screens.",
        "captions.",
        "streamTargets.",
        "overlays.",
        "comments.",
        "clip.",
        "replay.",
        "agents.",
        "agent.",
        "preview.",
        "account.",
        "platformAccounts.",
    ];

    /// `namespace.identifier`, not the word "banners" ending a sentence.
    fn mentions_method(text: &str, namespace: &str) -> bool {
        let mut from = 0;
        while let Some(at) = text[from..].find(namespace) {
            let after = from + at + namespace.len();
            if text[after..]
                .chars()
                .next()
                .is_some_and(|next| next.is_ascii_alphabetic() || next == '_')
            {
                return true;
            }
            from = after;
        }
        false
    }

    fn every_string(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::String(text) => out.push(text.clone()),
            Value::Array(items) => items.iter().for_each(|item| every_string(item, out)),
            Value::Object(fields) => fields.values().for_each(|item| every_string(item, out)),
            _ => {}
        }
    }

    #[test]
    fn the_shipped_catalog_parses_and_keeps_its_rules() {
        let catalog = catalog();
        assert_eq!(catalog.version, 1);
        assert_eq!(catalog.server_name, "videorc");
        assert!(!catalog.tools.is_empty());
        assert!(catalog.tools.len() <= MAX_TOOLS);
        let mut names: Vec<&str> = catalog
            .tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "tool names must be unique");
        for tool in &catalog.tools {
            assert!(is_snake_case_name(&tool.name), "{}", tool.name);
            let length = tool.description.chars().count();
            assert!(
                (MIN_DESCRIPTION_CHARS..=MAX_DESCRIPTION_CHARS).contains(&length),
                "{} description is {length} characters",
                tool.name
            );
            assert!(compile_schema(&tool.input_schema).is_ok());
            assert!(compile_schema(&tool.output_schema).is_ok());
        }
        // The instructions carry the four sentences the plan asks for.
        for needle in ["get_status", "viewers", "public", "Trash"] {
            assert!(catalog.instructions.contains(needle), "{needle}");
        }
    }

    #[test]
    fn no_catalog_text_mentions_a_method_name() {
        let raw: Value = serde_json::from_str(CATALOG_JSON).unwrap();
        let mut strings = Vec::new();
        every_string(&raw, &mut strings);
        assert!(!mentions_method("the banners. Chat", "banners."));
        assert!(mentions_method("call banners.show now", "banners."));
        for text in strings {
            for namespace in METHOD_NAMESPACES {
                assert!(
                    !mentions_method(&text, namespace),
                    "catalog text mentions the method namespace `{namespace}`: {text}"
                );
            }
        }
    }

    #[test]
    fn every_tool_carries_the_full_field_set_and_honest_notice_pairing() {
        let raw: Value = serde_json::from_str(CATALOG_JSON).unwrap();
        let expected = [
            "name",
            "title",
            "description",
            "inputSchema",
            "outputSchema",
            "annotations",
            "runsIn",
            "buddy",
            "onAir",
            "rateFamily",
            "notice",
            "set",
            "apps",
            "gpuiOnly",
            "since",
            "confirm",
            "askWhen",
            "switchWhen",
            "ask",
        ];
        // serde_json sorts object keys; compare the sets.
        let mut expected: Vec<&str> = expected.to_vec();
        expected.sort_unstable();
        for tool in raw["tools"].as_array().unwrap() {
            let mut keys: Vec<&str> = tool
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            keys.sort_unstable();
            assert_eq!(keys, expected, "{}", tool["name"]);
            assert_eq!(
                tool["onAir"].as_bool().unwrap(),
                !tool["notice"].is_null(),
                "{}",
                tool["name"]
            );
        }
    }

    #[test]
    fn a_schema_typo_fails_the_catalog() {
        let broken = CATALOG_JSON.replacen("\"type\": \"string\"", "\"type\": \"strnig\"", 1);
        let error = parse_catalog(&broken).unwrap_err();
        assert!(error.contains("strnig"), "{error}");
        let misspelt_keyword = CATALOG_JSON.replacen("\"required\"", "\"require\"", 1);
        let error = parse_catalog(&misspelt_keyword).unwrap_err();
        assert!(error.contains("require"), "{error}");
        let duplicate =
            CATALOG_JSON.replacen("\"name\": \"notify\"", "\"name\": \"add_marker\"", 1);
        assert!(parse_catalog(&duplicate).unwrap_err().contains("twice"));
        let camel = CATALOG_JSON.replacen("\"name\": \"notify\"", "\"name\": \"notifyMe\"", 1);
        assert!(parse_catalog(&camel).unwrap_err().contains("snake_case"));
        let unknown_field =
            CATALOG_JSON.replacen("\"buddy\": false", "\"buddy\": false, \"x\": 1", 1);
        assert!(parse_catalog(&unknown_field).is_err());
        let notice_without_on_air = CATALOG_JSON.replacen("\"onAir\": true", "\"onAir\": false", 1);
        assert!(
            parse_catalog(&notice_without_on_air)
                .unwrap_err()
                .contains("onAir")
        );
    }

    #[test]
    fn descriptions_outside_40_to_400_characters_fail_the_catalog() {
        let mut raw: Value = serde_json::from_str(CATALOG_JSON).unwrap();
        raw["tools"][0]["description"] = Value::String("Too short to say when.".to_string());
        let error = parse_catalog(&raw.to_string()).unwrap_err();
        assert!(error.contains("must be 40 to 400"), "{error}");
        raw["tools"][0]["description"] = Value::String("x".repeat(401));
        assert!(parse_catalog(&raw.to_string()).is_err());
    }

    #[test]
    fn arguments_are_checked_against_the_input_schema_with_sentences() {
        let catalog = catalog();
        let notify = catalog.tool("notify").unwrap();
        assert!(
            notify
                .validate_arguments(&serde_json::json!({ "message": "hi" }))
                .is_ok()
        );
        assert_eq!(
            notify.validate_arguments(&serde_json::json!({})),
            Err("arguments.message is required.".to_string())
        );
        assert_eq!(
            notify.validate_arguments(&serde_json::json!({ "message": "" })),
            Err("arguments.message must not be empty.".to_string())
        );
        assert_eq!(
            notify.validate_arguments(&serde_json::json!({ "message": 4 })),
            Err("arguments.message must be text.".to_string())
        );
        assert_eq!(
            notify.validate_arguments(&serde_json::json!({ "message": "hi", "loud": true })),
            Err("arguments has no field `loud`.".to_string())
        );
        assert_eq!(
            notify.validate_arguments(&serde_json::json!({ "message": "x".repeat(201) })),
            Err("arguments.message must be at most 200 characters.".to_string())
        );
        assert_eq!(
            notify.validate_arguments(&serde_json::json!([])),
            Err("arguments must be an object.".to_string())
        );
        let set_banner = catalog.tool("set_banner").unwrap();
        assert!(
            set_banner
                .validate_arguments(&serde_json::json!({ "shown": false }))
                .is_ok()
        );
        assert_eq!(
            set_banner.validate_arguments(&serde_json::json!({ "shown": "yes" })),
            Err("arguments.shown must be true or false.".to_string())
        );
    }

    #[test]
    fn the_validator_covers_the_rest_of_the_subset() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "seconds": { "type": "integer", "enum": [30, 60] },
                "gain": { "type": "number", "minimum": -30, "maximum": 10 },
                "ids": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 2 },
                "place": { "oneOf": [ { "type": "string" }, { "type": "null" } ] },
                "mode": { "const": "fast" }
            },
            "required": ["seconds"]
        });
        compile_schema(&schema).unwrap();
        let ok = serde_json::json!({ "seconds": 30, "gain": 0, "ids": ["a"], "place": null, "mode": "fast", "extra": 1 });
        assert!(validate_value(&schema, &ok, "arguments").is_ok());
        assert_eq!(
            validate_value(&schema, &serde_json::json!({ "seconds": 45 }), "arguments"),
            Err("arguments.seconds must be one of 30, 60.".to_string())
        );
        assert_eq!(
            validate_value(
                &schema,
                &serde_json::json!({ "seconds": 30, "gain": 11 }),
                "arguments"
            ),
            Err("arguments.gain must be at most 10.".to_string())
        );
        assert_eq!(
            validate_value(
                &schema,
                &serde_json::json!({ "seconds": 30, "ids": [] }),
                "arguments"
            ),
            Err("arguments.ids must list at least 1 items.".to_string())
        );
        assert_eq!(
            validate_value(
                &schema,
                &serde_json::json!({ "seconds": 30, "ids": [1] }),
                "arguments"
            ),
            Err("arguments.ids[0] must be text.".to_string())
        );
        assert_eq!(
            validate_value(
                &schema,
                &serde_json::json!({ "seconds": 30, "place": 2 }),
                "arguments"
            ),
            Err("arguments.place does not match any of its allowed shapes.".to_string())
        );
        assert_eq!(
            validate_value(
                &schema,
                &serde_json::json!({ "seconds": 30, "mode": "slow" }),
                "arguments"
            ),
            Err("arguments.mode must be \"fast\".".to_string())
        );
        assert!(
            compile_schema(&serde_json::json!({ "type": "object", "required": ["x"] })).is_err()
        );
        assert!(compile_schema(&serde_json::json!({ "description": "no type" })).is_err());
        assert!(compile_schema(&serde_json::json!({ "type": "string", "pattern": "x" })).is_err());
    }

    #[test]
    fn hide_screen_is_a_parameterless_hide_only_buddy_tool() {
        let tool = catalog().tool("hide_screen").unwrap();
        assert!(tool.buddy && tool.on_air);
        assert_eq!(tool.runs_in, AgentToolRunsIn::Studio);
        assert!(tool.validate_arguments(&serde_json::json!({})).is_ok());
        assert!(
            tool.validate_arguments(&serde_json::json!({"show": true}))
                .is_err()
        );
        assert!(catalog().tool("show_screen").is_none());
    }

    #[test]
    fn notices_fill_the_agent_the_arguments_and_the_result() {
        let catalog = catalog();
        let notify = catalog.tool("notify").unwrap();
        assert_eq!(
            notify.fill_notice(
                "Claude Desktop",
                &serde_json::json!({ "message": "the sponsor banner is up" }),
                None
            ),
            Some("Claude Desktop: the sponsor banner is up".to_string())
        );
        let stop = catalog.tool("stop").unwrap();
        assert!(stop.on_air);
        assert_eq!(
            stop.fill_notice(
                "Cursor",
                &serde_json::json!({}),
                Some(&serde_json::json!({ "stopped": "livestream" }))
            ),
            Some("Cursor ended the livestream.".to_string())
        );
        assert_eq!(
            catalog
                .tool("add_marker")
                .unwrap()
                .fill_notice("Cursor", &serde_json::json!({}), None),
            None
        );
    }

    #[test]
    fn the_pr_a_tools_run_where_the_plan_says() {
        let catalog = catalog();
        let backend = [
            "get_status",
            "get_picture",
            "list_scenes",
            "list_sources",
            "list_assets",
            "read_chat",
            "list_destinations",
            "list_recordings",
            "get_recording",
            "save_clip",
            "add_marker",
            "set_banner",
        ];
        let studio = [
            "start_recording",
            "stop",
            "switch_scene",
            "set_audio",
            "set_takeover",
            "hide_screen",
            "play_sound",
            "stop_sounds",
            "set_highlight",
            "open_window",
            "notify",
        ];
        for name in backend {
            assert_eq!(
                catalog.tool(name).map(|tool| tool.runs_in),
                Some(AgentToolRunsIn::Backend),
                "{name}"
            );
        }
        for name in studio {
            assert_eq!(
                catalog.tool(name).map(|tool| tool.runs_in),
                Some(AgentToolRunsIn::Studio),
                "{name}"
            );
        }
        // D15: Buddy never reads one take's files, never opens windows.
        for name in ["get_recording", "open_window", "notify"] {
            assert!(!catalog.tool(name).unwrap().buddy, "{name}");
        }
        // D11: the two PR A tools that earn a notice (PR B adds its own).
        let on_air: Vec<&str> = backend
            .iter()
            .chain(studio.iter())
            .copied()
            .filter(|name| catalog.tool(name).unwrap().on_air)
            .collect();
        assert_eq!(on_air, ["stop", "hide_screen", "notify"]);
        // Every read is a read, honestly hinted.
        for tool in &catalog.tools {
            assert_eq!(
                tool.annotations.read_only_hint,
                matches!(
                    tool.rate_family,
                    AgentRateFamily::Read | AgentRateFamily::Picture
                ),
                "{}",
                tool.name
            );
        }
        // Review fixes 4 and 11: stop and get_picture have budgets of their own.
        assert_eq!(
            catalog.tool("stop").unwrap().rate_family,
            AgentRateFamily::Stop
        );
        assert_eq!(
            catalog.tool("get_picture").unwrap().rate_family,
            AgentRateFamily::Picture
        );
        assert!(catalog.tool("stop").unwrap().annotations.destructive_hint);
    }

    /// Plan 209 PR B, Run the show and Arrange the picture (S10, S11,
    /// S11b): where each runs, its rate family and notice. Buddy may use all
    /// of them (D15).
    #[test]
    fn the_pr_b_run_the_show_and_arrange_tools_run_where_the_plan_says() {
        let catalog = catalog();
        let expected: &[(&str, AgentToolRunsIn, AgentRateFamily, bool)] = &[
            (
                "go_live",
                AgentToolRunsIn::Studio,
                AgentRateFamily::Session,
                true,
            ),
            (
                "set_sources",
                AgentToolRunsIn::Studio,
                AgentRateFamily::Action,
                false,
            ),
            (
                "set_captions",
                AgentToolRunsIn::Studio,
                AgentRateFamily::Action,
                false,
            ),
            (
                "set_background",
                AgentToolRunsIn::Studio,
                AgentRateFamily::Action,
                false,
            ),
            (
                "edit_banner",
                AgentToolRunsIn::Backend,
                AgentRateFamily::Action,
                false,
            ),
            (
                "get_scene_layout",
                AgentToolRunsIn::Studio,
                AgentRateFamily::Read,
                false,
            ),
            (
                "move_on_scene",
                AgentToolRunsIn::Studio,
                AgentRateFamily::Action,
                false,
            ),
            (
                "set_scene_item",
                AgentToolRunsIn::Studio,
                AgentRateFamily::Action,
                false,
            ),
        ];
        for (name, runs_in, rate_family, on_air) in expected {
            let tool = catalog
                .tool(name)
                .unwrap_or_else(|| panic!("{name} is listed"));
            assert_eq!(tool.runs_in, *runs_in, "{name}");
            assert_eq!(tool.rate_family, *rate_family, "{name}");
            assert_eq!(tool.on_air, *on_air, "{name}");
            // Review fix 18: Buddy never imports an image from a path.
            assert_eq!(tool.buddy, *name != "edit_banner", "{name}: D15");
        }
        assert_eq!(
            catalog
                .tool("go_live")
                .unwrap()
                .fill_notice("Claude Desktop", &serde_json::json!({}), None)
                .as_deref(),
            Some("Claude Desktop started the livestream.")
        );
        assert!(catalog.tool("go_live").unwrap().annotations.open_world_hint);
    }

    /// Plan 255 D15: `go_live` takes the dialog's "Go live anyway?" answer
    /// for an SRT Camera with no signal, beside `allowNonPublic`.
    #[test]
    fn go_live_takes_allow_no_signal_beside_allow_non_public() {
        let catalog = catalog();
        let go_live = catalog.tool("go_live").unwrap();
        let properties = go_live.input_schema["properties"].as_object().unwrap();
        assert!(properties.contains_key("allowNonPublic"));
        assert_eq!(properties["allowNoSignal"]["type"], "boolean");
        assert!(go_live.description.contains("allowNoSignal"));
        assert!(
            go_live
                .validate_arguments(&serde_json::json!({ "allowNoSignal": true }))
                .is_ok()
        );
        assert_eq!(
            go_live.validate_arguments(&serde_json::json!({ "allowNoSignal": "yes" })),
            Err("arguments.allowNoSignal must be true or false.".to_string())
        );
    }

    #[test]
    fn the_chat_buddy_prepare_and_library_tools_keep_d11_d15_and_d16() {
        let catalog = catalog();
        // Plan 209 S12 to S15: where each runs, and whether Buddy may use it.
        let tools = [
            ("send_chat_message", AgentToolRunsIn::Backend, true),
            ("remove_chat_message", AgentToolRunsIn::Backend, true),
            ("buddy_say", AgentToolRunsIn::Backend, true),
            ("set_buddy", AgentToolRunsIn::Studio, true),
            ("update_stream_info", AgentToolRunsIn::Studio, true),
            ("set_destinations", AgentToolRunsIn::Studio, false),
            ("schedule_stream", AgentToolRunsIn::Backend, false),
            ("get_settings", AgentToolRunsIn::Studio, false),
            ("update_settings", AgentToolRunsIn::Studio, false),
            ("rename_recording", AgentToolRunsIn::Backend, false),
            ("delete_recording", AgentToolRunsIn::Studio, false),
            ("export_recording", AgentToolRunsIn::Studio, false),
            ("start_clean_cut", AgentToolRunsIn::Backend, false),
        ];
        for (name, runs_in, buddy) in tools {
            let tool = catalog.tool(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(tool.runs_in, runs_in, "{name}");
            assert_eq!(tool.buddy, buddy, "{name} (D15)");
        }
        assert!(!catalog.tool("get_recording").unwrap().buddy);
        // D11: posting, removing and deleting show a notice naming the agent.
        for name in [
            "send_chat_message",
            "remove_chat_message",
            "delete_recording",
        ] {
            assert!(catalog.tool(name).unwrap().on_air, "{name}");
        }
        assert_eq!(
            catalog.tool("delete_recording").unwrap().fill_notice(
                "Claude Desktop",
                &serde_json::json!({}),
                None
            ),
            Some("Claude Desktop moved a recording to the Trash.".to_string())
        );
        assert_eq!(
            catalog.tool("send_chat_message").unwrap().rate_family,
            AgentRateFamily::Chat
        );
        assert_eq!(
            catalog.tool("remove_chat_message").unwrap().rate_family,
            AgentRateFamily::Removal
        );
        for name in ["remove_chat_message", "delete_recording"] {
            assert!(
                catalog.tool(name).unwrap().annotations.destructive_hint,
                "{name}"
            );
        }
        for name in [
            "send_chat_message",
            "remove_chat_message",
            "buddy_say",
            "schedule_stream",
        ] {
            assert!(
                catalog.tool(name).unwrap().annotations.open_world_hint,
                "{name}"
            );
        }
    }

    /// Plan 211 D12: Buddy's tools follow the talk mode. `set_buddy` takes
    /// and answers `talk` (off, bubble, suggest); the old `chatMode` stays
    /// in the input schema only so an agent holding the old schema reaches
    /// the Studio's sentence ("Auto is gone…") instead of a schema error.
    /// `buddy_say` answers `{ bubble }` alone: it never posts.
    #[test]
    fn buddy_tools_follow_the_talk_mode_d12() {
        let catalog = catalog();
        let set_buddy = catalog.tool("set_buddy").unwrap();
        let talk = serde_json::json!(["off", "bubble", "suggest"]);
        assert_eq!(set_buddy.input_schema["properties"]["talk"]["enum"], talk);
        assert_eq!(set_buddy.output_schema["properties"]["talk"]["enum"], talk);
        assert_eq!(
            set_buddy.output_schema["required"],
            serde_json::json!(["on", "talk", "onStream"])
        );
        assert_eq!(
            set_buddy.input_schema["properties"]["chatMode"]["enum"],
            serde_json::Value::Null,
            "chatMode takes any value, so the Studio can refuse it in words"
        );
        assert_eq!(
            set_buddy.validate_arguments(&serde_json::json!({ "talk": "auto" })),
            Err("arguments.talk must be one of \"off\", \"bubble\", \"suggest\".".to_string())
        );
        assert_eq!(
            set_buddy.validate_arguments(&serde_json::json!({ "chatMode": "auto" })),
            Ok(())
        );
        assert!(!set_buddy.description.contains("auto"));

        let buddy_say = catalog.tool("buddy_say").unwrap();
        let outputs: Vec<&String> = buddy_say.output_schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        assert_eq!(outputs, ["bubble"]);
        assert_eq!(
            buddy_say.output_schema["required"],
            serde_json::json!(["bubble"])
        );
        assert!(!buddy_say.description.contains("chat mode"));
    }

    #[test]
    fn update_settings_takes_the_curated_list_and_refuses_everything_else() {
        let tool = catalog().tool("update_settings").unwrap();
        let mut curated: Vec<&str> = tool.input_schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        curated.sort_unstable();
        // D16, and the Studio executor's `CURATED_SETTINGS`.
        assert_eq!(
            curated,
            [
                "captionsLanguage",
                "captionsOutputs",
                "captionsStyle",
                "captionsTextSize",
                "chatInStudio",
                "clips",
                "frameRate",
                "keepOriginalRecording",
                "openStreamManagerOnLive",
                "recordingFolder",
                "resolution",
                "saveRecording",
                "separateSourceRecordings",
                "theme",
                "videorcCamera",
            ]
        );
        for name in [
            "streamKey",
            "outputDirectory",
            "accounts",
            "youtubeChannel",
            "permissions",
            "remoteControl",
            "phoneRemote",
            "agents",
            "agentsEnabled",
            "autoUpdate",
            "updates",
            "diagnostics",
            "usageStats",
            "billing",
            "premium",
            "globalShortcuts",
        ] {
            assert_eq!(
                tool.validate_arguments(&serde_json::json!({ name: true })),
                Err(format!("arguments has no field `{name}`.")),
                "{name}"
            );
        }
        assert!(
            tool.validate_arguments(&serde_json::json!({ "theme": "light", "frameRate": 60 }))
                .is_ok()
        );
        assert!(
            tool.validate_arguments(&serde_json::json!({ "recordingFolder": "/tmp" }))
                .is_err()
        );
        assert!(
            catalog()
                .tool("get_settings")
                .unwrap()
                .annotations
                .read_only_hint
        );
    }

    /// Owner request 12-16: Microphone sync rides on `set_audio` (D10 keeps
    /// the catalog near forty tools). The slider's range, whole ms, and null
    /// for Reset; anything else is refused before the Studio hears of it.
    #[test]
    fn set_audio_takes_microphone_sync_in_the_sliders_range() {
        let catalog = catalog();
        let tool = catalog.tool("set_audio").unwrap();
        for ok in [
            serde_json::json!(-1000),
            serde_json::json!(0),
            serde_json::json!(160),
            serde_json::json!(1000),
            Value::Null,
        ] {
            assert!(
                tool.validate_arguments(
                    &serde_json::json!({ "microphone": { "syncOffsetMs": ok } })
                )
                .is_ok(),
                "{ok}"
            );
        }
        for bad in [
            serde_json::json!(1001),
            serde_json::json!(-1001),
            serde_json::json!(12.5),
            serde_json::json!("120"),
            serde_json::json!(true),
        ] {
            assert!(
                tool.validate_arguments(
                    &serde_json::json!({ "microphone": { "syncOffsetMs": bad } })
                )
                .is_err(),
                "{bad}"
            );
        }
        // Read back through get_status, as the Studio's slider shows it.
        let status = catalog.tool("get_status").unwrap();
        let microphone = &status.output_schema["properties"]["microphone"]["properties"];
        assert_eq!(microphone["syncOffsetMs"]["type"], "integer");
        assert_eq!(microphone["syncOffsetUserSet"]["type"], "boolean");
        assert!(catalog.tools.len() <= MAX_TOOLS);
    }

    /// Plan 266 M0: Look holds the eleven reads; the legacy sets hold the 44
    /// tools agents had before plan 266, so an existing agent loses none.
    #[test]
    fn the_tool_sets_hold_what_the_plan_says() {
        let catalog = catalog();
        let look = catalog.mcp_tools_for(&AgentGrant::sets(&[AgentToolSet::Look]), None);
        let reads = catalog
            .tools
            .iter()
            .filter(|tool| tool.annotations.read_only_hint)
            .count();
        assert_eq!(look.len(), reads, "Look is every read tool");
        // Plan 209's eleven reads are Look's first eleven.
        let plan_209_look = catalog
            .tools
            .iter()
            .filter(|tool| tool.set == AgentToolSet::Look && tool.since == 209)
            .count();
        assert_eq!(plan_209_look, 11);
        assert!(
            look.iter()
                .all(|tool| tool["annotations"]["readOnlyHint"] == true)
        );
        let before_266 = [
            "get_status",
            "get_picture",
            "list_scenes",
            "list_sources",
            "list_assets",
            "read_chat",
            "list_destinations",
            "list_recordings",
            "get_recording",
            "get_settings",
            "get_scene_layout",
            "start_recording",
            "stop",
            "save_clip",
            "add_marker",
            "switch_scene",
            "set_audio",
            "set_banner",
            "set_takeover",
            "play_sound",
            "stop_sounds",
            "set_highlight",
            "send_chat_message",
            "remove_chat_message",
            "buddy_say",
            "set_buddy",
            "update_stream_info",
            "set_destinations",
            "schedule_stream",
            "update_settings",
            "rename_recording",
            "delete_recording",
            "export_recording",
            "start_clean_cut",
            "open_window",
            "notify",
            "go_live",
            "set_sources",
            "set_captions",
            "set_background",
            "edit_banner",
            "move_on_scene",
            "set_scene_item",
            "hide_screen",
        ];
        assert_eq!(before_266.len(), 44);
        for name in before_266 {
            let tool = catalog.tool(name).unwrap_or_else(|| panic!("{name}"));
            assert!(AgentToolSet::LEGACY.contains(&tool.set), "{name}");
            assert_eq!(tool.apps, [AgentApp::Gpui, AgentApp::Electron], "{name}");
        }
        let legacy = catalog.mcp_tools_for(&AgentGrant::plan_209(), None);
        let legacy_names: Vec<&str> = legacy
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        for name in before_266 {
            assert!(legacy_names.contains(&name), "{name}");
        }
        // Stop is never out of reach of an agent that can start a recording.
        assert_eq!(catalog.tool("stop").unwrap().set, AgentToolSet::RunTheShow);
        assert_eq!(
            catalog.tool("start_recording").unwrap().set,
            AgentToolSet::RunTheShow
        );
        assert_eq!(
            serde_json::to_value(AgentToolSet::ChatAndSidekick).unwrap(),
            "chat-and-sidekick"
        );
    }

    /// Plan 266 Q1: the switch covers the public and hard-to-undo tools
    /// agents already had; `stop` asks only while live.
    #[test]
    fn the_ask_first_switch_covers_the_public_and_hard_to_undo_tools() {
        let catalog = catalog();
        let switch: Vec<&str> = catalog
            .tools
            .iter()
            .filter(|tool| tool.confirm == AgentToolConfirm::Switch)
            .map(|tool| tool.name.as_str())
            .collect();
        for name in [
            "go_live",
            "stop",
            "schedule_stream",
            "delete_recording",
            "send_chat_message",
            "remove_chat_message",
        ] {
            assert!(switch.contains(&name), "{name}");
        }
        let go_live = catalog.tool("go_live").unwrap();
        assert!(!go_live.asks_for(&serde_json::json!({}), false, false));
        assert!(go_live.asks_for(&serde_json::json!({}), true, false));
        let stop = catalog.tool("stop").unwrap();
        assert!(!stop.asks_for(&serde_json::json!({}), true, false));
        assert!(stop.asks_for(&serde_json::json!({}), true, true));
        // M10 (R1): with a Cloud room open both always ask, switch or not.
        assert!(go_live.asks_for_in(&serde_json::json!({}), false, false, true));
        assert!(stop.asks_for_in(&serde_json::json!({}), false, false, true));
        assert!(!catalog.tool("get_status").unwrap().asks_for_in(
            &serde_json::json!({}),
            true,
            true,
            true
        ));
        assert_eq!(
            catalog
                .tool("send_chat_message")
                .unwrap()
                .fill_ask("Cursor", &serde_json::json!({ "text": "hi all" })),
            Some("Cursor wants to post in chat: hi all".to_string())
        );
        assert_eq!(
            catalog
                .tool("notify")
                .unwrap()
                .fill_ask("Cursor", &serde_json::json!({})),
            None
        );
    }

    #[test]
    fn ask_when_narrows_which_calls_ask() {
        let mut raw: Value = serde_json::from_str(CATALOG_JSON).unwrap();
        let notify = raw["tools"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|tool| tool["name"] == "notify")
            .unwrap();
        notify["confirm"] = serde_json::json!("ask");
        notify["ask"] = serde_json::json!("{agent} wants to say {message}.");
        notify["askWhen"] = serde_json::json!({ "message": ["loud", true] });
        let catalog = parse_catalog(&raw.to_string()).unwrap();
        let tool = catalog.tool("notify").unwrap();
        assert!(tool.asks_for(&serde_json::json!({ "message": "x" }), false, false));
        assert!(!tool.asks_for(&serde_json::json!({}), false, false));
        assert_eq!(
            tool.fill_ask("Cursor", &serde_json::json!({ "message": "hello" })),
            Some("Cursor wants to say hello.".to_string())
        );

        // Each rule fails the catalog in words.
        let mut broken = raw.clone();
        let tools = broken["tools"].as_array_mut().unwrap();
        let notify = tools
            .iter_mut()
            .find(|tool| tool["name"] == "notify")
            .unwrap();
        notify["askWhen"] = serde_json::json!({ "nope": [true] });
        assert!(
            parse_catalog(&broken.to_string())
                .unwrap_err()
                .contains("not an argument")
        );
        let mut broken = raw.clone();
        let tools = broken["tools"].as_array_mut().unwrap();
        let notify = tools
            .iter_mut()
            .find(|tool| tool["name"] == "notify")
            .unwrap();
        notify["ask"] = Value::Null;
        assert!(
            parse_catalog(&broken.to_string())
                .unwrap_err()
                .contains("ask sentence")
        );
        let mut broken = raw.clone();
        let tools = broken["tools"].as_array_mut().unwrap();
        let notify = tools
            .iter_mut()
            .find(|tool| tool["name"] == "notify")
            .unwrap();
        notify["apps"] = serde_json::json!([]);
        assert!(parse_catalog(&broken.to_string()).is_err());
        let mut broken = raw.clone();
        let tools = broken["tools"].as_array_mut().unwrap();
        let status = tools
            .iter_mut()
            .find(|tool| tool["name"] == "get_status")
            .unwrap();
        status["set"] = serde_json::json!("setup");
        assert!(
            parse_catalog(&broken.to_string())
                .unwrap_err()
                .contains("Look")
        );
    }

    /// Plan 266 R3: `switchWhen` asks only for agents with the switch on;
    /// `askWhen` under `confirm: ask` always asks.
    #[test]
    fn switch_when_asks_only_with_the_switch_and_ask_when_always() {
        let mut raw: Value = serde_json::from_str(CATALOG_JSON).unwrap();
        let notify = raw["tools"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|tool| tool["name"] == "notify")
            .unwrap();
        notify["confirm"] = serde_json::json!("ask");
        notify["askWhen"] = serde_json::json!({ "message": ["delete"] });
        notify["switchWhen"] = serde_json::json!({ "message": ["save"] });
        notify["ask"] = serde_json::json!("{agent} wants to {message}.");
        let catalog = parse_catalog(&raw.to_string()).unwrap();
        let tool = catalog.tool("notify").unwrap();
        let call = |message: &str| serde_json::json!({ "message": message });
        assert!(tool.asks_for(&call("delete"), false, false));
        assert!(tool.asks_for(&call("delete"), true, false));
        assert!(!tool.asks_for(&call("save"), false, false));
        assert!(tool.asks_for(&call("save"), true, false));
        assert!(!tool.asks_for(&call("list"), true, false));
        // switchWhen alone (confirm never) still needs its sentence.
        let notify = raw["tools"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|tool| tool["name"] == "notify")
            .unwrap();
        notify["confirm"] = serde_json::json!("never");
        notify["askWhen"] = Value::Null;
        let catalog = parse_catalog(&raw.to_string()).unwrap();
        assert!(
            catalog
                .tool("notify")
                .unwrap()
                .asks_for(&call("save"), true, false)
        );
        let notify = raw["tools"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|tool| tool["name"] == "notify")
            .unwrap();
        notify["ask"] = Value::Null;
        assert!(parse_catalog(&raw.to_string()).is_err());
    }

    /// Plan 266 D5: a GPUI-only tool is hidden while an Electron Studio is
    /// attached, listed with a GPUI Studio or none.
    #[test]
    fn a_gpui_only_tool_is_hidden_from_an_electron_studio() {
        let mut raw: Value = serde_json::from_str(CATALOG_JSON).unwrap();
        let notify = raw["tools"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|tool| tool["name"] == "notify")
            .unwrap();
        notify["apps"] = serde_json::json!(["gpui"]);
        notify["since"] = serde_json::json!(266);
        let catalog = parse_catalog(&raw.to_string()).unwrap();
        let names = |attached| -> Vec<String> {
            catalog
                .mcp_tools_for(&AgentGrant::sets(&AgentToolSet::ALL), attached)
                .iter()
                .filter_map(|tool| tool["name"].as_str().map(str::to_string))
                .collect()
        };
        assert!(names(None).contains(&"notify".to_string()));
        assert!(names(Some(AgentApp::Gpui)).contains(&"notify".to_string()));
        assert!(!names(Some(AgentApp::Electron)).contains(&"notify".to_string()));
        let tool = catalog.tool("notify").unwrap();
        assert!(!tool.runs_in_app(Some(AgentApp::Electron)));
        assert!(tool.runs_in_app(None));
    }

    /// Plan 266 R5: an agent saved before plan 266 keeps exactly the 44;
    /// a plan 266 tool in one of its sets stays out until the streamer
    /// changes its sets. Every tool names its set.
    #[test]
    fn the_plan_209_grant_admits_exactly_the_44() {
        let catalog = catalog();
        let old = catalog.mcp_tools_for(&AgentGrant::plan_209(), None);
        assert_eq!(old.len(), 44);
        for tool in &catalog.tools {
            assert_eq!(
                tool.granted(&AgentGrant::plan_209()),
                tool.since == 209,
                "{}",
                tool.name
            );
        }
        let mut raw: Value = serde_json::from_str(CATALOG_JSON).unwrap();
        let notify = raw["tools"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|tool| tool["name"] == "notify")
            .unwrap();
        notify["since"] = serde_json::json!(266);
        let newer = parse_catalog(&raw.to_string()).unwrap();
        let tool = newer.tool("notify").unwrap();
        assert!(!tool.granted(&AgentGrant::plan_209()));
        assert!(tool.granted(&AgentGrant::sets(&AgentToolSet::LEGACY)));
        // A tool without a set fails the catalog.
        let mut setless: Value = serde_json::from_str(CATALOG_JSON).unwrap();
        setless["tools"][0].as_object_mut().unwrap().remove("set");
        assert!(parse_catalog(&setless.to_string()).is_err());
    }

    /// Plan 266 R7: an Electron Studio never sees a GPUI-only argument, and
    /// a call that gives one is caught before the relay.
    /// Review #3155 (14): `open_window`'s Mac and Linux pages are GPUI-only
    /// values: Electron's list keeps only its three windows, and a call for
    /// a page is a GPUI-only argument there (`not-in-this-app`).
    #[test]
    fn open_window_pages_are_gpui_only_values() {
        let catalog = super::catalog();
        let tool = catalog.tool("open_window").unwrap();
        let electron = tool.mcp_tool_for(Some(AgentApp::Electron));
        assert_eq!(
            electron["inputSchema"]["properties"]["window"]["enum"],
            serde_json::json!(["stream-manager", "notes", "preview"])
        );
        let gpui = tool.mcp_tool_for(Some(AgentApp::Gpui));
        assert_eq!(
            gpui["inputSchema"]["properties"]["window"]["enum"]
                .as_array()
                .unwrap()
                .len(),
            16
        );
        assert_eq!(
            tool.gpui_only_argument(&serde_json::json!({ "window": "library" })),
            Some("window=library")
        );
        assert_eq!(
            tool.gpui_only_argument(&serde_json::json!({ "window": "notes" })),
            None
        );
    }

    #[test]
    fn gpui_only_arguments_are_stripped_for_electron_and_found_in_calls() {
        let mut raw: Value = serde_json::from_str(CATALOG_JSON).unwrap();
        let set_audio = raw["tools"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|tool| tool["name"] == "set_audio")
            .unwrap();
        set_audio["gpuiOnly"] = serde_json::json!(["microphone.syncOffsetMs"]);
        let catalog = parse_catalog(&raw.to_string()).unwrap();
        let tool = catalog.tool("set_audio").unwrap();
        let electron = tool.mcp_tool_for(Some(AgentApp::Electron));
        assert!(
            electron["inputSchema"]["properties"]["microphone"]["properties"]
                .get("syncOffsetMs")
                .is_none()
        );
        assert!(
            electron["inputSchema"]["properties"]["microphone"]["properties"]
                .get("muted")
                .is_some()
        );
        let gpui = tool.mcp_tool_for(Some(AgentApp::Gpui));
        assert!(
            gpui["inputSchema"]["properties"]["microphone"]["properties"]
                .get("syncOffsetMs")
                .is_some()
        );
        assert_eq!(
            tool.gpui_only_argument(
                &serde_json::json!({ "microphone": { "muted": true, "syncOffsetMs": 40 } })
            ),
            Some("microphone.syncOffsetMs")
        );
        assert_eq!(
            tool.gpui_only_argument(&serde_json::json!({ "microphone": { "muted": true } })),
            None
        );
        set_audio_bad_path(raw);
        // Through a list: each destination's quality and orientation.
        let destinations = super::catalog().tool("set_destinations").unwrap();
        assert!(
            destinations
                .gpui_only_argument(&serde_json::json!({
                    "destinations": [{ "id": "a", "on": true }, { "id": "b", "quality": null }]
                }))
                .is_none(),
            "null is no argument"
        );
        assert_eq!(
            destinations.gpui_only_argument(&serde_json::json!({
                "destinations": [{ "id": "a", "on": true }, { "id": "b", "orientation": "vertical" }]
            })),
            Some("destinations.orientation")
        );
        let electron = destinations.mcp_tool_for(Some(AgentApp::Electron));
        assert!(
            electron["inputSchema"]["properties"]["destinations"]["items"]["properties"]
                .get("quality")
                .is_none()
        );
    }

    fn set_audio_bad_path(mut raw: Value) {
        let set_audio = raw["tools"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|tool| tool["name"] == "set_audio")
            .unwrap();
        set_audio["gpuiOnly"] = serde_json::json!(["microphone.nope"]);
        assert!(
            parse_catalog(&raw.to_string())
                .unwrap_err()
                .contains("not an argument")
        );
    }

    #[test]
    fn mcp_tool_shape_keeps_catalog_fields_inside_videorc() {
        let catalog = catalog();
        let notify = catalog.tool("notify").unwrap();
        let wire = notify.mcp_tool();
        assert_eq!(wire["name"], "notify");
        assert_eq!(wire["title"], "Show a notice");
        assert_eq!(wire["annotations"]["readOnlyHint"], false);
        assert_eq!(wire["outputSchema"]["type"], "object");
        for internal in [
            "runsIn",
            "buddy",
            "onAir",
            "rateFamily",
            "notice",
            "set",
            "apps",
            "gpuiOnly",
            "since",
            "confirm",
            "askWhen",
            "switchWhen",
            "ask",
        ] {
            assert!(
                wire.get(internal).is_none(),
                "catalog-only field {internal} stays inside Videorc"
            );
        }
        assert_eq!(catalog.mcp_tools().len(), catalog.tools.len());
    }
}
