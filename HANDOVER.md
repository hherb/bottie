# Bottie handover

Last verified: 2026-12-18 (branch `audit/storage-followup`).

## Start here

1. Check the PR list first. As of 2026-12-18, PRs up to #307 are merged. In review: PR #309, the storage slice of
   the follow-up audit (branch `audit/storage-followup`). Land all work through PRs.
2. **Next items.** None of the four open `FIX_BOTTIE.md` items can be done on this Mac alone:
   - **9** (Linux `main.py` left in /tmp): confirm on Linux first, then let the parent own and delete the workspace.
   - **10** (MOSS CUDA hash lock): generate `--require-hashes` requirements on the DGX and prove the install there.
   - **14** (answer links): click a link in the running app first; if dead, add a scoped opener.
   - **19** (batch export memory): low priority; stream conversations into the ZIP writer.

   Doable here: #308 (the lexical FTS triggers scan the whole index on every change; forgetting a long conversation
   takes seconds), #310 (a failed staged migration loses its cause; keyword-only memory search is not marked), then the
   next slices of the follow-up audit in `FIX_BOTTIE.md` (native tools, then workers), and the semantic-indexer causes
   added to #226. #226's last bullet (spawners outside `SPAWN_LOCK`) may have shown up once: on 2026-12-10 the Kastellan
   test `the_probe_runs_the_inbox_subcommand` timed out in one of three full `cargo test` runs on a heavily loaded Mac
   (details in the issue). If it recurs, do it.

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

2026-12-18 (storage slice of the follow-up audit, PR #309): schema 26 is new. It adds a data step and indexes, nothing
else.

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

2026-12-17 (#305, part of #306, PR #307, merged): speech-model failures now say why in Recent diagnostics.
`SpeechFailure` (`microphone/failure.rs`) carries the stable code plus a path-free cause from `pinned_assets.rs`, Silero
and Whisper; the microphone status still gets only the code. `FailureLog` records each failure (code and cause) once per
capture, and a lasting one not again in later captures, so eight windows a second cannot flood the 100-entry history.
`microphone/native_log.rs` is the process `log` logger (whisper-rs feature `log_backend`): it keeps the first
whisper.cpp error line per thread. `strict_native_call` uses it to fail the one Silero call that reports a failed
compute as success. A panic no longer ends the release-gate worker or the recognition worker: it is reported, and the
model is loaded again (the gate's at most once per capture). `process_job` takes a `Recognizer` trait, so a scripted
recognizer now pins what it publishes. #306: if sending a voice turn throws, the session ends with "not sent" while the
turn is still the draft, and the composer is unlocked again; any other exception leaves a message too.
`transcription.rs`'s tests moved to `transcription/tests.rs`.

2026-12-15 (#302, #303, #247, PR #304): the reason a voice conversation ended now stays on screen. `MicrophoneControl`
shows it below the microphone line once no session is active, and also shows the error of a conversation that could
not start, which was invisible too. `VoiceTurnState.clearEndedFeedback` drops it on the next capture, discard,
correction, sent message or new chat; the "Transcript added" line now clears on the last two as well. If a failed turn
left no error of its own and cannot resume, the resume error is shown. An over-limit turn waits for a reply that is
still speaking before it ends the session, since ending stops playback. Silero inference failures now reach
`speechDetectionErrorCode` from both workers, and the next successful inference clears them. The VAD frame trace lost
its 64-frame cap, so no frame is dropped: the capture's 60 s ceiling already bounds it, and a dropped frame counted as
silence, which could end a turn early. #303's mutations are pinned. The layout was checked in the browser preview with
injected feedback, not in the native app.

The review of PR #304 (2026-12-16) added: a failed recognition now ends the conversation with its reason, where it used
to say "nothing was heard" and reopen the microphone every turn; a turn that does not fit the draft is no longer said
to be copied into it; a finished dictation says "Silence filter unavailable" too; a refused transcript correction is
reported. The voice test statuses moved to `page-state-voice.fixtures.ts`. Filed instead of fixed: #305 (speech
failures leave no cause or log) and #306 (unreachable quiet-input hint, console-only turn error).

2026-12-12 (#240, PR #301): the voice test gaps from the phase-0 review are closed. A finished conversation turn whose
transcript is over the 32 KiB draft limit no longer resumes listening over it: `voiceTurnAction` returns `too_long`
and the session ends with the transcript kept. This is a guard only: native capture caps a transcript at 4,000 bytes
(`MAX_TRANSCRIPT_TEXT_BYTES`). New tests: six `EndPointer` cases, a split code fence in `SpeakableReducer`,
multi-frame `PcmQueue` downsampling, the real 200 ms voice poll and the `voiceReconciling` drop (fake timers), and an
ignored test that runs the real Silero model on `docs/voice-mode-parts/samples/kokoro-fp32-short.wav` to pin
whisper.cpp's centisecond unit. `EndPointer` derives run confirmation instead of storing it. Splits by verbatim moves,
apart from two clippy fixes in the moved code: `speech/streaming.rs` (983 → 290, plus `streaming/text.rs` for the pure
text shaping and `streaming/tests.rs`), `microphone/endpointing.rs` (670 → 306) and `speech/audio_owner.rs`
(558 → 488) moved their tests into child `tests.rs` files. Kept on purpose (agreed with the user): the 32 KiB
streamed-reply cap still counts raw provider bytes, code included. `push_delta`'s raw cap is what bounds the channel
to the speech worker. The default 8,192-token output limit is about the same size as the cap, so only a reply near
that limit reaches it.

Earlier work, with details in the PRs, `FIX_BOTTIE.md` status lines and git history:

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

## Validation (2026-12-18)

- Rust: `cargo test` passes 1036 library tests (43 ignored; the feature build was not rerun) plus the updater, adapter
  and transport suites. The ignored live Silero and Whisper tests pass
  (`cargo test --lib -- --ignored live_silero live_pinned_model_loads`). `cargo fmt` is clean.
  `cargo clippy --all-targets` prints 67 `warning:` lines (style lints, none new).
- Over 500 lines: 11 Rust non-test files, all over the cap before this work. The largest are `inference/settings.rs`
  (562), `storage.rs` (541), then `storage/export.rs` and `inference/openai/protocol.rs` (540 each). Frontend:
  `storage.ts` (583), `ProviderSettingsDialog.svelte` (539) and `+page.svelte` (513). Split each one when you next
  touch it.
- Frontend: `npm test` passes 613 tests; `npm run check` is clean. `page-state-runs.test.ts` is now 515 lines;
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
