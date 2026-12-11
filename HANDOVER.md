# Bottie handover

Last verified: 2026-12-10 (branch `refactor/split-lib-rs`, stacked on `fix/issue-298-failed-clears-stop-meta`).

## Start here

1. Check the PR list first. As of 2026-12-10, PRs up to #297 are merged. Two are in review; merge them in order:
   PR #299 (#298, a failed chat run kept its Stop text) on `fix/issue-298-failed-clears-stop-meta`, then PR #300
   (the `lib.rs` split) on `refactor/split-lib-rs`, which is stacked on #299. Land all work through PRs.
2. **Next items.** None of the four open `FIX_BOTTIE.md` items can be done on this Mac alone:
   - **9** (Linux `main.py` left in /tmp): confirm on Linux first, then let the parent own and delete the workspace.
   - **10** (MOSS CUDA hash lock): generate `--require-hashes` requirements on the DGX and prove the install there.
   - **14** (answer links): click a link in the running app first; if dead, add a scoped opener.
   - **19** (batch export memory): low priority; stream conversations into the ZIP writer.

   Doable here: #240 (voice test gaps), #247 and the follow-up audit in `FIX_BOTTIE.md` "Not audited yet". #226's
   last bullet (spawners outside `SPAWN_LOCK`) may have shown up once: on 2026-12-10 the Kastellan test
   `the_probe_runs_the_inbox_subcommand` timed out in one of three full `cargo test` runs on a heavily loaded Mac
   (details in the issue). If it recurs, do it.

3. **Hands-free voice conversation mode:** phase 0 is merged (#241). Still owed: a real-device run, especially with
   Bluetooth input, to check endpoint timing, word loss under a slow first `speak`, and the new Silero gate. #237
   (stream recovery reports success) needs that device too.
4. **Kastellan:** `@kastellan:` runs through `kastellan-cli session` (#236). It has not been clicked through in the
   running app yet; do that before relying on the UI.
5. Owed hardware re-checks (cannot run in a normal session):
   - Re-run the MOSS MLX (Mac) and CUDA (DGX) proofs to confirm item 5's minimal worker environment strips nothing a
     runtime needs (`docs/moss-image-local.md`).
   - Item 4 changed `mlx_worker.py`, but both shipped builds of it are frozen from the old bytes. Until each is rebuilt
     and re-pinned, the fix reaches no user:
     - the Mac managed Qwen-Image-2512 worker, a PyInstaller bundle pinned by hash in `model_package.rs`
       (`docs/local-image-model-package.md`);
     - the Linux clean-runtime image (`sha256:740816cb…`) and its closure record. Their source pins now name the new
       bytes, so rerun both DGX rebuilds and closures before relying on that evidence.

## Audit fixes done

2026-12-10 (PR #300): `lib.rs` (1242 → 464 lines) was split by verbatim moves, with no behaviour change. It keeps
the module list, `AppState`, `app_info`, `get_diagnostics` and `run()`. The Tauri commands moved to
`provider_commands.rs` (settings, credentials, connection test, model discovery), `audio_commands.rs` (microphone,
speech, voice conversation) and `local_image_commands.rs`. `startup_tasks.rs` holds `schedule_automatic_backup` and
the new `record_recovery_startup`, which is the recovery branch's diagnostics task lifted out of `run()`. Moved
items that `lib.rs` uses became `pub(crate)`; the test count is unchanged (998).

2026-12-10 (#298, PR #299): a chat reply whose run fails no longer keeps a Stop text. Both failure paths in
`chat-run.ts` now clear `reply.meta`: the `failed` event and a rejected start. Before, "Stopping · saving partial
response" or "Could not stop · press Stop to try again" stayed beside the error when the history refresh returned
nothing. Two tests in `page-state-runs.test.ts` (589 → 591).

2026-12-09 (#296, PR #297): a finished run keeps its final text. `GenerationRunState.finalizing` is set by
`finalizeNativeGeneration` (through `markFinalizing`) when a terminal event arrives or a chat start is rejected, and
cleared by `begin`, `finish` and `retire`. While it is set, `stopGenerating` does nothing and `sendStop` skips the
"Could not stop" notice, so neither a Stop pressed during the history refresh nor a cancel rejected during it writes
over the run's final text. Six tests in `page-state-runs.test.ts` and four in the new `generation-run.svelte.test.ts`
(579 → 589); they also pin that Stop works again on the next run. The follow-up #298 is fixed above.

2026-12-09 (#294, PR #295): a failed native cancel no longer locks Stop or fails a running reply.
`sendNativeCancel(kind, runId)` (`generation-run.svelte.ts`) never throws: it logs a rejection and returns `false`.
Every cancel goes through it: New chat's `retire`, and the late-accept cancels in `chat-run.ts` and
`image-state.svelte.ts`. Stops go through `PageState.sendStop` → `GenerationRunState.cancelActive`. On failure these
clear `cancellationRequested`, so Stop works again, and show "Could not stop · press Stop to try again" in a chat
reply's meta or the Image tab's feedback line (the next image progress event replaces it). A failed deferred
stop-time cancel no longer lands in the provider-error catch. Nine tests in `page-state-runs.test.ts` cover chat,
new and retried image runs, and `retire` (570 → 579).

2026-12-09 (#261, PR #293): `PageState` (1235 → 424 lines) and `ConversationState` (594 → 460) were split by
verbatim moves, with no behaviour change. `PageState` now owns `run` (`GenerationRunState`: the shared chat/image run
counter, native cancel and retire), `provider` (`ProviderSelectionState`: models, provider status/error/settings, tool
availability), `image` (`ImageState`: Image tab options, image runs, generated-image actions) and `voiceTurn`
(`VoiceTurnState`: hands-free turn decisions); chat streaming is `startChatGeneration` in `chat-run.ts`.
`ConversationState` owns `backups` (`BackupState`: export, backup, restore and their feedback). Callers use the new
paths, for example `state.image.imageMode` and `state.history.backups.restoreBackup()`. Review follow-up: the test
count went from 563 to 570, with 7 tests that pin the wiring between the new modules (`page-state-runs.test.ts`:
stream events, stale-run drop, stop by run kind, provider change, local-image readiness; plus restore clearing search
and New chat clearing export feedback). Silent cancel-path failures in the moved code, already on `main`, are #294.

2026-12-09 (#291, PR #292): when the status re-read after a failed restore also fails, `recheckAfterFailedRestore` now
drops `status` to null and sets `startupError` ("… after a failed restore"). The #284 startup-error screen replaces
the chat UI, `isReady` turns false so shortcuts stop, and "Check again" reruns startup, which shows the recovery
screen if the store is paused. The startup error carries the restore message in brackets, since the chat UI that
showed it is gone and it may say to restore the safety copy.

2026-12-09 (#286-#289, PR #290): a finished restore or recovery now clears its marker through
`clear_recovery_marker`. A file that cannot be removed is rewritten as settled (`:settled`), atomically or else in
place, and a settled marker pauses nothing, so the next launch opens the healthy store instead of offering the
safety copy as an undo (#286). If all three fail, the restore result warns that the latest recovery point offered
may undo the restore. `usable_marked_safety_copy` (in `recovery_marker.rs`) checks the marked copy's name, type
and validity and returns a path-free reason when it cannot be offered; startup records it as a `warn` diagnostic,
and `StorageRecoveryStatus.interruptedRestoreCopyUnavailable` makes the recovery screen say the backups shown may be
older (#287). A failed marker write now reads `StorageError::restore_not_started(io::ErrorKind)`: "Your current
data was not changed". App shortcuts return early while `PageState.shortcutsBlocked`, which includes
`!RecoveryState.isReady` (#288). New faults:
`RemoveMarker`, `ReplaceMarker`, `OverwriteMarker`. #289's four tests are in `restore_marker_tests.rs`,
`backup_tests.rs` and `page-state.test.ts`.

2026-12-08 (#283, #284, PR #285): a restore killed part-way relaunches into recovery. `restore_through_staging`
writes the marker, naming the safety copy, after saving that copy and before the first live change, and refuses to
start if it cannot. `settle_restore_pause` clears it. `recovery_points` offers the marked copy beside the automatic
snapshots, so "Restore latest" brings back the pre-restore data. The marker is written atomically. Faults
`KillAfterLiveRestore` and `WriteMarker`. A failed startup status read blocks startup (`RecoveryState.startupError`,
`StorageStartup.svelte`).

2026-12-08 (#277, #279, #280, #281): the recovery pause now survives a relaunch. `require_recovery` also writes
`.bottie-recovery-required` beside the database (`storage/recovery_marker.rs`, flushed with its folder on Unix), and
`initialize_for_app` starts in recovery when it exists, before opening the store, so an empty live path no longer
becomes a fresh store. A marker check that fails counts as a marker. A corrupt startup writes it too; only a
successful recovery removes it. When the flag and the file disagree after a restore, the commands record a `warn`
and also tell the user: a failed restore's message gains the detail (`with_pause_mismatch`), and a successful one
sets `recoveryMarkerLeft` in its outcome (`recoveryMarkerNote`). A failed recovery now checks that it removed its
installed database, sidecars and folders before the put-back (`undo_failed_install`). If the put-back works but
something stayed, the error is `recovery_leftovers`; a failed put-back stays `recovery_rollback_failed`. After a
failed restore whose status re-read also fails, the startup-error screen blocks the app (#291). The recovery screen
no longer blames SQLite for every pause.
`storage/fault_seam.rs` (test-only, thread-local) forces the live restore, rollback, recovery open, replacement
install, put-back or a checked removal to fail; `restore_fault_tests.rs` drives `restore_from` end to end through
it. Follow-ups: #283 (a process killed mid-restore leaves no marker) and #284 (a failed startup status read shows
the chat UI over a paused store).

2026-12-08 (#274, #275, #276): a restore that could not put the store back now pauses it. `restore_from` sets
`recovery_required` on `restore_rollback_failed` (`require_recovery_after_failed_rollback`), so `open()` refuses
connections and a failed Settings restore re-reads the status to show the recovery screen
(`PageState.restoreBackup`). A panicked restore worker records an `error` diagnostic with the panic text. Its
`pause_if_unwinding` guard pauses the store before the background workers resume, but only once the safety copy
exists, and the error claims only what the store state shows (`panicked_restore_error`). The corrupt-store
recovery's put-back (`rollback_preserved_bundle`) now tries every file and returns
`StorageError::recovery_rollback_failed`, whose message and diagnostic (`recovery_rollback_failed_detail`) point to
the damaged-data folder and ask for another restore. A retry now works when that put-back left the live path empty.
Recovery failures say the damaged data was left as it was (`recovery_failed`), not that a safety copy was kept.

2026-12-07 (#272): a failed restore's rollback is no longer discarded. `roll_back_live_database` (in
`storage/backup.rs`) opens the safety copy read-only, since `Connection::restore` would create a missing copy and
roll back to an empty database. Any rollback failure returns `StorageError::restore_rollback_failed`, whose message
points to the safety copy, and the command records an `error` diagnostic naming the file
(`rollback_failed_detail`). The attachment and generated-asset root rollbacks (`rollback_attachment_install`,
`install_attachment_staging`'s put-back) now report a failed put-back the same way. Follow-ups: #274 (block use of
the half-restored store), #275 (worker panic), #276 (corrupt-store recovery put-back).

2026-12-07 (#269): `restore_from` returns the pre-restore safety copy's `SkippedFiles` (none for a corrupt-store
recovery). `RestoreOutcome` adds `safetyCopyMissingFiles`/`safetyCopyDamagedFiles`, the command records a `warn`
diagnostic (`skipped_files_detail`), and the restore note names the count (`safetyCopyNote`).

2026-11-26 (#267): a backup counts its left-out files as `SkippedFiles { missing, damaged }` (in
`storage/portable_backup.rs`). `BackupOutcome` adds `damagedFiles`; the UI note names damaged files apart and points
to Recent diagnostics, whose detail, like the rotation report's (already `warn`), adds a failing-disk hint.
`write_verified_backup` checks the omitted count through the pure `SkippedFiles::check_omitted`, now unit-tested.

2026-11-26 (#263, #264, #265):

- **#263:** payload reads and checks return `PayloadFault` (`Sqlite(rusqlite::Error)`, `Invalid` or `NotBottie`), now
  in `storage/portable_backup/validation.rs` (moved, with errors switched to `PayloadFault`; `portable_backup.rs` went
  from 547 to 437 lines). Backup sites name SQLite's code (`PayloadFault::backup_error`); restore still turns every
  fault into "Choose a valid Bottie backup." The catalog row reads, both payload validations and the omitted-count
  check all keep it now.
- **#264:** rotation carries the first failed check's cause (`AutomaticBackupRotation.check_error`) and names it in
  the warning. A snapshot SQLite calls corrupt or not a database expires like an incomplete one, since nothing can
  read or restore it (`PayloadFault::is_permanent`; agreed with the user). So does a file without Bottie's core tables
  (`PayloadFault::NotBottie`), so an empty file never reads as complete. These expiries are counted and named
  (`unreadable_expired`/`unreadable_error`, a `warn`), since a damaged backup can mean a failing disk. Busy, I/O and
  can't-open faults are still held back. Every catalog table postdates rotation, so a missing payload or catalog table
  (pre-portable, version 1, or older than `generated_assets`/`generated_asset_sources`) reads as "no files there"
  instead of failing the check. The same readers serve restore validation.
- **#265:** a stored file that fails its checksum is left out and counted like a missing one, so it no longer
  blocks every backup. Damage is reported apart from missing files since #267.

2026-11-26 (#258, #259, #260):

- **#259:** while no retained automatic snapshot is complete, an expired snapshot whose completeness check fails is
  kept, not pruned. `hold_back_from_expiry` keeps the newest complete one plus every newer unreadable one.
  `AutomaticBackupRotation.check_failed` counts them and raises the report to `warn`. The inline unit tests moved
  verbatim to `storage/automatic_backup/tests.rs`.
- **#258:** backup failures keep a path-free cause. `StorageError::backup_sqlite` keeps only SQLite's code text
  ("Error code 13: database or disk is full") and drops its free text, which can hold a path. `backup_because` takes
  any path-free cause, such as an `io::ErrorKind`. Covered: the snapshot copy, the payload's SQLite inserts, opening
  and `quick_check` in verification, reading a file into the payload (its `io::ErrorKind`; the checksum message was
  dropped when #265 began skipping such files), the manual rename and the rotation's clock read. Follow-ups #263-#265
  are fixed above.
- **#260:** a Settings restore whose reload fails clears the stale view (`PageState.restoreBackup`). The pre-restore
  conversation, branch, attachments and list are dropped, so nothing acts on a conversation the restored data may
  lack. `restoreReloadFailed` now resets before the `isManaging` guard, so a refused restore never clears a live
  view.

2026-11-26 (#254, #255, #256):

- **#255:** a failed automatic backup names its step and cause in diagnostics
  (`StorageError::automatic_backup_during`). Folder creation, folder listing and the rename into place carry the
  `io::ErrorKind`. A failed snapshot write carries the inner (path-free) `StorageError` message. That message is still
  generic, because `write_verified_backup` maps its SQLite errors away; this is shared with manual backup (#258).
- **#254:** when a restore replaces the data but reloading it fails, `ConversationState.restoreReloadFailed` is set and
  the note adds "Relaunch Bottie to check again". `RecoveryState.restore` then sets `recheckFailed`, which locks both
  restore buttons, as #253 did for a failed re-check. The normal-mode restore still keeps the stale view (#260).
- **#256:** the flake was not a missed cancel window. `Transport` comes only from `send()` failing, so the fixture
  server had stopped listening: its 3 s accept timeout ran out during fsync-heavy setup under load. Reproduced with a
  3.2 s setup delay. The accept timeout is now 30 s (a hang guard only). The one test whose client may never connect
  calls `download_fixtures::release_unused_server`, and the `local_image_worker` tests went from 3.8 s to 1.4 s.

2026-11-25 (#235): every automatic-backup rotation now prunes expired snapshots, not only one that creates a
snapshot, so a snapshot an earlier launch failed to remove is retried and reported (`warn`) at the next launch. The
report names the first failure's `io::ErrorKind` (`AutomaticBackupRotation::report`). On the recovery screen, a failed
status re-read after a restore no longer rejects unhandled: it keeps the screen, adds an amber note, and turns restore
off until relaunch (`RecoveryState.recheckFailed` → `StorageRecovery` `locked`). `StorageRecovery` takes the `warning`
prop. Follow-ups: #254 (the same lock for a failed reload after restore) and #255 (snapshot-creation errors drop their
`io::ErrorKind`).

2026-11-25 (#249): the feature-gated `bottie-local-image-model-fetch` and `-runtime-proof` bins compile again. The
`local_image_worker` tree they include by `#[path]` no longer reaches crate-root modules the bins lack:
`QWEN_IMAGE_PROVIDER_ID` now lives in `local_image_worker/backend.rs` (re-exported by `image_generation`), the
download fixtures moved to `local_image_worker/download_fixtures.rs`, and the MOSS request-validation assertions moved
to `image_generation/tests.rs`. The bins declare `worker_env`. The Linux packaging smoke workflow now runs
`cargo check --all-targets --features local-image-runtime-proof`, so the bins cannot drift unnoticed again.

2026-11-25 (#232, #234): the local image execution boundary keeps its causes. `ModelUnavailable`,
`GenerationFailed` and `ShutdownFailed` carry the cache or transport error, and `InvalidLayout` and `InvalidOutput`
carry the shutdown failure when the worker then refuses to stop. A cancel that did not end cleanly still reads as
cancelled, but it is logged at `warn` with its cause (`CancelledAfterFault`). A failed cancel never leaves a live
worker behind: the transport tears down and the session is replaced. `runtime.shutdown()` no longer reports a
false `ShutdownFailed` for a worker that already stopped.

2026-11-25 (#246): `CaptureState` and its impl moved verbatim to `microphone/capture_state.rs`, with `pub(super)` on
its fields and methods. `microphone.rs` went from 713 to 326 lines; the test count is unchanged (919).

2026-11-25 (issues #238, #239; #242 closed as already fixed by #236):

- **#238:** `vad_silero::LoadPerCapture` retries a failed Silero load once per new capture, both in the recognizer
  (`WhisperTranscriber::prepare_vad`, lazily on the first job) and in the release gate. Each worker keeps its own last
  failure. `MicrophoneStatus.speechDetectionErrorCode` reports the gate's failure (conversation mode only), or else
  the recognizer's. Push-to-talk recording feedback adds "Silence filter unavailable", and the conversation listening
  line adds "silence filter unavailable". A cached model that fails its digest is deleted
  (`pinned_assets::verify_cached_file`), so the retry downloads it again; hf-hub never re-fetches a cached file. A
  gate inference error keeps the last verdict instead of reading as silence. Not yet reported to the user: inference
  failures after a successful load, and dropped VAD frames (#247).
- **#239:** `VoiceActivityDetector` counts the frames it drops from a callback over 64 frames (1.28 s).
  `take_frame_activities` returns that count, and the capture path adds it to the frame clock.
- The pinned-model gate moved verbatim to `microphone/pinned_assets.rs` (`transcription.rs` went from 558 to 434
  lines).
- #242 (`interpret_output` parking-line forgery) no longer applies: #236 removed that path, and a parked task now
  arrives as the typed `task.awaiting_operator` notification.

2026-11-07 (review of `feat/voice-mode-phase0`, merged as #241): streaming speech no longer drops words or hangs,
conversation state cannot be overwritten by a late reply, both endpointer inputs use the audio frame clock, and the
frontend recovers from failed polls and microphones. Details are in #241 and `docs/voice-mode-*`; open items are #240.

Earlier (2026-10-29 to 10-31): FIX_BOTTIE items 1-8, 11-13, 15-18, 20-22 and issues #214, #216-#218, #220,
#221, #223-#226 (bullets 1-2), #228, #230, #231. Their details are in `FIX_BOTTIE.md` status lines, the PRs (#213-#233)
and git history.

## Current state (summary; details in docs and git history)

- **Chat/providers:** oMLX, Ollama, OpenAI- and Anthropic-compatible remotes. Generation limits are in Settings (default
  12 rounds / 24 calls / 8,192 output tokens). `@kastellan:` requests go to a Kastellan agent (`docs/kastellan.md`).
- **Credentials:** one macOS keychain item, with session unlock by Touch ID or password. Localmail takes `lmk_` API
  keys, and paged PDF text works.
- **Composer:** Chat and Image tabs. Image has size tiers × five aspect ratios, and drafts survive tab switches.
- **Images:** hosted Qwen-Image-2.0; local Qwen-Image-2.1 through MLX Serve (`docs/qwen-image-2.1-local.md`); optional
  MOSS-Image on Apple MLX and NVIDIA CUDA (`docs/moss-image-local.md`). Base variants, Windows, lower-memory offload,
  and native Tauri UI clicks are unqualified.
- **Speech:** OS voices plus optional MOSS-TTS-Nano Ava/Adam (`docs/moss-nano-integration.md`).
- **Packaging:** development-signed contained-Python arm64 DMGs only. No notarization or production release.
- **Linux image runtime (frozen, Roadmap 8.4):** two offline ARM64 rebuilds agree. The closure is complete
  (`docs/local-image-linux-clean-runtime-closure-review.json`). 66 licence-only blockers remain, and `licenseReviewed`,
  `assemblyEligible`, and `distributionReviewed` are false. No bundle assembly, profile, signing, or release exists.

## Validation (2026-12-10)

- Rust (rerun after the `lib.rs` split): `cargo test` passes 998 library tests (42 ignored; the feature build was not
  rerun) plus the updater, adapter and transport suites. `cargo fmt` is clean. `cargo clippy --all-targets` prints 70
  `warning:` lines (style lints, none new).
- Over 500 lines: 14 Rust non-test files, all over the cap before this work. The largest are `speech/streaming.rs`
  (983), `microphone/endpointing.rs` (670) and `inference/settings.rs` (562). Frontend: `storage.ts` (583),
  `ProviderSettingsDialog.svelte` (539) and `+page.svelte` (513). Split each one when you next touch it.
- Frontend: `npm test` passes 591 tests; `npm run check` is clean. `page-state-runs.test.ts` is now 515 lines;
  split it when it is next touched.
- Python: `local-image-worker` was not touched (121 tests passed on 2026-10-29).
- Prettier reports pre-existing unformatted files (docs JSON, website config, `FIX_BOTTIE.md`).

## Linux runtime next slice (blocked on external input)

Complete independent expression review for the exact clean closure without assembling a bundle:

1. Obtain a complete independent review record for all 62 component identities, including reviewed expressions for
   Jinja2, safetensors, tokenizers, and Triton. Do not infer expressions from package metadata.
2. TDD a clean-profile-only two-trace review intake bound to the exact image, lock, traces, source archives,
   licence/notice bytes, and per-component review evidence. Keep the NGC review route intact.
3. Rerun both closures. Keep the output only if every expression and review byte agrees and no licence blocker
   remains; then `licenseReviewed` and `assemblyEligible` become true, and `distributionReviewed` stays false.

Stop if the review record is unavailable. Do not author review conclusions, assemble or publish bytes, accept a
Linux profile, or do signing, release, Store, updater, provider, or legal-terms work.
