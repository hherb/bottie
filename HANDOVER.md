# Bottie handover

Last verified: 2027-01-01 (branch `fix/issues-358-363-settings-file`, from `main` at PR #360's merge).

## Start here

1. Check the PR list first. As of 2027-01-01, PRs up to #360 are merged. In review: PR #366 (#358 and #363; branch
   `fix/issues-358-363-settings-file`). Land all work through PRs.
2. **Next items.** None of the four open `FIX_BOTTIE.md` items can be done on this Mac alone:
   - **9** (Linux `main.py` left in /tmp): confirm on Linux first, then let the parent own and delete the workspace.
   - **10** (MOSS CUDA hash lock): generate `--require-hashes` requirements on the DGX and prove the install there.
   - **14** (answer links): click a link in the running app first; if dead, add a scoped opener.
   - **19** (batch export memory): low priority; stream conversations into the ZIP writer.

   Doable here: the last slice of the follow-up audit in `FIX_BOTTIE.md` (workers). Of #226 only the spawners
   outside `SPAWN_LOCK` are left. That may have shown up once: on 2026-12-10 the Kastellan test
   `the_probe_runs_the_inbox_subcommand` timed out in one of three full `cargo test` runs on a heavily loaded Mac
   (details in the issue). If it recurs, do it.

   Decide first, filed by PR #366: #365. A missing `providers.json` counts as a first start, so a key that is still in
   the vault goes to the default endpoint. Holding it, as for a damaged file, costs retyping the keys after a reset.
   Also filed by its review: #367. The first-run screen does not say that a damaged file reset the Web restrictions.

   Also filed by PR #360 and its review:
   - #359: the conversation exports do not say that a reply was cut at the output limit.
   - #361: the reason a generation failed disappears from the reply once it is reloaded from the store.
   - #362: a tool call cut at the output limit is reported as an invalid tool call, or runs without arguments.
   - #364: the key warnings in Settings are untested, and a cancelled unlock can be followed by a second prompt.

   Filed by the native-tools audit (PR #356):
   - #352: Stop during a tool. The tool keeps running, its audit row gets no result, and Stop can be stored as
     Failed.
   - #353: a restore does not see a running Kastellan task.
   - #349 (credentials: the unlock prompt can block the main thread, one bad keychain item locks all, dropped
     causes), #354 (web fetch: a cut page is not marked, XHTML `<script/>`, slow deep nesting) and #355 (schemas
     looser than the validators, two OpenAI stream variants).
   - #357, left by the review of PR #356: a wrapper hidden until a script shows it comes out empty,
     `finish_reason: "error"` is ignored, characters the approval dialog may draw differently, and test gaps.

   Also doable here, filed by the review of PR #328:
   - #334: folders a restore renames into place are not synced; test gaps left by PR #328. Two gaps are closed: the
     restore's check of its staged copy is pinned by `Fault::CheckStagedCopy`, and `hidden_files` matches the
     prefix constants.
   - #337, filed by the review of PR #336: three test gaps around the sidecars a backup left aside, and the one case
     in which a copy of a replaced backup can still receive them.

   Needs the running app: #317. A store that fails to open or update returns an error from Tauri's setup hook, which
   panics, so Bottie closes with no window and no message. None of the `migration_failed` or `newer_schema` texts can
   reach the user until that is fixed; `storage-failures.log` is the only trace.

   Decide with #317: #322. The migration lock waits without limit, does not cover the creation of a new store, and does
   not stop an older Bottie that already has the store open. Closing that needs a lock held while the app runs, and a
   way to tell the user why a second Bottie does not start.

   **Owed by the user:**
   - Deploy the website (`website/README.md`). The merge of PR #341 alone does not change bottie.org: until then it
     runs the build deployed last, with the React version that has the critical alert.
   - Run the app once on SvelteKit 3 (`npm run tauri dev`, then a packaged build). PR #345 was checked in a browser
     only.

   Doable here, left by PR #345:
   - #343: Svelte 5.63 deprecates `class:` directives and `{@const}`; 81 warnings in the check, build and test output.
   - #346: Rolldown's platform packages ship a `THIRD-PARTY-LICENSE` file that the notice collection does not pick up.
   - #347: the macOS packaged Python proof failed in the CI of PRs #345 and #360 ("The XPC-owned runner survived its
     client process") and passed on both reruns. Not known: slow runner, or a runner that really outlives its client.
     On macOS only the XPC service's connection handler kills the runner early; else it stops at its 30 s deadline.
   - #338: LocalMail uses the `ring` provider that rustls 0.23.48 deprecates, so `Cargo.lock` holds rustls at 0.23.47.
   - Dependabot alerts still open, none reachable (see 2026-12-26 below): `glib`, `transformers` (two files) and
     `pillow`.

   Owed for PR #360: click through a changed endpoint in Settings (the warning under the key field, and an unlock prompt
   that is cancelled), and see one reply cut by a real provider (set a low output limit in Settings).

   Owed: PRs #324, #328, #335 and #336 ran on macOS only, and their backup, restore and recovery were not clicked
   through in the running app.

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

2027-01-01 (#358, #363, PR #366): no schema change. The user decided on 2027-01-01 that a key is held until it is
entered again.

- #358: when `providers.json` cannot be read, parsed or validated at the start, Bottie runs with the built-in settings
  and holds the OpenAI, Anthropic and Qwen Image keys (`held_keys.rs`, which wraps the vault). Reading a held key fails
  with the reason; Settings says so under the key field; Recent diagnostics gives the reason (for a JSON error the line
  and column), never the content of the file. Entering or removing a key ends the hold for that key.
  `held-api-keys.json` keeps the hold across restarts, because the page writes a good settings file soon after the
  start. A list that cannot be read holds all three, and Recent diagnostics says so.
- The unusable file is renamed to `providers.json.unusable` (one copy, the latest), because the next save would replace
  it. The lost endpoints can be looked up there.
- `atomic_file.rs` (moved out of the Kastellan config, plus a sync of the folder on Unix) now writes `providers.json`,
  `kastellan.json` and the list. A symbolic link stays a link. `localmail.json` and `local-audio.json` are still written
  in place; a damaged `localmail.json` already sends no key anywhere.
- #363: `SettingsFile` is the path inside a mutex, so nothing can write the settings without the lock. A provider
  selection waits while an unlock prompt for a removed key is open; a chat with a local model does not. A cloud chat
  reads the vault and waits too.
- `AppState.credentials` has the type `HeldKeyStore`, so the compiler refuses the bare vault there.
- Limits: if the list of held keys cannot be written, the hold ends with the app once the settings have been saved (the
  diagnostic says that the hold could not be stored). An older Bottie does not know the hold.
- `inference/settings.rs` is below the cap: its tests moved to `settings_tests.rs` (verbatim, plus one new test).
- Filed by the review: #367 (the first-run screen does not say that a damaged file also reset the Web restrictions).
- Not exercised: the running app. To try it, quit Bottie, cut `providers.json` short, start it and open Settings.

2026-12-30 (#348, #350, #351, PR #360): schema 29. The three behaviours were decided by the user on 2026-12-29.

- #348: saving another endpoint (OpenAI, Anthropic, Qwen Image) or Localmail origin removes the saved key, and does so
  before the endpoint is written (`credential_endpoints.rs`, `update_connection`). A vault that refuses therefore leaves
  the old endpoint with its key. A key that is removed is not put back when a later step fails; the error names it. A
  renewed certificate on the same origin keeps the key. Settings warns beforehand; its comparison (`endpointChanged` in
  `credential-status.ts`) is only for that warning, the native side decides.
- Found on the way: when a key could not be stored, the page kept the settings from before the save, and the next Web
  toggle wrote the old endpoint back. `saveSettingsThenKeys` now reports the saved settings in that case too.
- #350: the tool loop stores a call as `<round>:<id>` and returns the provider's own id (`ToolLoopState::begin_round`).
  An id repeated inside one round fails the reply before any call of that round runs.
- #351: the adapters report a cut reply through `StreamSink::output_limit_reached`; `provider_runs` keeps the mark, and
  "Stopped at the output limit" stands before the time and token count. For Anthropic a full context window counts too.
  A round that goes on with a tool call is not marked. Replies stored before schema 29 are not marked.
- `finish_reason` values other than `length` are still ignored (#357).
- The review of the PR found, and the PR now fixes: a save that failed part-way did not say what was saved and which key
  was gone, and Localmail's settings kept showing the old origin and key. The error waited for the model discovery.
  A key status that could not be read showed as "No credential configured". The mark's way into the store and the
  settings command had no test.

2026-12-28 (native-tools slice of the follow-up audit, PR #356, merged): no schema change, no frontend change.

- Five reviewers read the credentials, tool arguments, generation cancellation, web-page extraction and provider
  tool-call decoding. What is fixed was first reproduced by a failing test, apart from the Ollama limit. What is
  filed (#348 to #355) was read in the code, not reproduced.
- Web fetch: a page of 17 KB could make the HTML parser build 2.25 million nodes (about 18 million at the 48 KiB
  limit). The parser now runs behind `extraction/bounded_dom.rs`, which counts nodes and attributes, feeds the
  parser one tag at a time, and stops it and refuses the page as malformed past twice the largest source size.
  `html5ever` is a direct dependency for that, at the version `dom_query` already used.
- Web fetch text: `<noscript>` is read as a browser with scripting reads it, so markup left open in it no longer
  takes the rest of the page. `dt`, `dd`, `header`, `nav`, `main`, `footer`, `option` and others end a line or a
  paragraph (`Price40` before), and a `<br>` in `<pre>` is a line end. `[hidden]`, `noembed`, `noframes` and elements
  whose own style hides them are dropped. The page title is the first `title` outside an SVG.
- OpenAI-compatible and oMLX: an error object sent in place of a stream chunk fails the reply with the provider's
  message. Before, it was read as an empty chunk, and with `[DONE]` after it a cut-off reply was stored as complete.
  Also accepted now: `"tool_calls": null`, an id or type repeated as `""`, a call without a type, and `""` as the
  arguments of a tool that takes none.
- Ollama: at most 64 tool calls in one response and 64 KiB of arguments per call (`MAX_STREAMED_TOOL_CALLS` in
  `inference/limits.rs`, shared by the three adapters).
- Anthropic: what a block starts with counts toward the round's text limit, at most 1,024 blocks of a response
  are kept (a block of an unknown type is dropped and does not count), and a text block without text is not sent
  back with the tool results.
- Python: source with an encoding declaration other than UTF-8 in its first two lines, a carriage return on its
  own, or a direction control is refused (`runs_as_shown` in `tool_contract/python.rs`). Each made Python run
  something other than the approval dialog showed; the first two were confirmed on CPython 3. Invalid Python
  arguments are reported as invalid, no longer as a failed approval.
- `inference/openai/protocol.rs` is below the cap: its stream half moved to `protocol/stream.rs` (a verbatim move).
- The review of the PR found, and the PR now fixes, each reproduced by a failing test first:
  - The first node limit handed the parser one stand-in element for every node over the budget. `html5ever` finds
    its place by element names, so a page of 5 KB made it panic (`no current element`) in the generation task. The
    sink now builds real nodes and only counts; `parse_html` stops between two tags.
  - Attributes did not count, and the parser copies them with each reopened element. They count as nodes now.
  - `backface-visibility: hidden` was read as `visibility: hidden` and dropped visible text. A `title` that the
    parser moved into the body was lost.
  - OpenAI-compatible and oMLX: an event that is itself an error object (`"object": "error"`) fails the reply,
    `false`, `0` and `[]` in `error` are no error, and an error without a message names its `type` or `code`.
  - A refused Python call told the model "The approved Python request is no longer valid". The message and the
    schema now name the rules.
- Not exercised: any of this in the running app or against a real provider. The server behaviours behind the four
  accepted OpenAI variants were recalled, not checked against a server.

2026-12-28 (SvelteKit 3, #342, PR #345, merged): no schema change, no Rust change.

- SvelteKit 3.7.0 with `adapter-static` 4.0.2, the Svelte plugin 7.4.0, Vite 8.4.6, Svelte 5.63.0 and TypeScript 6.0.3.
  This closes the four `@sveltejs/kit` alerts and the `cookie` one. Node 22.17 or later is required (`package.json`,
  README, programmer's manual); the workflows ask for Node 22 and get its newest release.
- Done by `npx sv migrate sveltekit-3`, then checked by hand. `svelte.config.js` is gone: its options are in
  `vite.config.js`. `tsconfig.json` extends `$app/tsconfig`, which SvelteKit writes into `node_modules/$app` when Vite
  or `svelte-kit sync` starts, so a fresh checkout needs no extra step. The effective compiler options are the same.
- `$lib` no longer exists. All 269 imports are `#lib/<file>` with the file's extension (`#lib/chat.ts`,
  `#lib/Icon.svelte`), resolved by `imports` in `package.json`. The app imports no `$app/*` module, so nothing else
  changed in `src/`.
- SvelteKit 3 looks for a new deployment by fetching `_app/version.json` every hour and at each window focus. The
  hourly timer is off (`version.pollInterval: 0`). The focus check cannot be switched off: the app's `connect-src`
  policy refuses it, which prints two console errors per focus and changes nothing else. Seen with the build served
  under the policy of `tauri.conf.json`; the page itself loads without a violation.
- npm could not move the old lockfile to SvelteKit 3 (`ERESOLVE`), and a fresh lockfile would also have moved Tauri's
  CLI and API, `markdown-it` and `prettier`. So only the entries of `@sveltejs/*`, `svelte`, `svelte-check`,
  `typescript` and `vite` were deleted from `package-lock.json` before `npm install`; every other pin stayed.
- Vite 8 builds with Rolldown and Lightning CSS instead of esbuild and Rollup: 129 npm paths, down from 157.
  `third-party-notices.mjs` takes the licence text of their platform packages from the parent package, as it did for
  esbuild and Rollup. `lightningcss 1.33.0` is MPL-2.0; its review was approved on 2026-12-28 and is recorded (#344).
- #342: the workflow `workflow-guard.yml` runs `scripts/windows-workflow-steps.test.mjs` on Linux for every pull
  request that changes a workflow or the test.
- Not exercised: the app in a Tauri window, on any system, and a packaged build. The Linux and Windows package smoke
  workflows build the frontend in the PR's CI.

2026-12-27 (Dependabot alerts of the build tools and the website, #340, PR #341, merged): no schema change, no Rust
change.

- App: `vite` 6.4.6, `vitest` 4.1.12, `@sveltejs/kit` 2.70.4, `adapter-static` 3.0.11, `devalue` 5.9.4 and
  `source-map-js` 1.3.0; `package.json` is unchanged. The critical `vite` alert needs a dev server open to the network,
  which Bottie has only while `TAURI_DEV_HOST` is set.
- Website: React 19.3.1, `vinext` 1.4.9 (from a beta), `vite` 8.1.7, `wrangler` 4.177.0 and the Cloudflare plugin. The
  new `wrangler` needs Node 22.19, which `package.json` and the README now say. The old and new builds render the same
  page: text, links, metadata and CSS. Left: `fflate` in the social-card generator that `vinext` ships (`npm audit`
  only); the site uses a static `og.png` and never runs it.
- The new website build imports `cloudflare:workers`, which Node cannot load. So `npm test` there now builds the site
  and runs the built worker in the Workers runtime through wrangler's `createTestHarness`, with the configuration that
  the build writes for `wrangler deploy`. `npm run start` now runs `wrangler dev`, because `vinext start` cannot load
  the build either. `npm run dev` works again: the old `wrangler` was too old for the `compatibility_date` in
  `wrangler.jsonc`. `vite.config.ts` no longer repeats `nodejs_compat`, which the deploy configuration listed twice. No
  CI job builds or tests the website; run its README's checks after a change there.
- #340: GitHub fails a `pwsh` step only on a PowerShell error or on the exit code of the last program it ran. The two
  contract steps that the issue lists now use Bash. Its four other steps, and five that it does not list, set
  `$PSNativeCommandUseErrorActionPreference = $true` and stop at the first program that fails. A failing command was
  tried with PowerShell 7.7 on macOS (plain, through a script like `npm.ps1`, piped, in `try`/`finally`). The changed
  steps of the AppContainer and Python provenance workflows pass on Windows in the PR's CI. The Windows distribution
  and Store MSIX workflows run only by hand or from a release, and have not run with the change.
- `scripts/windows-workflow-steps.test.mjs` fails for a new PowerShell step without that preference, also in a matrix
  job and for a step that only calls `& $tool`. It runs in `npm test` and in no CI job (#342), so run `npm test` after
  a workflow change. It does not see other programs such as `git` or `tar`.
- The Linux step "Build and stage the first runtime" of the provenance workflow now names Bash, which adds `pipefail`;
  `tee` hid a failing `node` there.
- After an npm update, run `node scripts/dependency-inventory.mjs`, then
  `node scripts/third-party-notices.mjs --collect`, then `dependency-inventory.mjs` again. The licence texts are stored
  per exact version; `--collect` takes the versions from the inventory, and the inventory hashes the two files that
  `--collect` writes. `notices:check` fails without it.

2026-12-26 (runtime Dependabot alerts, PR #339, merged): no schema change.

- Reachable and fixed: `markdown-it` 15.2.1. A reply of 80 KB of `a://` or 140 KB of email addresses, one per line,
  froze the window for 1 to 2 seconds, again for each streamed update. `performance.test.ts` pins four such inputs
  (`npm run performance:frontend`; `npm test` skips it).
- Reachable, with little effect, and fixed: `rustls` 0.23.47. GHSA-2mjx-qc3c-rqvc applied to every TLS 1.3 connection,
  but nobody on the network could alter or complete a handshake with it. Its other alerts need features Bottie does not
  use.
- Not reachable, updated anyway: `zip` 9.10.1 (the DOCX reader never unpacks to disk and refuses links and encrypted
  entries), `cookie` 0.18.4, and Wasmtime 48.0.7 in the Python helper, which compiles for Pulley. The updater's `zip`
  feature is off, which removes `zip` 4.6.1; Bottie publishes no zipped update.
- Not reachable and still open: `glib` (Linux; needs a Tauri without gtk 0.18; only `glib` itself uses the unsound
  iterator), `transformers` in the Diffusers proof requirements and the MOSS CUDA installer's requirements (Bottie never
  runs `transformers serve`; new pins need the CUDA proofs again) and `pillow` (no fixed release; Bottie does not use
  `ImageMath`).
- A DOCX that names an entry twice is now refused. Before, Bottie read the last `word/document.xml`, and another reader
  may show the first.
- The Windows AppContainer job was green while its three script test files failed to parse (Windows line endings after
  `#!`). `.gitattributes` now keeps `.mjs` files and the AppContainer sources on LF, and the job stops at the first
  failing command.
- `dependencies:check` had failed on `main` since PR #313. Run `node scripts/dependency-inventory.mjs` after a change to
  a file listed under `inputs` in `dependency-inventory.json` (lockfiles, manifests, `semantic_indexer.rs`, release
  scripts and workflows). No pull-request job runs that check; the release gate does.
- Not exercised here: an update installed by the updater without its `zip` feature, on any system.

2026-12-25 (#333, PR #336, merged): no schema change. `install_backup` moved to `storage/earlier_backup.rs`.

- A sidecar (`-wal`, `-shm`, `-journal`) that a manual backup moves aside from the backup it replaces is named
  `.bottie-earlier-backup-<uuid>-<stamp>.sqlite3<ending>`. The stamp is a hash of the backup's name plus its length
  and modified time.
- Before each manual backup, the backup command settles the stamped files in that folder
  (`settle_sidecars_left_aside`). One whose backup is still there with the same length and time goes back beside it,
  as after a Bottie killed before the new backup took its place. Any other is removed, and so is every `-shm`. Where
  a sidecar with content is already beside the backup, that one stays and the file left aside is removed; an empty
  one is replaced. Each outcome is logged. A file that could not be settled raises the "Files of an earlier backup
  were left aside" diagnostic and is tried again by the next backup into that folder. The diagnostic counts files
  that can hold commits apart from files that only could not be removed.
- The name in the stamp is hashed in lower case, for volumes that ignore case. A file of that name with another
  length or time is the backup, replaced or changed, so the sidecar is removed. Only when no file has that name is a
  file of the same length and time taken for the backup: the user renamed it, or the folder spells the name another
  way.
- Found by the final review and fixed. An empty `-wal`, as a read-only open leaves one, counted as a newer sidecar,
  so the WAL left aside was removed. The sidecars of a replaced backup went to a Finder copy of it. A file that
  could not be examined counted as absent, so a WAL could be removed after a read error: now nothing is removed
  while a file in the folder cannot be examined, and a backup over an earlier one that cannot be examined fails
  before it moves anything. A hand-made name with a stamp of the right length that is not hex made every backup
  into that folder fail.
- After a failed backup the WAL and the journal are each tried, and the message names every hidden file that stayed
  and what to rename it to. The log gets the endings only.
- Limits: a file with the unstamped name of the builds of 2026-12-24 and 12-25 is not touched. Two backups of one
  length written within one step of the file system's clock look the same. A second Bottie replacing a backup in
  the same folder at the same instant is not guarded against. A leftover after a successful backup is still only
  logged at that time; the next backup into the folder settles it. A copy can still receive the sidecars of a
  replaced backup when no file in the folder has the backup's name any more (#337).
- Not exercised by a test (#337): a journal whose rename back fails (the fault fires for the WAL only; the message
  for it is tested), an entry that the folder cannot list, and the command's call of the settle step and its
  diagnostic, which need the dialog.

Earlier work, with details in the PRs, `FIX_BOTTIE.md` status lines and git history:

- **Restore follow-ups (2026-12-24 to 12-25, PRs #324, #328, #335):** a restore updates its copy of the backup in a
  private `.bottie-restore-staging-<uuid>` folder (`restore_staging.rs`). A restore that fails before the live store
  changes says so. A backup that could not be read is not called invalid (`CheckFailed::could_not_read`). Restores sync
  every commit and unpacked file. A new backup no longer inherits the sidecars of the one it replaces. `StorageError`
  carries a path-free cause for the failure log (`because`, `during`, `log_text`), and paused starts, passed-over
  recovery points and marker errors log theirs. An index failure that cannot be stored is kept in memory
  (`unsaved_semantic_failure`) and lost at the next start. A marker left by a build from before PR #324 that was killed
  during a staged migration is taken once for the live store's. Not exercised by a test: the command-layer changes that
  need the dialog, a real I/O error in the middle of a check, and a power loss (#334).
- **Staged migration (2026-12-21 to 12-23, PRs #318, #320; contract in `MIGRATION-ROLLBACK.md`):** every exit of the
  staged migration logs a path-free `step: cause` line to stderr and to `storage-failures.log` beside the store
  (`error/failure_log.rs`, 64 KiB, then it starts over). An interrupted update whose recovery point is bad retries
  from the live store instead of locking the user out. One process at a time prepares the store
  (`migration_rollback/lock.rs`); where the file system has no locks, the start logs that and goes on.
  `replace_database` moves the WAL aside with the live file and puts it back first. A store, marker or data folder
  that cannot be examined fails the start instead of looking like a first start. Five unix-only tests make a folder
  read-only or a store unreadable, so they fail when run as root. Not exercised by a test: a failed rename of the live
  main file inside `replace_database`, an unreadable recovery-folder entry, a lock wait that a signal interrupts, and
  the lock on Windows and Linux.
- **Semantic counters and migration causes (2026-12-20, PR #315, schema 28):** the chunk triggers keep the progress
  counters by adding and subtracting instead of recounting for every chunk; `memory_semantic_tests/counters.rs` pins the
  counts and the cost. The validators return `CheckFailed`, which has no `From` for `StorageError`, so a bare `?` cannot
  drop its cause.
- **Lexical triggers (2026-12-18, PR #313, schema 27):** they delete by rowid through `memory_lexical_rows` instead of
  reading the whole index; `memory_lexical_tests/rowids.rs` pins the step count. When semantic search fails, the memory
  tools return `keywordOnly: true`.
- **Chunks and indexes (2026-12-18, PR #309, schema 26):** `chunks_for_text` no longer stores repeats after a whitespace
  run, loses the text after one, or starts a chunk at every character of text without whitespace; schema 26 repairs
  stored chunks. It also indexes every foreign key (`every_foreign_key_column_leads_an_index`). A marker left by the
  previous build no longer locks out the next one. Search keeps the selected branch when it has a match. Tests use
  `CURRENT_SCHEMA_VERSION`, not a number.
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
  (`docs/manual/developers/`) were last checked as a whole against `main` as of PR #307 (2026-12-18); later PRs updated
  the parts they changed. Update them when a workflow or structure they name changes.
- **Packaging:** development-signed contained-Python arm64 DMGs only. No notarization or production release.
- **Linux image runtime (frozen, Roadmap 8.4):** two offline ARM64 rebuilds agree. The closure is complete
  (`docs/local-image-linux-clean-runtime-closure-review.json`). 66 licence-only blockers remain, and `licenseReviewed`,
  `assemblyEligible`, and `distributionReviewed` are false. No bundle assembly, profile, signing, or release exists.

## Validation (2027-01-01)

- Rust: `cargo test` passes 1221 library tests (44 ignored; the feature build was not rerun) plus the updater, adapter
  and transport suites; the 19 ignored tests of `generation_tools_tests` pass too (18 need loopback access,
  one a live oMLX). The ignored live Silero and Whisper tests passed earlier on 2026-12-18 and were not rerun
  (`cargo test --lib -- --ignored live_silero live_pinned_model_loads`). `cargo fmt` is clean.
  `cargo clippy --all-targets` prints 66 `warning:` lines (style lints, none new). The Python helper's 11 tests pass on
  Wasmtime 48.0.7 with the real runtime (`BOTTIE_PYTHON_WASI_RUNTIME`, `--release -- --include-ignored`; without
  `--release` a busy Mac can hit the 30 s limit).
- Over 500 lines: 8 Rust non-test files, all over the cap before this work. The largest are `storage/export.rs` (540)
  and `storage/attachments.rs` (532). Frontend: `storage.ts` (584) and `+page.svelte` (517). Split each one when you
  next touch it. Close to the cap: `migration_rollback_tests.rs` (500), `credentials.rs` (498),
  `ProviderSettingsDialog.svelte` (498), `python_execution_tests.rs` (493),
  `semantic_indexer.rs` (492), `memory_semantic.rs` (490) and `migration_rollback.rs` (476).
- Frontend: `npm test` passes 632 tests, `npm run performance:frontend` 7 (not rerun). `npm run check` reports 0 errors
  and 81 deprecation warnings (#343). The website passes its 2 (not rerun for PR #366). `page-state-runs.test.ts` is 515
  lines; split it when it is next touched.
- `dependencies:check`, `notices:check`, `release:assets:check` and `format:check` pass. No inventory entry is
  `review-required`; the release-candidate gate itself was not run.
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
