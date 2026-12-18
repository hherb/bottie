# Bottie handover

Last verified: 2026-12-17 (branch `fix/issues-305-306-speech-causes`).

## Start here

1. Check the PR list first. As of 2026-12-17, PRs up to #304 are merged and PR #307 (#305, part of #306) is
   in review. Land all work through PRs.
2. **Next items.** None of the four open `FIX_BOTTIE.md` items can be done on this Mac alone:
   - **9** (Linux `main.py` left in /tmp): confirm on Linux first, then let the parent own and delete the workspace.
   - **10** (MOSS CUDA hash lock): generate `--require-hashes` requirements on the DGX and prove the install there.
   - **14** (answer links): click a link in the running app first; if dead, add a scoped opener.
   - **19** (batch export memory): low priority; stream conversations into the ZIP writer.

   Doable here: the follow-up audit in `FIX_BOTTIE.md` "Not audited yet". #226's last bullet (spawners outside
   `SPAWN_LOCK`) may have shown up once: on 2026-12-10 the Kastellan test `the_probe_runs_the_inbox_subcommand` timed
   out in one of three full `cargo test` runs on a heavily loaded Mac (details in the issue). If it recurs, do it.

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

2026-12-17 (#305, part of #306, PR #307): speech-model failures now say why in Recent diagnostics. `SpeechFailure`
(`microphone/failure.rs`) carries the stable code plus a path-free cause from `pinned_assets.rs`, Silero and Whisper;
the microphone status still gets only the code. `FailureLog` records each failure (code and cause) once per capture, and
a lasting one not again in later captures, so eight windows a second cannot flood the 100-entry history.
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

Earlier work, with details in the PRs, `FIX_BOTTIE.md` status lines and git history:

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

## Validation (2026-12-17)

- Rust: `cargo test` passes 1027 library tests (43 ignored; the feature build was not rerun) plus the updater, adapter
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
