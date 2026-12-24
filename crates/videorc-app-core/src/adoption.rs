//! S4.M1 (plan 260 D4, owner R5): a crash of this app never ends a live
//! session. When the app dies with a recording or a stream running, its
//! backend holds the session (`videorc-backend`'s `supervisor_watch`) and
//! writes where it listens to the rendezvous file the app named
//! ([`rendezvous_path`], in the app's data folder beside the database,
//! owner-only). The next app of this profile looks there before it reaps the
//! ledger's leftovers: a backend that the ledger recorded, that still
//! carries its recorded identity, and that agrees to the adoption (it does
//! only while a session runs) becomes this app's backend, session and all.
//! Anything else is reaped as before.
//!
//! The file holds the main-process credential. It is read only from this
//! profile's own data folder, never logged, and trusted only for a pid the
//! ledger itself recorded with an identity that still matches.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use videorc_protocol::backend_proof;

use crate::ledger::{OwnedProcessRecord, ProbeResult, ProcessIdentity};
use crate::log::Logger;
use crate::process::{BackendBootstrap, BackendProcess};

/// The file's name in the app's data folder.
pub const RENDEZVOUS_FILE: &str = "backend-rendezvous.json";
/// The version the backend writes; any other is ignored.
pub const RENDEZVOUS_VERSION: u32 = 1;
/// The most a rendezvous file may hold (it is about 1 KiB).
pub const RENDEZVOUS_MAX_BYTES: u64 = 64 * 1024;
/// The adoption handshake's budget (connect, then the one request).
const ADOPT_TIMEOUT: Duration = Duration::from_secs(3);

pub fn rendezvous_path(data_dir: &Path) -> PathBuf {
    data_dir.join(RENDEZVOUS_FILE)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rendezvous {
    version: u32,
    bootstrap: Value,
}

/// Why a rendezvous is not adopted (each is logged, none is an error).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skip {
    Unreadable(String),
    OtherVersion(u32),
    /// The pid is not a backend this profile's ledger recorded (with an
    /// identity): never trusted, never signalled from here.
    NotInLedger(u32),
    /// The pid is gone, or now belongs to another process.
    Gone(u32),
    /// Its identity can't be read: not adopted (the reap decides).
    Unprobeable(u32),
}

impl std::fmt::Display for Skip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Skip::Unreadable(error) => write!(f, "the rendezvous could not be read ({error})"),
            Skip::OtherVersion(version) => {
                write!(
                    f,
                    "the rendezvous is version {version}, not {RENDEZVOUS_VERSION}"
                )
            }
            Skip::NotInLedger(pid) => {
                write!(
                    f,
                    "pid {pid} is not a backend this profile's ledger recorded"
                )
            }
            Skip::Gone(pid) => write!(f, "backend pid {pid} is gone"),
            Skip::Unprobeable(pid) => write!(f, "backend pid {pid}'s identity can't be read"),
        }
    }
}

/// A backend worth asking: the rendezvous names a pid the ledger recorded,
/// and that pid still carries the recorded identity. Pure but for `probe`.
pub fn candidate(
    text: &str,
    records: &[OwnedProcessRecord],
    probe: impl Fn(u32) -> ProbeResult,
) -> Result<(BackendBootstrap, ProcessIdentity), Skip> {
    let rendezvous: Rendezvous =
        serde_json::from_str(text).map_err(|error| Skip::Unreadable(error.to_string()))?;
    if rendezvous.version != RENDEZVOUS_VERSION {
        return Err(Skip::OtherVersion(rendezvous.version));
    }
    let bootstrap = BackendBootstrap::parse(&rendezvous.bootstrap)
        .map_err(|error| Skip::Unreadable(format!("{error:#}")))?;
    let pid = bootstrap.pid;
    let Some(recorded) = records
        .iter()
        .find(|record| record.pid == pid)
        .and_then(|record| record.identity.clone())
    else {
        return Err(Skip::NotInLedger(pid));
    };
    match probe(pid) {
        ProbeResult::Live(identity) if identity.is_same_process(&recorded) => {
            Ok((bootstrap, recorded))
        }
        ProbeResult::Live(_) | ProbeResult::Dead => Err(Skip::Gone(pid)),
        ProbeResult::Unprobeable => Err(Skip::Unprobeable(pid)),
    }
}

/// One adoption attempt (S4.M1 follow-up: token-free, the answer proved).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
    /// A proved answer from the backend the rendezvous named.
    Verified { adopted: bool },
    /// No proved answer; the reason starts with its name (`adopt-unreachable`,
    /// `adopt-refused`, `adopt-malformed`, `adopt-wrong-backend`,
    /// `adopt-forged`).
    Unverified(String),
}

/// What follows an attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Adopt,
    /// The startup reap stops it, as before.
    Reap,
    Retry(Duration),
}

/// Attempts before giving up on an answer that never comes proved.
pub const ADOPT_ATTEMPTS: usize = 3;

/// After `attempt` (1-based): a proved verdict is final; an unproved one is
/// retried (a lost answer must not end a session the backend kept for us),
/// with a short backoff, until the attempts run out. Pure.
pub fn next_step(outcome: &Attempt, attempt: usize) -> Next {
    match outcome {
        Attempt::Verified { adopted: true } => Next::Adopt,
        Attempt::Verified { adopted: false } => Next::Reap,
        Attempt::Unverified(_) if attempt < ADOPT_ATTEMPTS => {
            Next::Retry(Duration::from_millis(250 << (attempt - 1)))
        }
        Attempt::Unverified(_) => Next::Reap,
    }
}

/// Checks the backend's answer against the identity the rendezvous named.
/// Pure.
pub fn check_adopt_answer(
    admin_token: &str,
    challenge: &str,
    adopter_pid: u32,
    backend: (u32, Option<u64>),
    status: u16,
    body: &str,
) -> Attempt {
    // 503: the backend can't read this adopter's identity right now; a
    // retry may succeed (an unproved answer is never final).
    if status == 503 {
        return Attempt::Unverified("adopt-transient: HTTP 503".to_string());
    }
    if status != 200 {
        return Attempt::Unverified(format!("adopt-refused: HTTP {status}"));
    }
    let Ok(answer) = serde_json::from_str::<Value>(body) else {
        return Attempt::Unverified("adopt-malformed: not JSON".to_string());
    };
    let adopted = answer.get("adopted").and_then(Value::as_bool);
    let pid = answer
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok());
    let start = answer.get("start").and_then(Value::as_u64);
    let proof = answer.get("answer").and_then(Value::as_str);
    let (Some(adopted), Some(pid), Some(proof)) = (adopted, pid, proof) else {
        return Attempt::Unverified("adopt-malformed: missing fields".to_string());
    };
    if (pid, start) != backend {
        return Attempt::Unverified(format!(
            "adopt-wrong-backend: answered for pid {pid} (start {start:?})"
        ));
    }
    if !backend_proof::verify_adopt_answer(
        admin_token,
        challenge,
        adopter_pid,
        adopted,
        pid,
        start,
        proof,
    ) {
        return Attempt::Unverified(
            "adopt-forged: the answer does not prove the token".to_string(),
        );
    }
    Attempt::Verified { adopted }
}

/// One token-free adoption request: a fresh challenge and a proof of the
/// admin token, never the token itself.
pub async fn attempt_adopt(
    host: &str,
    port: u16,
    admin_token: &str,
    backend: (u32, Option<u64>),
    adopter_pid: u32,
) -> Attempt {
    let challenge = crate::peer_proof::challenge();
    let proof = backend_proof::adopt_request_proof(admin_token, &challenge, adopter_pid);
    let path = format!(
        "{}?pid={adopter_pid}&challenge={challenge}&proof={proof}",
        backend_proof::ADOPT_PATH
    );
    match tokio::time::timeout(
        ADOPT_TIMEOUT,
        crate::peer_proof::request(host, port, "POST", &path),
    )
    .await
    {
        Ok(Ok((status, body))) => {
            check_adopt_answer(admin_token, &challenge, adopter_pid, backend, status, &body)
        }
        Ok(Err(error)) => Attempt::Unverified(format!("adopt-unreachable: {error}")),
        Err(_) => Attempt::Unverified(format!(
            "adopt-unreachable: no answer within {ADOPT_TIMEOUT:?}"
        )),
    }
}

/// Why a rendezvous file is not read: it must be what the backend wrote,
/// a regular file this user owns that no one else can read or write, and
/// small. Mirrors how the backend creates it (`O_EXCL|O_NOFOLLOW`, 0600).
/// Pure.
pub fn untrusted_file(
    is_file: bool,
    owner: Option<(u32, u32)>,
    mode: Option<u32>,
    len: u64,
) -> Option<String> {
    if !is_file {
        return Some("it is not a regular file".to_string());
    }
    if let Some((owner, me)) = owner
        && owner != me
    {
        return Some(format!("it belongs to uid {owner}, not this user ({me})"));
    }
    if let Some(mode) = mode
        && mode & 0o077 != 0
    {
        return Some(format!(
            "its mode {:o} lets others read or write it",
            mode & 0o777
        ));
    }
    if len > RENDEZVOUS_MAX_BYTES {
        return Some(format!("it is {len} bytes (limit {RENDEZVOUS_MAX_BYTES})"));
    }
    None
}

/// Reads the rendezvous without following a link, after checking it is the
/// backend's own owner-only file. `Ok(None)`: there is none.
pub fn read_rendezvous(path: &Path) -> std::io::Result<Option<String>> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    // Never through a link; never blocked by a planted FIFO (the open
    // returns at once and the type check below refuses it; a regular file
    // reads the same with O_NONBLOCK).
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    // Windows: open the reparse point itself, never its target (refused
    // below). The owner is not checked here: the backend creates the file
    // with a protected owner/SYSTEM DACL in the user's own profile.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    // The open handle's own metadata: no swap between the check and the read.
    let metadata = file.metadata()?;
    #[cfg(unix)]
    let (owner, mode) = {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        (Some((metadata.uid(), me)), Some(metadata.mode()))
    };
    #[cfg(not(unix))]
    let (owner, mode) = (None, None);
    #[cfg(windows)]
    let regular = {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.is_file() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    };
    #[cfg(not(windows))]
    let regular = metadata.is_file();
    if let Some(reason) = untrusted_file(regular, owner, mode, metadata.len()) {
        return Err(std::io::Error::other(format!("not trusted: {reason}")));
    }
    let mut text = String::new();
    file.take(RENDEZVOUS_MAX_BYTES + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > RENDEZVOUS_MAX_BYTES {
        return Err(std::io::Error::other("not trusted: it grew past its limit"));
    }
    Ok(Some(text))
}

/// Before the startup reap: the backend an earlier app of this profile left
/// holding a session, adopted, or `None` (then the reap runs as before).
pub async fn try_adopt(
    data_dir: &Path,
    records: &[OwnedProcessRecord],
    logger: &Logger,
) -> Option<BackendProcess> {
    let path = rendezvous_path(data_dir);
    // The file read and the identity probe (`ps` on macOS) block: off the
    // async runtime.
    let looked = {
        let path = path.clone();
        let records = records.to_vec();
        tokio::task::spawn_blocking(move || {
            read_rendezvous(&path).map(|text| {
                text.map(|text| candidate(&text, &records, crate::ledger::probe_process))
            })
        })
        .await
    };
    let found = match looked {
        Ok(Ok(Some(found))) => found,
        Ok(Ok(None)) => return None,
        Ok(Err(error)) => {
            logger.warn(format!(
                "Could not read the backend rendezvous {}: {error}",
                path.display()
            ));
            return None;
        }
        Err(error) => {
            logger.warn(format!("The rendezvous check did not finish: {error}"));
            return None;
        }
    };
    let (bootstrap, identity) = match found {
        Ok(found) => found,
        Err(skip) => {
            logger.info(format!("No backend to adopt: {skip}."));
            if matches!(skip, Skip::Gone(_) | Skip::OtherVersion(_)) {
                // A backend that was killed never removed it.
                let _ = std::fs::remove_file(&path);
            }
            return None;
        }
    };
    let pid = bootstrap.pid;
    let backend = (pid, bootstrap.start);
    let me = std::process::id();
    let mut attempt = 1;
    loop {
        let outcome = attempt_adopt(
            &bootstrap.host,
            bootstrap.port,
            &bootstrap.admin_token,
            backend,
            me,
        )
        .await;
        if let Attempt::Unverified(reason) = &outcome {
            logger.warn(format!(
                "Adoption attempt {attempt} of {ADOPT_ATTEMPTS} for backend pid {pid}: {reason}."
            ));
        }
        match next_step(&outcome, attempt) {
            Next::Adopt => {
                logger.warn(format!(
                    "Adopted backend pid {pid} on {}:{}: it kept a session running after the last Videorc quit unexpectedly.",
                    bootstrap.host, bootstrap.port
                ));
                return Some(BackendProcess::adopted(
                    bootstrap,
                    identity,
                    data_dir.to_path_buf(),
                ));
            }
            Next::Reap => {
                logger.info(format!(
                    "Backend pid {pid} is not adopted ({}); it is stopped as before.",
                    match outcome {
                        Attempt::Verified { .. } => "the backend answered a proved 'not adopted': no session runs, or it refused this adopter".to_string(),
                        Attempt::Unverified(reason) => reason,
                    }
                ));
                return None;
            }
            Next::Retry(delay) => {
                tokio::time::sleep(delay).await;
                attempt += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn identity(birth: &str) -> ProcessIdentity {
        ProcessIdentity {
            birth_token: birth.to_string(),
            executable_path: "/Applications/Videorc.app/Contents/MacOS/videorc-backend".to_string(),
        }
    }

    fn record(pid: u32, identity: Option<ProcessIdentity>) -> OwnedProcessRecord {
        OwnedProcessRecord {
            pid,
            label: "backend".to_string(),
            started_at: "2026-11-29T00:00:00.000Z".to_string(),
            identity,
        }
    }

    fn rendezvous(pid: u32, version: u32) -> String {
        json!({
            "version": version,
            "bootstrap": {
                "host": "127.0.0.1",
                "port": 47123,
                "token": "00000000-0000-4000-8000-000000000001",
                "adminToken": "00000000-0000-4000-8000-000000000002",
                "pid": pid,
                "parentPid": 1,
            },
            "writtenAt": 0,
        })
        .to_string()
    }

    #[test]
    fn a_ledger_backend_with_its_identity_is_a_candidate() {
        let (bootstrap, found) = candidate(
            &rendezvous(4242, 1),
            &[record(4242, Some(identity("a")))],
            |_| ProbeResult::Live(identity("a")),
        )
        .expect("a candidate");
        assert_eq!(bootstrap.pid, 4242);
        assert_eq!(bootstrap.port, 47123);
        assert_eq!(found, identity("a"));
    }

    /// An engine an earlier version left running, whose path PowerShell wrote
    /// into the ledger as the app was started: through a junction, in another
    /// letter case. Anything else that differs is another process.
    #[cfg(windows)]
    #[test]
    fn an_engine_recorded_under_another_spelling_of_its_path_is_a_candidate() {
        let at = |birth: &str, path: &str| ProcessIdentity {
            birth_token: birth.to_string(),
            executable_path: path.to_string(),
        };
        let recorded = at("639022000000000001", r"c:\apps\videorc\VIDEORC-backend.exe");
        let found = |now: ProcessIdentity| {
            candidate(
                &rendezvous(4242, 1),
                &[record(4242, Some(recorded.clone()))],
                |_| ProbeResult::Live(now.clone()),
            )
            .is_ok()
        };
        let real = r"D:\Programs\Videorc\videorc-backend.exe";
        assert!(found(at("639022000000000001", real)));
        assert!(!found(at("639022000000000002", real)), "a reused PID");
        assert!(!found(at(
            "639022000000000001",
            r"D:\Programs\Videorc\ffmpeg.exe"
        )));
    }

    #[test]
    fn a_pid_the_ledger_never_recorded_is_never_trusted() {
        let probe = |_| ProbeResult::Live(identity("a"));
        assert_eq!(
            candidate(
                &rendezvous(4242, 1),
                &[record(9, Some(identity("a")))],
                probe
            ),
            Err(Skip::NotInLedger(4242))
        );
        // A record without an identity can't be checked either.
        assert_eq!(
            candidate(&rendezvous(4242, 1), &[record(4242, None)], probe),
            Err(Skip::NotInLedger(4242))
        );
    }

    #[test]
    fn a_dead_or_reused_pid_is_gone() {
        let records = [record(4242, Some(identity("a")))];
        assert_eq!(
            candidate(&rendezvous(4242, 1), &records, |_| ProbeResult::Dead),
            Err(Skip::Gone(4242))
        );
        assert_eq!(
            candidate(&rendezvous(4242, 1), &records, |_| ProbeResult::Live(
                identity("b")
            )),
            Err(Skip::Gone(4242)),
            "the pid now belongs to another process"
        );
        assert_eq!(
            candidate(&rendezvous(4242, 1), &records, |_| ProbeResult::Unprobeable),
            Err(Skip::Unprobeable(4242))
        );
    }

    #[test]
    fn a_file_left_from_before_a_reboot_is_ignored() {
        // After a reboot the pid may be alive again as anything else, even
        // another backend: its start time (the identity) differs.
        let records = [record(4242, Some(identity("Sat Nov 28 10:00:00 2026")))];
        assert_eq!(
            candidate(&rendezvous(4242, 1), &records, |_| {
                ProbeResult::Live(identity("Sun Nov 29 09:00:00 2026"))
            }),
            Err(Skip::Gone(4242))
        );
    }

    #[test]
    fn another_version_or_a_torn_file_is_skipped() {
        let records = [record(4242, Some(identity("a")))];
        let live = |_| ProbeResult::Live(identity("a"));
        assert_eq!(
            candidate(&rendezvous(4242, 2), &records, live),
            Err(Skip::OtherVersion(2))
        );
        assert!(matches!(
            candidate("{\"version\":1,", &records, live),
            Err(Skip::Unreadable(_))
        ));
    }

    const ADMIN: &str = "22222222-2222-4222-8222-222222222222";
    const C: &str = "0123456789abcdef0123456789abcdef";

    fn answer_body(adopted: bool, pid: u32, start: Option<u64>, answer: &str) -> String {
        json!({ "adopted": adopted, "sessionRunning": adopted, "pid": pid, "start": start, "answer": answer })
            .to_string()
    }

    #[test]
    fn only_a_proved_answer_from_the_named_backend_counts() {
        let backend = (4242, Some(7));
        let real = backend_proof::adopt_answer(ADMIN, C, 900, true, 4242, Some(7));
        assert_eq!(
            check_adopt_answer(
                ADMIN,
                C,
                900,
                backend,
                200,
                &answer_body(true, 4242, Some(7), &real)
            ),
            Attempt::Verified { adopted: true }
        );
        let name = |attempt: Attempt| match attempt {
            Attempt::Unverified(reason) => reason.split(':').next().unwrap().to_string(),
            Attempt::Verified { .. } => "verified".to_string(),
        };
        // A forged "adopted" (a squatter can't compute it).
        assert_eq!(
            name(check_adopt_answer(
                ADMIN,
                C,
                900,
                backend,
                200,
                &answer_body(true, 4242, Some(7), &"00".repeat(32))
            )),
            "adopt-forged"
        );
        // A real "not adopted" relabelled as "adopted".
        let refused = backend_proof::adopt_answer(ADMIN, C, 900, false, 4242, Some(7));
        assert_eq!(
            name(check_adopt_answer(
                ADMIN,
                C,
                900,
                backend,
                200,
                &answer_body(true, 4242, Some(7), &refused)
            )),
            "adopt-forged"
        );
        // Another backend's identity, a refusal, garbage.
        assert_eq!(
            name(check_adopt_answer(
                ADMIN,
                C,
                900,
                backend,
                200,
                &answer_body(true, 4243, Some(7), &real)
            )),
            "adopt-wrong-backend"
        );
        assert_eq!(
            name(check_adopt_answer(ADMIN, C, 900, backend, 409, "")),
            "adopt-refused"
        );
        // A transient refusal is retried, never final.
        let transient = check_adopt_answer(ADMIN, C, 900, backend, 503, "");
        assert_eq!(name(transient.clone()), "adopt-transient");
        assert_eq!(
            next_step(&transient, 1),
            Next::Retry(Duration::from_millis(250))
        );
        assert_eq!(
            name(check_adopt_answer(ADMIN, C, 900, backend, 200, "{")),
            "adopt-malformed"
        );
    }

    #[test]
    fn a_lost_answer_is_retried_a_bounded_number_of_times() {
        let lost = Attempt::Unverified("adopt-unreachable: reset".to_string());
        assert_eq!(next_step(&lost, 1), Next::Retry(Duration::from_millis(250)));
        assert_eq!(next_step(&lost, 2), Next::Retry(Duration::from_millis(500)));
        assert_eq!(next_step(&lost, ADOPT_ATTEMPTS), Next::Reap);
        // A proved verdict is final at once.
        assert_eq!(
            next_step(&Attempt::Verified { adopted: true }, 1),
            Next::Adopt
        );
        assert_eq!(
            next_step(&Attempt::Verified { adopted: false }, 1),
            Next::Reap
        );
    }

    #[tokio::test]
    async fn a_squatter_on_the_port_gets_no_token_and_its_adopted_is_refused() {
        let (port, received) = crate::peer_proof::tests::squatter(|_| {
            answer_body(true, 4242, Some(7), &"00".repeat(32))
        })
        .await;
        let outcome = attempt_adopt("127.0.0.1", port, ADMIN, (4242, Some(7)), 900).await;
        assert!(
            matches!(&outcome, Attempt::Unverified(reason) if reason.starts_with("adopt-forged")),
            "{outcome:?}"
        );
        let received = String::from_utf8_lossy(&received.lock().unwrap()).to_string();
        assert!(received.contains("/supervisor/adopt"), "{received}");
        assert!(
            !received.contains(ADMIN),
            "the admin token reached the squatter"
        );
    }

    #[test]
    fn only_a_small_owner_only_regular_file_of_this_user_is_trusted() {
        assert_eq!(
            untrusted_file(true, Some((501, 501)), Some(0o100600), 900),
            None
        );
        assert!(untrusted_file(false, Some((501, 501)), Some(0o600), 900).is_some());
        assert!(untrusted_file(true, Some((0, 501)), Some(0o600), 900).is_some());
        assert!(untrusted_file(true, Some((501, 501)), Some(0o644), 900).is_some());
        assert!(untrusted_file(true, Some((501, 501)), Some(0o620), 900).is_some());
        assert!(untrusted_file(true, Some((501, 501)), Some(0o600), 70_000).is_some());
        // Windows: no uid or mode bits (the backend's DACL protects it).
        assert_eq!(untrusted_file(true, None, None, 900), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_rendezvous_is_read_only_when_it_is_the_backends_own_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = rendezvous_path(dir.path());
        assert_eq!(
            read_rendezvous(&path).unwrap(),
            None,
            "no file is no rendezvous"
        );
        std::fs::write(&path, rendezvous(4242, 1)).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read_rendezvous(&path).unwrap().is_some());
        // Readable by others: refused.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_rendezvous(&path).is_err());
        // A link planted in its place: never followed.
        std::fs::remove_file(&path).unwrap();
        let elsewhere = dir.path().join("elsewhere.json");
        std::fs::write(&elsewhere, rendezvous(4242, 1)).unwrap();
        std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        assert!(read_rendezvous(&path).is_err(), "a symlink was followed");
        // A FIFO planted in its place: refused at once, never waited on.
        std::fs::remove_file(&path).unwrap();
        let fifo = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let started = std::time::Instant::now();
        assert!(read_rendezvous(&path).is_err(), "a FIFO was read");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "a FIFO blocked the read"
        );
        // Oversized: refused.
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, vec![b' '; 70_000]).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read_rendezvous(&path).is_err());
    }

    #[test]
    fn the_rendezvous_lives_in_the_data_folder() {
        let dir = std::env::temp_dir().join("videorc-profile");
        assert_eq!(rendezvous_path(&dir), dir.join("backend-rendezvous.json"));
    }
}
