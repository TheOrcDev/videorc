//! The one-time `localStorage` migration for a profile only an Electron
//! release before 0.38 used (W131): Electron's renderer is the only side
//! that ever ran it (`migrateLocalStorage` in `lib/ui-settings-store.ts`),
//! so this app reads Electron's `localStorage` itself and sends the same
//! batches, before the Studio reads its scenes.
//!
//! **Read only.** Chromium keeps `localStorage` in LevelDB at
//! `<userData>/Local Storage/leveldb`. Its files are copied into
//! rusty-leveldb's in-memory env and opened there: the folder on disk is
//! only read, never written, locked or compacted (an Electron that still
//! runs keeps its own lock).
//!
//! **Checked first.** rusty-leveldb reads a damaged folder as a shorter one
//! (a bad log or manifest record ends its recovery quietly, a bad table
//! block is skipped, and its compaction on open rewrites a damaged table
//! without it), which would mark a partial copy migrated. So CURRENT, its
//! manifest, the live tables and the logs recovery replays are all checked
//! against their checksums before anything is opened (`check_live_files`).
//!
//! **Chromium's framing.** A `file://` page's entry is keyed
//! `_file://` + `0x00` + the script key; the script key and the value each
//! start with a format byte: `0x01` Latin-1, `0x00` UTF-16LE (Chromium
//! picks UTF-16 when a character is past U+00FF, an emoji scene name).
//!
//! **The batches** mirror `localStorageMigrationBatches`: every `videorc.*`
//! key but the renderer's journals, skipping the keys the store holds or
//! this app has pending, a key past the store's limits named and left where
//! it is, at most 256 keys and 12 MiB a batch, `ifAbsent`, and the last
//! batch marks the migration done only when every key was copied.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::rc::Rc;

use rusty_leveldb::env::Env;
use rusty_leveldb::{DB, LdbIterator, MemEnv, Options};
use serde_json::Value;
use videorc_protocol::ui_settings::UiSettingsSetParams;

use super::settings;

/// `UI_SETTINGS_LOCAL_STORAGE_PREFIX`: every migrated key starts with it.
pub const LOCAL_STORAGE_PREFIX: &str = "videorc.";
/// `UI_SETTINGS_JOURNAL_PREFIX`: a window's journal, never migrated.
pub const JOURNAL_PREFIX: &str = "videorc.uiSettings.journal.v1:";
/// `UI_SETTINGS_BATCH_MAX_KEYS` (`ui_settings.rs`' `MAX_BATCH_KEYS`).
pub const BATCH_MAX_KEYS: usize = 256;
/// `UI_SETTINGS_BATCH_MAX_BYTES` (`ui_settings.rs`' `MAX_BATCH_BYTES`).
pub const BATCH_MAX_BYTES: usize = 12 * 1024 * 1024;
/// The packaged app's origin (`file://`), as Chromium prefixes its keys.
const FILE_ORIGIN_PREFIX: &[u8] = b"_file://\x00";
/// A `localStorage` folder past this is not read into memory.
const MAX_FOLDER_BYTES: u64 = 256 * 1024 * 1024;

/// One Chromium `localStorage` string: a format byte, then Latin-1 (`1`) or
/// UTF-16LE (`0`). `None` for anything else.
pub fn decode_chromium_string(bytes: &[u8]) -> Option<String> {
    let (format, rest) = bytes.split_first()?;
    match format {
        0 => {
            let (pairs, []) = rest.as_chunks::<2>() else {
                return None;
            };
            let units: Vec<u16> = pairs.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
            String::from_utf16(&units).ok()
        }
        1 => Some(rest.iter().map(|&byte| char::from(byte)).collect()),
        _ => None,
    }
}

/// What the `file://` origin's `localStorage` holds for Videorc.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LocalStorage {
    /// Every `videorc.*` key but the journals, with its value, in key order.
    pub entries: Vec<(String, String)>,
    /// `videorc.*` keys whose value is not a string Chromium writes (named,
    /// and never migrated).
    pub unreadable: Vec<String>,
}

/// Reads Electron's `localStorage` folder (`dir`) without changing it.
pub fn read_local_storage(dir: &Path) -> Result<LocalStorage, String> {
    let files = read_folder(dir)?;
    check_live_files(&files)?;
    let env = MemEnv::new();
    let root = Path::new("/local-storage");
    for (name, bytes) in &files {
        let mut copy = env
            .open_writable_file(&root.join(name))
            .map_err(|error| format!("can't copy {name:?}: {error}"))?;
        copy.write_all(bytes)
            .and_then(|()| copy.flush())
            .map_err(|error| format!("can't copy {name:?}: {error}"))?;
    }
    let options = Options {
        env: Rc::new(Box::new(env)),
        create_if_missing: false,
        ..Options::default()
    };
    // Opening may compact; every table and log it reads was checked above.
    let mut db = DB::open(root, options).map_err(|error| format!("can't open it: {error}"))?;
    let mut iter = db
        .new_iter()
        .map_err(|error| format!("can't read it: {error}"))?;
    let mut storage = LocalStorage::default();
    while iter.advance() {
        let Some((key, value)) = iter.current() else {
            break;
        };
        let Some(script_key) = key.strip_prefix(FILE_ORIGIN_PREFIX) else {
            continue;
        };
        let Some(name) = decode_chromium_string(script_key) else {
            continue;
        };
        if !name.starts_with(LOCAL_STORAGE_PREFIX) || name.starts_with(JOURNAL_PREFIX) {
            continue;
        }
        match decode_chromium_string(&value) {
            Some(text) => storage.entries.push((name, text)),
            None => storage.unreadable.push(name),
        }
    }
    Ok(storage)
}

/// Every file of the folder but Chromium's own lock (the copy needs none),
/// by name.
fn read_folder(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut files = BTreeMap::new();
    let mut total: u64 = 0;
    let listing = std::fs::read_dir(dir).map_err(|error| format!("can't list it: {error}"))?;
    for entry in listing {
        let entry = entry.map_err(|error| format!("can't list it: {error}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry
            .file_type()
            .map_err(|error| format!("can't read {name:?}: {error}"))?;
        if !kind.is_file() || name == "LOCK" {
            continue;
        }
        let bytes =
            std::fs::read(entry.path()).map_err(|error| format!("can't read {name:?}: {error}"))?;
        total += bytes.len() as u64;
        if total > MAX_FOLDER_BYTES {
            return Err(format!(
                "it is larger than {} MiB",
                MAX_FOLDER_BYTES / 1024 / 1024
            ));
        }
        files.insert(name, bytes);
    }
    Ok(files)
}

/// rusty-leveldb reads a damaged folder as a shorter one: it stops quietly
/// at a bad log or manifest record, skips a table block that fails its
/// checksum, and its compaction on open can rewrite a damaged table into a
/// valid one. So before it opens anything, every file the database is made
/// of is checked: CURRENT, the manifest it names (every record), each table
/// that manifest keeps live (every block), and each log it replays.
fn check_live_files(files: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    let manifest = files
        .get("CURRENT")
        .and_then(|current| std::str::from_utf8(current).ok())
        .and_then(|current| current.strip_suffix('\n'))
        .filter(|name| {
            name.strip_prefix("MANIFEST-")
                .is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
        })
        .ok_or("its CURRENT file is missing or damaged")?;
    let records = files
        .get(manifest)
        .ok_or_else(|| format!("{manifest:?} is missing"))
        .and_then(|bytes| {
            log_records(bytes).map_err(|error| format!("{manifest:?} is damaged: {error}"))
        })?;
    let live = LiveFiles::from_manifest(&records)
        .map_err(|error| format!("{manifest:?} is damaged: {error}"))?;
    for number in &live.tables {
        let name = [format!("{number:06}.ldb"), format!("{number:06}.sst")]
            .into_iter()
            .find(|name| files.contains_key(name))
            .ok_or_else(|| format!("table {number:06} is missing"))?;
        check_table(&files[&name]).map_err(|error| format!("{name:?} is damaged: {error}"))?;
    }
    for (name, bytes) in files {
        let Some(number) = name
            .strip_suffix(".log")
            .and_then(|number| number.parse::<u64>().ok())
        else {
            continue;
        };
        // The logs recovery replays (LevelDB's `DBImpl::Recover`).
        if number >= live.log_number || number == live.prev_log_number {
            log_records(bytes).map_err(|error| format!("{name:?} is damaged: {error}"))?;
        }
    }
    Ok(())
}

/// What the manifest's version edits leave live.
#[derive(Debug, Default)]
struct LiveFiles {
    tables: BTreeSet<u64>,
    log_number: u64,
    prev_log_number: u64,
}

impl LiveFiles {
    /// Each record is one `VersionEdit` (LevelDB's `version_edit.cc`).
    fn from_manifest(records: &[Vec<u8>]) -> Result<Self, String> {
        let mut live = Self::default();
        let mut by_level = BTreeSet::new();
        for edit in records {
            let damaged = || "a version edit is damaged".to_string();
            let mut at = 0;
            let number = |at: &mut usize| {
                varint(edit, at)
                    .and_then(|value| u64::try_from(value).ok())
                    .ok_or_else(damaged)
            };
            let skip_slice = |at: &mut usize| {
                let length = varint(edit, at).ok_or_else(damaged)?;
                *at = at
                    .checked_add(length)
                    .filter(|&end| end <= edit.len())
                    .ok_or_else(damaged)?;
                Ok::<(), String>(())
            };
            while at < edit.len() {
                match number(&mut at)? {
                    1 => skip_slice(&mut at)?,
                    2 => live.log_number = number(&mut at)?,
                    3 | 4 => {
                        number(&mut at)?;
                    }
                    5 => {
                        number(&mut at)?;
                        skip_slice(&mut at)?;
                    }
                    6 => {
                        let level = number(&mut at)?;
                        by_level.remove(&(level, number(&mut at)?));
                    }
                    7 => {
                        let level = number(&mut at)?;
                        let file = number(&mut at)?;
                        number(&mut at)?;
                        skip_slice(&mut at)?;
                        skip_slice(&mut at)?;
                        by_level.insert((level, file));
                    }
                    9 => live.prev_log_number = number(&mut at)?,
                    tag => return Err(format!("a version edit has tag {tag}")),
                }
            }
        }
        live.tables = by_level.into_iter().map(|(_, file)| file).collect();
        Ok(live)
    }
}

/// LevelDB's stored checksum: crc32c, masked.
fn checksum_matches(data: &[u8], stored: u32) -> bool {
    crc32c::crc32c(data)
        .rotate_right(15)
        .wrapping_add(0xa282_ead8)
        == stored
}

/// A LevelDB varint at `at`, moving past it.
fn varint(bytes: &[u8], at: &mut usize) -> Option<usize> {
    let mut value: u64 = 0;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return usize::try_from(value).ok();
        }
    }
    None
}

/// The records of a log (a write-ahead log or a manifest), each checked:
/// 32 KiB blocks of `crc (4) | length (2) | type (1) | data`, the crc over
/// type and data, a record split across blocks as first, middle and last
/// fragments. A block's tail too short for a header is zeros, and a zeroed
/// header is where writing stopped: everything after it must be zeros too.
fn log_records(bytes: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    const BLOCK: usize = 32 * 1024;
    const HEADER: usize = 7;
    let mut records = Vec::new();
    let mut partial: Option<Vec<u8>> = None;
    'blocks: for (index, block) in bytes.chunks(BLOCK).enumerate() {
        let mut at = 0;
        while at < block.len() {
            let offset = index * BLOCK + at;
            if block.len() - at < HEADER {
                if block[at..].iter().any(|&byte| byte != 0) {
                    return Err(format!("the padding at byte {offset} is not zeros"));
                }
                break;
            }
            let header = &block[at..at + HEADER];
            if header.iter().all(|&byte| byte == 0) {
                if bytes[offset..].iter().any(|&byte| byte != 0) {
                    return Err(format!(
                        "an empty record at byte {offset} has data after it"
                    ));
                }
                break 'blocks;
            }
            let length = usize::from(u16::from_le_bytes([header[4], header[5]]));
            let end = at + HEADER + length;
            let stored = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
            if end > block.len() || !checksum_matches(&block[at + 6..end], stored) {
                return Err(format!("a record at byte {offset} fails its checksum"));
            }
            let data = &block[at + HEADER..end];
            let out_of_order = || format!("a record at byte {offset} is out of order");
            match header[6] {
                1 if partial.is_none() => records.push(data.to_vec()),
                2 if partial.is_none() => partial = Some(data.to_vec()),
                3 => partial
                    .as_mut()
                    .ok_or_else(out_of_order)?
                    .extend_from_slice(data),
                4 => {
                    let mut record = partial.take().ok_or_else(out_of_order)?;
                    record.extend_from_slice(data);
                    records.push(record);
                }
                1 | 2 => return Err(out_of_order()),
                kind => return Err(format!("a record at byte {offset} has type {kind}")),
            }
            at = end;
        }
    }
    if partial.is_some() {
        return Err("its last record is cut short".to_string());
    }
    Ok(records)
}

/// A table block at `offset`, `size` long: its checksum (over the block and
/// its compression byte) checked, its contents uncompressed.
fn table_block(table: &[u8], offset: usize, size: usize) -> Result<Vec<u8>, String> {
    let end = offset
        .checked_add(size)
        .filter(|end| end.checked_add(5).is_some_and(|tail| tail <= table.len()))
        .ok_or_else(|| format!("a block at byte {offset} runs past the end"))?;
    let stored = u32::from_le_bytes([
        table[end + 1],
        table[end + 2],
        table[end + 3],
        table[end + 4],
    ]);
    if !checksum_matches(&table[offset..=end], stored) {
        return Err(format!("the block at byte {offset} fails its checksum"));
    }
    match table[end] {
        0 => Ok(table[offset..end].to_vec()),
        1 => snap::raw::Decoder::new()
            .decompress_vec(&table[offset..end])
            .map_err(|error| format!("the block at byte {offset} won't uncompress: {error}")),
        other => Err(format!(
            "the block at byte {offset} has compression {other}"
        )),
    }
}

/// Every block of a table has its checksum: the footer's metaindex and
/// index blocks, and each data block the index names.
fn check_table(table: &[u8]) -> Result<(), String> {
    const FOOTER: usize = 48;
    const MAGIC: u64 = 0xdb47_7524_8b80_fb57;
    let Some(footer_at) = table.len().checked_sub(FOOTER) else {
        return Err("it is shorter than a table's footer".to_string());
    };
    let footer = &table[footer_at..];
    if footer[40..] != MAGIC.to_le_bytes() {
        return Err("it has no table footer".to_string());
    }
    let mut at = 0;
    let mut handle = || varint(footer, &mut at).ok_or("its footer is damaged");
    let (meta_offset, meta_size) = (handle()?, handle()?);
    let (index_offset, index_size) = (handle()?, handle()?);
    table_block(table, meta_offset, meta_size)?;
    let index = table_block(table, index_offset, index_size)?;
    let damaged = || "its index is damaged".to_string();
    let restarts = index
        .len()
        .checked_sub(4)
        .map(|at| u32::from_le_bytes([index[at], index[at + 1], index[at + 2], index[at + 3]]))
        .ok_or_else(damaged)?;
    let entries_end = usize::try_from(restarts)
        .ok()
        .and_then(|restarts| restarts.checked_mul(4))
        .and_then(|restarts| index.len().checked_sub(4 + restarts))
        .ok_or_else(damaged)?;
    let mut at = 0;
    while at < entries_end {
        let _shared = varint(&index, &mut at).ok_or_else(damaged)?;
        let unshared = varint(&index, &mut at).ok_or_else(damaged)?;
        let value_len = varint(&index, &mut at).ok_or_else(damaged)?;
        let value_at = at.checked_add(unshared).ok_or_else(damaged)?;
        at = value_at
            .checked_add(value_len)
            .filter(|&end| end <= entries_end)
            .ok_or_else(damaged)?;
        let mut cursor = value_at;
        let offset = varint(&index, &mut cursor).ok_or_else(damaged)?;
        let size = varint(&index, &mut cursor).ok_or_else(damaged)?;
        table_block(table, offset, size)?;
    }
    Ok(())
}

/// The migration's batches, and the keys it leaves in `localStorage`.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MigrationPlan {
    pub batches: Vec<BTreeMap<String, Value>>,
    /// Each key left where it is, with why.
    pub skipped: Vec<(String, String)>,
}

impl MigrationPlan {
    /// Every key copied: the last batch marks the migration done.
    pub fn complete(&self) -> bool {
        self.skipped.is_empty()
    }

    /// `migrateLocalStorage`'s sends: each batch `ifAbsent`, the last one
    /// marked when complete, an empty one sent only to carry the mark.
    pub fn sends(&self, writer: &str) -> Vec<UiSettingsSetParams> {
        let last = self.batches.len().saturating_sub(1);
        self.batches
            .iter()
            .enumerate()
            .filter_map(|(index, put)| {
                let mark = self.complete() && index == last;
                (mark || !put.is_empty()).then(|| UiSettingsSetParams {
                    put: put.clone(),
                    if_absent: true,
                    local_storage_migrated: mark,
                    writer: Some(writer.to_string()),
                    ..UiSettingsSetParams::default()
                })
            })
            .collect()
    }
}

/// `localStorageMigrationBatches`: `storage`'s keys the store lacks
/// (`held` says which it holds or has pending), in batches the engine
/// accepts.
pub fn plan_migration(storage: &LocalStorage, held: impl Fn(&str) -> bool) -> MigrationPlan {
    let mut plan = MigrationPlan::default();
    for key in &storage.unreadable {
        plan.skipped.push((
            key.clone(),
            "its value is not text Chromium stores".to_string(),
        ));
    }
    let mut batch = BTreeMap::new();
    let mut batch_bytes = 0;
    for (key, text) in &storage.entries {
        if held(key) {
            continue;
        }
        let value = Value::String(text.clone());
        if let Some(reason) = settings::write_refusal(key, Some(&value)) {
            plan.skipped.push((key.clone(), reason));
            continue;
        }
        let bytes = serde_json::to_string(&value).map_or(0, |json| json.len());
        if batch.len() >= BATCH_MAX_KEYS || batch_bytes + bytes > BATCH_MAX_BYTES {
            plan.batches.push(std::mem::take(&mut batch));
            batch_bytes = 0;
        }
        batch.insert(key.clone(), value);
        batch_bytes += bytes;
    }
    plan.batches.push(batch);
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latin1(text: &str) -> Vec<u8> {
        std::iter::once(1)
            .chain(text.chars().map(|c| u8::try_from(u32::from(c)).unwrap()))
            .collect()
    }

    fn utf16(text: &str) -> Vec<u8> {
        std::iter::once(0)
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect()
    }

    /// A `localStorage` folder as Chromium leaves it, written with
    /// rusty-leveldb into its in-memory env and then onto disk.
    fn chromium_folder(dir: &Path, entries: &[(&[u8], Vec<u8>)]) {
        let env: Rc<Box<dyn Env>> = Rc::new(Box::new(MemEnv::new()));
        let root = Path::new("/written");
        {
            let options = Options {
                env: Rc::clone(&env),
                ..Options::default()
            };
            let mut db = DB::open(root, options).unwrap();
            db.put(b"VERSION", b"1").unwrap();
            db.put(b"META:file://", b"\x08\x01").unwrap();
            for (key, value) in entries {
                db.put(key, value).unwrap();
            }
            db.flush().unwrap();
        }
        std::fs::create_dir_all(dir).unwrap();
        for name in env.children(root).unwrap() {
            let mut bytes = Vec::new();
            let mut file = env.open_sequential_file(&root.join(&name)).unwrap();
            std::io::Read::read_to_end(&mut file, &mut bytes).unwrap();
            std::fs::write(dir.join(name.file_name().unwrap()), bytes).unwrap();
        }
    }

    fn file_key(name: &str, encode: fn(&str) -> Vec<u8>) -> Vec<u8> {
        [FILE_ORIGIN_PREFIX, &encode(name)].concat()
    }

    #[test]
    fn chromium_strings_decode_in_both_formats() {
        assert_eq!(decode_chromium_string(&latin1("light")).unwrap(), "light");
        assert_eq!(decode_chromium_string(&latin1("café")).unwrap(), "café");
        assert_eq!(
            decode_chromium_string(&utf16("Stream 🎬 night")).unwrap(),
            "Stream 🎬 night"
        );
        assert_eq!(decode_chromium_string(&[]), None);
        assert_eq!(decode_chromium_string(&[2, b'x']), None);
        assert_eq!(decode_chromium_string(&[0, 0x41]), None, "half a unit");
        assert_eq!(decode_chromium_string(&[0, 0x00, 0xd8]), None, "odd length");
        assert_eq!(
            decode_chromium_string(&[0, 0x3d, 0xd8, 0x41, 0x00]),
            None,
            "a lone surrogate"
        );
    }

    #[test]
    fn the_folder_reads_videorc_keys_of_the_file_origin_and_stays_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("leveldb");
        let scenes = r#"{"version":2,"scenes":[{"id":"s1","name":"Stream 🎬 night"}]}"#;
        chromium_folder(
            &folder,
            &[
                (&file_key("videorc.theme", latin1), latin1("light")),
                (&file_key("videorc.scenes.v2", latin1), utf16(scenes)),
                (
                    &file_key("videorc.uiSettings.journal.v1:studio:1", latin1),
                    latin1("{}"),
                ),
                (&file_key("other.key", latin1), latin1("x")),
                (&file_key("videorc.broken", latin1), vec![7, 1, 2]),
                (
                    &[
                        b"_http://localhost:5173\x00".as_slice(),
                        &latin1("videorc.theme"),
                    ]
                    .concat(),
                    latin1("dark"),
                ),
            ],
        );
        std::fs::write(folder.join("LOCK"), b"").unwrap();
        let before: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (entry.file_name(), std::fs::read(entry.path()).unwrap())
            })
            .collect();

        let storage = read_local_storage(&folder).unwrap();
        assert_eq!(
            storage.entries,
            [
                ("videorc.scenes.v2".to_string(), scenes.to_string()),
                ("videorc.theme".to_string(), "light".to_string()),
            ]
        );
        assert_eq!(storage.unreadable, ["videorc.broken"]);

        let mut after: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (entry.file_name(), std::fs::read(entry.path()).unwrap())
            })
            .collect();
        let mut before = before;
        before.sort();
        after.sort();
        assert_eq!(before, after, "the folder is only read");
    }

    /// A real Electron 0.37.1 profile's folder (fixture data only), as
    /// Chromium left it: the settings flushed into a snappy-compressed
    /// level-0 table, a throwaway `fixture.pad` key in the table and its
    /// deletion in the newer log, and a scene named with an emoji, so the
    /// scene library is stored as UTF-16.
    #[test]
    fn a_real_compacted_chromium_folder_reads_as_electron_left_it() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/electron-0371-local-storage");
        let files = ["CURRENT", "MANIFEST-000001", "000004.log", "000005.ldb"];
        let read_all = || -> Vec<Vec<u8>> {
            files
                .iter()
                .map(|name| std::fs::read(folder.join(name)).unwrap())
                .collect()
        };
        let before = read_all();
        let table = &before[3];
        assert_eq!(
            table[table.len() - 8..],
            0xdb4775248b80fb57_u64.to_le_bytes(),
            "a LevelDB table"
        );

        let storage = read_local_storage(&folder).unwrap();
        let keys: Vec<_> = storage
            .entries
            .iter()
            .map(|(key, _)| key.as_str())
            .collect();
        assert_eq!(
            keys,
            [
                "videorc.backgroundAssets",
                "videorc.captureConfig",
                "videorc.firstRun",
                "videorc.scene-window-apps.v1",
                "videorc.scenes.v2",
                "videorc.settings",
                "videorc.theme",
                "videorc.whatsNewLastSeenVersion",
                "videorc.working-scene.v1",
            ],
            "the padding's deletion in the log wins over the table"
        );
        assert!(storage.unreadable.is_empty());
        let value = |key: &str| {
            storage
                .entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.as_str())
                .unwrap()
        };
        assert_eq!(value("videorc.theme"), "light");
        let library: Value = serde_json::from_str(value("videorc.scenes.v2")).unwrap();
        let names: Vec<_> = library["scenes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|scene| scene["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "Screen + camera",
                "Screen only",
                "Camera only",
                "Side by side",
                "Crossover scene 🎬"
            ]
        );

        let plan = plan_migration(&storage, |_| false);
        assert!(plan.complete());
        assert_eq!(plan.batches.len(), 1);
        assert_eq!(plan.batches[0].len(), 9);

        assert_eq!(before, read_all(), "the folder is only read");
        assert_eq!(
            std::fs::read_dir(&folder).unwrap().count(),
            files.len(),
            "nothing is added (no LOCK, no LOG)"
        );
    }

    /// The `videorc.*` keys rusty-leveldb reads from `dir` on its own,
    /// with no checks: what a damaged folder would migrate as without them.
    fn unchecked_keys(dir: &Path) -> Vec<String> {
        let env: Rc<Box<dyn Env>> = Rc::new(Box::new(MemEnv::new()));
        let root = Path::new("/unchecked");
        for (name, bytes) in read_folder(dir).unwrap() {
            let mut file = env.open_writable_file(&root.join(name)).unwrap();
            file.write_all(&bytes).unwrap();
        }
        let options = Options {
            env,
            create_if_missing: false,
            ..Options::default()
        };
        let mut db = DB::open(root, options).unwrap();
        let mut iter = db.new_iter().unwrap();
        let mut keys = Vec::new();
        while iter.advance() {
            let (key, _) = iter.current().unwrap();
            if let Some(name) = key
                .strip_prefix(FILE_ORIGIN_PREFIX)
                .and_then(decode_chromium_string)
                .filter(|name| name.starts_with(LOCAL_STORAGE_PREFIX))
            {
                keys.push(name);
            }
        }
        keys
    }

    fn flip(dir: &Path, file: &str, at: usize) {
        let path = dir.join(file);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[at] ^= 0x20;
        std::fs::write(&path, bytes).unwrap();
    }

    /// rusty-leveldb skips a table block that fails its checksum, and stops
    /// its log and manifest recovery quietly at a bad record: each would
    /// read as a complete `localStorage` with keys missing, so the read
    /// refuses them, and a missing table.
    #[test]
    fn a_damaged_or_incomplete_folder_is_an_error_never_a_shorter_read() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/electron-0371-local-storage");
        let copy = |damage: &dyn Fn(&Path)| {
            let dir = tempfile::tempdir().unwrap();
            for entry in std::fs::read_dir(&fixture).unwrap() {
                let entry = entry.unwrap();
                std::fs::copy(entry.path(), dir.path().join(entry.file_name())).unwrap();
            }
            damage(dir.path());
            dir
        };
        assert!(
            read_local_storage(copy(&|_| {}).path()).is_ok(),
            "an intact copy reads"
        );

        let table =
            read_local_storage(copy(&|dir| flip(dir, "000005.ldb", 200)).path()).unwrap_err();
        assert!(
            table.contains("000005.ldb") && table.contains("checksum"),
            "{table}"
        );
        let log = read_local_storage(copy(&|dir| flip(dir, "000004.log", 30)).path()).unwrap_err();
        assert!(
            log.contains("000004.log") && log.contains("checksum"),
            "{log}"
        );
        let missing = read_local_storage(
            copy(&|dir| std::fs::remove_file(dir.join("000005.ldb")).unwrap()).path(),
        )
        .unwrap_err();
        assert!(missing.contains("table 000005 is missing"), "{missing}");

        // The manifest's second edit (bytes 41 to 124) adds the table:
        // rusty-leveldb alone recovers the first edit only and reads none
        // of the settings.
        let manifest = copy(&|dir| flip(dir, "MANIFEST-000001", 100));
        assert!(
            unchecked_keys(manifest.path()).is_empty(),
            "the premise: an unchecked read is empty"
        );
        let error = read_local_storage(manifest.path()).unwrap_err();
        assert!(
            error.contains("MANIFEST-000001") && error.contains("checksum"),
            "{error}"
        );
        let current = read_local_storage(
            copy(&|dir| std::fs::write(dir.join("CURRENT"), b"MANI").unwrap()).path(),
        )
        .unwrap_err();
        assert!(current.contains("CURRENT"), "{current}");
    }

    /// Opening a folder with four level-0 tables after its log is
    /// recovered compacts them, and rusty-leveldb's compaction skips a
    /// block that fails its checksum and writes a valid table without it.
    /// Each live table is checked before the open, so a damaged one fails.
    #[test]
    fn a_damaged_table_the_open_would_compact_away_is_an_error() {
        let key = |name: &str| [FILE_ORIGIN_PREFIX, &latin1(name)].concat();
        let env: Rc<Box<dyn Env>> = Rc::new(Box::new(MemEnv::new()));
        let root = Path::new("/written");
        {
            // Small memtables: each round flushes a table that overlaps
            // the last, so they stack up on level 0. The padding sorts
            // after the settings, so they share the table's first block.
            let options = Options {
                env: Rc::clone(&env),
                write_buffer_size: 64 * 1024,
                ..Options::default()
            };
            let mut db = DB::open(root, options).unwrap();
            for round in 0..5 {
                db.put(&key("videorc.a"), &latin1("a")).unwrap();
                db.put(&key(&format!("videorc.round{round}")), &latin1("r"))
                    .unwrap();
                db.put(&key("videorc.z"), &latin1("z")).unwrap();
                db.put(&key("zz.pad"), &latin1(&"p".repeat(70_000)))
                    .unwrap();
                db.put(&key("zz.next"), &latin1("n")).unwrap();
            }
            db.close().unwrap();
        }
        {
            // More than the reader's 4 MiB memtable left in the log: its
            // recovery writes level-0 tables, then compacts on open.
            let options = Options {
                env: Rc::clone(&env),
                write_buffer_size: 64 * 1024 * 1024,
                ..Options::default()
            };
            let mut db = DB::open(root, options).unwrap();
            for n in 0..72 {
                db.put(&key(&format!("zz.log{n:02}")), &latin1(&"q".repeat(65_536)))
                    .unwrap();
            }
            db.close().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let mut tables = Vec::new();
        for name in env.children(root).unwrap() {
            let name = name.file_name().unwrap().to_string_lossy().into_owned();
            if name == "LOCK" || name.starts_with("LOG") {
                continue;
            }
            let mut bytes = Vec::new();
            let mut file = env.open_sequential_file(&root.join(&name)).unwrap();
            std::io::Read::read_to_end(&mut file, &mut bytes).unwrap();
            std::fs::write(dir.path().join(&name), bytes).unwrap();
            if name.ends_with(".ldb") {
                tables.push(name);
            }
        }
        let intact = read_local_storage(dir.path()).unwrap();
        assert_eq!(intact.entries.len(), 7, "a, z and five rounds");

        // The premise: opening an intact copy compacts written tables away.
        let copy: Rc<Box<dyn Env>> = Rc::new(Box::new(MemEnv::new()));
        let opened = Path::new("/opened");
        for (name, bytes) in read_folder(dir.path()).unwrap() {
            let mut file = copy.open_writable_file(&opened.join(name)).unwrap();
            file.write_all(&bytes).unwrap();
        }
        let options = Options {
            env: Rc::clone(&copy),
            create_if_missing: false,
            ..Options::default()
        };
        drop(DB::open(opened, options).unwrap());
        let left: Vec<_> = copy
            .children(opened)
            .unwrap()
            .iter()
            .map(|name| name.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        let compacted = tables
            .iter()
            .find(|table| !left.contains(table))
            .expect("the open compacts a written table away");

        flip(dir.path(), compacted, 10);
        assert!(
            unchecked_keys(dir.path()).len() < 7,
            "the premise: unchecked, the damaged block's keys are dropped"
        );
        let error = read_local_storage(dir.path()).unwrap_err();
        assert!(
            error.contains(compacted.as_str()) && error.contains("checksum"),
            "{error}"
        );
    }

    #[test]
    fn a_log_is_its_records_then_zeros_only() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/electron-0371-local-storage/000004.log");
        let record = std::fs::read(fixture).unwrap();
        let count = log_records(&record).unwrap().len();
        let padded = [record.as_slice(), &[0; 100]].concat();
        assert_eq!(log_records(&padded).unwrap().len(), count, "zeros after it");
        // A zeroed header where LevelDB's reader stops quietly, with a
        // record after it.
        let hidden = [&[0; 7], record.as_slice()].concat();
        let error = log_records(&hidden).unwrap_err();
        assert!(error.contains("byte 0 has data after it"), "{error}");
        let mut torn = record.clone();
        torn.truncate(record.len() - 1);
        assert!(log_records(&torn).is_err(), "a torn last record");
    }

    #[test]
    fn a_table_block_past_the_end_is_an_error_not_an_overflow() {
        let table = [0_u8; 64];
        assert!(table_block(&table, 0, usize::MAX - 2).is_err());
        assert!(table_block(&table, usize::MAX, 1).is_err());
        assert!(table_block(&table, 60, 0).is_err());
    }

    #[test]
    fn a_folder_that_is_not_leveldb_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_local_storage(&dir.path().join("missing")).is_err());
        std::fs::write(dir.path().join("CURRENT"), b"MANIFEST-000009\n").unwrap();
        assert!(read_local_storage(dir.path()).is_err(), "no manifest");
    }

    #[test]
    fn the_plan_mirrors_the_renderers_batches() {
        let storage = LocalStorage {
            entries: vec![
                ("videorc.held".into(), "kept".into()),
                ("videorc.theme".into(), "light".into()),
                ("videorc.scenes.v2".into(), "{}".into()),
            ],
            unreadable: Vec::new(),
        };
        let plan = plan_migration(&storage, |key| key == "videorc.held");
        assert!(plan.complete());
        assert_eq!(plan.batches.len(), 1);
        assert_eq!(
            plan.batches[0].keys().collect::<Vec<_>>(),
            ["videorc.scenes.v2", "videorc.theme"]
        );
        let sends = plan.sends("studio:1");
        assert_eq!(sends.len(), 1);
        assert!(sends[0].if_absent && sends[0].local_storage_migrated);
        assert_eq!(sends[0].writer.as_deref(), Some("studio:1"));

        // Nothing to copy: one empty batch, sent only for its mark.
        let nothing = plan_migration(&LocalStorage::default(), |_| false);
        let sends = nothing.sends("w");
        assert_eq!(sends.len(), 1);
        assert!(sends[0].put.is_empty() && sends[0].local_storage_migrated);
    }

    #[test]
    fn batches_split_at_the_engines_limits() {
        let storage = LocalStorage {
            entries: (0..BATCH_MAX_KEYS + 3)
                .map(|n| (format!("videorc.k{n:04}"), "v".to_string()))
                .collect(),
            unreadable: Vec::new(),
        };
        let plan = plan_migration(&storage, |_| false);
        assert_eq!(
            plan.batches.iter().map(BTreeMap::len).collect::<Vec<_>>(),
            [BATCH_MAX_KEYS, 3]
        );
        let sends = plan.sends("w");
        assert!(!sends[0].local_storage_migrated && sends[1].local_storage_migrated);

        // Two values that fit alone but not together: two batches.
        let big = "x".repeat(7 * 1024 * 1024);
        let storage = LocalStorage {
            entries: vec![("videorc.a".into(), big.clone()), ("videorc.b".into(), big)],
            unreadable: Vec::new(),
        };
        let plan = plan_migration(&storage, |_| false);
        assert_eq!(plan.batches.len(), 2);
    }

    #[test]
    fn a_key_past_the_limits_or_unreadable_keeps_the_migration_open() {
        let storage = LocalStorage {
            entries: vec![
                ("videorc.theme".into(), "light".into()),
                ("videorc.huge".into(), "x".repeat(settings::VALUE_MAX_BYTES)),
            ],
            unreadable: vec!["videorc.broken".into()],
        };
        let plan = plan_migration(&storage, |_| false);
        assert!(!plan.complete());
        assert_eq!(
            plan.skipped
                .iter()
                .map(|(key, _)| key.as_str())
                .collect::<Vec<_>>(),
            ["videorc.broken", "videorc.huge"]
        );
        let sends = plan.sends("w");
        assert_eq!(sends.len(), 1, "what fits is still copied");
        assert!(sends[0].put.contains_key("videorc.theme"));
        assert!(!sends[0].local_storage_migrated, "never marked done");
    }

    /// Plan 262 C8: the synthetic 0.37.1-alpha.1 (`3aeaf6516`, pre-S1.4)
    /// Linux crossover fixture generated under
    /// `scripts/fixtures/gpui-linux-crossover-0371/`. Exercises realistic
    /// renderer keys across both an uncompressed `.ldb` SSTable and a newer
    /// `.log` WAL (value update + deletion tombstone + UTF-16LE emoji scene
    /// name + non-ASCII Latin-1), plus ignored journal/non-videorc/other-
    /// origin entries.
    #[test]
    fn synthetic_0371_alpha_1_crossover_fixture_imports_cleanly_and_read_only() {
        let fixture_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/fixtures/gpui-linux-crossover-0371");
        let folder = fixture_root.join("leveldb");
        let spec: Value = serde_json::from_str(
            &std::fs::read_to_string(fixture_root.join("profile.json")).unwrap(),
        )
        .unwrap();

        let mut expected = BTreeMap::<String, String>::new();
        for (key, value) in spec["tableEntries"].as_object().unwrap() {
            expected.insert(key.clone(), value.as_str().unwrap().to_string());
        }
        for (key, value) in spec["walPutEntries"].as_object().unwrap() {
            expected.insert(key.clone(), value.as_str().unwrap().to_string());
        }
        for key in spec["walDeleteKeys"].as_array().unwrap() {
            expected.remove(key.as_str().unwrap());
        }

        let files = ["000004.ldb", "000005.log", "CURRENT", "MANIFEST-000001"];
        let read_all = || -> Vec<Vec<u8>> {
            files
                .iter()
                .map(|name| std::fs::read(folder.join(name)).unwrap())
                .collect()
        };
        let before = read_all();

        let storage = read_local_storage(&folder).unwrap();
        assert!(
            storage.unreadable.is_empty(),
            "no unreadable entries: {:?}",
            storage.unreadable
        );
        let actual: BTreeMap<String, String> = storage.entries.iter().cloned().collect();
        assert_eq!(
            actual, expected,
            "every 0.37.1-alpha.1 key arrives verbatim; WAL overrides SSTable and deletes win; journals and other origins stay out"
        );
        assert_eq!(
            actual.get("videorc.theme").map(String::as_str),
            Some("light")
        );
        assert_eq!(
            actual
                .get("videorc.whatsNewLastSeenVersion")
                .map(String::as_str),
            Some("0.37.1-alpha.1")
        );
        assert!(
            actual["videorc.buddyPetReviewMarks"].contains("café"),
            "non-ASCII Latin-1 preserved"
        );
        assert!(
            actual["videorc.scenes.v2"].contains("Unmigrated 0.37.1 🎬"),
            "UTF-16LE emoji scene name preserved"
        );
        assert!(!actual.contains_key("videorc.deletedPad"));
        assert!(!actual.contains_key("other.ignored"));
        assert!(!actual.contains_key("videorc.uiSettings.journal.v1:studio:1"));

        let plan = plan_migration(&storage, |_| false);
        assert!(plan.complete());
        assert_eq!(plan.batches.len(), 1);
        assert_eq!(plan.batches[0].len(), expected.len());
        let sends = plan.sends("studio:c8");
        assert_eq!(sends.len(), 1);
        assert!(sends[0].if_absent && sends[0].local_storage_migrated);

        assert_eq!(before, read_all(), "the fixture folder is only read");
        assert_eq!(
            std::fs::read_dir(&folder).unwrap().count(),
            files.len(),
            "nothing is added to the fixture folder"
        );

        // Damaged copies of the synthetic fixture fail closed instead of reading short.
        for (file, offset) in [("000004.ldb", 100), ("000005.log", 40)] {
            let dir = tempfile::tempdir().unwrap();
            for name in files {
                std::fs::copy(folder.join(name), dir.path().join(name)).unwrap();
            }
            flip(dir.path(), file, offset);
            let error = read_local_storage(dir.path()).unwrap_err();
            assert!(
                error.contains(file) && error.contains("checksum"),
                "{file}: {error}"
            );
        }
    }
}
