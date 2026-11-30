//! Composer commands and completions for the Stream Manager (`chat-pane.tsx`,
//! `shared/session-markers.ts`, P972–P978):
//! - Slash commands: `/hide`, `/show`, `/marker [title]`, `/clip`, `/clip 60`,
//!   `/banner [name|off]`, `/sound [name|stop]`, `/sidekick [words]`,
//!   `/buddy [words]`, `/help`, plus `//` escape to literal chat.
//! - Named `!` chat commands (`!go` posts its reply to every writable chat;
//!   `!!go` escapes to literal `!go`; bare `!` offers `"Edit chat commands…"`).
//! - Mode tags (`"Local · current session"`, `"Sidekick"`, `"All chats"`,
//!   `"Local"`).

use crate::livestream::chat_commands::ChatCommandsSummary;

/// Maximum Unicode scalar characters for a `/marker [title]` label.
pub const MARKER_LABEL_MAX_CHARS: usize = 120;
pub const DEFAULT_CLIP_SECONDS: u32 = 30;
pub const LONG_CLIP_SECONDS: u32 = 60;
pub const CLIP_COMMAND_LENGTH_ERROR: &str = "A clip is 30 seconds or 1 minute: /clip or /clip 60.";
pub const MARKER_CONTROL_CHAR_ERROR: &str =
    "A marker title must be one line without control characters.";
pub const MARKER_MAX_LEN_ERROR: &str = "A marker title can have at most 120 characters.";
pub const UNKNOWN_COMMAND_ERROR: &str = "Unknown command. Use /hide, /show, /marker [title], /clip, /banner [name], /sound [name], /sidekick [words], or /help. To send a literal slash, start with //.";

/// One static completion row: the value to insert and a short hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerCompletion {
    pub value: &'static str,
    pub hint: &'static str,
}

/// One owned completion row (supports dynamic banner, sound, and `!command`
/// names as well as static slash commands).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionRow {
    pub value: String,
    pub hint: String,
}

/// Lightweight banner reference for `/banner` classification and completions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerRef {
    pub id: String,
    pub name: String,
    pub shown: bool,
}

/// Lightweight sound reference for `/sound` classification and completions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundRef {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BannerCommandAction {
    Toggle { id: String, show: bool },
    HideAll,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundCommandAction {
    Play { id: String },
    StopAll,
}

/// Classification of the Stream Manager composer's current draft
/// (`classifyComposerDraft` in `shared/session-markers.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerCommand {
    Chat { text: String },
    Marker { label: Option<String> },
    Clip { seconds: u32 },
    Banner { action: BannerCommandAction },
    Sound { action: SoundCommandAction },
    Buddy { sentence: String },
    ChatCommand { name: String },
    Privacy { hidden: bool },
    Help,
    Error { message: String },
}

impl ComposerCommand {
    /// True when the draft is a local command or a `!command` reply (not
    /// ordinary chat text).
    pub fn is_local(&self) -> bool {
        !matches!(self, Self::Chat { .. })
    }
}

/// The composer's own slash commands, in offer order.
pub const COMPOSER_COMMANDS: &[ComposerCompletion] = &[
    ComposerCompletion {
        value: "/hide",
        hint: " · Hide screen",
    },
    ComposerCompletion {
        value: "/show",
        hint: " · Show screen",
    },
    ComposerCompletion {
        value: "/marker",
        hint: " [title] · Save a timeline point",
    },
    ComposerCompletion {
        value: "/clip",
        hint: " · Save the last seconds as a clip",
    },
    ComposerCompletion {
        value: "/clip 60",
        hint: " · Save the last minute as a clip",
    },
    ComposerCompletion {
        value: "/banner",
        hint: " [name] · Show or hide a banner",
    },
    ComposerCompletion {
        value: "/sound",
        hint: " [name] · Play a sound",
    },
    ComposerCompletion {
        value: "/sidekick",
        hint: " [words] · Ask Sidekick",
    },
    ComposerCompletion {
        value: "/buddy",
        hint: " [words] · Ask Sidekick",
    },
    ComposerCompletion {
        value: "/help",
        hint: " · Command help",
    },
];

/// The completion row that opens the chat command editor (plan 226).
pub const EDIT_CHAT_COMMANDS: &str = "edit-chat-commands";

/// Mode tag shown in the composer's leading addon for local commands (P972).
pub fn mode_tag(command: &ComposerCommand) -> Option<&'static str> {
    match command {
        ComposerCommand::Chat { .. } => None,
        ComposerCommand::Marker { .. } => Some("Local · current session"),
        ComposerCommand::Buddy { .. } => Some("Sidekick"),
        ComposerCommand::ChatCommand { .. } => Some("All chats"),
        _ => Some("Local"),
    }
}

/// Validates a `/marker` label (`markerLabel`).
pub fn validate_marker_label(raw: &str) -> Result<Option<String>, &'static str> {
    if raw.chars().any(|ch| {
        let code = ch as u32;
        code <= 31 || (127..=159).contains(&code) || code == 0x2028 || code == 0x2029
    }) {
        return Err(MARKER_CONTROL_CHAR_ERROR);
    }
    let label = raw.trim();
    if label.chars().count() > MARKER_LABEL_MAX_CHARS {
        return Err(MARKER_MAX_LEN_ERROR);
    }
    Ok((!label.is_empty()).then(|| label.to_string()))
}

/// Formats a marker timestamp as `m:ss` or `h:mm:ss` (`markerTime`).
pub fn marker_time(seconds: f64) -> String {
    let total = seconds.max(0.0).floor() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}

/// Formats a clip length as `"30 seconds"` or `"1 minute"` (or `"0:30"` / `"1:00"`).
pub fn clip_duration_words(seconds: u32) -> String {
    if seconds == 60 {
        "1 minute".to_string()
    } else {
        format!("{seconds} seconds")
    }
}

/// Result notice after posting a `!name` chat command (`chatCommandPostNotice`).
pub fn chat_command_post_notice(name: &str, sent: u32, failed: u32) -> String {
    if sent > 0 && failed == 0 {
        if sent == 1 {
            format!("Posted the !{name} reply to 1 chat.")
        } else {
            format!("Posted the !{name} reply to {sent} chats.")
        }
    } else if sent > 0 && failed > 0 {
        format!("Posted the !{name} reply to {sent} chats; {failed} failed.")
    } else {
        format!("Couldn't post the !{name} reply.")
    }
}

/// Classifies the composer's draft into a local command, `!command`, or
/// ordinary chat text (`classifyComposerDraft`).
pub fn classify_composer_draft(
    raw: &str,
    banners: &[BannerRef],
    sounds: &[SoundRef],
    chat_commands: Option<&ChatCommandsSummary>,
) -> ComposerCommand {
    let text = raw.trim();
    if let Some(rest) = text.strip_prefix("!!") {
        return ComposerCommand::Chat {
            text: format!("!{rest}"),
        };
    }
    if let Some(rest) = text.strip_prefix('!') {
        let lower = rest.to_ascii_lowercase();
        if !lower.is_empty()
            && !lower.contains(char::is_whitespace)
            && chat_commands
                .is_some_and(|summary| summary.commands.iter().any(|cmd| cmd.name == lower))
        {
            return ComposerCommand::ChatCommand { name: lower };
        }
        return ComposerCommand::Chat {
            text: text.to_string(),
        };
    }
    if !text.starts_with('/') {
        return ComposerCommand::Chat {
            text: text.to_string(),
        };
    }
    if let Some(escaped) = text.strip_prefix("//") {
        return ComposerCommand::Chat {
            text: format!("/{escaped}"),
        };
    }
    let (head, arg) = match text.find(char::is_whitespace) {
        Some(pos) => (&text[..pos], text[pos..].trim()),
        None => (text, ""),
    };
    let head_lower = head.to_ascii_lowercase();
    match head_lower.as_str() {
        "/hide" if arg.is_empty() => ComposerCommand::Privacy { hidden: true },
        "/show" if arg.is_empty() => ComposerCommand::Privacy { hidden: false },
        "/help" if arg.is_empty() => ComposerCommand::Help,
        "/clip" => {
            if arg.is_empty() || arg == "30" {
                ComposerCommand::Clip {
                    seconds: DEFAULT_CLIP_SECONDS,
                }
            } else if arg == "60" {
                ComposerCommand::Clip {
                    seconds: LONG_CLIP_SECONDS,
                }
            } else {
                ComposerCommand::Error {
                    message: CLIP_COMMAND_LENGTH_ERROR.to_string(),
                }
            }
        }
        "/marker" => {
            // Preserve the raw remainder after `/marker ` so control-char
            // validation catches embedded newlines.
            let raw_arg = text.get(head.len()..).unwrap_or("");
            match validate_marker_label(raw_arg) {
                Ok(label) => ComposerCommand::Marker { label },
                Err(message) => ComposerCommand::Error {
                    message: message.to_string(),
                },
            }
        }
        "/banner" => classify_banner_command(arg, banners),
        "/sound" => classify_sound_command(arg, sounds),
        "/sidekick" | "/buddy" => {
            if arg.is_empty() {
                ComposerCommand::Error {
                    message: "Tell Sidekick what to do, like /sidekick switch to BRB.".to_string(),
                }
            } else {
                ComposerCommand::Buddy {
                    sentence: arg.to_string(),
                }
            }
        }
        _ => ComposerCommand::Error {
            message: UNKNOWN_COMMAND_ERROR.to_string(),
        },
    }
}

fn classify_banner_command(arg: &str, banners: &[BannerRef]) -> ComposerCommand {
    if arg.is_empty() {
        return ComposerCommand::Error {
            message: "Name a banner to show or hide, or use /banner off.".to_string(),
        };
    }
    if arg.eq_ignore_ascii_case("off") {
        return ComposerCommand::Banner {
            action: BannerCommandAction::HideAll,
        };
    }
    let needle = arg.to_ascii_lowercase();
    let matched = banners
        .iter()
        .find(|b| b.name.eq_ignore_ascii_case(&needle))
        .or_else(|| {
            banners
                .iter()
                .find(|b| b.name.to_ascii_lowercase().starts_with(&needle))
        });
    match matched {
        Some(banner) => ComposerCommand::Banner {
            action: BannerCommandAction::Toggle {
                id: banner.id.clone(),
                show: !banner.shown,
            },
        },
        None => ComposerCommand::Error {
            message: format!("No banner matches \"{arg}\"."),
        },
    }
}

fn classify_sound_command(arg: &str, sounds: &[SoundRef]) -> ComposerCommand {
    if arg.is_empty() {
        return ComposerCommand::Error {
            message: "Name a sound to play, or use /sound stop.".to_string(),
        };
    }
    if arg.eq_ignore_ascii_case("stop") {
        return ComposerCommand::Sound {
            action: SoundCommandAction::StopAll,
        };
    }
    let needle = arg.to_ascii_lowercase();
    let matched = sounds
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(&needle))
        .or_else(|| {
            sounds
                .iter()
                .find(|s| s.name.to_ascii_lowercase().starts_with(&needle))
        });
    match matched {
        Some(sound) => ComposerCommand::Sound {
            action: SoundCommandAction::Play {
                id: sound.id.clone(),
            },
        },
        None => ComposerCommand::Error {
            message: format!("No sound matches \"{arg}\"."),
        },
    }
}

/// Completions for the current draft: slash prefix match, or the edit row
/// under a bare `!`. Kept for callers without dynamic lists.
pub fn composer_completions(draft: &str) -> Vec<ComposerCompletion> {
    let trimmed = draft.trim_start();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('!') {
        if trimmed == "!" {
            return vec![ComposerCompletion {
                value: EDIT_CHAT_COMMANDS,
                hint: " · Edit chat commands…",
            }];
        }
        return Vec::new();
    }
    if !trimmed.starts_with('/') || trimmed.starts_with("//") {
        return Vec::new();
    }
    let needle = trimmed.to_ascii_lowercase();
    COMPOSER_COMMANDS
        .iter()
        .filter(|row| row.value.to_ascii_lowercase().starts_with(&needle))
        .cloned()
        .collect()
}

/// Dynamic completions including named `!commands`, `/banner <name>`,
/// `/sound <name>`, and `"Edit chat commands…"` under a bare `!` (P976).
pub fn composer_completions_for(
    draft: &str,
    banners: &[BannerRef],
    sounds: &[SoundRef],
    chat_commands: Option<&ChatCommandsSummary>,
    clip_seconds: u32,
) -> Vec<CompletionRow> {
    let trimmed = draft.trim_start();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('!') && !trimmed.starts_with("!!") {
        let query = trimmed[1..].to_ascii_lowercase();
        if query.contains(char::is_whitespace) {
            return Vec::new();
        }
        let mut rows: Vec<CompletionRow> = chat_commands
            .map(|summary| {
                summary
                    .commands
                    .iter()
                    .filter(|cmd| cmd.name.starts_with(&query))
                    .map(|cmd| CompletionRow {
                        value: format!("!{}", cmd.name),
                        hint: if cmd.description.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", cmd.description)
                        },
                    })
                    .collect()
            })
            .unwrap_or_default();
        if trimmed == "!" {
            rows.push(CompletionRow {
                value: EDIT_CHAT_COMMANDS.to_string(),
                hint: String::new(),
            });
        }
        return rows;
    }
    if !trimmed.starts_with('/') || trimmed.starts_with("//") {
        return Vec::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("/banner ") {
        let needle = rest.trim();
        let mut rows = Vec::new();
        if "off".starts_with(needle) {
            rows.push(CompletionRow {
                value: "/banner off".to_string(),
                hint: " · Hide all banners".to_string(),
            });
        }
        for banner in banners {
            if banner.name.to_ascii_lowercase().starts_with(needle) {
                rows.push(CompletionRow {
                    value: format!("/banner {}", banner.name),
                    hint: if banner.shown {
                        " · Hide".to_string()
                    } else {
                        " · Show".to_string()
                    },
                });
            }
        }
        return rows;
    }
    if let Some(rest) = lower.strip_prefix("/sound ") {
        let needle = rest.trim();
        let mut rows = Vec::new();
        if "stop".starts_with(needle) {
            rows.push(CompletionRow {
                value: "/sound stop".to_string(),
                hint: " · Stop all sounds".to_string(),
            });
        }
        for sound in sounds {
            if sound.name.to_ascii_lowercase().starts_with(needle) {
                rows.push(CompletionRow {
                    value: format!("/sound {}", sound.name),
                    hint: " · Play".to_string(),
                });
            }
        }
        return rows;
    }
    if trimmed.contains(' ') && !"/clip 60".starts_with(&lower) {
        return Vec::new();
    }
    COMPOSER_COMMANDS
        .iter()
        .filter(|row| row.value.to_ascii_lowercase().starts_with(&lower))
        .map(|row| CompletionRow {
            value: row.value.to_string(),
            hint: if row.value == "/clip" {
                format!(
                    " · Save the last {} as a clip",
                    clip_duration_words(clip_seconds)
                )
            } else {
                row.hint.to_string()
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::livestream::chat_commands::{ChatCommandSummary, ChatCommandsSummary};

    fn sample_commands() -> ChatCommandsSummary {
        ChatCommandsSummary {
            commands: vec![
                ChatCommandSummary {
                    name: "discord".into(),
                    description: "Join the server".into(),
                },
                ChatCommandSummary {
                    name: "go".into(),
                    description: String::new(),
                },
            ],
            list_enabled: true,
        }
    }

    #[test]
    fn slash_prefix_filters_and_bang_offers_edit() {
        let hide = composer_completions("/hi");
        assert_eq!(hide.len(), 1);
        assert_eq!(hide[0].value, "/hide");
        assert!(composer_completions("hello").is_empty());
        assert!(composer_completions("//hide").is_empty());
        let bang = composer_completions("!");
        assert_eq!(bang[0].value, EDIT_CHAT_COMMANDS);
        assert!(composer_completions("!go").is_empty());
    }

    #[test]
    fn classifies_local_commands_escapes_and_mode_tags() {
        let banners = vec![BannerRef {
            id: "b1".into(),
            name: "BRB".into(),
            shown: false,
        }];
        let sounds = vec![SoundRef {
            id: "s1".into(),
            name: "Airhorn".into(),
        }];
        let cmds = sample_commands();

        let marker = classify_composer_draft("/marker Great play", &banners, &sounds, Some(&cmds));
        assert_eq!(
            marker,
            ComposerCommand::Marker {
                label: Some("Great play".into())
            }
        );
        assert_eq!(mode_tag(&marker), Some("Local · current session"));

        let buddy =
            classify_composer_draft("/sidekick switch to BRB", &banners, &sounds, Some(&cmds));
        assert_eq!(
            buddy,
            ComposerCommand::Buddy {
                sentence: "switch to BRB".into()
            }
        );
        assert_eq!(mode_tag(&buddy), Some("Sidekick"));

        let alias =
            classify_composer_draft("/buddy play drum roll", &banners, &sounds, Some(&cmds));
        assert_eq!(
            alias,
            ComposerCommand::Buddy {
                sentence: "play drum roll".into()
            }
        );

        let bang = classify_composer_draft("!go", &banners, &sounds, Some(&cmds));
        assert_eq!(bang, ComposerCommand::ChatCommand { name: "go".into() });
        assert_eq!(mode_tag(&bang), Some("All chats"));

        assert_eq!(
            classify_composer_draft("!!go", &banners, &sounds, Some(&cmds)),
            ComposerCommand::Chat { text: "!go".into() }
        );
        assert_eq!(
            classify_composer_draft("//marker hi", &banners, &sounds, Some(&cmds)),
            ComposerCommand::Chat {
                text: "/marker hi".into()
            }
        );
        assert_eq!(
            mode_tag(&classify_composer_draft(
                "/clip 60",
                &banners,
                &sounds,
                Some(&cmds)
            )),
            Some("Local")
        );
        assert_eq!(
            classify_composer_draft("/clip 45", &banners, &sounds, Some(&cmds)),
            ComposerCommand::Error {
                message: CLIP_COMMAND_LENGTH_ERROR.into()
            }
        );
        assert_eq!(
            classify_composer_draft("/banner brb", &banners, &sounds, Some(&cmds)),
            ComposerCommand::Banner {
                action: BannerCommandAction::Toggle {
                    id: "b1".into(),
                    show: true
                }
            }
        );
        assert_eq!(
            classify_composer_draft("/sound air", &banners, &sounds, Some(&cmds)),
            ComposerCommand::Sound {
                action: SoundCommandAction::Play { id: "s1".into() }
            }
        );
    }

    #[test]
    fn marker_label_enforces_120_char_limit_and_time_formatting() {
        let ok = "a".repeat(MARKER_LABEL_MAX_CHARS);
        assert!(validate_marker_label(&ok).is_ok());
        let too_long = "a".repeat(MARKER_LABEL_MAX_CHARS + 1);
        assert_eq!(validate_marker_label(&too_long), Err(MARKER_MAX_LEN_ERROR));
        assert_eq!(marker_time(125.0), "2:05");
        assert_eq!(marker_time(3725.0), "1:02:05");
    }

    #[test]
    fn dynamic_completions_include_named_chat_commands_and_edit_row() {
        let cmds = sample_commands();
        let bare = composer_completions_for("!", &[], &[], Some(&cmds), 30);
        assert_eq!(bare.len(), 3);
        assert_eq!(bare[0].value, "!discord");
        assert_eq!(bare[1].value, "!go");
        assert_eq!(bare[2].value, EDIT_CHAT_COMMANDS);

        let filtered = composer_completions_for("!g", &[], &[], Some(&cmds), 30);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].value, "!go");
    }
}
