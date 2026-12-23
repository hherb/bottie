# Bottie handover

Last verified: 2026-12-23 (branch `fix/issue-319-staged-migration-followups`).

## Start here

1. Check the PR list first. As of 2026-12-23, PRs up to #318 are merged. In progress: #319 (branch
   `fix/issue-319-staged-migration-followups`). Land all work through PRs.
2. **Next items.** None of the four open `FIX_BOTTIE.md` items can be done on this Mac alone:
   - **9** (Linux `main.py` left in /tmp): confirm on Linux first, then let the parent own and delete the workspace.
   - **10** (MOSS CUDA hash lock): generate `--require-hashes` requirements on the DGX and prove the install there.
   - **14** (answer links): click a link in the running app first; if dead, add a scoped opener.
   - **19** (batch export memory): low priority; stream conversations into the ZIP writer.

   Doable here: the next slices of the follow-up audit in `FIX_BOTTIE.md` (native tools, then workers) and the
   semantic-indexer causes added to #226. #226's last bullet (spawners outside `SPAWN_LOCK`) may have shown up once: on
   2026-12-10 the Kastellan test `the_probe_runs_the_inbox_subcommand` timed out in one of three full `cargo test` runs
   on a heavily loaded Mac (details in the issue). If it recurs, do it.

   Needs the running app: #317. A store that fails to open or update returns an error from Tauri's setup hook, which
   panics, so Bottie closes with no window and no message. None of the `migration_failed` or `newer_schema` texts can
   reach the user until that is fixed; `storage-failures.log` is the only trace.

   Doable here, storage: #319, what the review of PR #318 found but did not fix. Its first item (an intact store stays
   locked out when only the recovery point is bad) matters most.

3. **Hands-free voice conversation mode:** phase 0 is merged (#241). Still owed: a real-device run, especially with
   Bluetooth input, to check endpoint timing, word loss under a slow first `speak`, and the new Silero gate. Two issues
   need that device too: #237 (stream recovery reports success) and what is left of #306 (the "Very quiet input" hint
   can never appear; showing it needs a delay and a threshold checked on real microphones).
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

2026-12-21 (#316, PR #318, merged): no schema change.

- Every exit of the staged migration now logs a path-free `step: cause` line through `error::log_step`. The lines also
  go to `storage-failures.log` beside the store, because a release build shows no stderr. `initialize_for_app` names
  the file (`log_failures_beside`; skipped in tests, where the file would be named once for the whole process). The
  log starts over at 64 KiB. The writer (`error/failure_log.rs`) appends whole lines in one write, keeps a line the
  file could not take (full disk) until a clean-up frees space, and cannot panic on a broken stderr.
- The rest of the start logs its failed step too: a store from a newer Bottie, the app's first corruption check
  (`recovery/corruption.rs`), and each step after the preflight (`StorageError::during`), though those name only the
  error code. `ConversationStore::initialize` moved to `storage/startup.rs`.
- Newly logged: the promotion marker's read, parse, broken contract rule, write and removal
  (`migration_rollback/marker.rs`, moved out of `migration_rollback.rs` first); the data directory, store metadata and
  path helpers; both restore attempts and each replacement step (`restore_database`, `replace_database`); listing and
  pruning recovery points; a candidate that cannot be removed (`discard`).
- Behaviour changes:
  - A failed prune no longer fails a start whose store is migrated and valid.
  - Candidate and replacement copies older than an hour, matched by their exact names, are removed by the next start
    that reaches the preflight (`sweep_stale_copies`, through `staging_sweep`). A displaced file that a failure leaves
    behind is never swept: it is a previous live store.
  - An update whose rollback also failed returns `migration_not_put_back`. Its text points at `migration-backups`
    instead of saying the conversations were kept. An interrupted update whose marker or recovery point is bad returns
    `migration_unfinished`, which promises neither.
  - `replace_database` stops when it cannot remove the old WAL, which SQLite would replay into the new file (#279).
- Better causes: `sqlite_cause` reads SQLite's code from a statement SQLite refused to prepare (it printed "not a
  SQLite error" for those) and names the variant of rusqlite's own errors. The ledger check names its three cases.
  The log prefix no longer says "migration" for a plain store check.
- Tests are in `migration_rollback_tests/causes.rs`, `cleanup.rs` and `startup.rs`; four unix-only tests make a folder
  read-only or a store unreadable, so they fail when run as root.
  Still not exercised: the safety copy's real validation failure, the rename failures in `replace_database`, and a
  marker that cannot be written or removed.
- Filed #317 and #319 (see "Start here"). Older entries below that say "the user still sees `migration_failed`"
  predate #317.

2026-12-20 (#312, #314, PR #315, merged): schema 28 is new. It replaces three triggers and recounts once; it
re-indexes nothing.

- #312: for every chunk, the schema-18 insert trigger counted `memory_chunks` in full and the delete trigger counted
  `memory_chunks` and `memory_embedding_records` twice each. Schema 28 adds or subtracts one instead
  (`memory_semantic_migration.rs`). A deleted chunk's embedding record goes first by cascade, so its trigger lowers
  `completed_chunks` before the chunk's trigger lowers `total_chunks`. `MAX` guards keep the CHECKs true if a counter
  ever drifts, so a delete cannot fail on it, and every semantic batch still recounts both tables once.
  `memory_semantic_tests/counters.rs` compares the counters with real counts through batches, forgetting and reset,
  pins the state a delete leaves and the guard, and pins the cost by page fetches: one chunk delete made 31 at 100
  rows and 197 at 2,100 before. `COUNT(*)` is a single VM step, so the lexical test's step count cannot see it.
- #314: the chunk data steps return `rusqlite::Result`, so a failed schema-17 or schema-26 data step logs SQLite's
  cause. The validators return `CheckFailed` (`migration_validation.rs`), which names the check (open, quick_check,
  version, foreign keys, tables, profile, ledger, semantic contract, source rows) and SQLite's cause; the user still
  sees `migration_failed`. `CheckFailed` has no `From` for `StorageError`, so a bare `?` cannot drop it: every caller
  passes it to `migration_step`. The store preflight, source snapshot, safety copy, live promotion and its rollback
  log it, and so does the startup reconciliation of an interrupted promotion (`reconcile_promotion`). A failed read of
  the semantic contract is told apart from a mismatch (`semantic_contract_matches`). Schema 1 now runs through
  `apply_migration_with_backfill` (`insert_default_profile`), and the version read, ledger name and clock log too.
  The `migration_failed` text now says "Any existing conversations were kept", which is also true of a brand-new
  store. Tests read the logged lines from `error::LOGGED_STEPS` (`migration_rollback_tests/causes.rs`).
- Filed instead of fixed, as #316: the marker, cleanup and `restore_database` fallback exits still log nothing
  (`restore_database` logs only "restore into the live file"), and `migration_step` writes to stderr, which a release
  GUI launch does not show. Fixed in PR #318.

2026-12-18 (#308, #310, PR #313, merged): schema 27 is new. It adds a rowid mapping table and rewrites the lexical
triggers; it re-indexes nothing.

- #308: the lexical FTS5 triggers found a source's row with `WHERE source_id = ?` on an `UNINDEXED` column, which read
  the whole index once or twice per changed block, message or extraction. Schema 27 adds `memory_lexical_rows`, an
  indexed `(source_kind, source_id) → rowid` table, and the triggers now delete by rowid. The mapping is built from
  the rowids the index already has. One message delete cost 3,867 SQLite steps at about 100 indexed rows and 71,833 at
  about 2,100; it now stays flat, and so does adding a block.
  `changing_one_indexed_message_does_not_scan_the_whole_lexical_index` counts the steps with a progress handler
  (dev-only rusqlite feature `hooks`), so it does not depend on timing. The schema-27 tests, including the attachment
  triggers' mapping and the dropped duplicate rows, are in `memory_lexical_tests/rowids.rs`.
- #310: a failed SQLite migration step now logs the schema version, the step and SQLite's code text (`migrate.rs`; a
  data step logs only its error code). `staged_migration` logs a failed candidate copy, open or check, recovery
  directory, safety copy or promotion marker, and removes the candidate if the recovery directory fails
  (`StorageError::migration_step`, `error::sqlite_cause`). The user still sees `migration_failed`. When semantic search
  fails, `search_memory` and `search_attached_files` results carry `keywordOnly: true` (left out otherwise), from
  `MemoryHybridResults.semantic_available`, and both tool descriptions say what it means.
- `migration_rollback.rs`'s pure path helpers moved to `migration_rollback/paths.rs` (500 → 470 lines).
- Filed instead of fixed: #312 (the semantic chunk triggers' per-row `COUNT(*)`, the smaller half of #308) and #314
  (the staged-migration failures that still log no cause, or a misleading one). Both were fixed in PR #315.

2026-12-18 (storage slice of the follow-up audit, PR #309, merged): schema 26 is new. It adds a data step and indexes,
nothing else.

- `chunks_for_text` (`memory_chunks.rs`) stored ever-shorter repeats after a chunk that ended in a whitespace run. Every
  text file ending in a newline had this: 1,500 characters plus a newline gave 166 chunks instead of 2, and the repeats
  could fill the top 50 semantic hits. A one-character chunk before a run longer than a window also lost all the text
  after the run. The loop now resumes after the run. Schema 26 recomputes each source's chunk ids and re-chunks only the
  sources whose stored ids differ, so other sources keep their embeddings.
- Text with no whitespace (CJK, a long URL or base64) started each chunk one character after the last: 5,000 characters
  gave 3,801 chunks. `next_chunk_start` now looks back for a word boundary only as far as `chunk_end` looks forward
  (300 characters), so such text overlaps by the usual 200. The same schema-26 pass repairs it.
- Schema 26 also indexes six foreign-key child columns. Each deleted message used to scan `messages` and
  `provider_runs`. `every_foreign_key_column_leads_an_index` pins this.
- A promotion marker left by the previous build no longer locks out the next build (`marker_paths`). A newer build's
  marker is still refused.
- Search keeps the selected branch when it has a match, instead of opening, and so selecting, a newer match's branch.
  It also folds Greek final sigma consistently.
- `search_memory_hybrid` logs a semantic failure instead of dropping it, and each failed step in
  `memory_semantic_query.rs` logs its cause (SQLite's code and fixed text only, never a path).
- Schema-version pins in tests now use `CURRENT_SCHEMA_VERSION`.

Earlier work, with details in the PRs, `FIX_BOTTIE.md` status lines and git history:

- **Speech failure causes (2026-12-17, PR #307):** speech-model failures carry a path-free cause into Recent
  diagnostics, once per capture (`microphone/failure.rs`, `native_log.rs`). A panic no longer ends the release-gate or
  recognition worker. A voice turn whose send throws ends the session with "not sent" and unlocks the composer.
- **Voice feedback and tests (2026-12-12 to 12-16, PRs #301, #304):** a voice session's end reason, and the error of
  one that could not start, stay on screen until the next capture, sent message or new chat. A failed recognition ends
  the conversation with its reason. Silero inference failures reach `speechDetectionErrorCode`. A turn over the 32 KiB
  draft limit ends the session with the transcript kept. Agreed with the user: the 32 KiB streamed-reply cap still
  counts raw provider bytes. `speech/streaming.rs`, `microphone/endpointing.rs` and `speech/audio_owner.rs` were split
  below the cap.

- **Run state and splits (2026-12-09 to 12-10, PRs #293-#300):** `PageState`, `ConversationState` and `lib.rs` were
  split below the cap by verbatim moves. A failed native cancel no longer locks Stop. A finished run keeps its final
  text (`GenerationRunState.finalizing`). A failed chat run drops its Stop text.
- **Restore and recovery (2026-12-07 to 12-09, PRs #271-#292):** a failed restore rolls back through the safety copy and
  reports any rollback that fails; a store left half-restored is paused. The pause survives a relaunch through the
  `.bottie-recovery-required` marker (`storage/recovery_marker.rs`), which also names the safety copy so a restore
  killed part-way relaunches into recovery. A settled marker pauses nothing. A status read that fails at startup or
  after a failed restore blocks the app with a "Check again" screen. `storage/fault_seam.rs` (test-only) forces each
  step to fail; `restore_fault_tests.rs` and `restore_marker_tests.rs` drive it.
- **Backups (2026-11-25 to 11-26, PRs #253-#268):** failures keep a path-free cause (SQLite's code text or an
  `io::ErrorKind`). Missing and damaged files are left out and counted apart (`SkippedFiles`) instead of blocking a
  backup. While no retained snapshot is complete, rotation also keeps the newest complete automatic one plus newer
  ones it could not read. It expires permanently unreadable ones with a warning, as agreed with the user in #264
  (`PayloadFault` in `storage/portable_backup/validation.rs`).
- **Before that (2026-10-29 to 11-25):** #235, #249, #232/#234, #246, #238/#239, #242, voice mode phase 0 (#241),
  FIX_BOTTIE items 1-8, 11-13, 15-18, 20-22 and issues #214, #216-#218, #220, #221, #223-#226 (bullets 1-2), #228,
  #230, #231.

## Current state (summary; details in docs and git history)

- **Chat/providers:** oMLX, Ollama, OpenAI- and Anthropic-compatible remotes. Generation limits are in Settings (default
  12 rounds / 24 calls / 8,192 output tokens). `@kastellan:` requests go to a Kastellan agent (`docs/kastellan.md`).
- **Credentials:** one macOS keychain item, with session unlock by Touch ID or password. Localmail takes `lmk_` API
  keys, and paged PDF text works.
- **Composer:** Chat and Image tabs. Image has size tiers × five aspect ratios, and drafts survive tab switches.
- **Images:** hosted Qwen-Image-2.0; local Qwen-Image-2.1 through MLX Serve (`docs/qwen-image-2.1-local.md`); optional
  MOSS-Image on Apple MLX and NVIDIA CUDA (`docs/moss-image-local.md`). Base variants, Windows, lower-memory offload,
  and native Tauri UI clicks are unqualified.
- **Speech:** OS voices plus optional MOSS-TTS-Nano Ava/Adam (`docs/moss-nano-integration.md`). Push-to-talk dictation
  and the hands-free conversation (phase 0) use local Whisper and Silero.
- **Docs:** README, the user manual (`docs/manual/users/index.html`, second edition) and the programmer's manual
  (`docs/manual/developers/`) match `main` as of PR #307 (2026-12-18). Update them when a workflow or structure they
  name changes.
- **Packaging:** development-signed contained-Python arm64 DMGs only. No notarization or production release.
- **Linux image runtime (frozen, Roadmap 8.4):** two offline ARM64 rebuilds agree. The closure is complete
  (`docs/local-image-linux-clean-runtime-closure-review.json`). 66 licence-only blockers remain, and `licenseReviewed`,
  `assemblyEligible`, and `distributionReviewed` are false. No bundle assembly, profile, signing, or release exists.

## Validation (2026-12-21)

- Rust: `cargo test` passes 1078 library tests (43 ignored; the feature build was not rerun) plus the updater, adapter
  and transport suites. The ignored live Silero and Whisper tests passed earlier on 2026-12-18 and were not rerun
  (`cargo test --lib -- --ignored live_silero live_pinned_model_loads`). `cargo fmt` is clean.
  `cargo clippy --all-targets` prints 67 `warning:` lines (style lints, none new).
- Over 500 lines: 11 Rust non-test files, all over the cap before this work. The largest are `inference/settings.rs`
  (562), then `storage/export.rs` and `inference/openai/protocol.rs` (540 each). Frontend:
  `storage.ts` (583), `ProviderSettingsDialog.svelte` (539) and `+page.svelte` (513). Split each one when you next
  touch it. Close to the cap after PR #318: `migration_rollback_tests.rs` (497), `migration_rollback.rs` (474) and
  `storage/recovery.rs` (473).
- Frontend: `npm test` passes 613 tests (PR #318 touches no frontend file).
  `page-state-runs.test.ts` is 515 lines; split it when it is next touched.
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
