//! Startup corruption detection and guided restoration from verified recovery points.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use serde::Serialize;

use super::{
    ConversationStore, StorageError,
    automatic_backup::{automatic_backup_directory, managed_backups},
    backup::{
        DATABASE_SIDECAR_SUFFIXES, copy_database, remove_database_files_checked,
        remove_dir_checked, validate_restore_source,
    },
    error::{log_failed, log_step, sqlite_cause},
    fault_seam::{Fault, injected, unless_injected},
    now_ms,
    portable_backup::{extract_portable_payload, strip_portable_payload},
    recovery_marker::{
        clear_recovery_marker, recovery_marker_exists, usable_marked_safety_copy,
        write_recovery_marker,
    },
    restore_staging::RestoreStaging,
};

mod corruption;

use corruption::existing_store_is_corrupt;

const DAMAGED_STORE_DIRECTORY_PREFIX: &str = "bottie-damaged-data";
/// The step every failure of a guided recovery is logged under (#319).
const STEP: &str = "guided recovery";

/// Startup result that keeps the native app available when SQLite reports corruption.
pub(crate) struct StorageStartup {
    /// Path-backed store shared by normal commands and recovery actions.
    pub(crate) store: ConversationStore,
    /// Whether conversation access must remain paused until a verified restore completes.
    pub(crate) recovery_required: bool,
}

/// Stable local-data availability returned to the WebView without filesystem paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StorageRecoveryState {
    /// The conversation store passed startup integrity and is available normally.
    Ready,
    /// SQLite reported corruption, or a restore did not finish, and only native recovery actions are available.
    RecoveryRequired,
}

/// Path-redacted recovery guidance derived from verified app-private snapshots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageRecoveryStatus {
    /// Current conversation-store availability.
    pub(crate) state: StorageRecoveryState,
    /// Number of valid recovery points Bottie can restore without a file picker: automatic snapshots, plus the safety
    /// copy of a restore that did not finish (#283). The name predates the safety copy.
    pub(crate) automatic_backup_count: usize,
    /// Creation timestamp of the newest valid recovery point, when one exists.
    pub(crate) latest_automatic_backup_at_ms: Option<i64>,
    /// Whether an unfinished restore's safety copy was expected but cannot be offered (#287), so the newest
    /// recovery point may be older than the data that restore replaced.
    pub(crate) interrupted_restore_copy_unavailable: bool,
}

impl ConversationStore {
    /// Initializes healthy data, or returns a restricted store when SQLite identifies corruption or an earlier
    /// session left the store paused for recovery (#277).
    pub(crate) fn initialize_for_app(path: PathBuf) -> Result<StorageStartup, StorageError> {
        // Not in tests: the file is named once per process, so every test would log into one test's folder.
        #[cfg(not(test))]
        super::error::log_failures_beside(&path);
        super::memory_semantic::register_sqlite_vec()
            .map_err(StorageError::during("sqlite-vec"))?;
        super::migration_rollback::reconcile_promotion(&path)?;
        // The marker is checked first: after a failed put-back the live path may be empty, and opening it
        // normally would create a fresh empty store.
        if recovery_marker_exists(&path) || existing_store_is_corrupt(&path)? {
            let store = Self {
                path,
                recovery_required: Arc::new(AtomicBool::new(false)),
            };
            // Saves the pause, so a recovery that fails part-way still starts in recovery next launch.
            store.require_recovery();
            return Ok(StorageStartup {
                store,
                recovery_required: true,
            });
        }
        let store = Self::initialize(path)?;
        store
            .apply_conversation_retention()
            .map_err(StorageError::during("retention"))?;
        Ok(StorageStartup {
            store,
            recovery_required: false,
        })
    }

    /// Returns recovery availability and counts only recovery points that pass validation (see `recovery_points`).
    pub(crate) fn recovery_status(&self) -> Result<StorageRecoveryStatus, StorageError> {
        if !self.recovery_required.load(Ordering::Acquire) {
            return Ok(StorageRecoveryStatus {
                state: StorageRecoveryState::Ready,
                automatic_backup_count: 0,
                latest_automatic_backup_at_ms: None,
                interrupted_restore_copy_unavailable: false,
            });
        }
        let backups = self.recovery_points();
        Ok(StorageRecoveryStatus {
            state: StorageRecoveryState::RecoveryRequired,
            automatic_backup_count: backups.len(),
            latest_automatic_backup_at_ms: backups.first().map(|backup| backup.0),
            interrupted_restore_copy_unavailable: self.interrupted_restore_copy_warning().is_some(),
        })
    }

    /// Returns whether normal conversation access is currently paused for recovery.
    pub(crate) fn is_recovery_required(&self) -> bool {
        self.recovery_required.load(Ordering::Acquire)
    }

    /// Pauses normal conversation access until a restore succeeds, as a corrupt store at startup does.
    ///
    /// Use when the live store's contents are unknown: `open()` then refuses connections, so nothing
    /// (chat, background workers, automatic backups) can build on half-restored data (#274, #275).
    /// The pause is also saved as a marker file, so a relaunch keeps it (#277). Writing that file can fail;
    /// the in-memory pause holds either way, and the restore commands report the gap through `recovery_pause_saved`.
    pub(crate) fn require_recovery(&self) {
        self.recovery_required.store(true, Ordering::Release);
        let _ = write_recovery_marker(&self.path, None);
    }

    /// Why the safety copy an unfinished restore left cannot be offered for recovery, for the startup diagnostic
    /// (#287). `None` when the marker names no copy or the copy is usable.
    pub(crate) fn interrupted_restore_copy_warning(&self) -> Option<&'static str> {
        usable_marked_safety_copy(&self.path).err()
    }

    /// Whether the recovery marker exists, so the next launch starts in recovery even if the database reads as healthy.
    ///
    /// Compare it with `is_recovery_required`: a mismatch means the pause could not be saved or cleared.
    pub(crate) fn recovery_pause_saved(&self) -> bool {
        recovery_marker_exists(&self.path)
    }

    /// Returns a guard that pauses the store if the restore worker unwinds once the safety copy exists (#275).
    ///
    /// Declare it after the background-worker pause guards: it drops first, so the store is paused before
    /// they resume. Without a safety copy nothing live was changed yet, so the store stays usable.
    pub(crate) fn pause_if_unwinding<'a>(&'a self, safety_copy: &'a Path) -> PauseIfUnwinding<'a> {
        PauseIfUnwinding {
            store: self,
            safety_copy,
        }
    }

    /// Passes a restore result through, pausing the store when its rollback failed (#274), and otherwise clearing
    /// the marker the restore wrote before changing the live store (#283).
    ///
    /// A failed rollback can leave part of the backup in the live store; only the safety copy holds the pre-restore data.
    /// A marker that can be neither removed nor marked settled makes the next launch ask for recovery; the command
    /// reports that mismatch through `recovery_pause_saved`.
    pub(super) fn settle_restore_pause<T>(
        &self,
        result: Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        if matches!(&result, Err(error) if *error == StorageError::restore_rollback_failed()) {
            self.require_recovery();
        } else {
            clear_recovery_marker(&self.path);
        }
        result
    }

    /// Chooses an application-private preservation target appropriate to the store state.
    pub(crate) fn restore_preservation_path(&self) -> Result<PathBuf, StorageError> {
        if !self.recovery_required.load(Ordering::Acquire) {
            return self.pre_restore_backup_path();
        }
        let parent = self
            .path
            .parent()
            .ok_or_else(StorageError::recovery_preservation)?;
        Ok(parent.join(format!(
            "{DAMAGED_STORE_DIRECTORY_PREFIX}-{}-{}",
            now_ms().map_err(|_| StorageError::recovery_preservation())?,
            uuid::Uuid::new_v4()
        )))
    }

    /// Restores the newest verified recovery point (see `recovery_points`) and returns its native creation timestamp.
    pub(crate) fn restore_latest_automatic_backup(
        &self,
        preservation: &Path,
    ) -> Result<i64, StorageError> {
        if !self.recovery_required.load(Ordering::Acquire) {
            return Err(StorageError::invalid(
                "Automatic recovery is available only when local data needs recovery.",
            ));
        }
        let (timestamp_ms, source) = self
            .recovery_points()
            .into_iter()
            .next()
            .ok_or_else(|| StorageError::invalid("No verified backup is available."))?;
        self.recover_corrupt_store(&source, preservation)?;
        Ok(timestamp_ms)
    }

    /// Replaces a corrupt live database only after staging a migrated verified replacement.
    pub(super) fn recover_corrupt_store(
        &self,
        source: &Path,
        preservation: &Path,
    ) -> Result<(), StorageError> {
        let logged = StorageError::during(STEP);
        validate_restore_source(source).map_err(&logged)?;
        let staging = RestoreStaging::create(&self.path).map_err(&logged)?;
        let result = self
            .recover_through_replacement(source, preservation, &staging)
            .map_err(&logged);
        staging.remove(STEP);
        // Removes the folder only when nothing is preserved in it, e.g. after a clean put-back.
        let _ = fs::remove_dir(preservation);
        // Shared restore steps report a kept "pre-restore safety copy", which recovery never makes.
        result.map_err(|error| {
            if error == StorageError::restore() {
                StorageError::recovery_failed()
            } else {
                error
            }
        })
    }

    /// Builds the replacement independently, preserves the damaged bundle, and installs atomically by rename.
    fn recover_through_replacement(
        &self,
        source: &Path,
        preservation: &Path,
        restore_staging: &RestoreStaging,
    ) -> Result<(), StorageError> {
        restore_staging.copy_and_update(source)?;
        let staging = &restore_staging.database();
        let replacement = &restore_staging.replacement();
        let attachment_staging = &restore_staging.attachments();
        let generated_asset_staging = &restore_staging.generated_assets();
        let has_portable_payload =
            extract_portable_payload(staging, attachment_staging, generated_asset_staging)?;
        let has_generated_asset_payload = generated_asset_staging.exists();
        strip_portable_payload(staging)?;
        copy_database(staging, replacement).map_err(|error| {
            StorageError::restore().because(format!("replacement: {}", sqlite_cause(&error)))
        })?;
        validate_restore_source(replacement).map_err(|error| {
            StorageError::restore().because(format!("replacement: {}", error.log_text()))
        })?;

        let mut moved = preserve_database_bundle(&self.path, preservation)?;
        if has_portable_payload {
            preserve_content_root(&self.path, preservation, "attachments", &mut moved)?;
        }
        if has_generated_asset_payload {
            preserve_content_root(&self.path, preservation, "generated-assets", &mut moved)?;
        }
        // From here each cause is logged at once: undoing the step can fail for a cause of its own.
        let installed = unless_injected(Fault::InstallReplacement, || {
            fs::rename(replacement, &self.path)
        });
        if step_failed("install", installed) {
            rollback_preserved_bundle(&moved)?;
            return Err(StorageError::restore());
        }
        if has_portable_payload
            && step_failed(
                "install attachments",
                unless_injected(Fault::InstallAttachments, || {
                    fs::rename(attachment_staging, self.attachment_root())
                }),
            )
        {
            return Err(self.undo_failed_install(&moved, false, false));
        }
        if has_generated_asset_payload
            && step_failed(
                "install generated images",
                unless_injected(Fault::InstallGeneratedAssets, || {
                    fs::rename(generated_asset_staging, self.generated_asset_root())
                }),
            )
        {
            return Err(self.undo_failed_install(&moved, has_portable_payload, false));
        }
        let opened = if injected(Fault::RecoveryInitialize) {
            Err(StorageError::internal().because("injected failure"))
        } else {
            ConversationStore::initialize(self.path.clone()).map(drop)
        };
        if let Err(error) = opened {
            log_step(
                STEP,
                format!("open the installed store: {}", error.log_text()),
            );
            return Err(self.undo_failed_install(
                &moved,
                has_portable_payload,
                has_generated_asset_payload,
            ));
        }
        // A marker that cannot be removed is marked settled; one that cannot be settled either makes the next
        // launch ask for recovery again, and the restore command reports that through `recovery_pause_saved`.
        clear_recovery_marker(&self.path);
        self.recovery_required.store(false, Ordering::Release);
        Ok(())
    }

    /// Removes a failed recovery's installed database (and the content folders it installed, when flagged),
    /// then puts the damaged files back. Returns the error to report.
    ///
    /// Anything left behind is reported (#279): a leftover WAL would replay into the damaged database, and a
    /// leftover folder would mix the backup's files into the live one.
    fn undo_failed_install(
        &self,
        moved: &[(PathBuf, PathBuf)],
        installed_attachments: bool,
        installed_generated_assets: bool,
    ) -> StorageError {
        let mut removed = remove_database_files_checked(&self.path);
        if installed_attachments {
            removed = removed.and(remove_dir_checked(&self.attachment_root()));
        }
        if installed_generated_assets {
            removed = removed.and(remove_dir_checked(&self.generated_asset_root()));
        }
        let leftovers = step_failed("remove the failed install", removed);
        match rollback_preserved_bundle(moved) {
            Err(error) => error,
            Ok(()) if leftovers => StorageError::recovery_leftovers(),
            Ok(()) => StorageError::restore(),
        }
    }

    /// Finds valid recovery points newest-first while ignoring malformed or corrupt lookalikes: the managed
    /// automatic snapshots, plus the safety copy of a restore that did not finish, which the marker names (#283).
    fn recovery_points(&self) -> Vec<(i64, PathBuf)> {
        // An unusable copy is left out here and reported through `interrupted_restore_copy_warning` (#287).
        let interrupted_restore = usable_marked_safety_copy(&self.path).ok().flatten();
        // An unreadable folder counts as no snapshots (startup reports it, #228); it must not hide the marked copy.
        let automatic = automatic_backup_directory(&self.path)
            .and_then(|directory| managed_backups(&directory))
            .map(|listing| listing.backups)
            .unwrap_or_default()
            .into_iter()
            .map(|backup| (backup.timestamp_ms, backup.path))
            .filter(|(_, path)| validate_restore_source(path).is_ok());
        let mut backups = interrupted_restore
            .into_iter()
            .chain(automatic)
            .collect::<Vec<_>>();
        backups.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| right.1.cmp(&left.1)));
        backups
    }
}

/// Pauses its store when dropped during a panic after the safety copy was written; see `pause_if_unwinding`.
pub(crate) struct PauseIfUnwinding<'a> {
    store: &'a ConversationStore,
    safety_copy: &'a Path,
}

impl Drop for PauseIfUnwinding<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() && self.safety_copy.exists() {
            self.store.require_recovery();
        }
    }
}

/// Logs a failed file operation of a guided recovery with its path-free cause; returns whether it failed.
fn step_failed(operation: &str, result: std::io::Result<()>) -> bool {
    log_failed(STEP, operation, result)
}

/// Moves the damaged main database and present SQLite sidecars into one private directory.
fn preserve_database_bundle(
    live: &Path,
    preservation: &Path,
) -> Result<Vec<(PathBuf, PathBuf)>, StorageError> {
    fs::create_dir(preservation).map_err(|error| {
        StorageError::recovery_preservation()
            .because(format!("damaged-data folder: {}", error.kind()))
    })?;
    let mut moved = Vec::new();
    for source in database_bundle_paths(live) {
        if !source.exists() {
            continue;
        }
        let file_name = source
            .file_name()
            .ok_or_else(StorageError::recovery_preservation)?;
        let destination = preservation.join(file_name);
        if step_failed("move the damaged store", fs::rename(&source, &destination)) {
            rollback_preserved_bundle(&moved)?;
            let _ = fs::remove_dir(preservation);
            return Err(StorageError::recovery_preservation());
        }
        moved.push((source, destination));
    }
    // An empty bundle means an earlier failed put-back (#276) stranded it; a retry must still work.
    Ok(moved)
}

/// Restores a partially or fully preserved damaged bundle to its original filenames.
///
/// Tries every file, newest move first, and fails if any stayed in the preservation folder: the
/// live path may then be empty, which must not read as "nothing was replaced" (#276).
pub(super) fn rollback_preserved_bundle(moved: &[(PathBuf, PathBuf)]) -> Result<(), StorageError> {
    let mut all_put_back = true;
    for (source, destination) in moved.iter().rev() {
        let put_back = unless_injected(Fault::PutBack, || fs::rename(destination, source));
        all_put_back &= !step_failed("put back", put_back);
    }
    if all_put_back {
        Ok(())
    } else {
        Err(StorageError::recovery_rollback_failed())
    }
}

/// Moves one live content tree into the same damaged-data preservation directory.
fn preserve_content_root(
    live: &Path,
    preservation: &Path,
    directory_name: &str,
    moved: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), StorageError> {
    let source = live
        .parent()
        .ok_or_else(StorageError::recovery_preservation)?
        .join(directory_name);
    if !source.exists() {
        return Ok(());
    }
    let destination = preservation.join(directory_name);
    if step_failed("move the live files", fs::rename(&source, &destination)) {
        rollback_preserved_bundle(moved)?;
        let _ = fs::remove_dir(preservation);
        return Err(StorageError::recovery_preservation());
    }
    moved.push((source, destination));
    Ok(())
}

/// Resolves the exact main database plus its SQLite sidecar paths.
fn database_bundle_paths(live: &Path) -> Vec<PathBuf> {
    let mut paths = vec![live.to_path_buf()];
    for suffix in DATABASE_SIDECAR_SUFFIXES {
        let mut sidecar = live.as_os_str().to_os_string();
        sidecar.push(suffix);
        paths.push(PathBuf::from(sidecar));
    }
    paths
}
