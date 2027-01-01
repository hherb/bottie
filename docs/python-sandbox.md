# Python sandbox feasibility slice

Status: the standalone runner, its inner denial tests, development-only macOS, Windows, and Linux containment proofs,
official-source runtime provenance with packaged macOS app containment plus installed Windows MSI and Linux DEB
containment, credential-free protected-package comparison and three-platform aggregate contracts plus macOS
staging/inspection and
shipping-containment producers plus Linux protected-DEB and Windows protected-MSI inspection/installed-containment
producers, the
approval-required native proposal/review contract, a process-local one-use
approve/deny lifecycle, provider-neutral async wait/resume,
append-only durable audit, explicit oMLX, Ollama, OpenAI-compatible, and Anthropic-compatible mappings, and
selected-lineage execution-result presentation are implemented. The native waiter also publishes bounded approval
lifecycle events to the existing WebView review state. An approved exact mapped-provider call can now cross the
provider-neutral Rust execution boundary into the helper's bounded private-pipe protocol through Linux containment, a
macOS XPC client, or a Windows AppContainer controller. Only an explicitly marked development bundle advertises the
tool, and only on a discovered tool-capable mapped-provider route. Credential-free macOS producers can now stage and
inspect an opt-in unsigned protected app after candidate acceptance, then verify and exercise an already signed copy.
The protected macOS, Linux, and Windows distribution workflows have separate optional same-revision compositions for
those inputs; their default paths remain unchanged. None of the protected compositions has been dispatched. Bottie
does not ship a Python tool.

## Chosen core

Bottie can run generated Python through a separate Rust helper that embeds CPython/WASI in Wasmtime. The helper uses
Wasmtime's Pulley interpreter target so the guest does not require native WebAssembly JIT execution.

```text
future native tool dispatcher
        |
        | bounded JSON over private pipes
        v
bottie-python-runner process
        |
        | explicit WASI capabilities only
        v
CPython/WASI -> read-only /runtime + read-only /work/main.py
```

The helper accepts source and a user-visible purpose through stdin. It never places source in a shell command or
process argument. It returns one bounded JSON result and replaces internal Wasmtime errors with stable statuses.
Paths, traps, and WebAssembly backtraces do not cross that boundary.

The macOS proof adds an outer native boundary without changing this portable contract:

```text
transient proof host.app
        |
        | private XPC connection
        v
App-Sandboxed service.xpc (no file/network entitlements)
        |
        | private stdin/stdout/stderr pipes
        v
inherited-sandbox bottie-python-runner -> CPython/WASI
```

The runner currently enforces:

| Resource                  | Limit or policy                                         |
| ------------------------- | ------------------------------------------------------- |
| Request JSON              | 256 KiB                                                 |
| Python source             | 32 KiB UTF-8                                            |
| Execution purpose         | 512 Unicode scalar values                               |
| Wall time                 | 30 seconds, including interpreter startup               |
| WebAssembly linear memory | 256 MiB                                                 |
| stdout                    | 32 KiB after UTF-8 replacement and JSON string escaping |
| stderr                    | 32 KiB after UTF-8 replacement and JSON string escaping |
| Filesystem                | Two explicit read-only mounts; no ambient host paths    |
| Environment               | Only `PYTHONHOME=/runtime`                              |
| Network                   | TCP, UDP, name lookup, and address use denied           |
| Subprocesses              | Not provided by WASI                                    |
| Random-data request       | At most 1 MiB per host call                             |

The opt-in runtime suite proves ordinary execution and checks host-file denial, network denial, subprocess denial,
read-only mounts, environment isolation, timeout interruption, output ceilings, and memory-growth denial. The normal
unit suite checks the request and stable-result contracts without requiring a Python runtime.

## Runtime input and supply chain

`python-runner/runtime-manifest.json` pins the official CPython 3.14.7 source and SBOM from python.org, WASI SDK 24,
Wasmtime 45.0.3 as the build runner, the fixed build command and environment, the required runtime layout, and every
input's exact byte count and SHA-256 digest. The previous Brett Cannon `cpython-wasi-build` archive remains pinned only
as a compatibility-test input for the existing containment suites; the bundling workflow cannot select it as build
provenance.

The credential-free pull-request workflow downloads and verifies the official inputs, builds at one fixed path,
stages the reviewed 539-file runtime, cleans and rebuilds at that same path, then requires the two staged trees and
path-free evidence documents to be byte-identical. It passes that exact artifact to macOS, Windows, and Linux jobs,
which build the locked native helper plus the platform XPC client/service or AppContainer controller, create an opt-in
development Tauri package, extract it, and compare the packaged helper/runtime against the original evidence while
recording each required native transport's package-relative path, byte count, and digest. Same-path repeatability is a
bounded hosted proof, not a claim that independent hosts produce identical bytes.

Each platform job also writes a closed marker for its checked-out source revision. After all three package and native
containment proofs pass, a credential-free aggregate job downloads their path-free JSON and runs
`python:evidence:bind`. The binder requires one complete macOS/Windows/Linux set at the candidate revision, exact
extracted/installed equality on Windows and Linux, closed successful containment records, reviewed native transport
paths, supported targets, bounded byte counts, valid hashes, and one identical CPython/WASI runtime core. macOS and
Linux must retain the same 539-file runtime tree. Windows must retain the same core plus its one deterministic
`python314.zip`, producing a separately recorded 540-file platform tree. The binder emits only normalized public
metadata, exact per-platform runtime identities, and canonical input hashes to
`package/python-release-candidate-evidence.json`. Missing, mixed-revision, added-field, or inconsistent evidence is
rejected rather than downgraded.

`python:protected:compare` is the separate credential-free gate for a future protected package. It independently
revalidates the accepted three-platform manifest and its canonical package, installed-package, and containment hashes;
then it requires one closed protected-package inspection at the same source revision and platform target. The complete
runtime identity must equal that platform's accepted development identity, including the Windows-only deterministic
standard-library ZIP. The runner and native transport bytes may differ because shipping signatures can change them,
but their exact protected-package sizes and hashes remain in the comparison result.

Runtime equality is not treated as containment. A separate closed platform-native shipping record must report the
existing denial, private-pipe, cancellation, resource, and owned-process cleanup outcomes appropriate to that target.
Windows and Linux additionally require installed-protected-package evidence; macOS requires inspection of the protected
app. The shipping record includes the same source revision, target, and canonical protected-inspection hash, so stale
or substituted containment evidence fails closed. The accepted result is path-free and contains no credential,
identity, host path, or raw command output.

`python:protected:bind-envelope` first revalidates one accepted comparison and normalizes the final outer-distribution
record produced by that same protected run through the ordinary release-candidate distribution normalizer. Its closed,
path-free envelope carries canonical hashes for both records plus a relationship hash over source, platform, and both
digests. Missing values, the wrong updater target, digest drift, added envelope fields, or a substituted
source/platform/comparison fails closed.

`python:protected:bind-platforms` independently revalidates the complete Linux, macOS, and Windows envelope set. It
requires one exact source revision and accepted release-candidate digest, reconstructs and canonically hashes every
protected inspection, validates and hashes each platform's closed shipping-containment record and outer-distribution
binding, and requires one shared CPython/WASI runtime core. Linux and macOS retain the same runtime tree, while Windows
retains its platform-specific standard-library ZIP layout. The aggregate keeps each signed runner and native transport
size/digest plus each canonical outer-distribution digest instead of collapsing platform identity. It reads only fixed
envelope filenames from a supplied private directory and emits one path-free JSON record; it does not download
artifacts, dispatch workflows, use credentials, or create shipping proof.

The separate manual `Protected Python platform evidence` workflow accepts three explicit prior distribution run IDs.
It checks that each ID is a successful manual Linux, macOS, or Windows distribution run for the exact checked-out
revision before downloading a dedicated one-file envelope artifact. It rejects unexpected file counts or names,
stages the three fixed binder inputs, and uploads only the aggregate path-free record for seven days. The producing
distribution workflows retain their existing combined evidence artifacts and additionally expose only the accepted
comparison plus normalized same-run outer evidence as the dedicated envelope. The aggregate workflow has read-only
repository/action permissions, no protected environment or secrets, and cannot trigger a distribution, sign bytes,
release, publish, or perform Store work.

`python:protected:release-eligibility` then binds one closed, fully passed ordinary Bottie release-candidate manifest to
one revalidated same-revision protected-platform aggregate. It canonically hashes both inputs, retains the ordinary
versioned beta metadata, shared CPython/WASI runtime core, and every protected runner/native transport identity. It
also requires each ordinary candidate artifact summary to exactly match the corresponding revalidated protected-run
outer distribution and retains that canonical digest in the output. It emits only a path-free `eligible` record.
Eligibility is evidence review, not authority: the command cannot build, sign, upload, tag, release, publish an updater,
or perform Store work.

The macOS protected-package producer is a separate pre-containment step. It copies only the exact source runner,
runtime tree, and runtime evidence from the development artifact into a fresh ignored root, rejecting unsupported
targets, overlapping roots, non-regular top-level inputs, and links or special entries in the runtime. It compiles a
fresh XPC client and service, composes the existing updater config with a dedicated opt-in Python overlay, and builds
only an app with `--no-sign`, `--ci`, and locked Cargo inputs. Before invoking Rust, Swift, frontend, or Tauri tools it
removes Bottie, Apple, Tauri-signing, updater, and platform signing environment values.

After packaging, the producer inspects the exact client, service, runner, and runtime paths into the comparison
contract's bounded path-free shape and requires the runtime identity to match the accepted macOS candidate. The
credential-free provenance workflow runs this job only after all three development platforms have been accepted and
uploads only the inspection JSON. It does not sign nested code, exercise App Sandbox containment, produce a shipping
containment record, invoke the protected macOS distribution workflow, notarize, or publish anything.

The separate macOS shipping-containment producer accepts only a source revision, an already signed protected app, its
exact path-free inspection, and an output path. It independently re-inspects the packaged client, service, runner, and
runtime before any execution and requires canonical equality with the supplied closed inspection. It then verifies the
runner, XPC service, XPC client, and outer app independently with strict `codesign` checks and no recursive verification.
Only after those checks pass does it rerun the existing private-pipe execution, cancellation, App Sandbox host-fixture
denial, and client-exit cleanup proof.

Signing-related Bottie, Apple, and Tauri environment values plus dynamic-loader and code-signing tool overrides are
removed from every verification and proof child. Signature checks invoke the fixed system `codesign` executable. The
producer cannot build, sign, notarize, staple, dispatch a workflow, or publish. Its output is exactly the closed macOS
shipping record required by `python:protected:compare`, bound to the canonical supplied-inspection digest and source
revision without identities, credentials, host paths, or raw command output. An unsigned staging app cannot produce
this record.

The manual protected macOS distribution workflow now accepts an optional prior provenance run ID. The opt-in path
first requires that run to be a successful `Python runtime provenance` run for the exact checked-out source revision,
then downloads only its runtime, accepted candidate, and protected inspection artifacts. Before Apple credentials are
made available, it rebuilds the helper and protected app through the credential-free producer and requires the new
inspection to equal the carried inspection byte for byte.

The exact `package:macos:distribution:python` mode revalidates that candidate and inspection against the staged app,
then signs the runner, XPC service, and XPC client inside out with hardened runtime, secure timestamps, and the existing
least-privilege entitlements before signing the outer app. It reuses the existing notarization, stapling, Gatekeeper,
and updater-evidence path and emits a fresh candidate-validated inspection only after final trust verification. The
workflow then runs the credential-free shipping-containment producer and `python:protected:compare` against that final
inspection. Only path-free inspection, containment, comparison, distribution, and short-lived updater evidence are
uploaded.

Leaving the optional run ID blank retains the existing standard distribution command, including the reusable call from
the updater-publication workflow. No pull request, push, or release trigger was added. This composition has not been
dispatched and establishes no current signed, notarized, stapled, Gatekeeper-accepted, contained, or published Python
artifact.

The separate Linux shipping-containment producer accepts one source revision, already signed DEB, accepted candidate,
and separate inspection and containment output paths. It strips protected signing, updater-signing, GnuPG, and loader
override environment values, creates transient private public-trust roots from Bottie's checked-in certificate and
policy, and requires `debsig-verify` to accept the package before extraction. It then inspects the extracted helper,
runtime, and package-owned runtime marker and requires the complete runtime identity to match the accepted Linux
candidate.

The producer does not install the DEB. After the caller has separately installed those exact bytes, it reinspects only
the fixed `/usr/bin/bottie-python-runner` and `/usr/lib/bottie/python-runtime` layout and requires the installed
inspection to equal the extracted signed-package inspection canonically. Only then does it run the existing installed
Landlock/seccomp/rlimit, private-pipe, cancellation, and parent-close proof. The outputs are the closed path-free
inspection and its source-, target-, and inspection-digest-bound shipping record. The producer cannot build, sign,
install, compose or dispatch a workflow, release, or publish, and it has not produced Linux shipping evidence on this
macOS host.

The manual protected Linux distribution workflow now accepts an optional prior provenance run ID. The opt-in path
requires a successful `Python runtime provenance` run for the exact checked-out revision and downloads only its runtime
and accepted candidate. Before signing credentials enter a command environment, it rebuilds the locked helper, creates
the Python-bearing product and isolated-smoke DEBs through the existing package inspector, and candidate-validates a
fresh extraction with `python:protected:inspect`.

The workflow then signs that one retained product DEB through the existing OpenPGP and updater path, installs those
exact final bytes, and invokes the credential-free Linux shipping-containment producer. The final extracted inspection
must equal the pre-credential inspection byte for byte before `python:protected:compare` can emit accepted evidence.
Only path-free distribution, signed inspection, containment, comparison, and short-lived updater evidence are
uploaded. The installed package, transient trust roots, package bytes, and Python inputs are removed even after
failure.

Leaving the optional run ID blank retains the existing standard build, inspection, smoke, and signing commands,
including reusable workflow calls. No pull request, push, or release trigger was added. This composition has not been
dispatched and establishes no current signed, installed, contained, or published Linux Python artifact.

The separate Windows shipping-containment producer accepts one source revision, already signed MSI, separately
installed application directory, accepted candidate, and separate inspection and containment output paths. It requires
one caller-selected absolute Windows SDK SignTool path, removes that path plus signing, updater, Python-runtime, Node,
.NET profiling, and startup-hook environment overrides from every child, and independently verifies the MSI under
Windows distribution policy before administrative extraction. It then verifies the extracted Bottie executable,
AppContainer controller, and Python runner independently without retaining signer identities or tool output.

The extracted controller, runner, runtime, and package-owned evidence marker must form a closed protected inspection
whose runtime identity matches the accepted Windows candidate. The producer reinspects the same fixed files below the
supplied installed application root, requires exact canonical equality, and only then invokes the existing installed
zero-capability AppContainer proof for low integrity, stripped privileges, host-fixture denial, resource limits,
private-pipe execution, cancellation, and controller-close cleanup. The outputs are the path-free protected inspection
and exact inspection-digest-bound shipping record. The producer cannot build, sign, install, compose or dispatch a
workflow, release, publish, or perform Store work, and no Windows shipping evidence was produced on this macOS host.

The manual protected Windows distribution workflow now accepts an optional prior provenance run ID. The opt-in path
requires a successful `Python runtime provenance` run for the exact checked-out revision and downloads only its runtime
and accepted candidate. Before Authenticode or updater credentials enter a command environment, it rebuilds the locked
runner and AppContainer controller, creates the Python-bearing MSI through the explicit development-resource overlay,
extracts it administratively, and candidate-validates its complete unsigned Python inspection.

The protected distribution mode signs and independently verifies the staged controller and runner before bundling,
refreshing only the package-owned runner size and digest changed by Authenticode. It then reuses the existing signed
Bottie executable, MSI, and updater path. The workflow installs the exact exported final MSI into a fresh application
directory, invokes the credential-free Windows shipping-containment producer, and runs `python:protected:compare`.
Only path-free distribution, signed inspection, containment, and comparison evidence is uploaded alongside the
existing one-day updater bytes. The installed product, signing material, updater bytes, runtime, candidate, and
intermediate evidence are removed after the run.

Leaving the optional run ID blank retains the existing standard build, isolated smoke, signing, and evidence path,
including reusable workflow calls. No pull request, push, release, or Store trigger was added. This composition has not
been dispatched and establishes no current signed, installed, contained, released, published, or Microsoft
Store-certified Python artifact.

The Linux job additionally installs that one inspected development DEB, reinspects the fixed installed helper and
runtime against the package-owned evidence marker, and requires the installed result to match the extracted result
byte for byte. It then runs the same Landlock/seccomp/rlimit and process-lifecycle verifier directly against the
installed resources. The uploaded containment result contains only the closed path-free Boolean evidence.

The Windows job similarly installs its one inspected development MSI into a fresh fixed application directory,
reinspects the controller, helper, and runtime, and requires its path-free evidence to equal the extracted package
evidence. It then copies only those installed bytes into the transient AppContainer-owned proof tree and runs the
existing token, access, private-pipe, cancellation, and controller-close checks without a helper or controller rebuild.

The macOS job creates a one-day self-signed code-signing identity in a transient keychain, makes that keychain the job's
user search/default keychain, and adds the public certificate to system trust for code signing. It signs runner ->
service -> client app inside out without a timestamp, updates only the nested evidence's runner size and digest changed
by signing, and builds an otherwise unsigned Bottie development app before proving it. A bounded unconditional cleanup
deletes and verifies removal of the system certificate before removing the keychain, certificate, and private key. The
verifier inspects the exact packaged client app, service, helper, and runtime before running ordinary execution, direct
host-fixture denial, cancellation, and client-exit cleanup against those same paths. Uploaded evidence contains only
package-relative identities, digests, sizes, runtime provenance, and closed Boolean outcomes.

The development runtime, helper, evidence, and platform-native transport are selected only by the three
`src-tauri/tauri.python-development.*.conf.json` overlays. The staging-only protected macOS producer explicitly selects
`src-tauri/tauri.python-protected.macos.conf.json` alongside the unchanged updater config; Bottie's base configuration
and protected distribution workflow remain unchanged. macOS places the client app under `Contents/Helpers`, with the
helper/runtime inside its private XPC service, and requires macOS 14. Windows and Linux retain the resource directory
plus sidecar layout. The official CPython licence
is checked by digest, included in `THIRD-PARTY-NOTICES.txt`, and represented alongside the complete runner Cargo graph
in `dependency-inventory.json`. No application runtime download occurs.

For interactive development, `npm run tauri:python` is the only convenience entry point that selects these ignored
resources. Linux and Windows reuse their existing development overlays. macOS supplies the complete nested XPC client
as a debug resource because `tauri dev` runs an adjacent executable rather than a packaged `Contents/MacOS` binary;
before launch the command development-signs and verifies the staged runner, XPC service, and client app inside-out with
the sole active Apple Development identity. When more than one usable identity exists, the caller must select one with
`BOTTIE_APPLE_SIGNING_IDENTITY`. The native resolver accepts that exact marked debug layout while continuing to require
`Contents/Helpers` in packaged apps. A fixed process-scoped flag is set only for that command, so copied debug resources
left by Tauri cannot enable a later ordinary run. The ordinary `npm run tauri dev` path and every base package remain
Python-free.

On the current Apple-silicon macOS host, the locally built official runtime is 40,864,108 bytes with tree digest
`293a02f7cc9bf01945c53a0fa68429cd7d7570b94da5bdde8502c857a2c97b2b`; the optimized unsigned helper was 14,273,328
bytes with Wasmtime 45.0.3. An otherwise unsigned `.app` was built with its native XPC transport under a nested signed client app;
extracted-package inspection matched all 539 runtime files and the helper, and the packaged Bottie executable started
with the native resolver active. The local host could not complete the new credential-free trust ceremony because it
does not permit noninteractive system-trust changes; the pull-request macOS job is the authoritative packaged
containment evidence. Draft PR #153 passed that exact proof on `b646a96`, including bounded removal of the ephemeral
system-trust certificate and path-free evidence upload. These are development measurements, not distribution-signed,
notarized, installed-production, or release evidence.

The helper's Wasmtime and `wasmtime-wasi` are exactly pinned to 48.0.7. That release contains the fixes for the June
2026 read-only-directory bypass and for the aarch64 `br_table` sandbox escape (GHSA-mghf-wjfp-p5xm). The second never
applied to Bottie: the helper compiles for Pulley, not for aarch64, and loads only the CPython module that Bottie
packages. The CPython build still runs under Wasmtime 45.0.3 on x86-64 Linux, which that advisory does not affect;
changing it would change the runtime's build provenance. Re-audit the current supported Wasmtime release and
RustSec/GitHub advisories before any distributed build rather than treating these pins as permanent.

Sources:

- [CPython WASI platform notes](https://github.com/python/cpython/blob/main/Platforms/WASI/README.md)
- [CPython 3.14.7 source release](https://www.python.org/downloads/release/python-3147/)
- [WASI SDK 24](https://github.com/WebAssembly/wasi-sdk/releases/tag/wasi-sdk-24)
- [Pinned unofficial CPython/WASI build](https://github.com/brettcannon/cpython-wasi-build/releases/tag/v3.14.7)
- [Wasmtime 48.0.7 (helper)](https://github.com/bytecodealliance/wasmtime/releases/tag/v48.0.7)
- [Wasmtime 45.0.3 (CPython build runner)](https://github.com/bytecodealliance/wasmtime/releases/tag/v45.0.3)
- [Wasmtime aarch64 `br_table` advisory](https://github.com/bytecodealliance/wasmtime/security/advisories/GHSA-mghf-wjfp-p5xm)
- [Wasmtime read-only filesystem advisory](https://github.com/bytecodealliance/wasmtime/security/advisories/GHSA-4ch3-9j33-3pmj)
- [Wasmtime Pulley design and usage](https://github.com/bytecodealliance/wasmtime/blob/main/docs/examples-pulley.md)

## Platform containment options

WASI capability denial is the portable inner boundary. The separate helper limits memory-corruption impact on the
main Bottie process, but process separation alone does not stop a hypothetical Wasmtime escape from using the user's
ambient operating-system permissions. Do not expose the runner to model-generated code until a second, OS-owned
boundary is implemented and tested.

### macOS

Implemented as a development proof: a private, separately signed App-Sandboxed XPC service has no network,
user-selected-file, Downloads, home-directory, app-group, or temporary-exception entitlement. It starts the exact Rust
runner with an empty host environment and private pipes; the nested runner is separately signed with only App Sandbox
and sandbox inheritance. The host retains no source in process arguments. Cancellation owns the identified child, XPC
connection invalidation kills every retained child, and a direct service-process read of a host-owned fixture outside
the container is denied.

The transient app, service, helper, copied checksum-verified runtime, and fixture are deleted after the proof. The
packaged development app places the XPC executable as the main executable of a signed client app under
`Contents/Helpers`, with the service under that client's `Contents/XPCServices`; the native resolver requires this
complete fixed layout before retaining the client-backed runner. The credential-free hosted smoke inspects and runs
those exact packaged paths. This proves development-package identity and containment only. Distribution packages must
still prove the exact shipping nested code, containment launch, hardened runtime, notarization, Gatekeeper acceptance,
and release-candidate hashes. Deprecated custom sandbox profiles are not a release strategy.

References: [Apple XPC documentation](https://developer.apple.com/documentation/xpc) and
[Apple's XPC service guidance](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingXPCServices.html).

### Windows

Implemented as a development proof: a transient AppContainer profile's `AC` subtree owns only a copied proof host, the
unchanged Rust runner, and the already checksum-verified runtime, keeping Python package traversal inside
AppContainer-local storage. The existing `AC\proof` DACL gains one inheritable read/execute ACE for the exact transient
AppContainer SID; it does not grant runtime writes or replace the inherited DACL. The controller supplies an empty
capability list, combines the AppContainer launch attribute with a `DISABLE_MAX_PRIVILEGE` primary token, and inherits
only the three anonymous-pipe protocol handles. The child inherits no host environment; the controller supplies only
transient profile locations, and Windows maps them into the AppContainer. Source is supplied on stdin and never enters
a command line or shell.

Before launch, the proof wrapper and product bundle preparation use the same deterministic in-process ZIP32 writer to
derive an uncompressed `python314.zip` from the copied standard-library tree, with no shell or archive subprocess. The
product archive is included before its Windows-specific runtime evidence is calculated. CPython/WASI searches that
archive before the directory tree; storing rather than deflating it is required because this pinned WASI build does
not provide `zlib`. The copied source tree remains present so the contained probe separately proves exact
standard-library file reads and directory listing.

Every child is assigned at process creation to a Job Object limited to one process, 768 MiB committed memory, 120
seconds of user CPU time, and kill-on-last-handle-close. That outer allowance includes bounded Wasmtime cold startup;
the unchanged runner retains its separate 256 MiB linear-memory limit and 30-second execution deadline. The native proof
checks that the child token is AppContainer, has zero capability SIDs, and has no enabled privilege except Windows'
non-removable directory-traverse privilege. The controller materializes the profile's canonical `AC` and `AC\Temp`
directories without replacing their inherited security. Inside the child, the proof requires `TMP` and `GetTempPathW`
to resolve to the same directory within that `AC` subtree, materializes that resolved directory there, then creates,
writes, and deletes a file at the resolved location. It uses the same launch path to deny a host-owned fixture outside
the profile, executes the unchanged runner contract, cancels a running request through the Job Object, and observes
that controller exit kills the retained runner. The transient profile, copied runtime, executables, and fixture are
deleted afterward.

On Windows versions that support it, evaluate the newer `CreateProcessInSandbox` API before maintaining the complete
low-level AppContainer launch sequence in the product. This proof retains the Windows 10-compatible low-level path so
its exact token, handle, and Job Object policy stays inspectable. MSIX package identity alone does not make Bottie's
full-trust desktop process or a future helper an AppContainer.

The credential-free pull-request workflow now proves exact extracted-to-installed controller, helper, and runtime byte
identity for the unsigned development MSI. It runs the same zero-capability, low-integrity, privilege-stripped,
host-fixture-denial, private-pipe, cancellation, and controller-close proof against those installed resources. Both
shipping routes still need evidence that the final signed bytes retain the intended containment policy and terminate
with Bottie.

The provider-neutral Windows product runner now starts an injected controller with the fixed `execute` mode, a
controller-safe `com.bottie.python.runner.<process-id>` profile, and native-only helper/runtime paths. Source and purpose
stay in bounded JSON on private stdin. The shared 45-second outer deadline and cancellation kill and reap the
controller; closing it activates the controller's existing kill-on-close Job Object and terminates the retained
AppContainer runner. The Tauri application now requires the complete marked development-bundle layout, provisions its
process-scoped profile before retaining the injected runner, and cleans up only that owned profile when native state is
dropped. Overlapping app processes therefore cannot delete one another's AppContainer registration or local storage.
Windows compilation, packaging, and lifecycle execution for this product path remain hosted evidence rather than local
macOS evidence.

References: [AppContainer isolation](https://learn.microsoft.com/en-us/windows/win32/secauthz/appcontainer-isolation),
[launching an AppContainer](https://learn.microsoft.com/en-us/windows/win32/secauthz/implementing-an-appcontainer),
[Create Process In Sandbox](https://learn.microsoft.com/en-us/windows/win32/secauthz/createprocessinsandbox), and
[Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects).

### Linux

Implemented as a development proof in the unchanged standalone runner: the Linux-only launch mode first requires a
single-threaded process and arms `PR_SET_PDEATHSIG` with a parent-race check. It then creates a Landlock ruleset that
handles all filesystem rights available through ABI 3 while granting only read-file and read-directory access to the
exact configured runtime and per-request staged workspace. Generated source still enters over stdin and the child
receives only its private `TMPDIR`; no source, output, runtime path, or fixture path enters the final evidence.

The runner creates its existing deadline thread only after Landlock is active, so that thread inherits the filesystem
domain. It then applies fixed address-space, data, CPU, file-size, and open-descriptor `rlimit` ceilings before
installing one architecture-checked seccomp BPF filter across all threads with `TSYNC`. The filter denies IPv4/IPv6 and
Unix socket operations, process-form `clone`, `clone3`, namespace creation, and `execve`/`execveat` while also closing
the `io_uring` network bypass; it retains thread-form `clone` for the bounded deadline worker. The proof directly
observes exact runtime/workspace reads, host-fixture denial, network/process/exec denial, ordinary private-pipe
execution, explicit caller cancellation, and kernel-enforced kill on parent exit.

This is the built-in baseline for the development DEB path; it does not depend on Bubblewrap or Flatpak. Those
containers may add namespaces, an empty home, and private temporary storage later, but must not replace or weaken these
controls. The credential-free pull-request workflow now proves exact installed development-DEB helper/runtime identity,
containment launch, denials, cancellation, and parent-exit cleanup on Ubuntu. It does not prove protected signing,
shipping-runtime identity, release-candidate binding, publication, or another Linux distribution/kernel baseline.

References: [Landlock](https://docs.kernel.org/userspace-api/landlock.html) and
[seccomp BPF](https://docs.kernel.org/userspace-api/seccomp_filter.html). The kernel explicitly describes seccomp as
one sandbox-building tool rather than a complete sandbox by itself.

## Local verification

Run the runtime-free contract suite with:

```sh
npm run python:bundle:test
cargo fmt --manifest-path python-runner/Cargo.toml -- --check
cargo clippy --manifest-path python-runner/Cargo.toml --offline --all-targets -- -D warnings
cargo test --manifest-path python-runner/Cargo.toml --offline
cargo build --manifest-path python-runner/Cargo.toml --release --locked --offline
```

The credential-free development, protected-package comparison, and aggregate contracts can be checked with:

```sh
npm test -- scripts/python-release-candidate.test.mjs scripts/python-protected-package.test.mjs \
  scripts/python-protected-platforms.test.mjs
node scripts/python-protected-package.mjs --inspect \
  <source-sha> <platform> <candidate-json> <raw-inspection-json> <accepted-inspection-json>
node scripts/python-protected-package.mjs --compare \
  <source-sha> <platform> <candidate-json> <inspection-json> <containment-json> <output-json>
npm run python:protected:bind-envelope -- \
  <source-sha> <platform> <comparison-json> <outer-distribution-json> <envelope-output-json>
npm run python:protected:bind-platforms -- \
  <source-sha> <envelope-directory> <aggregate-output-json>
npm run python:protected:release-eligibility -- \
  <source-sha> <ordinary-release-candidate-json> <protected-platform-json> <eligibility-output-json>
```

The comparison command consumes only pre-existing path-free evidence. It does not build a protected package, use
credentials, sign or notarize bytes, dispatch a workflow, or establish shipping containment by itself.
The aggregate command likewise consumes only fixed `linux-protected-envelope.json`, `macos-protected-envelope.json`,
and `windows-protected-envelope.json` inputs copied into the supplied directory.
The manual workflow runs the same command only after validating the three explicit source-bound distribution run IDs;
it is not called automatically by pull requests, releases, or any protected distribution workflow.

On macOS, after the current candidate runtime/helper inputs have been placed in `package/python-development`, produce
the unsigned opt-in protected app inspection with:

```sh
npm run python:protected:macos:produce -- \
  <source-sha> <candidate-json> <inspection-output-json>
```

The command deletes and recreates only ignored `package/python-protected`, rebuilds the exact app with both the updater
and protected-Python overlays, and writes only the candidate-validated inspection. It strips signing credentials and
does not produce the separate containment input required by `python:protected:compare`.

After a separately authorized path has signed and verified that exact protected app, run the credential-free native
proof with:

```sh
npm run python:protected:macos:prove-shipping -- \
  <source-sha> <signed-app> <inspection-json> <containment-output-json>
```

The command re-inspects the signed app, rejects any change from the supplied closed inspection, verifies every native
code object independently, and emits the inspection-bound containment record only if all four packaged XPC checks pass.
It neither signs nor changes the app. The comparison step remains separate and still requires the accepted candidate,
protected inspection, and this containment record.

On Linux, after a separately authorized path has built, signed, verified, and installed one protected Python DEB, run
the credential-free producer with:

```sh
npm run python:protected:linux:prove-shipping -- \
  <source-sha> <signed-deb> <candidate-json> \
  <inspection-output-json> <containment-output-json>
```

The command verifies the DEB again from checked-in public trust material, extracts and candidate-validates its Python
resources, requires the fixed installed resources to match that extraction, and runs the installed native proof. It
does not install or mutate the supplied DEB. `python:protected:compare` remains a separate final gate.

On Windows, after a separately authorized path has built, signed, verified, and installed one protected Python MSI,
run the credential-free producer with:

```powershell
$env:BOTTIE_WINDOWS_SIGNTOOL_PATH = "C:\absolute\Windows SDK\signtool.exe"
npm run python:protected:windows:prove-shipping -- `
  <source-sha> <signed-msi> <installed-application-directory> <candidate-json> `
  <inspection-output-json> <containment-output-json>
```

The command verifies the MSI before extracting it, verifies each extracted executable independently,
candidate-validates the exact Python resources, requires the separately installed inspection to match, and runs the
installed AppContainer proof. It does not install or mutate the supplied MSI. `python:protected:compare` remains a
separate final gate.

The credential-dependent compositions are intentionally available only through the manual macOS, Linux, and Windows
distribution workflows' `python_provenance_run_id` input. Each requires an exact source-bound unsigned package before
its platform credentials are used. Do not dispatch any path without separate release-owner authorization; running local
contract tests does not create shipping evidence.

The provenance workflow is the authoritative official-source build and package-inspection recipe. Locally, after
building official CPython with the exact manifest inputs, stage and inspect it with:

```sh
node scripts/python-runtime-bundle.mjs --stage-built /path/to/Python-3.14.7 /new/runtime/path
node scripts/python-runtime-bundle.mjs --inspect-runtime /new/runtime/path
```

After downloading and independently verifying the compatibility archive in `runtime-manifest.json`, extract it
outside the repository and run the native boundary suite with:

```sh
BOTTIE_PYTHON_WASI_RUNTIME=/absolute/path/to/extracted/python \
  cargo test --manifest-path python-runner/Cargo.toml --offline --test runtime -- --ignored
```

On macOS, use the same verified extracted runtime for the transient signed XPC proof:

```sh
BOTTIE_PYTHON_WASI_RUNTIME=/absolute/path/to/extracted/python npm run python:xpc:prove
```

The command requires one usable Apple Development identity, signs runner -> service -> app inside out, verifies every
signature independently, exercises execution/cancellation/client-exit cleanup/host-file denial, and performs no
notarization or publication.

On Windows with MSVC available, use the same runtime for the transient AppContainer proof:

```powershell
$env:BOTTIE_PYTHON_WASI_RUNTIME = "C:\absolute\path\to\extracted\python"
npm run python:appcontainer:prove
```

The credential-free pull-request workflow independently verifies the pinned development-runtime size and digest,
compiles the controller with warnings as errors, builds the locked runner, and exercises private-pipe execution,
zero-capability/Low-integrity/privilege-stripped token state, profile-contained writable temporary storage,
host-fixture denial, cancellation, and kill-on-controller-close.

After installing the opt-in development MSI, the fixed installed-resource variant runs without rebuilding the helper
or controller:

```powershell
$env:BOTTIE_PYTHON_INSTALLED_ROOT = "C:\absolute\installed\bottie"
npm run python:appcontainer:prove-installed
```

On Linux, the credential-free native proof uses that same independently verified runtime:

```sh
BOTTIE_PYTHON_WASI_RUNTIME=/absolute/path/to/extracted/python npm run python:linux:prove
```

The command builds the locked runner and returns only path-free boolean evidence for its Landlock, seccomp, rlimit,
private-environment, runtime/workspace-read, host-fixture-denial, private-pipe, cancellation, and parent-close checks.
After installing the opt-in development DEB, the fixed installed-resource variant runs without rebuilding the helper:

```sh
npm run python:linux:prove-installed
```

## Approval-required product contract

`run_python` is now reserved as a provider-independent native contract with exactly two required fields: `source` and
`purpose`. The native validator rejects unknown fields, blank or NUL-containing values, source over 32 KiB UTF-8, and
purpose over 512 Unicode scalar values. These limits match the unchanged standalone runner request boundary. The
oMLX, Ollama, and OpenAI-compatible product mappings submit this request only after its exact native approval is
durably recorded.

The existing native tool policy classifies `run_python` as `ApprovalRequired`. Missing approval fails closed before
argument validation, and an approval grant is consumed and bound to the exact call identity, tool name, source, and
purpose. The definition is appended only to the oMLX, Ollama, OpenAI-compatible, or Anthropic-compatible native tool
set when the selected model explicitly reports tool capability and startup resolved the complete marked development
runtime.

One Rust-owned process-local slot can now retain a validated proposal for an explicit decision. The WebView receives a
random opaque request token plus the complete bounded source and purpose, never the provider call identity. A closed
Tauri command accepts only that token and `approve` or `deny`; it rejects unknown tokens, competing proposals, and a
second decision. Future native orchestration can consume the resolved decision only for the unchanged complete call,
and consumption clears it. An approval produces the existing exact one-use grant; a denial never does.

Provider-neutral native orchestration can now publish that exact proposal and wait asynchronously for its terminal
decision. Approval resumes with the exact one-use grant; denial resumes as a non-execution outcome. The waiter also
observes the same cancellation signal already shared by provider and native-tool work. Cancellation before publication
creates no review, while cancellation during a wait clears the exact slot and makes the old opaque token stale. A drop
guard applies the same exact-call cleanup if the provider task is aborted before it observes cancellation. No branch in
this orchestration launches code.

When a proposal becomes pending, the native controller emits the same bounded path-free status returned by
`get_python_approval`; it does not add provider call identity or native paths. Cancellation and waiter abortion emit a
`null` lifecycle update after clearing the exact slot. The WebView installs this listener before its startup read and
uses an event sequence to prevent an older `null` read from overwriting a newly published request. It removes the
listener on page disposal. If the native event cannot be published, the proposal fails closed and is removed rather
than leaving orchestration waiting on an invisible decision.

The Tool activity surface recognizes only the exact bounded argument shape and shows the proposed purpose followed by
the complete inert source. It explicitly states that Bottie has not run the code and suppresses the redundant raw
approval-error envelope. A separate modal shows the native pending proposal, traps keyboard focus, and offers one
Approve once or Deny action. After native code records either decision, the production modal closes immediately so it
cannot obscure the resumed provider turn; durable Tool activity presents the eventual decision and result. Malformed
or future-shaped records retain the generic inert JSON disclosure instead. The development-only
`?python=approval-review` browser fixture retains explicit pending, approved, and denied acknowledgements so every
presentation remains reproducible without native inference or execution.

After the waiter consumes an approval, the new provider-neutral execution boundary applies the existing policy grant
to the unchanged complete call and validates the arguments again. Only then does it translate `source` to the helper's
stdin-only `code` field. The provider call identity never enters that JSON, process arguments, or the child environment.
The helper response must match the exact closed status/stdout/stderr/duration contract, fit the 96 KiB transport cap,
and retain the helper's 32 KiB per-stream limits. Malformed, future-shaped, oversized, non-zero-exit, launch, and
transport failures become fixed path-free native errors.

The concrete Linux launcher selects the already-proven `--linux-contained` runner mode. The macOS product transport
launches a native client whose sole fixed argument is `execute`; that client connects to Bottie's private App-Sandboxed
XPC service and never launches the runner directly. The Windows product transport launches the proven AppContainer
controller with its process-scoped profile plus native-only helper/runtime paths; the controller creates the
restricted-token, zero-capability child inside its one-process Job Object. All three transports clear the inherited
environment, use
bounded private stdin/stdout/stderr pipes, apply a 45-second outer deadline, and kill and reap their owned process on
cancellation. Killing the macOS client invalidates its XPC connection, while killing the Windows controller closes its
Job Object; both actions terminate the retained helper. Denial and cancellation while review is pending never touch a
transport; cancellation after approval is shared with the running transport.

## Durable audit boundary

Schema 22 extends the existing native tool audit with one immutable optional `tool_approvals` row. The storage boundary
accepts only `approved` or `denied` for an existing approval-required call while its provider run is active. It rejects
duplicates, decisions after a result, decisions for safe tools, successful results without approval, and successful
results after denial. Older records reopen with no invented decision.

The provider-neutral orchestration seam checkpoints the exact invocation before review, checkpoints an
explicit decision before any approved helper launch, then checkpoints one bounded terminal payload. Executed payloads
contain only the existing closed status, bounded stdout/stderr, and helper duration; denial and cancellation have fixed
payloads, and approval/helper failures retain only a stable error code. Reconstructed audit data omits provider call
identity, approval request tokens, and native paths. Native duration excludes user decision time. If approval storage
fails, no helper starts; if execution is interrupted after approval, the durable decision remains without a fabricated
result.

The selected response's typed Tool activity now parses only the exact closed Python audit shapes. It distinguishes
proposed from approved source and purpose, labels bounded stdout and stderr independently, shows the helper's stable
outcome and duration, and identifies Bottie's contained Python runtime as execution provenance. Denial, cancellation,
and native failure codes map to fixed path-free explanations. Malformed, contradictory, oversized, or future-shaped
payloads fail closed to one fixed unavailable message instead of reflecting their fields. Portable exports retain the
existing structured audit representation.

## Deferred product integration

The mapped-provider integration deliberately does not:

- decide automatically that Python is appropriate for a user question;
- expose Python in a default or shipping package without the complete native runtime marker;
- select the development bundle config for ordinary development or distribution, automatically dispatch protected
  distribution, or publish the runtime/helper; or
- claim shipping-package containment, installed production behavior, or release identity on macOS, Windows, or Linux.

The protected-package comparison, aggregate, staging, and shipping-containment producer contracts do not change these
exclusions.
Only the explicit development command and protected-distribution inputs select Python resources; no default path does.
The shipping producers require matching already trusted bytes, and none of the optional workflows has produced a
current record.

The OpenAI-compatible mapping uses the same asynchronous provider-neutral executor as the local providers. It adds the
definition only for an explicitly tool-capable selected model with the complete marked development runtime, and reuses
the existing loop budgets and cumulative usage accounting. Invocation, approval, and durable audit carry the Chat
Completions call ID with its round in front (`<round>:<id>`); the follow-up request returns the provider's own ID
unchanged. The configured remote provider receives the tool definition and its own proposed source/purpose, but the
helper remains local and cannot start without Bottie's exact one-use approval.

The Anthropic-compatible mapping uses that same asynchronous executor and runtime gate. It preserves complete thinking
and redacted-thinking blocks, returns each bounded success or error as a Messages `tool_result`, and treats the opaque
`tool_use` identity the same way: with the round in front inside Bottie, unchanged in the follow-up request. Denial and
shared cancellation remain terminal non-execution paths, while usage and the existing loop budgets span the whole
exchange.

The next step is fresh same-revision protected macOS, Linux, and Windows evidence production followed by aggregate and
eligibility review. That crosses protected environments, platform credentials, signing/notarization, and hosted-runner
source egress, so it requires explicit release-owner authorization and configured credentials before dispatch. Evidence
linkage is not release authority; release, publication, and Microsoft Store work remain separately authorized and
deferred.
