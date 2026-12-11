//! #2939: a page that locks "while you record or stream" reads
//! `SessionView::is_session_active` (Electron's `isSessionActive`) or
//! `owns_transport` (`sessionOwnsTransport`), never `phase.is_active()`:
//! the Clips ring runs at launch with an active phase, and a page that
//! counts it is locked while nothing records. Only the captions feed,
//! which follows the capture itself (`captionsCaptureActive`), reads it.

use std::path::Path;

/// Files allowed to read `session.phase.is_active()`, and how often.
const ALLOWED: &[(&str, usize)] = &[
    // Captions follow the capture, the ring included (`captionsCaptureActive`).
    ("screens/captions/burn.rs", 1),
    ("screens/captions/feed.rs", 2),
    // #2938 already keeps the Takeovers lock off the ring there (`&& !replay_only`).
    ("screens/images_sounds/images.rs", 1),
];

/// How often `text` reads `session.phase.is_active()`. rustfmt wraps a long
/// chain one call a line, so the count ignores whitespace.
fn ring_reads(text: &str) -> usize {
    let flat: String = text.split_whitespace().collect();
    flat.matches("session.phase.is_active()").count()
}

fn visit(dir: &Path, root: &Path, found: &mut Vec<(String, usize)>) {
    for entry in std::fs::read_dir(dir).expect("read the source directory") {
        let path = entry.expect("read a source entry").path();
        if path.is_dir() {
            visit(&path, root, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let text = std::fs::read_to_string(&path).expect("read a source file");
            let count = ring_reads(&text);
            if count > 0 {
                let relative = path.strip_prefix(root).expect("under src");
                let name = relative.to_string_lossy().replace('\\', "/");
                found.push((name, count));
            }
        }
    }
}

#[test]
fn only_the_captions_feed_counts_the_clips_ring_as_a_session() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    visit(&root, &root, &mut found);
    // This file names the call it guards.
    found.retain(|(name, _)| name != "screens/session_lock_guard.rs");
    found.sort();
    let mut allowed: Vec<(String, usize)> = ALLOWED
        .iter()
        .map(|(name, count)| ((*name).to_string(), *count))
        .collect();
    allowed.sort();
    assert_eq!(
        found, allowed,
        "a page reads `session.phase.is_active()`, which counts the Clips ring: \
         use `session.is_session_active()` or `session.owns_transport()`"
    );
}

#[test]
fn a_chain_wrapped_over_lines_is_counted_too() {
    let wrapped = "snapshot\n    .session\n    .phase\n    .is_active()\n    .then_some(1)";
    assert_eq!(ring_reads(wrapped), 1);
    let twice = "a.session.phase.is_active() || b.session . phase.is_active()";
    assert_eq!(ring_reads(twice), 2);
    assert_eq!(ring_reads("snapshot.session.is_session_active()"), 0);
}
