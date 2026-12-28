//! What a stored scene library holds that this build can't read, kept so
//! that a save never deletes it.
//!
//! Every write is the whole library. A scene saved by another version of
//! Videorc can name a background, a screen or a field this build doesn't
//! know; such a scene isn't listed (the Scenes list says that some couldn't
//! be loaded), and the next save of any other scene used to write the library
//! without it. Here its stored JSON stays beside the library and goes back
//! into the write as it was. The same goes for the parts of a listed scene,
//! or of the library, that this build reads past.
//!
//! A library this build reads in full keeps nothing, and is written as
//! before.

use serde_json::{Map, Value};

use super::v2::Scene;
use crate::studio::js_value::{canonical_eq, string};

/// The stored JSON of a listed scene, and what this build read of it.
#[derive(Debug, Clone, PartialEq)]
struct KeptScene {
    id: String,
    stored: Value,
    read: Value,
}

/// A stored scene that didn't load, and its place in the written list.
#[derive(Debug, Clone, PartialEq)]
struct UnreadScene {
    index: usize,
    stored: Value,
}

/// The parts of a stored library this build can't read.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Kept {
    scenes: Vec<KeptScene>,
    unread: Vec<UnreadScene>,
    /// The library's own fields: as stored, and as read.
    fields: Option<(Map<String, Value>, Map<String, Value>)>,
}

/// The library fields the scenes and the switch own.
const LIBRARY_KEYS: [&str; 3] = ["version", "scenes", "onStreamId"];

/// `stored` says something that `read` doesn't: a key or an entry that is
/// gone, or another value. A default that `read` fills in is no loss.
fn loses(stored: &Value, read: &Value) -> bool {
    match (stored, read) {
        (Value::Object(stored), Value::Object(read)) => {
            stored.iter().any(|(key, value)| match read.get(key) {
                Some(read) => loses(value, read),
                None => !value.is_null(),
            })
        }
        (Value::Array(stored), Value::Array(read)) => {
            stored.len() != read.len()
                || stored
                    .iter()
                    .zip(read)
                    .any(|(stored, read)| loses(stored, read))
        }
        _ => !canonical_eq(stored, read),
    }
}

fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => canonical_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// `now` with every field that nobody changed since it was read as it was
/// stored: what [`Kept::written`] took for the last write.
fn unchanged_as_stored(
    stored: &Map<String, Value>,
    read: &Map<String, Value>,
    now: &mut Map<String, Value>,
) {
    for (key, value) in stored {
        if same(read.get(key), now.get(key)) {
            now.insert(key.clone(), value.clone());
        }
    }
}

/// A listed scene as it is written: the stored one while it is unchanged;
/// after an edit, the edit over every field it left alone. An edited layout
/// keeps the keys this build doesn't know.
fn scene_as_stored(kept: &KeptScene, now: Value) -> Value {
    if canonical_eq(&kept.read, &now) {
        return kept.stored.clone();
    }
    let (Value::Object(stored), Value::Object(read)) = (&kept.stored, &kept.read) else {
        return now;
    };
    let Value::Object(mut now) = now else {
        return now;
    };
    unchanged_as_stored(stored, read, &mut now);
    if let (Some(Value::Object(stored)), Some(Value::Object(read)), Some(Value::Object(layouts))) = (
        stored.get("layouts"),
        read.get("layouts"),
        now.get_mut("layouts"),
    ) {
        unchanged_as_stored(stored, read, layouts);
        for (orientation, layout) in layouts {
            let (Some(Value::Object(stored)), Some(Value::Object(read)), Value::Object(layout)) =
                (stored.get(orientation), read.get(orientation), layout)
            else {
                continue;
            };
            // Only the keys this build didn't read: a layout's own values
            // depend on each other.
            for (key, value) in stored {
                if !read.contains_key(key) && !layout.contains_key(key) {
                    layout.insert(key.clone(), value.clone());
                }
            }
        }
    }
    Value::Object(now)
}

impl Kept {
    /// A scene that loaded: kept only when this build reads past a part of it.
    pub(super) fn listed(&mut self, stored: &Value, scene: &Scene) {
        let read = scene.to_json();
        if loses(stored, &read) {
            self.scenes.push(KeptScene {
                id: scene.id.clone(),
                stored: stored.clone(),
                read,
            });
        }
    }

    /// An entry that didn't load, after `listed` scenes that did. Anything
    /// without an id is no scene of any version and is not kept.
    pub(super) fn unread(&mut self, listed: usize, stored: &Value) {
        if string(stored.get("id")).is_some_and(|id| !id.is_empty()) {
            self.unread.push(UnreadScene {
                index: listed + self.unread.len(),
                stored: stored.clone(),
            });
        }
    }

    /// The stored scene with `id` didn't load.
    pub fn is_unread(&self, id: &str) -> bool {
        self.unread
            .iter()
            .any(|unread| string(unread.stored.get("id")) == Some(id))
    }

    /// The names of the stored scenes that didn't load.
    pub(super) fn unread_names(&self) -> impl Iterator<Item = &str> {
        self.unread
            .iter()
            .filter_map(|unread| string(unread.stored.get("name")))
    }

    /// The library's own fields, `read` being those this build writes for it.
    pub(super) fn library(&mut self, stored: &Value, read: Map<String, Value>) {
        let own = |fields: Map<String, Value>| -> Map<String, Value> {
            fields
                .into_iter()
                .filter(|(key, _)| !LIBRARY_KEYS.contains(&key.as_str()))
                .collect()
        };
        let stored = own(stored.as_object().cloned().unwrap_or_default());
        let read = own(read);
        if loses(&Value::Object(stored.clone()), &Value::Object(read.clone())) {
            self.fields = Some((stored, read));
        }
    }

    /// One listed scene as it is written.
    pub(super) fn scene_json(&self, scene: &Scene) -> Value {
        let now = scene.to_json();
        match self.scenes.iter().find(|kept| kept.id == scene.id) {
            Some(kept) => scene_as_stored(kept, now),
            None => now,
        }
    }

    /// The scenes as they are written: the listed ones in their order, and
    /// each one that didn't load in its place among them.
    pub(super) fn scenes_json(&self, scenes: &[Scene]) -> Vec<Value> {
        let mut out: Vec<Value> = scenes.iter().map(|scene| self.scene_json(scene)).collect();
        // Ascending, so an earlier one is already in when a later one's
        // place is counted.
        for unread in &self.unread {
            out.insert(unread.index.min(out.len()), unread.stored.clone());
        }
        out
    }

    /// `scenes` and the library's own `fields` were stored: what was written
    /// is what an edit is measured against from here on. A field this build
    /// couldn't read, then set, then cleared stays cleared.
    pub(super) fn written(&mut self, scenes: &[Scene], fields: Map<String, Value>) {
        for kept in &mut self.scenes {
            if let Some(scene) = scenes.iter().find(|scene| scene.id == kept.id) {
                let now = scene.to_json();
                kept.stored = scene_as_stored(kept, now.clone());
                kept.read = now;
            }
        }
        if let Some((stored, read)) = &mut self.fields {
            let mut now = fields.clone();
            unchanged_as_stored(stored, read, &mut now);
            (*stored, *read) = (now, fields);
        }
    }

    /// The library's own fields put back into `out`, the library as this
    /// build writes it.
    pub(super) fn put_back_fields(&self, out: &mut Map<String, Value>) {
        if let Some((stored, read)) = &self.fields {
            unchanged_as_stored(stored, read, out);
        }
    }
}
