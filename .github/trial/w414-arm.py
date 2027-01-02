#!/usr/bin/env python3
"""Trial only, never merged: test switches read from /tmp/videorc-trial-w414.

nostill    no still picture is taken, as before #3514
restart    the in-place switch is refused, so the capture starts anew
slowlist   macOS's window list answers 5 s late
oldfilter  the stream keeps the window before (a fault the judge must see)
"""
import sys

def edit(path, pairs):
    text = open(path).read()
    for old, new in pairs:
        assert text.count(old) == 1, (path, text.count(old), old[:80])
        text = text.replace(old, new)
    open(path, "w").write(text)

edit("crates/videorc-backend/src/preview_screen.rs", [
    ("""    pub(super) fn takes_still_pictures() -> bool {
""", """    pub(super) fn takes_still_pictures() -> bool {
        if w414_trial("nostill") {
            return false;
        }
"""),
    ("""    fn swap_stream(
        session: &mut ScreenSession,
        request: &ScreenSwapRequest,
        shared: &Arc<StdMutex<PreviewScreenShared>>,
    ) -> Result<ScreenSwapOutcome, String> {
""", """    fn w414_trial(name: &str) -> bool {
        std::fs::read_to_string("/tmp/videorc-trial-w414")
            .is_ok_and(|text| text.split(',').any(|part| part.trim() == name))
    }

    fn swap_stream(
        session: &mut ScreenSession,
        request: &ScreenSwapRequest,
        shared: &Arc<StdMutex<PreviewScreenShared>>,
    ) -> Result<ScreenSwapOutcome, String> {
        if w414_trial("restart") {
            return Err("trial: no in-place change".to_string());
        }
"""),
    ("""        // Where the previous target is now, not where it was when it was
        // switched to: it may have moved to the next one's place since.
""", """        if w414_trial("oldfilter") {
            selected.filter = session._filter.clone();
        }
        // Where the previous target is now, not where it was when it was
        // switched to: it may have moved to the next one's place since.
"""),
    ("""                let _ = tx.send(result);
            },
        );

        unsafe {
            match query {""", """                let tx = tx.clone();
                let wait = if w414_trial("slowlist") { 5_000 } else { 0 };
                // Beside macOS's own queue, which must stay free for the stop.
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(wait));
                    let _ = tx.send(result);
                });
            },
        );

        unsafe {
            match query {"""),
])
if "--app" in sys.argv:
    edit("crates/videorc-app-core/src/smoke/studio.rs", [(
        """    async fn select_screen(&self, params: Map<String, Value>) -> Result<Value, String> {
""", """    async fn select_screen(&self, params: Map<String, Value>) -> Result<Value, String> {
        if params.get("off").and_then(Value::as_bool) == Some(true) {
            self.studio
                .select_source_device(SourceKind::Capture, None)
                .await?;
            return Ok(json!({ "off": true }));
        }
""")])
