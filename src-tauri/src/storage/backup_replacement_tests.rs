//! Saving a backup over an earlier one: SQLite would replay the earlier file's leftover WAL or rollback journal into
//! the new backup (#323), and the earlier backup needs them when the new one cannot take its place (#327), also
//! after a Bottie that was killed in between (#333).

use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{
    ConversationStore,
    backup::MANUAL_BACKUP_STAGING_PREFIX,
    database_files::with_suffix,
    earlier_backup::{EARLIER_BACKUP_PREFIX, LeftAside, settle_sidecars_left_aside},
    error::LOGGED_STEPS,
    fault_seam::{Fault, with_faults},
    restore_fault_tests::live_store_and_backup,
    tests::test_database_path,
};

/// Puts a WAL, a journal and an -shm file beside the backup at `earlier`.
fn add_sidecars(earlier: &Path) {
    for suffix in ["-wal", "-journal", "-shm"] {
        fs::write(with_suffix(earlier, suffix), suffix).expect("sidecar should be written");
    }
}

/// The contents of the WAL and the journal beside `database`.
fn sidecars(database: &Path) -> [Option<Vec<u8>>; 2] {
    ["-wal", "-journal"].map(|suffix| fs::read(with_suffix(database, suffix)).ok())
}

const KEPT: [Option<&[u8]>; 2] = [Some(b"-wal"), Some(b"-journal")];

/// The files beside `backup` whose names start with one of `prefixes`.
fn files_named(backup: &Path, prefixes: &[&str]) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> =
        fs::read_dir(backup.parent().expect("backup should have a folder"))
            .expect("folder should list")
            .map(|entry| entry.expect("entry should read").path())
            .filter(|path| {
                let name = path.file_name().expect("entry should have a name");
                prefixes
                    .iter()
                    .any(|prefix| name.to_string_lossy().starts_with(prefix))
            })
            .collect();
    found.sort();
    found
}

/// The staging and moved-aside files a backup left beside `backup`.
fn hidden_files(backup: &Path) -> Vec<PathBuf> {
    files_named(
        backup,
        &[MANUAL_BACKUP_STAGING_PREFIX, EARLIER_BACKUP_PREFIX],
    )
}

/// The sidecars a backup moved aside from `backup` and left there.
fn moved_aside(backup: &Path) -> Vec<PathBuf> {
    files_named(backup, &[EARLIER_BACKUP_PREFIX])
}

/// A copy of `backup` beside it with its length and time, as Finder makes one.
fn copy_of(backup: &Path, name: &str) -> PathBuf {
    let copy = backup.with_file_name(name);
    fs::copy(backup, &copy).expect("the backup should be copied");
    let looks = |path: &Path| {
        let metadata = fs::metadata(path).expect("the file should be examined");
        (metadata.len(), metadata.modified().expect("time"))
    };
    let file = fs::File::options().write(true).open(&copy).expect("open");
    file.set_modified(looks(backup).1)
        .expect("the copy should be dated");
    assert_eq!(looks(&copy), looks(backup), "or the copy tests nothing");
    copy
}

/// Runs a backup over `earlier` that stops once the sidecars are moved aside, as a killed Bottie would (#333).
fn kill_a_backup(live: &ConversationStore, earlier: &Path) {
    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_faults(&[Fault::KillBackupInstall], || live.backup_to(earlier))
    }));
    assert!(killed.is_err(), "the backup should stop part-way");
    assert_eq!(sidecars(earlier), [None, None]);
    assert_eq!(moved_aside(earlier).len(), 3, "the WAL, journal and -shm");
}

#[test]
fn a_new_backup_does_not_inherit_the_earlier_ones_sidecars() {
    let (live, earlier) = live_store_and_backup();
    add_sidecars(&earlier);

    live.backup_to(&earlier).expect("the backup should save");

    assert_eq!(sidecars(&earlier), [None, None]);
    assert!(!with_suffix(&earlier, "-shm").exists());
    assert_eq!(hidden_files(&earlier), Vec::<PathBuf>::new());
}

/// As when another program holds the WAL open on Windows.
#[test]
fn a_backup_that_cannot_move_a_sidecar_away_fails_and_keeps_the_earlier_one_whole() {
    let (live, earlier) = live_store_and_backup();
    add_sidecars(&earlier);
    let before = fs::read(&earlier).expect("earlier backup should read");

    let error = with_faults(&[Fault::MoveAside], || live.backup_to(&earlier))
        .expect_err("a backup beside a stale WAL must not count as saved");

    assert!(error.message.contains("moving an earlier"), "{error:?}");
    assert_eq!(
        fs::read(&earlier).expect("earlier backup should read"),
        before
    );
    assert_eq!(sidecars(&earlier).each_ref().map(Option::as_deref), KEPT);
    assert_eq!(hidden_files(&earlier), Vec::<PathBuf>::new());
}

#[test]
fn a_backup_that_cannot_take_its_place_returns_the_earlier_ones_sidecars() {
    let (live, _) = live_store_and_backup();
    let earlier = test_database_path();
    // A file cannot be renamed over a folder, which stands in for a backup that another program holds open.
    fs::create_dir(&earlier).expect("folder should be created");
    add_sidecars(&earlier);

    live.backup_to(&earlier)
        .expect_err("the backup should not take the folder's place");

    assert_eq!(sidecars(&earlier).each_ref().map(Option::as_deref), KEPT);
    assert_eq!(hidden_files(&earlier), Vec::<PathBuf>::new());
}

/// The commits in that WAL are then nowhere else, so it must stay and the message must say where it is. The WAL
/// is tried first, so the journal going back shows that one failure does not stop the others (#333).
#[test]
fn a_wal_that_cannot_be_put_back_is_kept_and_named_and_the_journal_still_goes_back() {
    let (live, _) = live_store_and_backup();
    let earlier = test_database_path();
    fs::create_dir(&earlier).expect("folder should be created");
    add_sidecars(&earlier);
    LOGGED_STEPS.take();

    let error = with_faults(&[Fault::PutBack], || live.backup_to(&earlier))
        .expect_err("the backup should not take the folder's place");

    assert_eq!(
        sidecars(&earlier).each_ref().map(Option::as_deref),
        [None, KEPT[1]]
    );
    let [kept] = hidden_files(&earlier)
        .try_into()
        .expect("only the WAL should stay aside");
    assert_eq!(fs::read(&kept).expect("the WAL should be kept"), b"-wal");
    let kept_name = kept.file_name().expect("name").to_string_lossy();
    assert!(kept_name.ends_with("-wal"));
    let where_it_is = format!(
        "is kept in the same folder as the hidden file {kept_name}, to be renamed to the backup's name followed by \
         -wal; the next backup into that folder tries again"
    );
    assert!(error.message.contains(&where_it_is), "{error:?}");
    // The log may not name a file of the user's folder.
    let logged = LOGGED_STEPS.take().join("\n") + &error.log_text();
    assert!(!logged.contains(EARLIER_BACKUP_PREFIX), "{logged}");
    assert!(error.log_text().contains("-wal"), "{error:?}");
}

/// Bottie was killed after it moved the sidecars aside and before the new backup took the earlier one's place. The
/// earlier backup is still the user's backup, so it must get them back.
#[test]
fn the_next_backup_returns_the_sidecars_a_killed_backup_left_aside() {
    let (live, earlier) = live_store_and_backup();
    add_sidecars(&earlier);
    kill_a_backup(&live, &earlier);
    LOGGED_STEPS.take();

    let left = settle_sidecars_left_aside(&earlier);

    assert_eq!(left, LeftAside::default());
    assert_eq!(sidecars(&earlier).each_ref().map(Option::as_deref), KEPT);
    assert_eq!(moved_aside(&earlier), Vec::<PathBuf>::new());
    assert!(
        !with_suffix(&earlier, "-shm").exists(),
        "SQLite rebuilds it"
    );
    let logged = LOGGED_STEPS.take();
    assert!(
        logged.contains(
            &"backup: put back an earlier -wal file that a backup left aside: done".to_owned()
        ),
        "{logged:?}"
    );
}

/// With no file of the backup's name in the folder, the backup's length and time still say which file it is, so
/// its sidecars are not removed. The user renamed it here; a folder that spells the name another way than the save
/// dialog did looks the same.
#[test]
fn sidecars_left_aside_find_their_backup_under_another_name() {
    let (live, earlier) = live_store_and_backup();
    add_sidecars(&earlier);
    kill_a_backup(&live, &earlier);
    let renamed = earlier.with_file_name("Renamed.sqlite3");
    fs::rename(&earlier, &renamed).expect("the backup should be renamed");

    let left = settle_sidecars_left_aside(&earlier);

    assert_eq!(left, LeftAside::default());
    assert_eq!(sidecars(&renamed).each_ref().map(Option::as_deref), KEPT);
    assert_eq!(moved_aside(&earlier), Vec::<PathBuf>::new());
}

/// A copy made in Finder has the length and time of its original. The name then says which of the two the sidecars
/// left.
#[test]
fn sidecars_left_aside_go_to_their_backup_and_not_to_a_copy_of_it() {
    let (live, earlier) = live_store_and_backup();
    add_sidecars(&earlier);
    // Several copies, so the order in which the folder lists them cannot make this pass by chance.
    let copies = ["a.sqlite3", "c.sqlite3", "z.sqlite3"].map(|name| copy_of(&earlier, name));
    kill_a_backup(&live, &earlier);

    let left = settle_sidecars_left_aside(&earlier);

    assert_eq!(left, LeftAside::default());
    assert_eq!(sidecars(&earlier).each_ref().map(Option::as_deref), KEPT);
    for copy in &copies {
        assert_eq!(sidecars(copy), [None, None]);
    }
}

/// SQLite would replay them into a backup they do not belong to.
#[test]
fn sidecars_left_aside_do_not_go_to_a_backup_that_took_the_earlier_ones_place_or_to_a_copy() {
    let (live, earlier) = live_store_and_backup();
    // Two backups written within one tick of the clock can have the same size and time.
    let file = fs::File::options()
        .write(true)
        .open(&earlier)
        .expect("open");
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
        .expect("the earlier backup should be dated back");
    drop(file);
    add_sidecars(&earlier);
    // A copy still looks as the earlier backup did, and is another snapshot all the same.
    let copy = copy_of(&earlier, "copy.sqlite3");
    kill_a_backup(&live, &earlier);
    live.backup_to(&earlier).expect("the backup should save");

    let left = settle_sidecars_left_aside(&earlier);

    assert_eq!(left, LeftAside::default());
    assert_eq!(sidecars(&earlier), [None, None]);
    assert_eq!(sidecars(&copy), [None, None]);
    assert_eq!(moved_aside(&earlier), Vec::<PathBuf>::new());
}

/// Something opened the earlier backup after the kill and left a WAL of its own: that one stays.
#[test]
fn a_sidecar_left_aside_never_replaces_one_that_is_there() {
    let (live, earlier) = live_store_and_backup();
    add_sidecars(&earlier);
    kill_a_backup(&live, &earlier);
    fs::write(with_suffix(&earlier, "-wal"), b"newer").expect("WAL should be written");

    let left = settle_sidecars_left_aside(&earlier);

    assert_eq!(left, LeftAside::default());
    assert_eq!(
        sidecars(&earlier).each_ref().map(Option::as_deref),
        [Some(b"newer".as_slice()), KEPT[1]]
    );
    assert_eq!(moved_aside(&earlier), Vec::<PathBuf>::new());
}

/// Opening a backup only to read it, as a restore does to check it, can leave an empty WAL. That one holds nothing,
/// so the WAL left aside takes its place.
#[test]
fn a_sidecar_left_aside_replaces_an_empty_one() {
    let (live, earlier) = live_store_and_backup();
    add_sidecars(&earlier);
    kill_a_backup(&live, &earlier);
    fs::write(with_suffix(&earlier, "-wal"), b"").expect("WAL should be written");

    let left = settle_sidecars_left_aside(&earlier);

    assert_eq!(left, LeftAside::default());
    assert_eq!(sidecars(&earlier).each_ref().map(Option::as_deref), KEPT);
    assert_eq!(moved_aside(&earlier), Vec::<PathBuf>::new());
}

/// With its backup taken away, or without one from the start, a sidecar belongs nowhere.
#[test]
fn sidecars_left_aside_without_their_backup_are_removed() {
    let (live, earlier) = live_store_and_backup();
    let never_there = test_database_path();
    for backup in [&earlier, &never_there] {
        add_sidecars(backup);
        kill_a_backup(&live, backup);
    }
    fs::remove_file(&earlier).expect("the backup should be taken away");

    for backup in [&earlier, &never_there] {
        assert_eq!(settle_sidecars_left_aside(backup), LeftAside::default());
        assert_eq!(sidecars(backup), [None, None]);
        assert_eq!(moved_aside(backup), Vec::<PathBuf>::new());
    }
}

#[test]
fn a_sidecar_that_cannot_go_back_is_counted_and_tried_again_by_the_next_backup() {
    let (live, earlier) = live_store_and_backup();
    add_sidecars(&earlier);
    kill_a_backup(&live, &earlier);

    let left = with_faults(&[Fault::PutBack], || settle_sidecars_left_aside(&earlier));

    assert_eq!(left.kept, 1);
    assert_eq!(
        sidecars(&earlier).each_ref().map(Option::as_deref),
        [None, KEPT[1]]
    );
    assert_eq!(moved_aside(&earlier).len(), 1);

    assert_eq!(settle_sidecars_left_aside(&earlier), LeftAside::default());
    assert_eq!(sidecars(&earlier).each_ref().map(Option::as_deref), KEPT);
}

/// With its backup gone a sidecar is removed, so the folder must be known in full first: the backup can be the file
/// that could not be examined. A link to itself stands in for a file on a volume that does not answer.
#[cfg(unix)]
#[test]
fn a_sidecar_is_not_removed_while_a_file_in_the_folder_cannot_be_examined() {
    let (live, earlier) = live_store_and_backup();
    add_sidecars(&earlier);
    kill_a_backup(&live, &earlier);
    fs::remove_file(&earlier).expect("the backup should be taken away");
    let unanswering = earlier.with_file_name("unanswering");
    std::os::unix::fs::symlink(&unanswering, &unanswering).expect("link should be made");

    let left = settle_sidecars_left_aside(&earlier);

    let kept = LeftAside {
        kept: 2,
        not_removed: 0,
    };
    assert_eq!(left, kept, "the WAL and the journal; an -shm holds nothing");
    assert_eq!(moved_aside(&earlier).len(), 2);

    fs::remove_file(&unanswering).expect("link should be removed");
    assert_eq!(settle_sidecars_left_aside(&earlier), LeftAside::default());
    assert_eq!(moved_aside(&earlier), Vec::<PathBuf>::new());
}

/// A file that is no longer needed and stays is litter, and is counted apart from one that can hold commits.
#[test]
fn a_sidecar_that_cannot_be_removed_is_counted_as_not_removed() {
    let (live, earlier) = live_store_and_backup();
    add_sidecars(&earlier);
    kill_a_backup(&live, &earlier);

    let left = with_faults(&[Fault::RemoveChecked], || {
        settle_sidecars_left_aside(&earlier)
    });

    let litter = LeftAside {
        kept: 0,
        not_removed: 1,
    };
    assert_eq!(left, litter, "the -shm");
    assert_eq!(sidecars(&earlier).each_ref().map(Option::as_deref), KEPT);
}

/// A name without the earlier backup's stamp says nothing about where the file belongs, so it is not touched. Builds
/// before #333 gave such names.
#[test]
fn a_file_whose_name_does_not_say_which_backup_it_left_is_kept() {
    let (_, earlier) = live_store_and_backup();
    let unnamed = earlier.with_file_name(format!(
        "{EARLIER_BACKUP_PREFIX}-67e55044-10b1-426f-9247-bb680e5fe0c8.sqlite3-wal"
    ));
    fs::write(&unnamed, b"-wal").expect("file should be written");

    let left = settle_sidecars_left_aside(&earlier);

    assert_eq!(left, LeftAside::default());
    assert_eq!(moved_aside(&earlier), [unnamed]);
}

/// The new backup is complete by then, so a leftover is only logged.
#[test]
fn an_earlier_sidecar_that_cannot_be_deleted_does_not_fail_the_backup() {
    let (live, earlier) = live_store_and_backup();
    // A folder cannot be removed as a file.
    fs::create_dir(with_suffix(&earlier, "-wal")).expect("folder should be created");
    LOGGED_STEPS.take();

    live.backup_to(&earlier).expect("the backup should save");

    assert!(!with_suffix(&earlier, "-wal").exists());
    let logged = LOGGED_STEPS.take();
    assert!(
        logged.first().is_some_and(
            |line| line.starts_with("backup: remove an earlier -wal, -shm or -journal file: ")
        ),
        "{logged:?}"
    );
}

/// SQLite rebuilds an -shm, so it does not go back with the others; one that then cannot be deleted stays beside
/// the backup, and only the log says so.
#[test]
fn an_shm_that_cannot_be_deleted_after_a_failed_backup_is_logged() {
    let (live, _) = live_store_and_backup();
    let earlier = test_database_path();
    fs::create_dir(&earlier).expect("folder should be created");
    add_sidecars(&earlier);
    LOGGED_STEPS.take();

    with_faults(&[Fault::RemoveChecked], || live.backup_to(&earlier))
        .expect_err("the backup should not take the folder's place");

    let logged = LOGGED_STEPS.take();
    assert!(
        logged.contains(&"backup: remove an earlier -shm file: other error".to_owned()),
        "{logged:?}"
    );
}

/// The restore deletes the previous files once it has committed, so that commit must be on disk by then, not only
/// handed to the operating system (#327). A power loss cannot be tested, so this pins the settings that make the
/// commit durable.
#[test]
fn the_connection_a_restore_writes_through_syncs_every_commit() {
    let (live, _) = live_store_and_backup();
    let connection = live.open_for_restore().expect("live store should open");
    let setting = |name: &str| -> i64 {
        connection
            .pragma_query_value(None, name, |row| row.get(0))
            .expect("setting should read")
    };

    assert_eq!(setting("synchronous"), 2, "FULL");
    assert_eq!(setting("fullfsync"), 1);
}
