//! What the chat pane keeps from one chat update to the next, so that one
//! more message costs one more message and not a walk over every kept one:
//! the rows its filters show, and the pictures each kept message asks for.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::ListState;
use videorc_app_core::chat::highlight::RowHighlight;
use videorc_app_core::chat::model::LiveChatMessage;
use videorc_app_core::chat::view::{RowSplice, row_splices};
use videorc_app_core::stream_manager::pane::{ChatFilter, chat_pane_messages};
use videorc_app_core::stream_manager::rows::ManagerRow;

type Message = Arc<LiveChatMessage>;

/// A chat that only moved on: its `dropped` oldest messages are gone, and
/// `added` new ones stand at its end. Both can be 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MovedOn {
    pub dropped: usize,
    pub added: usize,
}

/// How `new` follows from `old` when every message both have is the very
/// same one, in the same place. `None` for anything else: an edit, a
/// removal, a late message slotted in, another chat, an empty one.
pub(super) fn moved_on<'a>(
    old: impl ExactSizeIterator<Item = &'a Message> + Clone,
    new: &[Message],
) -> Option<MovedOn> {
    let first = new.first()?;
    let dropped = old
        .clone()
        .position(|message| Arc::ptr_eq(message, first))?;
    let kept = old.len() - dropped;
    let same = kept <= new.len()
        && old
            .skip(dropped)
            .zip(new)
            .all(|(old, new)| Arc::ptr_eq(old, new));
    same.then(|| MovedOn {
        dropped,
        added: new.len() - kept,
    })
}

/// What a look at the shown rows found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowsChange {
    /// The same rows, or the same with new ones at the end and the oldest
    /// gone: the list knows the heights of all it had.
    MovedOn,
    /// Anything else.
    Other,
}

/// The messages the filters show, oldest first, as the list was last told.
#[derive(Default)]
pub(super) struct ShownRows {
    rows: Rc<Vec<Message>>,
    filter: ChatFilter,
    mention_names: Vec<String>,
    /// The chat is the one the rows were made from.
    current: bool,
}

impl ShownRows {
    pub fn rows(&self) -> &Rc<Vec<Message>> {
        &self.rows
    }

    /// The kept messages are not the ones the rows were made from any more.
    pub fn chat_changed(&mut self) {
        self.current = false;
    }

    /// Brings the rows up to date and tells the list which came, went or
    /// changed, so it keeps the heights it already measured for the rest.
    /// With the same chat and the same filters it does nothing.
    pub fn refresh(
        &mut self,
        messages: &[Message],
        filter: &ChatFilter,
        mention_names: &[String],
        list: &ListState,
    ) -> RowsChange {
        if self.current && self.filter == *filter && self.mention_names == mention_names {
            return RowsChange::MovedOn;
        }
        let rows: Vec<Message> = chat_pane_messages(messages, filter, mention_names)
            .into_iter()
            .cloned()
            .collect();
        let (change, splices) = list_splices(&self.rows, &rows);
        for splice in splices {
            list.splice(splice.range, splice.count);
        }
        if change == RowsChange::Other {
            // A row that stayed but changed (an edit, a removal's state) is
            // measured again; the rows on screen always are.
            let before: HashMap<&str, &Message> =
                self.rows.iter().map(|m| (m.id.as_str(), m)).collect();
            for (index, message) in rows.iter().enumerate() {
                if before
                    .get(message.id.as_str())
                    .is_some_and(|old| !Arc::ptr_eq(old, message))
                {
                    list.remeasure_items(index..index + 1);
                }
            }
        }
        self.rows = Rc::new(rows);
        self.filter = filter.clone();
        self.mention_names = mention_names.to_vec();
        self.current = true;
        change
    }
}

/// The splices that turn the list's `old` rows into `new` ones
/// ([`row_splices`]); a chat that only moved on needs no look at the ids.
fn list_splices(old: &[Message], new: &[Message]) -> (RowsChange, Vec<RowSplice>) {
    if old.is_empty() && new.is_empty() {
        return (RowsChange::MovedOn, Vec::new());
    }
    if let Some(MovedOn { dropped, added }) = moved_on(old.iter(), new) {
        let mut splices = Vec::new();
        if added > 0 {
            splices.push(RowSplice {
                range: old.len()..old.len(),
                count: added,
            });
        }
        if dropped > 0 {
            splices.push(RowSplice {
                range: 0..dropped,
                count: 0,
            });
        }
        return (RowsChange::MovedOn, splices);
    }
    let old_ids: Vec<&str> = old.iter().map(|m| m.id.as_str()).collect();
    let new_ids: Vec<&str> = new.iter().map(|m| m.id.as_str()).collect();
    (RowsChange::Other, row_splices(&old_ids, &new_ids))
}

/// One message's pictures: each URL once, and whether it is a GIF.
type Requests = Rc<[(String, bool)]>;

/// The pictures every kept message asks for, beside the message. A changed
/// message is another `Arc`, so it is asked again.
#[derive(Default)]
pub(super) struct WantedPictures {
    rows: Vec<(Message, Requests)>,
}

impl WantedPictures {
    /// Follows the kept messages, working out the pictures of those it has
    /// not seen only. False when that cannot change what is wanted: no
    /// message with a picture came or went.
    pub fn follow(&mut self, messages: &[Message]) -> bool {
        let old = self.rows.iter().map(|(message, _)| message);
        if let Some(MovedOn { dropped, added }) = moved_on(old, messages) {
            let mut changed = self
                .rows
                .drain(..dropped)
                .fold(false, |changed, (_, requests)| {
                    changed | !requests.is_empty()
                });
            for message in &messages[messages.len() - added..] {
                let requests = requests_of(message);
                changed |= !requests.is_empty();
                self.rows.push((message.clone(), requests));
            }
            return changed;
        }
        let mut before: HashMap<*const LiveChatMessage, (Message, Requests)> = self
            .rows
            .drain(..)
            .map(|row| (Arc::as_ptr(&row.0), row))
            .collect();
        self.rows = messages
            .iter()
            .map(|message| {
                before
                    .remove(&Arc::as_ptr(message))
                    .unwrap_or_else(|| (message.clone(), requests_of(message)))
            })
            .collect();
        true
    }

    /// Every picture wanted, the newest message's first.
    pub fn newest_first(&self) -> impl Iterator<Item = (&str, bool)> {
        self.rows
            .iter()
            .rev()
            .flat_map(|(_, requests)| requests.iter().map(|(url, as_gif)| (url.as_str(), *as_gif)))
    }
}

/// The pictures of one row. They hang on the message alone, not on the
/// highlight, the livestream or the mentions the row is drawn with.
fn requests_of(message: &LiveChatMessage) -> Requests {
    ManagerRow::new(message, RowHighlight::default(), false, &[])
        .image_requests()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ListAlignment, px};

    fn message(id: usize) -> Message {
        Arc::new(LiveChatMessage {
            id: format!("m{id}"),
            session_id: "s".into(),
            platform: if id.is_multiple_of(3) {
                "youtube"
            } else {
                "twitch"
            }
            .into(),
            author_name: format!("Viewer {}", id % 7),
            // Some repeat, some are one message's own, some have none.
            author_avatar_url: match id % 4 {
                0 => None,
                1 => Some(format!("https://cdn.example/own-{id}.png")),
                _ => Some(format!("https://cdn.example/face-{}.png", id % 7)),
            },
            message_text: format!("words {id}"),
            event_type: "message".into(),
            ..LiveChatMessage::default()
        })
    }

    fn messages(ids: std::ops::Range<usize>) -> Vec<Message> {
        ids.map(message).collect()
    }

    fn edited(message: &Message) -> Message {
        Arc::new(LiveChatMessage {
            is_deleted: true,
            ..(**message).clone()
        })
    }

    #[test]
    fn a_chat_moved_on_only_when_what_stayed_is_the_same() {
        let all = messages(0..12);
        let moved = |old: &[Message], new: &[Message]| moved_on(old.iter(), new);
        let by = |dropped, added| Some(MovedOn { dropped, added });
        assert_eq!(moved(&all[..10], &all[..10]), by(0, 0));
        assert_eq!(moved(&all[..10], &all[..11]), by(0, 1));
        assert_eq!(moved(&all[..10], &all[2..12]), by(2, 2));
        assert_eq!(moved(&all[..10], &all[3..10]), by(3, 0));
        // Nothing before, nothing after, nothing in common.
        assert_eq!(moved(&[], &all), None);
        assert_eq!(moved(&all, &[]), None);
        assert_eq!(moved(&all[..5], &all[5..]), None);
        // Shorter at the end, one slotted in, one gone, one edited.
        assert_eq!(moved(&all[..10], &all[..9]), None);
        let mut other = all[..10].to_vec();
        other.insert(4, all[11].clone());
        assert_eq!(moved(&all[..10], &other), None);
        other.drain(4..6);
        assert_eq!(moved(&all[..10], &other), None);
        let mut other = all[..11].to_vec();
        other[7] = edited(&all[7]);
        assert_eq!(moved(&all[..10], &other), None);
    }

    /// The short way tells the list just what [`row_splices`] would.
    #[test]
    fn the_list_hears_the_same_splices_either_way() {
        let all = messages(0..40);
        let mut late = all[..30].to_vec();
        late.insert(28, all[35].clone());
        let mut gone = all[..30].to_vec();
        gone.remove(12);
        let mut edit = all[..30].to_vec();
        edit[12] = edited(&all[12]);
        let filtered: Vec<_> = all[..30].iter().step_by(3).cloned().collect();
        let cases: [(&[Message], RowsChange); 10] = [
            (&all[..30], RowsChange::MovedOn),
            (&all[..31], RowsChange::MovedOn),
            (&all[1..31], RowsChange::MovedOn),
            (&all[5..40], RowsChange::MovedOn),
            (&all[30..], RowsChange::Other),
            (&late, RowsChange::Other),
            (&gone, RowsChange::Other),
            (&edit, RowsChange::Other),
            (&filtered, RowsChange::Other),
            (&[], RowsChange::Other),
        ];
        let ids =
            |rows: &[Message]| -> Vec<String> { rows.iter().map(|row| row.id.clone()).collect() };
        for (index, (new, expected)) in cases.into_iter().enumerate() {
            let (change, splices) = list_splices(&all[..30], new);
            assert_eq!(change, expected, "case {index}");
            assert_eq!(
                splices,
                row_splices(&ids(&all[..30]), &ids(new)),
                "case {index}"
            );
        }
        assert_eq!(
            list_splices(&[], &all[..3]).0,
            RowsChange::Other,
            "the first rows of a list have no heights"
        );
        assert_eq!(list_splices(&[], &[]).0, RowsChange::MovedOn);
    }

    #[test]
    fn the_shown_rows_follow_the_chat_the_filters_and_the_names() {
        let list = ListState::new(0, ListAlignment::Top, px(0.));
        let mut shown = ShownRows::default();
        let mut chat = messages(0..9);
        let mut filter = ChatFilter::default();
        let mut names: Vec<String> = Vec::new();
        let check =
            |shown: &mut ShownRows, chat: &[Message], filter: &ChatFilter, names: &[String]| {
                let change = shown.refresh(chat, filter, names, &list);
                let expected: Vec<Message> = chat_pane_messages(chat, filter, names)
                    .into_iter()
                    .cloned()
                    .collect();
                assert!(
                    shown.rows().len() == expected.len()
                        && shown
                            .rows()
                            .iter()
                            .zip(&expected)
                            .all(|(a, b)| Arc::ptr_eq(a, b))
                );
                assert_eq!(list.item_count(), expected.len());
                change
            };
        assert_eq!(check(&mut shown, &chat, &filter, &names), RowsChange::Other);
        let same = shown.rows().clone();
        check(&mut shown, &chat, &filter, &names);
        assert!(
            Rc::ptr_eq(&same, shown.rows()),
            "nothing moved, no new list"
        );

        chat.push(message(9));
        shown.chat_changed();
        assert_eq!(
            check(&mut shown, &chat, &filter, &names),
            RowsChange::MovedOn
        );
        // Nobody has to say that a filter or a name changed.
        filter.platform = Some("youtube".into());
        assert_eq!(check(&mut shown, &chat, &filter, &names), RowsChange::Other);
        filter.platform = None;
        filter.search = "WORDS 3".into();
        check(&mut shown, &chat, &filter, &names);
        assert_eq!(shown.rows().len(), 1);
        filter.search.clear();
        filter.mentions = true;
        check(&mut shown, &chat, &filter, &names);
        assert!(shown.rows().is_empty());
        chat[2] = Arc::new(LiveChatMessage {
            message_text: "hello @OrcDev".into(),
            ..(*chat[2]).clone()
        });
        shown.chat_changed();
        names.push("@orcdev".into());
        check(&mut shown, &chat, &filter, &names);
        assert_eq!(shown.rows().len(), 1);
    }

    /// Every picture as the pane worked it out before: from all messages.
    fn walked(messages: &[Message]) -> Vec<(String, bool)> {
        messages
            .iter()
            .rev()
            .flat_map(|message| {
                ManagerRow::new(message, RowHighlight::default(), true, &["Ada".into()])
                    .image_requests()
            })
            .collect()
    }

    fn wanted(pictures: &WantedPictures) -> Vec<(String, bool)> {
        pictures
            .newest_first()
            .map(|(url, as_gif)| (url.to_string(), as_gif))
            .collect()
    }

    #[test]
    fn one_new_message_is_the_only_one_worked_out() {
        let all = messages(0..2_003);
        let mut pictures = WantedPictures::default();
        assert!(pictures.follow(&all[..2_000]));
        let before: Vec<Requests> = pictures.rows.iter().map(|(_, r)| r.clone()).collect();

        assert!(pictures.follow(&all[2..2_002]));
        assert_eq!(wanted(&pictures), walked(&all[2..2_002]));
        let kept = pictures.rows.iter().zip(&before[2..]);
        assert!(kept.clone().all(|((_, now), then)| Rc::ptr_eq(now, then)));
        assert_eq!(kept.count(), 1_998);

        // An edit in the middle: that one again, and no other.
        let mut edit = all[2..2_002].to_vec();
        edit[998] = edited(&edit[998]);
        assert!(pictures.follow(&edit));
        assert_eq!(wanted(&pictures), walked(&edit));
        let again = pictures
            .rows
            .iter()
            .zip(&before[2..])
            .filter(|((_, now), then)| !Rc::ptr_eq(now, then))
            .count();
        assert_eq!(again, 1);

        // Another chat, and none.
        let other = messages(5_000..5_010);
        assert!(pictures.follow(&other));
        assert_eq!(wanted(&pictures), walked(&other));
        assert!(pictures.follow(&[]));
        assert!(wanted(&pictures).is_empty());
    }

    #[test]
    fn a_message_without_a_picture_changes_nothing_wanted() {
        // 0, 4 and 8 have none.
        let all = messages(0..9);
        let mut pictures = WantedPictures::default();
        assert!(pictures.follow(&all[..8]));
        assert!(!pictures.follow(&all[..8]));
        assert!(!pictures.follow(&all[1..]), "0 went, 8 came");
        assert_eq!(wanted(&pictures), walked(&all[1..]));
        assert!(pictures.follow(&all[2..]), "1 went, with its picture");
        assert_eq!(wanted(&pictures), walked(&all[2..]));
    }
}
