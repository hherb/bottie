//! The failure log: one timestamped `step: cause` line for each failed step of opening, updating,
//! restoring or cleaning up the store, on stderr and in `storage-failures.log` (#316).

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
};

/// Name of the failure log, kept beside the store in Bottie's data folder.
const FAILURE_LOG_FILE: &str = "storage-failures.log";
/// Largest failure log kept. A failed start adds a few lines of about 100 bytes each.
const FAILURE_LOG_MAX_BYTES: u64 = 64 * 1_024;

/// The file `log_step` appends to, named once by `log_failures_beside`.
static FAILURE_LOG: OnceLock<PathBuf> = OnceLock::new();
/// Timestamped lines the failure log has not taken yet.
static UNWRITTEN: Mutex<String> = Mutex::new(String::new());

#[cfg(test)]
thread_local! {
    /// Every "step: cause" `log_step` logged on this test's thread, so tests can pin them.
    pub(in crate::storage) static LOGGED_STEPS: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Logs one failed step of opening, updating, restoring or cleaning up the store, as "step: cause".
///
/// The user only ever sees a generic message, so this line is what tells a full disk from a
/// damaged file. It goes to stderr and, once `log_failures_beside` has named it, to the failure
/// log: a release build started from the Finder or the Start menu shows no stderr (#316).
/// Neither part may contain a path or a user's data.
pub(in crate::storage) fn log_step(step: &str, cause: impl std::fmt::Display) {
    let line = format!("{step}: {cause}");
    if FAILURE_LOG.get().is_some() {
        let written_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        unwritten_lines().push_str(&format!("{written_at} {line}\n"));
        retry_unwritten_lines();
    }
    // Not `eprintln!`: it panics when stderr is a closed pipe or a file on a full disk, and a log
    // line must never stop a start.
    let _ = writeln!(std::io::stderr(), "[bottie] conversation store: {line}");
    #[cfg(test)]
    LOGGED_STEPS.with_borrow_mut(|steps| steps.push(line));
}

/// Logs a failed file operation of `step` with its path-free cause; returns whether it failed.
pub(in crate::storage) fn log_failed(
    step: &str,
    operation: &str,
    result: std::io::Result<()>,
) -> bool {
    result
        .inspect_err(|error| log_step(step, format!("{operation}: {}", error.kind())))
        .is_err()
}

/// Writes the lines the failure log could not take yet. On a full disk the line that says so
/// cannot be written until the failed copy of the store is removed, so clean-up calls this again.
pub(in crate::storage) fn retry_unwritten_lines() {
    if let Some(path) = FAILURE_LOG.get() {
        append_lines(path, &mut unwritten_lines());
    }
}

fn unwritten_lines() -> MutexGuard<'static, String> {
    UNWRITTEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps every later `log_step` line in `storage-failures.log` beside the store at `store`.
/// Call it once, before the store is opened; only the first call names the file.
pub(in crate::storage) fn log_failures_beside(store: &Path) {
    let _ = FAILURE_LOG.set(store.with_file_name(FAILURE_LOG_FILE));
}

/// Appends `lines` to the failure log and empties it; a failed write leaves them for a retry.
fn append_lines(path: &Path, lines: &mut String) {
    if lines.is_empty() {
        return;
    }
    // shortcut: a log past the size limit starts over and loses its older lines; rotate into a
    // second file if that history is ever needed.
    if fs::metadata(path).is_ok_and(|metadata| metadata.len() > FAILURE_LOG_MAX_BYTES) {
        let _ = File::create(path);
    }
    // One write for whole lines, so another Bottie process cannot land in the middle of one.
    let written = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| file.write_all(lines.as_bytes()));
    if written.is_ok() {
        lines.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::StorageError;

    #[test]
    fn the_failure_log_appends_and_starts_over_when_too_large() {
        let directory = std::env::temp_dir().join(format!("bottie-log-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).expect("test directory should create");
        let log = directory.join(FAILURE_LOG_FILE);
        let append = |line: &str| append_lines(&log, &mut line.to_owned());

        append("safety copy: disk is full\n");
        append("store check: quick_check found damage\n");
        assert_eq!(
            fs::read_to_string(&log).expect("log should read"),
            "safety copy: disk is full\nstore check: quick_check found damage\n"
        );

        fs::write(&log, vec![b'x'; FAILURE_LOG_MAX_BYTES as usize + 1]).expect("log should grow");
        append("after the limit\n");
        assert_eq!(
            fs::read_to_string(&log).expect("log should read"),
            "after the limit\n"
        );
    }

    #[test]
    fn lines_the_failure_log_cannot_take_are_kept_for_the_next_write() {
        let directory = std::env::temp_dir().join(format!("bottie-log-{}", uuid::Uuid::new_v4()));
        let log = directory.join(FAILURE_LOG_FILE);
        let mut lines = String::from("schema 28 SQL: disk is full\n");

        append_lines(&log, &mut lines);
        assert_eq!(lines, "schema 28 SQL: disk is full\n");

        fs::create_dir_all(&directory).expect("test directory should create");
        append_lines(&log, &mut lines);
        assert!(lines.is_empty());
        assert_eq!(
            fs::read_to_string(&log).expect("log should read"),
            "schema 28 SQL: disk is full\n"
        );
    }

    #[test]
    fn a_logged_step_reaches_the_named_failure_log() {
        // Nothing else names the file in a test process (`initialize_for_app` skips it), so this
        // call always does. Other tests' lines land in the same file, hence `contains` below.
        let directory = std::env::temp_dir().join(format!("bottie-log-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).expect("test directory should create");
        log_failures_beside(&directory.join("bottie.sqlite3"));
        let log = FAILURE_LOG.get().expect("a failure log should be named");
        assert!(log.ends_with(FAILURE_LOG_FILE));
        let probe = format!("wiring probe {}", uuid::Uuid::new_v4());

        let error = StorageError::migration_step(&probe, "cause");

        assert_eq!(error.code, "migration_failed");
        let text = fs::read_to_string(log).expect("log should read");
        let line = text
            .lines()
            .find(|line| line.ends_with(&format!(" {probe}: cause")))
            .expect("the step should be logged on its own line");
        // An RFC 3339 UTC time, a space, then the line: "2026-12-21T09:30:00Z step: cause".
        assert_eq!(&line[19..21], "Z ", "{line}");
        assert_eq!(&line[21..], format!("{probe}: cause"));
    }
}
