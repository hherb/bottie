//! Test-only fault injection for backup, restore and recovery steps that are hard to make fail portably from inside
//! `backup_to` or `restore_from` (#281).
//!
//! Production builds compile [`injected`] to `false`. Tests arm faults with [`with_faults`]; the faults are
//! thread-local, so tests running in parallel never see each other's faults.

/// A backup, restore or recovery step a test can force to fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) enum Fault {
    /// Copying the chosen backup into the staging folder (`RestoreStaging::copy_and_update`), as on a full disk (#325).
    CopyBackup,
    /// Writing the files a backup carries into the staging folder (`write_unpacked_file`), as on a full disk (#325).
    UnpackFiles,
    /// Reading the files a backup carries out of Bottie's own copy of it (`extract_portable_payload`), as when that
    /// copy went bad on disk after the backup itself passed its checks (#325).
    ReadStagedCopy,
    /// Opening the connection that a restore writes the live database through (`open_for_restore`). Only that
    /// connection syncs each commit, so a restore that this fault does not stop writes through another one (#327).
    OpenForRestore,
    /// A restore's check of its updated copy of the backup, before it unpacks it (`restore_through_staging`).
    CheckStagedCopy,
    /// SQLite's restore of the staged backup into the live database (`restore_through_staging`).
    LiveRestore,
    /// Copying the pre-restore safety copy back after a failed restore (`roll_back_live_database`).
    LiveRollback,
    /// Opening the newly installed database at the end of a corrupt-store recovery.
    RecoveryInitialize,
    /// Renaming a replacement database into the live path, in a recovery (`recover_through_replacement`) or a
    /// staged migration (`replace_database`).
    InstallReplacement,
    /// Renaming the backup's attachments into the live folder, in a restore or a recovery.
    InstallAttachments,
    /// The same for the backup's generated images, which are installed after the attachments.
    InstallGeneratedAssets,
    /// Moving a store's WAL aside with it in a staged migration (`replace_database`), or an earlier backup's WAL
    /// before a new backup takes its place (`install_backup`).
    MoveAside,
    /// Moving the damaged files back from the damaged-data folder (`rollback_preserved_bundle`), the
    /// previous files after a failed restore (`rollback_attachment_install`), or a WAL after a failed install in a
    /// staged migration (`replace_database`) or a backup (`install_backup`), or one that a backup left aside
    /// (`settle_sidecars_left_aside`).
    PutBack,
    /// A checked removal (`remove_file_checked`, `remove_dir_checked`) reporting that its target stayed, as when
    /// a failed recovery cannot remove what it installed. The removal itself still runs.
    RemoveChecked,
    /// Panics while a restore's copy of an older backup is being updated, right after that update wrote its
    /// promotion marker, standing in for a killed process (`RestoreStaging::copy_and_update`, #321).
    KillStagingMigration,
    /// Panics once an earlier backup's sidecars are moved aside and before the new backup takes its place, standing
    /// in for a killed process (`install_backup`, #333).
    KillBackupInstall,
    /// Panics right after SQLite's restore changed the live database, standing in for a process killed mid-restore
    /// (#283). Only meaningful without the command layer's unwind guard, as in the storage tests.
    KillAfterLiveRestore,
    /// Writing the recovery marker (`write_recovery_marker`).
    WriteMarker,
    /// Removing the recovery marker (`remove_recovery_marker`), as when antivirus holds the file open (#286).
    RemoveMarker,
    /// Atomically replacing the recovery marker's contents (`replace_marker`, so every marker write), as when the
    /// folder turned read-only (#286).
    ReplaceMarker,
    /// Overwriting the recovery marker in place, the last way to mark it settled (#286).
    OverwriteMarker,
}

#[cfg(test)]
thread_local! {
    static ARMED: std::cell::RefCell<Vec<Fault>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Whether a test armed `fault` on this thread; always `false` outside tests.
#[cfg_attr(not(test), allow(unused_variables))]
pub(super) fn injected(fault: Fault) -> bool {
    #[cfg(test)]
    return ARMED.with(|armed| armed.borrow().contains(&fault));
    #[cfg(not(test))]
    false
}

/// Runs a file operation, unless a test armed `fault`: then it fails without running.
pub(super) fn unless_injected(
    fault: Fault,
    operation: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    if injected(fault) {
        return Err(std::io::Error::other("injected failure"));
    }
    operation()
}

/// Runs `body` with `faults` armed on this thread, then disarms them, also when `body` panics.
#[cfg(test)]
pub(super) fn with_faults<T>(faults: &[Fault], body: impl FnOnce() -> T) -> T {
    /// Disarms on drop, so a panicking test leaves no fault armed for the next test on this thread.
    struct Disarm;
    impl Drop for Disarm {
        fn drop(&mut self) {
            ARMED.with(|armed| armed.borrow_mut().clear());
        }
    }
    ARMED.with(|armed| armed.borrow_mut().extend_from_slice(faults));
    let _disarm = Disarm;
    body()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panicking_body_leaves_no_fault_armed() {
        let panicked =
            std::panic::catch_unwind(|| with_faults(&[Fault::WriteMarker], || panic!("body")));

        assert!(panicked.is_err());
        assert!(!injected(Fault::WriteMarker));
    }
}
