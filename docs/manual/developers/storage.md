# Storage and migrations

[Back to the manual index](index.md)

## Storage boundary

`ConversationStore` in `src-tauri/src/storage.rs` owns an app-private SQLite path, short-lived configured connections,
migrations, integrity verification, and interrupted-work recovery. App-private files contain attachments, generated
images, indexes, backups, and caches. The WebView receives application IDs and safe metadata—not paths or private bytes.
Validated custom protocols serve supported previews.

The schema begins with profiles, conversations, branches, messages, and ordered content blocks. Later migrations add
provider runs/usage, tool audit/approval, attachments and extraction/indexing, ratings/retention/memory, and generated
image lineage/recovery. History is a branch lineage, not a mutable list; edits/regeneration do not overwrite originals.
Read `storage/types.rs`, the relevant focused module, and tests before changing a table.

## Transactions and ordering

Use transactions for multi-row invariants and immediate behavior where writers must serialize. Use sequence/ordinal
columns for deterministic order; timestamps alone are insufficient. SQLite is synchronous, so large work must follow
existing `spawn_blocking`/background coordinator patterns. Return path-free domain errors.

Never edit an already released migration: installed databases have already applied it, and altered old SQL makes schema
shape depend on installation history.

## Adding a migration

1. Read `CURRENT_SCHEMA_VERSION`, the final migration, and migration dispatcher.
2. Add the next ordered constant with deterministic SQL, constraints, indexes, defaults, and transformations. The newest
   migration must be safe to run again, because `migration_rollback_tests.rs` rewinds only the version; for a new
   column, see `add_output_limit_column` in `storage/output_limit.rs`.
3. Increment the version and add it to the ordered application list.
4. Update migration validation/rollback and portable export/backup contracts as applicable.
5. Test fresh initialization and upgrade from the previous/relevant older schema.
6. Add deterministic injected-fault coverage for risky staging/file boundaries.
7. Verify data, indexes, foreign keys, integrity, and app behavior.
8. Review incident handling against `MIGRATION-ROLLBACK.md`.

A failed startup step has at most a generic message for the user, so log every failure exit with
`StorageError::migration_step(step, cause)`, `StorageError::during(step)` or `error::log_step`. The line goes to
stderr and to `storage-failures.log` beside the store (`error/failure_log.rs`). `during` also logs the cause that the
error carries: a `?` on an SQLite or I/O error attaches it, and `because(cause)` sets it by hand. The interface never
receives it. The cause must be path-free: `sqlite_cause`, an `io::ErrorKind`, a `CheckFailed` or fixed text. The tests
in `migration_rollback_tests/` and `restore_cause_tests.rs` pin the lines.

If a table must change substantially, create a replacement, copy/validate data, drop the old table, and rename within
the transaction. Preserve user semantics explicitly rather than resetting preferences for convenience.

## Files and lifecycle

Attachment ingest is native and bounded: identify, copy/normalize/extract, associate, deliver/export, remove, then
garbage-collect. Adding a format requires MIME detection, parser safety, count/byte bounds, preview CSP/protocol,
provider delivery, backup/export, branch/removal/forget, and garbage-collection review.

Generated files similarly require durable run/source/lineage state and interruption-safe file promotion/database order.
Orphan rows or files are privacy and disk-use defects.

Distinguish:

- **backup**: verified restorable store snapshot;
- **portable export**: versioned user interchange bundle;
- **Markdown/JSON export**: selected conversation representation;
- **retention**: lifecycle policy;
- **Trash/restore/forget**: explicit transitions, with permanent cleanup on forget;
- **recovery**: corruption/interruption handling and backup restoration.

A durable field is incomplete until backup, restore, exports, branch behavior, retention, recovery, and deletion are
explicitly decided and tested.

## Backups

Manual backups and automatic ones share the portable backup format (`storage/portable_backup.rs`). Automatic backups
(`storage/automatic_backup.rs`) take at most one verified snapshot per day and keep seven in an app-private folder;
`startup_tasks.rs` sweeps leftover staging files and rotates them at launch.

- A missing or damaged attachment or image file does not block a backup. It is left out and counted apart
  (`SkippedFiles`: missing versus damaged, since damage can mean disk failure), and the feedback line points to
  Recent diagnostics.
- While no retained snapshot is complete, rotation also keeps the newest complete automatic one plus newer ones it
  could not read. A permanently unreadable snapshot expires with a warning (`PayloadFault` in
  `storage/portable_backup/validation.rs`).
- Failures keep a path-free cause (SQLite's code text or an `io::ErrorKind`) for diagnostics.
- A manual backup is written and verified in a staging file. Just before that replaces an earlier backup, the earlier
  one's `-wal`, `-shm` and `-journal` files are moved aside, because SQLite would replay a leftover WAL or journal into
  the new backup (`storage/earlier_backup.rs`). If one cannot be moved, or the new backup cannot take its place, the
  backup fails and the WAL and journal go back, because they can hold commits that the earlier file lacks. One that
  cannot go back stays in the folder as a hidden `.bottie-earlier-backup-*` file, and the message names it. A Bottie
  killed between the move and the rename leaves them there too.
- The name of such a file carries a stamp: a hash of the backup's name in lower case, plus the backup's length and
  modified time. Before each manual backup, `settle_sidecars_left_aside` looks for these files in the folder. One
  whose backup is still there with the same length and time goes back beside it. A file of the backup's name with
  another length or time is the backup, replaced or changed. Only when no file has that name is a file of the same
  length and time taken for the backup, as after the user renamed it.
- Any other file is removed, because its backup was replaced, changed or taken away. An `-shm` is always removed.
  Where a sidecar with content is already beside the backup, that one stays and the file left aside is removed; an
  empty one is replaced. Nothing is removed while a file in the folder cannot be examined, because that file can be
  the backup.
- A file that cannot be settled raises the "Files of an earlier backup were left aside" diagnostic, and the next
  backup into that folder tries again. Files that builds before #333 left have no stamp and are not touched.

## Restore and recovery

A restore first copies the backup into a private staging folder (`storage/restore_staging.rs`) and updates the copy to
the current schema there. It then writes a pre-restore **safety copy** of the live database and restores the staged copy
over it. If the restore fails, Rust rolls back through the safety copy and reports a rollback that fails too. A store
left half-restored is paused: conversation and generation actions stop until a backup is restored.

A restore is refused while a chat, Kastellan or image run is registered (`lock_idle_generation` in
`run_cancellation.rs`), and a run that starts during a restore waits for it. Register a new kind of run there before
its first write to the store.

"Choose a valid Bottie backup." is only for a backup that was read and fails its own checks: SQLite calls it corrupt
or not a database, or a check finds a mismatch. A backup that could not be read (a drive that dropped out, a lock, no
access) gets "Bottie could not start the restore (the backup could not be read: …)", so the user does not discard a
good one; `CheckFailed::could_not_read` draws that line (#329). Until the safety copy exists, use
`StorageError::restore_not_started` for every other failure: `StorageError::restore` promises that copy. The restore
commits with `synchronous = FULL` and syncs each unpacked file, because it deletes the previous files right afterwards.
Only file contents are synced: the folders that are renamed into place are not.

The pause must survive a relaunch, because startup only detects SQLite corruption. `storage/recovery_marker.rs` writes
`.bottie-recovery-required` next to the store. Its presence pauses the store, and a restore writes its safety copy's
file name into it so a restore killed part-way relaunches into recovery that can offer that copy. Once the restore or
recovery settles, the marker is removed; if it cannot be removed, it is overwritten as settled, and a settled marker
pauses nothing. If the marker could not be cleared, the restore feedback says the next launch will ask for recovery.

The frontend side is `RecoveryState` with `StorageStartup.svelte` and `StorageRecovery.svelte`. A status read that
fails at startup, or after a failed restore, blocks the app with **Check again** rather than opening a store of
unknown state.

`storage/fault_seam.rs` is test-only fault injection: production builds compile `injected` to `false`, and tests arm
thread-local faults for steps such as the live restore, the rollback, installing a recovery's replacement or a backup's
files, putting damaged files back, a kill while the staged copy is updated or after the live restore, and each marker
write, removal, or overwrite. Use it instead of filesystem tricks that behave differently per platform. The
`restore_*_tests.rs` files and `migration_rollback_tests/` drive it. Follow `MIGRATION-ROLLBACK.md` for incidents.

## Test matrix

Cover applicable fresh/upgrade initialization, invalid constraints, injected rollback, busy/concurrent access,
deterministic branch order, lifecycle/forget, export or backup round trip, interrupted promotion/run recovery, garbage
collection, and path/secret-free command serialization. Performance budgets are separate ignored tests run by
`npm run performance:native`.
