# Architecture and request flow

[Back to the manual index](index.md)

## Process model

```text
User
  v
Svelte components + PageState (untrusted WebView)
  | typed invoke() / bounded event channels / status polling
  v
Tauri commands (Rust authority boundary)
  |-- provider registry/adapters --> local or explicit cloud provider
  |-- Kastellan transport --------> kastellan-cli locally or over ssh
  |-- ConversationStore ---------> app-private SQLite and files
  |-- credential store -----------> operating-system vault
  |-- tool policy/dispatch -------> web, Localmail, protected Python
  |-- voice conversation --------> microphone capture + streaming speech
  `-- controllers ---------------> mic, speech, image worker, updater, diagnostics
```

TypeScript owns presentation and transient UI coordination. Rust owns authority: secrets, validation, durable state,
native handles/paths, outbound clients, policy, and limits. A disabled button is usability—not authorization.

## Startup and composition

`src-tauri/src/main.rs` calls `bottie_lib::run()`. `src-tauri/src/lib.rs` keeps only the module list, `AppState`,
`app_info`, `get_diagnostics`, and `run()`. `run` constructs `AppState`, opens storage and the controllers, registers
the `generate_handler!` command list, and starts background work. `AppState` is similar to a C# dependency-injection
container; Tauri injects `State<'_, AppState>` into commands.

The commands themselves live in feature modules:

| Module | Commands |
| --- | --- |
| `provider_commands.rs` | provider settings, credentials, connection tests, model discovery |
| `audio_commands.rs` | microphone capture, local speech, voice conversation |
| `local_image_commands.rs` | local image worker, model acquisition, and generation |
| `storage_commands/` | conversations, attachments, exports, backup and restore, generated assets |
| `web_search_commands.rs`, `kastellan/`, `updater.rs` | web search settings, Kastellan settings, updates |

`startup_tasks.rs` holds what `run()` spawns at launch: on a normal start, the automatic-backup staging sweep and daily
rotation (`schedule_automatic_backup`); when the store needs recovery, the recovery diagnostics
(`record_recovery_startup`) instead. When `providers.json` or the list of held API keys cannot be used, it also records
why (`record_unusable_settings`).

On the frontend, `src/routes/+layout.ts` disables SSR. `+page.svelte` constructs `PageState`, installs appearance and
development-preview helpers in `onMount`, calls `initialize`, and disposes lifecycle resources on teardown. Until the
native store status is known, `StorageStartup.svelte` shows "Checking local data…"; a status read that fails offers
**Check again** instead of opening the app. A store that needs recovery shows `StorageRecovery.svelte` and pauses
conversation and generation actions (see [Storage](storage.md#restore-and-recovery)).

## Frontend layers

- `src/lib/*.svelte`: focused components and callbacks.
- `src/lib/*.ts`: native DTO/adapters and reusable pure presentation helpers.
- `src/routes/*-state.svelte.ts`: feature async/reactive controllers.
- `src/routes/page-state.svelte.ts`: cross-feature composition.
- `src/routes/+page.svelte`: visual tree and app-shell interactions.
- `src/lib/styles/`: feature CSS imported by the shell.

`PageState` composes feature controllers rather than holding their state itself. The main owners are:

| Field | Controller | Owns |
| --- | --- | --- |
| `run` | `GenerationRunState` | the shared chat/image run counter, native cancel, Stop, and retire |
| `provider` | `ProviderSelectionState` | models, provider status/settings, tool availability |
| `image` | `ImageState` | Image tab options, image runs, generated-image actions |
| `history` | `ConversationState` | conversation list, lineage, search; `history.backups` is `BackupState` |
| `recovery` | `RecoveryState` | startup store status and guided recovery |
| `microphone`, `speech` | `MicrophoneState`, `SpeechState` | push-to-talk capture and local playback |
| `voice`, `voiceTurn` | `VoiceConversationState`, `VoiceTurnState` | hands-free session status and turn decisions |
| `kastellan` | `KastellanState` | live Kastellan progress, Stop, and Correct |
| `tools` | `ToolPreferenceState` | Memory, Web, and Email choices |

Chat streaming is `startChatGeneration` in `chat-run.ts`. Callers use the owning path, for example
`state.image.imageMode` or `state.history.backups.restoreBackup()`.

Put state at the narrowest owner: visual state in a component, operation state in a controller, cross-feature state in
`PageState`, durable state in Rust, and secrets/native session resources only in Rust.

## Native layers

- `lib.rs` and the `*_commands` modules: composition and narrow commands that translate IPC to domain calls.
- `generation*`, `tool_*`, `microphone/`, `speech/`, `voice/`, `image_generation/`, `local_image_worker/`,
  `localmail/`, `kastellan/`: domain state machines and policy.
- `inference/`: provider discovery and protocol adapters.
- `provider_registry.rs`: selects a normalized provider route.
- `storage/`: SQLite, app-private content, migrations, recovery, backup, and exports.
- `diagnostics.rs`: the bounded, redacted session diagnostics that Settings shows and can export.

Shared mutation uses Rust synchronization types. Blocking SQLite/file/model work must not block an async/WebView task.

## Chat flow

1. The composer changes transient state and derives availability from provider/model/capture/run state.
2. Page state persists a user turn and starts generation with a typed request and event channel.
3. Rust validates IDs, capabilities, attachments, tool choices, and concurrency.
4. The provider registry chooses an adapter; Rust builds context from storage without exposing paths.
5. The adapter streams normalized text, reasoning, usage, and tool events. Rust bounds and checkpoints durable state;
   the WebView receives display-safe events.
6. Tool requests pass through contract parsing, policy, dispatch, bounded rounds, and durable audit. Approved Python is
   exact and one-use. Round, call, and output-token limits come from the saved Generation limits. A round's calls are
   stored under `<round>:<provider call id>`, because some servers reuse their ids; the provider gets its own id back.
   Ollama sends no ids, so Bottie makes one per call.
7. Cancellation follows the native run identity through provider/tool work. Stop drops the run's task, so a tool call
   that is still open gets its result when the run is closed (`storage/tool_cancellation.rs`). `generation_end.rs` reads
   an error that arrives after Stop as the stop, not as a failure.
8. Completion/failure writes a terminal state; startup repairs interrupted runs.

Trace success, failure, cancellation, and restart. A stream that renders correctly but leaves durable `running` state
is defective.

### Stop on the frontend

Every native cancel goes through `sendNativeCancel(kind, runId)` in `generation-run.svelte.ts`. It never throws: a
rejection is logged and returns `false`. Stop goes through `PageState.sendStop` → `GenerationRunState.cancelActive`;
on failure it clears `cancellationRequested`, so Stop works again, and shows "Could not stop · press Stop to try again"
on the reply (or in the Image tab's feedback line). Once a terminal event arrives, `GenerationRunState.finalizing` is
set until the run finishes, so a late Stop or a cancel rejected during the history refresh cannot overwrite the run's
final text. A failed run clears any Stop text from the reply's meta line.

## Voice conversation flow

Hands-free mode is half-duplex: Bottie never listens while it thinks or speaks.

1. **Start conversation** calls `start_voice_conversation`. Rust cancels chat and image runs, stops playback, and opens
   capture in conversation mode (`voice/conversation.rs`).
2. While listening, the capture worker feeds the energy VAD (`microphone/vad.rs`). A Silero worker
   (`microphone/vad_gate.rs`) re-checks a trailing window about every 120 ms so noise does not end the turn early.
   The pure `EndPointer` (`microphone/endpointing.rs`) decides when the user has finished: a settled transcript,
   terminal punctuation, a long enough pause, speech that produced no words, or a hard silence cap. The capture's
   own 60 s ceiling still applies.
3. `VoiceConversationState` polls `get_voice_conversation_status` every 200 ms. `VoiceTurnState.reconcile` asks the pure
   `voiceTurnAction` (`src/lib/voice-conversation.ts`) for one of `submit`, `resume`, `end`, `too_long`, or `none`.
4. `submit` arms the reply (`arm_voice_reply`) and hands the final transcript to the ordinary send path. If the
   transcript does not fit the 32 KiB draft limit, the provider is not ready, the draft is not empty, or the send
   throws, the session ends and the transcript is kept in the draft where possible.
5. The generation path asks `VoiceSpeech` (`voice/mod.rs`) whether its run is spoken. `ChannelSink` feeds that run's
   `StreamingSpeechSession` (`speech/streaming.rs`), which reduces Markdown tokens to speakable sentences and plays them
   in order while the reply still streams.
6. When the reply has drained, the frontend calls `resume_voice_listening`. **Interrupt** (`interrupt_voice_turn`) stops
   playback and generation and returns to listening; **End conversation** (`end_voice_conversation`) ends the session.
   The reason a session ended stays below the microphone line until the next capture, discard, correction, sent
   message, or new chat (`VoiceTurnState.clearEndedFeedback`).

Speech-model failures carry a stable code to the microphone status and a path-free cause to Recent diagnostics
(`microphone/failure.rs`). A failed recognition ends the conversation with its reason instead of reopening the
microphone every turn.

## Providers and tools

`InferenceProvider` normalizes oMLX, Ollama, OpenAI-compatible, and Anthropic-compatible protocols. Capabilities—not
model-name guesses—control vision, audio, reasoning, and tools. Keep wire DTOs, pure normalization, and authenticated
network I/O separate so fixture tests do not need live services.

Tool schemas/validation live in `tool_contract/`, policy in `tool_policy.rs`, dispatch in `tool_dispatch.rs`, bounded
orchestration in `tool_loop.rs`, and persistence in storage tool/audit modules. Every tool needs a stable name, strict
arguments, output/deadline/round bounds, fixed errors, audit representation, and malformed-input tests.

A message that starts with `@kastellan:` skips the provider. `kastellan/` records a provider run for durability and
runs the task through `kastellan-cli session` in the background, streaming progress lines to `KastellanProgress.svelte`
and accepting Stop and Correct while it runs. See `docs/kastellan.md`.

## External runtimes

`python-runner/` and platform helpers implement a closed approved Python contract, not shell access.
`local-image-worker/` is reached through a versioned native protocol. Microphone/speech/image controllers keep opaque
session resources native. Speech models (Whisper and Silero) download only after explicit capture and load only after
their bytes match `runtime-assets.json` (`microphone/pinned_assets.rs`). Extend these existing controllers rather than
adding frontend shortcuts.
