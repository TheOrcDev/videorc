//! Takes the shipped readers out of the backend's source, so this tool
//! measures the code the app runs and can never drift from a copy. The build
//! fails when the source no longer has the shape it expects.

use std::{env, fs, path::Path};

/// A top-level item: from `start` to the first line that is only `}`.
fn item<'a>(source: &'a str, start: &str) -> &'a str {
    let from = source
        .find(start)
        .unwrap_or_else(|| panic!("no {start:?} in the backend any more"));
    let len = source[from..].find("\n}\n").expect("the item's end") + 3;
    &source[from..from + len]
}

/// A top-level item that is one line.
fn line<'a>(source: &'a str, start: &str) -> &'a str {
    let from = source
        .find(start)
        .unwrap_or_else(|| panic!("no {start:?} in the backend any more"));
    source[from..].split_inclusive('\n').next().expect("a line")
}

/// The body of `mod platform { … }` behind `cfg`, without its tests.
fn platform(source: &str, cfg: &str) -> String {
    let start = format!("{cfg}\nmod platform {{\n");
    let whole = item(source, &start);
    let body = &whole[start.len()..whole.len() - 3];
    let tests = body
        .find("    #[cfg(test)]\n    mod tests {")
        .expect("the platform's tests");
    body[..tests].to_string()
}

fn main() {
    let backend = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/videorc-backend");
    let read = |file: &str| {
        let path = backend.join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        fs::read_to_string(&path)
            .unwrap_or_else(|why| panic!("{}: {why}", path.display()))
            .replace("\r\n", "\n")
    };
    let reader = read("src/say_point_ocr.rs");
    let frames = read("src/screen_frames.rs");
    let words = read("src/say_point_match.rs");
    let page = backend
        .join("assets/point-warm-up.png")
        .canonicalize()
        .expect("the warm-up page");

    let mac = platform(&reader, "#[cfg(target_os = \"macos\")]")
        // Built only for the backend's own tests; this tool measures it too.
        .replace(
            "    #[cfg(test)]\n    const LEVEL_ACCURATE",
            "    const LEVEL_ACCURATE",
        )
        .replace(
            "        #[cfg(test)]\n        fn accurate()",
            "        pub(super) fn accurate()",
        );
    assert!(
        mac.contains("pub(super) fn accurate()"),
        "the accurate reader moved"
    );
    let windows = platform(&reader, "#[cfg(target_os = \"windows\")]");
    // Windows warms its reader on a page of words from the reader's file.
    let warm_up = item(&reader, "fn warm_up_page(").replace(
        "include_bytes!(\"../assets/point-warm-up.png\")",
        &format!("include_bytes!(r\"{}\")", page.display()),
    );
    let picture = [
        item(&frames, "pub(crate) struct BgraImage {"),
        item(&frames, "pub(crate) fn fitted_size("),
        item(&frames, "pub(crate) fn downscale_bgra("),
    ]
    .join("\n");
    let boxes = [
        "#[derive(Debug, Clone, Copy, PartialEq)]\n",
        item(&words, "pub struct FracRect {"),
        "#[derive(Debug, Clone)]\n",
        item(&words, "pub struct OcrWord {"),
        "#[derive(Debug, Clone)]\n",
        item(&words, "pub struct OcrLine {"),
        // The Mac reader holds each line's text in a string that wipes itself.
        item(&words, "pub(crate) fn wipe_string("),
        line(&words, "pub(crate) struct WipedString("),
        item(&words, "impl std::ops::Deref for WipedString {"),
        item(&words, "impl Drop for WipedString {"),
    ]
    .concat();

    let out = env::var("OUT_DIR").expect("OUT_DIR");
    for (name, text) in [
        ("macos.rs", mac),
        ("windows.rs", windows),
        ("warm_up.rs", warm_up),
        ("picture.rs", picture),
        ("boxes.rs", boxes),
    ] {
        fs::write(Path::new(&out).join(name), text).expect("write");
    }
}
