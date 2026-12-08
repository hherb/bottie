//! Test-only fault injection for restore and recovery steps that are hard to make fail portably from inside
//! `restore_from` (#281).
//!
//! Production builds compile [`injected`] to `false`. Tests arm faults with [`with_faults`]; the faults are
//! thread-local, so tests running in parallel never see each other's faults.

/// A restore or recovery step a test can force to fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) enum Fault {
    /// SQLite's restore of the staged backup into the live database (`restore_through_staging`).
    LiveRestore,
    /// Copying the pre-restore safety copy back after a failed restore (`roll_back_live_database`).
    LiveRollback,
    /// Opening the newly installed database at the end of a corrupt-store recovery.
    RecoveryInitialize,
    /// Renaming a recovery's replacement database into the live path (`recover_through_replacement`).
    InstallReplacement,
    /// Moving the damaged files back from the damaged-data folder (`rollback_preserved_bundle`).
    PutBack,
    /// A checked removal (`remove_file_checked`, `remove_dir_checked`) reporting that its target stayed, as when
    /// a failed recovery cannot remove what it installed. The removal itself still runs.
    RemoveChecked,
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

/// Runs `body` with `faults` armed on this thread, then disarms them.
#[cfg(test)]
pub(super) fn with_faults<T>(faults: &[Fault], body: impl FnOnce() -> T) -> T {
    ARMED.with(|armed| armed.borrow_mut().extend_from_slice(faults));
    let result = body();
    ARMED.with(|armed| armed.borrow_mut().clear());
    result
}
