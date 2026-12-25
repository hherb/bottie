//! The copies guided recovery can restore: managed automatic snapshots, and an unfinished restore's safety copy.

use std::{path::PathBuf, sync::atomic::Ordering};

use super::STEP;
use crate::storage::{
    ConversationStore, StorageError,
    automatic_backup::{
        ManagedBackupListing, automatic_backup_directory, backup_folder_warning, managed_backups,
    },
    backup::check_restore_source,
    error::log_step,
    recovery_marker::usable_marked_safety_copy,
};

impl ConversationStore {
    /// The newest verified recovery point and its creation time. Logs why each unusable one was passed over: without
    /// that, a recovery that finds none, or that uses an older one, leaves no trace of the reason (#326).
    pub(crate) fn latest_recovery_point(&self) -> Result<(i64, PathBuf), StorageError> {
        if !self.recovery_required.load(Ordering::Acquire) {
            return Err(StorageError::invalid(
                "Automatic recovery is available only when local data needs recovery.",
            ));
        }
        self.recovery_points(|reason| log_step(STEP, reason))
            .into_iter()
            .next()
            .ok_or_else(|| {
                // With nothing passed over either, the log would not show that a recovery was tried at all.
                log_step(STEP, "no usable recovery point was found");
                StorageError::no_automatic_backup()
            })
    }

    /// Finds valid recovery points newest-first while ignoring malformed or corrupt lookalikes: the managed
    /// automatic snapshots, plus the safety copy of a restore that did not finish, which the marker names (#283).
    ///
    /// `passed_over` gets the path-free reason for each one left out. Status queries run often, so they ignore it.
    pub(super) fn recovery_points(&self, passed_over: impl Fn(String)) -> Vec<(i64, PathBuf)> {
        // An unusable copy is also reported through `interrupted_restore_copy_warning` (#287).
        let interrupted_restore = usable_marked_safety_copy(&self.path).unwrap_or_else(|reason| {
            passed_over(reason);
            None
        });
        // An unreadable folder counts as no snapshots (startup reports it, #228); it must not hide the marked copy.
        let automatic = automatic_backup_directory(&self.path)
            .and_then(|directory| managed_backups(&directory))
            .map(|listing| usable_snapshots(listing, &passed_over))
            .unwrap_or_else(|error| {
                passed_over(format!(
                    "automatic backups not listed: {}",
                    error.log_text()
                ));
                Vec::new()
            });
        let mut backups = interrupted_restore
            .into_iter()
            .chain(automatic)
            .collect::<Vec<_>>();
        backups.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| right.1.cmp(&left.1)));
        backups
    }
}

/// The snapshots in `listing` that pass their check. `passed_over` gets the reason for each one that does not, and
/// for the snapshots the listing itself may have missed: a newer one can be among them.
fn usable_snapshots(
    listing: ManagedBackupListing,
    passed_over: &impl Fn(String),
) -> Vec<(i64, PathBuf)> {
    if let Some(missed) = backup_folder_warning(listing.unreadable, listing.incomplete) {
        passed_over(format!("automatic backups not all listed: {missed}"));
    }
    listing
        .backups
        .into_iter()
        .filter(|backup| {
            check_restore_source(&backup.path)
                .map_err(|failed| {
                    passed_over(format!(
                        "automatic backup of {} not used: {failed}",
                        backup.timestamp_ms
                    ));
                })
                .is_ok()
        })
        .map(|backup| (backup.timestamp_ms, backup.path))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// The reasons `usable_snapshots` gives for a listing that saw no snapshot.
    fn passed_over(unreadable: usize, incomplete: bool) -> Vec<String> {
        let reasons = RefCell::new(Vec::new());
        let listing = ManagedBackupListing {
            backups: Vec::new(),
            unreadable,
            incomplete,
        };
        assert!(usable_snapshots(listing, &|reason| reasons.borrow_mut().push(reason)).is_empty());
        reasons.into_inner()
    }

    /// A folder cannot be made to fail part-way portably, so this starts from the listing. Without the reason, a
    /// recovery that used an older snapshot, or found none, would leave no trace of the newer one (#326).
    #[test]
    fn a_listing_that_missed_entries_is_passed_over_with_a_reason() {
        assert_eq!(passed_over(0, false), Vec::<String>::new());
        for missed in [passed_over(2, false), passed_over(0, true)] {
            let [reason] = missed.as_slice() else {
                panic!("{missed:?}");
            };
            assert!(
                reason.starts_with("automatic backups not all listed: "),
                "{reason}"
            );
        }
    }
}
