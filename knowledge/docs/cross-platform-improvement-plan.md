# Cross-Platform Assessment: Windows and macOS for a Personal Rust Computer Use Tool

**Assessment date:** 2026-12-18

**Code baseline:** `d390f2b` (the current Linux/Wayland implementation)

**Scope:** analysis and planning only. No product code was changed.

This report compares the current `superpower-mcp` implementation with all ten documents in the [Computer Use research bundle](computer-use-research/README.md). It then adapts the findings to a narrower goal than the bundle assumes: a **personal tool, built in Rust, usable on Windows and macOS without first becoming a commercial product**.

Evidence in this report is distinguished as follows:

- **Current code** — read directly from this repository; paths and line references are given.
- **Research fact** — the research bundle's Windows-only evidence about DeepSeek Harness (DSH).
- **Recommendation** — an engineering choice for this project, not an upstream DSH fact.
- **macOS check** — a quick validation against Apple documentation on the assessment date, not a provider audit. The bundle did not inspect macOS.

The audit was source-based. The current checkout was not built or exercised on Linux, and no Windows or macOS provider exists to test yet.

## 1. Decision summary

1. **The current application is a feature-rich Linux automation server, not yet a cross-platform Computer Use runtime.** It has useful perception and MCP features, but most control-plane invariants in the research bundle—application-scoped consent, fresh snapshots, cancellation, explicit outcomes, and bounded helper IPC—are missing or have the opposite behavior.
2. **Do not port the current tool handlers directly to two new operating systems.** That would duplicate the same unsafe semantics in three native implementations. Put one small execution boundary in front of the existing Linux backend first, and make Windows and macOS provide native capabilities behind it.
3. **Recommended order: Windows first, then macOS.** The research bundle contains real Windows evidence, the current development machine is Windows, and UIA/capture/input can be prototyped there immediately. macOS has a separate permission model and needs its own feasibility spike. Reverse the order if the target Mac is the actual daily-use machine; the shared architecture below does not change.
4. **Keep Rust for the MCP host and shared domain.** Use a separate native helper per OS. A Rust helper with the `windows` crate is the default Windows choice; a small Swift helper is the pragmatic macOS default. If Rust UIA interop blocks progress, a C# helper behind the same IPC contract is an acceptable fallback. The protocol boundary matters more than forcing every helper to use one language.
5. **Personal use changes scope, not the basic safety rules.** Skip multi-tenant policy, fleet management, code mode, rich animation, and a desktop control center for now. Keep explicit user control, least-disruptive actions, privacy, bounded operations, and honest results. A personal agent can still overwrite a document, read private screen content, or be manipulated by text on a page.

The immediate recommendation is therefore:

```text
now         fix the non-negotiable safety defects and introduce the shared host boundary
next        Windows read-only provider, then separately gated Windows input
then        macOS permissions/capture/AX feasibility, then read-only and controlled input
later       optional Linux feature parity, richer UI, persistent grant management, signing polish
```

## 2. What to take from the research bundle

The bundle is mature-product research, but it explicitly labels DSH facts, observations, recommendations, and unverified areas. I treated the ten invariants and failure semantics as design input, not as a product template.

| Topic | Adopt now | Adapt for a personal tool | Defer or reject as a first milestone |
|---|---|---|---|
| Authority and objects | Host enforces consent, targets, snapshots, and limits; model and screen text are untrusted | One local user and usually one agent session; start with a small allowlist instead of a full permission center | Multi-agent fairness, delegated-agent policy, plugin framework |
| Native boundary | Separate native helper so COM/AppKit/AX failures cannot wedge or expand the MCP host | One lazily spawned child helper per host, over current-user local pipes, is enough initially; no always-on multi-tenant daemon | Shared helper service, named-pipe server for many agents, custom update channel |
| Outcomes | Separate refusal, dispatch, fresh verification, and unknown outcome | A compact receipt and stable error code are enough; do not build a policy DSL | Automated verifiers for arbitrary applications |
| Least disruption | Prefer AX actions and window-scoped observation; system input is explicit and separate | On new providers, system input starts off and can be enabled for a run; preserve legacy Linux behavior behind an explicit migration flag | Preview animations, preparation observers, complex activity UI |
| Permissions and privacy | Per-application product allowlist remains separate from OS grants; scoped screenshots; metadata-only logs | Human-edited startup allowlist and session-only grants are a reasonable alpha; no model-callable "grant me" tool | SQLite grant UI, persistent deny administration, publisher-grade identity, enterprise audit |
| Bounds and recovery | Deadlines, byte limits, cancellation, cleanup, invalidation after helper failure | Atomic clicks/typing/hold-for-a-fixed-duration only. Remove free-form cross-call input holding from the portable surface | UIA diffs, live previews, code mode, long-running programs |
| UX | Clear error causes, target names, "sent" versus "needs check", visible pause/stop | CLI setup and diagnostics first; a Tauri UI is not a prerequisite for a safe personal alpha | Full settings/onboarding suite, themes, animations |
| Release | Versioned protocol, helper hash/version check, stable artifact identity | Local builds are fine. macOS still needs a stable signing identity to keep TCC grants; notarization can wait until distribution to another Mac | Commercial Authenticode process, SBOM program, auto-update/rollback, fleet rollout |

### Accuracy limits of the research

- DSH's audited Windows helper is C#/.NET. The Rust crate versions, SQLite schema, Tauri choice, and trait sketches are illustrative recommendations.
- The bundle did not inspect DSH's macOS provider and performed no macOS-provider audit. It cannot be used as a macOS implementation guide.
- Only the bundle's Windows design should be treated as grounded in an inspected reference. Apple and Windows API details below still need compile-and-run spikes on the chosen OS versions.
- DSH's executable-hash check detects a stale or wrong helper. Without a signature it is not a defense against a same-user attacker who can replace both the helper and the manifest. For personal use, first make the check a correct lifecycle/compatibility check; treat real signing requirements separately per OS.

## 3. Current architecture

The application is one Rust binary with an in-process concrete backend:

```text
MCP client (stdio JSON-RPC)
        |
        v
SuperpowerServer  (rmcp, 29 tools or compact 15-tool profile)
        |
        +--> policy.json + blocklist + one global rate counter
        |
        v
UbuntuBackend : shared session, clipboard, window manager, AT-SPI inspector
        |
        +--> ScreenCapture ---> PipeWire/GStreamer or xdg portal screenshot (full desktop)
        +--> InputDriver -----> libei/reis + kbvm (all real desktop input)
        +--> WindowManager ---> GNOME Window Calls / KWin D-Bus
        +--> AtspiInspector ---> AT-SPI2 over D-Bus
        +--> Clipboard -------> portal clipboard or wl-copy/wl-paste commands
```

Key ownership points in the code:

- [`SuperpowerServer`](../../src/src/mcp/server.rs#L155-L195) stores one concrete `UbuntuBackend`, not a platform-neutral provider or an authorized-agent actor. The 29 tools dispatch straight to its methods.
- [`UbuntuBackend`](../../src/src/backend/ubuntu.rs#L62-L102) owns one shared portal session, an EIS driver, window manager, clipboard, and AT-SPI inspector. There is no per-agent identity, app handle, or operation actor.
- The existing traits in [traits.rs](../../src/src/backend/traits.rs#L210-L256) model low-level capabilities (`ScreenCapture`, `InputDriver`, `WindowManager`, `Clipboard`). They do not carry authorization, snapshots, routes, deadlines, receipts, or cleanup ownership.
- The Linux integration is embedded throughout the binary: Unix-only file APIs in [config.rs](../../src/src/config.rs#L1-L8), hard-coded XDG/portal assumptions in [config.rs](../../src/src/config.rs#L201-L227), D-Bus status indicator, `.desktop` discovery and `gio` launching in [apps.rs](../../src/src/backend/apps.rs#L244-L275), and Unix-only executable checks in [main.rs](../../src/src/main.rs#L223-L233). [`Cargo.toml`](../../src/Cargo.toml#L8-L25) declares `ashpd`, `reis`, `zbus`, and `kbvm` unconditionally.
- CI only compiles and tests on `ubuntu-24.04` ([ci.yml](../../.github/workflows/ci.yml#L9-L30)). This Windows host has no usable build path for the current checkout because the Unix APIs are not target-gated.

### One real call path

For a coordinate click, the current flow is:

```text
tools/call click
  -> SuperpowerServer::exec_click
       -> backend.guard_mutation()
            read policy; check read_only and EIS/file pause; count one rate-limit slot
       -> backend.ensure_session()
       -> screenshot_to_logical(x, y) using the latest capture dimensions
       -> guard_pointer_target()
            reject only if the pointer is inside a focused app matching a blocklist
       -> optional full-frame hash
       -> EiInputDriver::click_with_mode()
            move pointer, press modifiers, press/release button, release modifiers
       -> optional verify_changed_if()
            compare desktop pixel hashes for a short period
       -> return text "Clicked (x, y)" or "Clicked (...) [verified changed]"
```

Evidence: [server.rs:431-460](../../src/src/mcp/server.rs#L431-L460), [ubuntu.rs:308-316](../../src/src/backend/ubuntu.rs#L308-L316), [ei_input.rs:499-538](../../src/src/backend/ei_input.rs#L499-L538), and [server.rs:400-428](../../src/src/mcp/server.rs#L400-L428).

This trace shows the central issue: there is a useful safety policy, but it is a **global mutation allow/deny check**, not an application-scoped authorization and outcome model.

## 4. What the current project does well

These are worth preserving rather than throwing away during a port:

- **Unusually broad Linux perception.** AT-SPI2 semantic reading, local OCR, zoom, ruler/Set-of-Mark overlays, smart waits, and batching give it strengths in custom-canvas and low-accessibility apps.
- **A useful MCP surface.** Typed `rmcp` schemas, full/compact profiles, and stdio-only JSON-RPC discipline are good foundations. Stdout hygiene is explicitly enforced in [main.rs](../../src/src/main.rs#L88-L106).
- **Practical safety ideas already exist.** Read-only mode, sensitive-app/dialog substring blocks, dangerous chord blocking, optional clipboard-read blocking, password-field detection, an action-rate breaker, and a manual pause file are useful last-line controls.
- **DPIs were considered.** `CoordMapper` is a clear physical/logical conversion helper with tests ([traits.rs:45-145](../../src/src/backend/traits.rs#L45-L145)).
- **Tree reads are already budgeted.** AT-SPI traversal has depth, node-count, and time limits. Monotonic IDs were chosen to avoid renumbering an old ID onto a new widget ([atspi_tree.rs:62-79](../../src/src/perception/atspi_tree.rs#L62-L79)); the missing part is age/version validity.
- **Batch and waits reduce round trips** for small/local models, a product advantage DSH's raw CUA surface does not provide.

The port should retain these as **platform-independent high-level tools where possible**, but they cannot sit above an authorization/snapshot model that does not exist.

## 5. Invariant scorecard

Scores follow the research playbook: **0 missing, 1 ad hoc/partial and unsafe, 2 partially solid, 3 solid with evidence**.

| Invariant | Score | Current evidence and gap |
|---|---:|---|
| Host-side app permission before native access | **0** | There is no product-level application consent. `guard_mutation` checks a global policy, not whether this agent may access a named app. Reads/capture have no app authorization at all. The portal restore token is an OS-level desktop grant, not an app grant. |
| Session/persistent grants and revocation | **0** | Only `restore_token` and `active_backend` are persisted in [config.rs:181-188](../../src/src/config.rs#L181-L188). No app identity, deny decision, grant scope, revocation, or handle generation exists. |
| Separate system-input gate, off by default | **0** | libei is the only input route. All coordinates/keys go to the real desktop. There is no alternative accessibility route and no separate opt-in gate. The EIS driver can report a compositor pause, but checks are not one atomic validated dispatch and there is no pre-dispatch quiet-period policy. |
| Opaque application/window handles with per-agent ownership | **0** | Tools accept raw numeric window IDs and AT-SPI `@eN` strings. App IDs are mutable desktop identifiers for display, not authenticated handles. All request contexts share one backend and inspector. |
| Fresh AX snapshot and stale-ID invalidation | **1** | IDs are monotonic and the cache is bounded, which prevents silent renumbering. However a new tree read adds entries and never invalidates earlier ones; up to 2,000 old elements remain usable. `click_element` and `type_into` look up that old cache and act without a freshness check. |
| Screenshot coordinate model and media limits | **1** | DPI conversion helpers and screenshot metadata exist. Capture is full-desktop/region rather than an authorized window; input mapping uses the latest width/size rather than a capture identity; there is no hard encoded-byte or pixel limit; OCR/annotation capture is not app-scoped. |
| Bounded in-flight work and deadlines | **1** | Many individual calls have timeouts and tree/OCR/rate limits. There is no single per-session request queue or in-flight limit, no operation-wide deadline, no request/response byte budget, and a batch of up to 50 steps can run for a long time. |
| Cancellation, cleanup acknowledgement, unknown outcome | **0** | No cancellation propagation, helper cancel/ack protocol, receipt type, `OutcomeUnknown`, held-resource registry, or cleanup confirmation. Results are plain strings; failure cannot tell a caller whether input already took effect. |
| Helper isolation, lifecycle, version/hash | **0** | Everything runs in the MCP server process. The PipeWire GStreamer process is a capture implementation detail, not an authorization/control-plane helper. |
| Structured events/audit without sensitive content | **1** | A transient status tracker and tool activity guard exist. There is no operation ID, route, outcome, duration, stable error taxonomy, or local audit. `health_check` statically lists capabilities as ready, even though no successful probe establishes them. |

**Overall: 4/30.** This is not a maturity score for the Linux features. It means the implementation is beyond a throwaway demo in feature reach, but it has not passed the research bundle's Level 1 control-plane requirements and should not be described as safe for unattended or cross-app use in its current form.

## 6. Confirmed problems, in priority order

### P0 — fix before exposing mutation to another platform

**1. Batch retry can repeat an action that already happened.**

[batch.rs:57-68](../../src/src/mcp/batch.rs#L57-L68) retries any `ErrorData` up to the caller's `retries` count. Errors are not classified as before-effect or after-effect. A concrete path is `click` with `verify_changed=true`: the click occurs, but no pixel change within the timeout returns an error from `verify_changed_if`; the batch retries the click. Typing, key presses, and element actions have the same problem.

*Direction:* only a typed `RefusedBeforeDispatch` may be eligible for a retry, and only operations explicitly documented as idempotent should retry. Unknown/post-dispatch failures must stop or return the original receipt/outcome. Do not make "screen changed?" the definition of success.

**2. Element IDs outlive the state they describe.**

New reads insert monotonically numbered elements into one cache ([atspi_tree.rs:253-270](../../src/src/perception/atspi_tree.rs#L253-L270)); they never expire the previous read. [`get_cached`](../../src/src/perception/atspi_tree.rs#L291-L294) only checks presence and capacity. [`exec_click_element`](../../src/src/mcp/server.rs#L849-L907) may call an AT-SPI action on that old object, or click the center of its old bounds. A widget can be replaced, moved, or reused while its `@eN` remains valid. The ID collision protection is good, but freshness is absent.

*Direction:* bind every observation to an app/window-scoped `SnapshotId`/generation; a new read for that target invalidates prior element handles. On execution, require a current snapshot and return `STALE_SNAPSHOT`; then re-read and re-target rather than clicking a cached rectangle.

**3. "One-time permission" is being used for two different concepts.**

The XDG restore token grants global desktop capture/input across sessions. It does not authorize a particular application. Once that portal session exists, the model can list/read/capture other applications; the only product-level restriction is a substring blocklist checked mostly on mutation. `get_ui_tree`, `screenshot`, `find_text`, and OCR capture are not guarded by an app allowlist. A blocked password manager could still be read if it were focused; only typing into an identified password field/matching dialog is prevented.

*Direction:* rename the OS grant to "desktop access" in documentation. Add host-side, application-scoped authorization before discovery-to-handle selection, observation, capture, and input. At minimum, alpha should read an explicit user-owned allowlist of bundle/executable identities and fail closed for unlisted apps. No grant tool is exposed to the model. Update `read_only`/blocklist language so users do not mistake them for consent.

**4. High-risk input is always available and held state has no owner.**

`mouse_down` and `mouse_up` are independent tools ([schema.rs:80-88](../../src/src/mcp/schema.rs#L80-L88)); `hold_keys` waits and then releases ([ei_input.rs:736-765](../../src/src/backend/ei_input.rs#L736-L765)). If a request is dropped/cancelled during that wait, the release statements after the sleep do not run. There is no cleanup registry or "turn ended while key/button is down" reminder. Click and drag have some error-path releases, but not a cancellation-safe ownership model. `pause_on_human_override` only reacts to the compositor's EIS pause signal; it is not a per-action quiet-gap or user-preemption mechanism.

*Direction:* portable alpha should expose only atomic gestures: click, drag with bounded duration, type, key tap, and a single bounded hold operation that cannot outlive the call. Remove or quarantine raw down/up tools until a per-connection resource owner, cancel-aware release, visible cleanup-failure status, and tests exist. System input on the new providers must be a separate permission, off by default.

**5. Typing can silently overwrite and fail to restore the clipboard.**

[type_text_smart](../../src/src/mcp/server.rs#L558-L596) reads the previous clipboard, writes the requested text, sends paste, and only then tries a best-effort restore. If `block_clipboard_read=true`, it deliberately skips the read but still writes the text, so the previous clipboard is permanently replaced. If restore fails or another program changes the clipboard first, it is overwritten without notification. There is no byte limit, no cross-operation clipboard lock, and clipboard read/write are separate tools plus hidden side effects of `type_text`.

*Direction:* typing should not mutate the clipboard implicitly. Either type directly, or make clipboard-assisted input an explicitly authorized operation using an owned clipboard transaction. For alpha, disable clipboard write/paste by default; never claim restoration is guaranteed. If clipboard access stays, bound bytes and serialize it with other operations.

### P1 — required for an honest portable alpha

**6. Results and errors do not express outcome.**

- Tool results are strings such as `Clicked`, `Typed text`, `Activated`, or `Clipboard updated`; errors are `rmcp::ErrorData`/`BackendError` with no stable code/category.
- `verify_changed=true` compares whole-desktop image hashes. Any unrelated pixel change counts as "verified changed"; no change can still mean a successful action with no visible update. It can report a false positive or a misleading failure, and currently raises an error after the action already happened.
- `health_check` reports `capabilities_ready` from a fixed list and `capabilities_pending: []` without probing capture/input/AT-SPI or considering the actual platform ([server.rs:1262-1304](../../src/src/mcp/server.rs#L1262-L1304)).

*Direction:* introduce `Dispatched(receipt)`, `RefusedBeforeDispatch(code)`, and `UnknownOutcome(code)` for mutating calls; keep `Confirmed` as a separate fresh-observation assertion. Use stable codes and next action text. Remove static "ready" claims; report supported, observed, denied, unknown, and unsupported separately. Treat pixel-diff wait as an optional hint, never proof of a semantic result.

**7. There is no operation-wide deadline or cancellation-safe concurrency model.**

The server is `Clone` and shares backend objects. Individual calls take their own locks; there is no actor serializing validate/dispatch, and a tool future can be dropped while awaiting I/O or sleeps. The batch permits 50 steps, three retries, 30-second waits, and 10-second sleeps per step, with no total budget. Screenshots are returned as full base64 with no encoded response cap. `actions` returns only the last image, but that image can be arbitrarily large and encoding it for the response adds another unbounded copy.

*Direction:* add a small operation actor or per-session queue with one active mutating op, bounded wait, monotonic deadline covering queue+native work, explicit cancellation tokens, and a maximum total batch duration/bytes. Bound request, frame, tree text, OCR, clipboard, image encoded size/dimensions, and response size. Avoid holding a mutex while awaiting native calls where possible.

**8. The code cannot be compiled or abstracted for Windows/macOS as-is.**

Linux dependencies and Unix APIs are unconditional; concrete backend/tools assume AT-SPI2, libei, portals, `.desktop`, D-Bus SNI, `gio`, `gsettings`, and `wl-*` commands. `setup` even registers Linux-only paths and probes ([setup.rs:104-143](../../src/src/setup.rs#L104-L143)). This is a compile-time blocker, not merely missing native wrappers. There is also no fake backend for state-machine tests; current tests mostly exercise schemas, helpers, static safety checks, and stdio smoke paths.

*Direction:* make the platform implementation a compile-time selected downstream provider, not a runtime branch inside every tool. Put portable types/host/IPC in crates with no Linux dependencies. Add a fake provider and run those tests on all three OSes in CI.

## 7. Windows and macOS: what changes technically

| Concern | Current Linux | Windows target | macOS target |
|---|---|---|---|
| OS permission | XDG RemoteDesktop/ScreenCast plus PipeWire/libei; persistent portal token is desktop-wide | UIA and same-user Win32 APIs generally do not provide an equivalent OS consent dialog; **the product must supply app authorization**. UIPI still blocks higher-integrity targets | Separate TCC capabilities: Accessibility/AX, Screen Recording (named Screen & System Audio Recording on newer releases), and post-event access. Query each relevant capability; changing the binary's signing identity can make the OS re-ask. |
| App/window identity | `.desktop` ID, GNOME/KWM window refs, AT-SPI bus/path | AUMID, executable path, package/process identity. Paths/AUMIDs are mutable and not publisher authentication | Bundle identifier, executable/process, and signing/team identity when available. Raw window numbers are not durable authorized handles. |
| Semantic observation | AT-SPI2 roles, states, actions over D-Bus | UI Automation via COM, window-scoped in DSH; different controls expose different patterns. Unreadable branches/partial trees and timeouts are normal. Do not assume every window has a full tree. | `AXUIElement` attributes/actions; quality varies by app and web content. Calls to an unresponsive app can hang; use dedicated threads and bounded/cancellable architecture. |
| Preferred control | Existing libei only | UIA patterns first for supported elements; explicit foreground/desktop input fallback. Background window-message input is app-framework-dependent and not universal. | AX actions/value setting first. Posting synthetic `CGEvent` input is a system-level fallback and is gated by macOS privilege; it is not equivalent to an AX action. |
| Capture | Full desktop via PipeWire stream/portal; region crop done locally | Window-scoped capture first. Spike `PrintWindow`/BitBlt versus Windows Graphics Capture on real apps; occlusion, minimized windows, black frames, HDR/protected output, and mixed DPI are test cases. | ScreenCaptureKit, not a screenshot of the whole desktop by default. Per-window capture avoids unrelated content. The single-frame `SCScreenshotManager` API is macOS 14+; older versions need a stream-based path. |
| Coordinates | Screenshot physical pixels versus compositor logical bounds through a mutable mapper | Per-monitor DPI awareness V2; decide title-bar/client-area inclusion and consistently use physical pixels. Never let Windows DPI virtualization supply coordinates unexpectedly. | Screen geometry and AX/CGEvent coordinates are generally in points; capture pixels differ on Retina displays. Store capture pixel size, point bounds, scale, and the exact screenshot generation together. |
| Launch/open | `.desktop` + `gio`/`xdg-open` | StartApps/Explorer or documented executable/package launch path; opening a file/URL through the OS handler is a separate, explicitly authorized action | `NSWorkspace`/bundle APIs; app bundle identity is primary. Do not shell out through a model-controlled string. |
| Clipboard | Portal/wl-clipboard commands, global | Win32 clipboard/OLE; global mutable state and potential focus contention | `NSPasteboard`; global and may contain secrets. Disable by default for the portable alpha. |
| Pause/status | D-Bus StatusNotifierItem plus a runtime pause file | Tray/status UI and low-level hooks are new native integrations. `GetLastInputInfo` alone is coarse and not per-window attribution. | Menu-bar helper/hotkey may need additional permissions; keep pause/stop as a host control first, native indicator later. |
| Packaging | `.deb`, local Rust binary | Local exe/command or app bundle; Windows service/Job object lifecycle for helper. Signing is optional for local-only use; required discipline before distribution. | Helper must have a stable signed app-bundle identity before relying on TCC. A non-sandboxed helper is required for cross-app AX control; do not design around Mac App Store sandboxing. |

### macOS specifics that need a spike, not assumptions

Apple's documentation identifies the pieces, but the combination must be tested on the target Mac:

- [SCScreenshotManager](https://developer.apple.com/documentation/screencapturekit/scscreenshotmanager) provides single-frame ScreenCaptureKit capture on macOS 14+. Capture permission is Screen Recording; hidden/minimized/DRM-protected windows may still be unavailable.
- `AXIsProcessTrusted`/`AXIsProcessTrustedWithOptions` report the Accessibility trust state, and AX actions are the preferred route for supported controls. The bundle's model of "background accessibility" maps naturally to AX actions, not to synthetic global input.
- macOS exposes post-event access separately through [CGPreflightPostEventAccess](https://developer.apple.com/documentation/coregraphics/cgpreflightposteventaccess()) and [CGRequestPostEventAccess](https://developer.apple.com/documentation/coregraphics/cgrequestposteventaccess()). Do not collapse Accessibility, post-event, and Screen Recording into one "allowed" flag.
- Apple's [App Sandbox guidance](https://developer.apple.com/documentation/security/protecting-user-data-with-app-sandbox) lists accessibility API use by assistive apps as incompatible with App Sandbox. A personal, directly signed and non-sandboxed helper is the plausible deployment model.
- **TCC attribution is a launch-path property.** A helper binary embedded in an app, launched by an MCP host, must be tested for which bundle identifier/requirement macOS shows in System Settings. Verify this before building the full provider. Re-signing ad hoc on every rebuild may reset grants; use a stable local/development signing identity and bundle ID. Notarization matters when distributing outside the developer's Mac, not for proving the native APIs.

Rust bindings do exist for these frameworks (for example `objc2-application-services`, Core Graphics/Foundation crates, and community ScreenCaptureKit wrappers). Their availability is not evidence that async/cancellation/timeout behavior is production-ready for this use case. For a small personal helper, Swift reduces FFI and framework-lifetime risk while leaving the host/domain/MCP in Rust. On Windows, prefer a Rust helper using the official `windows` crate; fall back to C# only if the UIA/capture timebox is being consumed by interop rather than product logic.

## 8. Recommended target design

### Minimal personal architecture

```text
MCP clients
   | stdio JSON-RPC via rmcp
   v
Rust MCP adapter
   | typed tool calls; no native calls
   v
Rust CUA host / executor                         <-- the only authority
   | validate -> authorize app -> resolve route -> actor -> deadline/cancel
   | owns handles, snapshots, fresh coordinates, receipts, media, session grants
   | bounded versioned JSONL request/reply over private child-process pipes
   v
native helper (one per host, user session, user privileges)
   | Windows: UIA + Win32 capture/input        macOS: Swift AX + ScreenCaptureKit + CGEvent
   v
operating system / desktop
```

For this personal tool, start with one **lazily spawned child helper per host process** communicating over stdin/stdout pipes (or current-user named pipes on Windows). Windows can put the helper in a kill-on-close Job object. A long-lived shared helper service is only needed when many hosts/agents must coordinate, so it is unnecessary complexity now. The helper must be the process holding native resources and OS permissions; it must not run as a network service or elevated/admin process.

This preserves the key control-plane split without copying DSH's multi-agent deployment:

- **MCP adapter:** schema and transport only.
- **Host/executor:** all product authorization and state. No tool or batch path may bypass it.
- **Helper:** validates the admitted native target again, performs bounded native operations, reports dispatch acknowledgement and cleanup state. It never decides whether an app is granted.

### Contract to settle before implementation

1. **Typed operations and capabilities.** Define one serializable operation enum or per-method typed structs, capability query, server-side hard limits, and capability-dependent schemas. Static support (OS/build), current OS permission, and user policy are different axes. Do not advertise a system-input parameter if it is disabled by policy on this run.
2. **Opaque handles and generations.** `AuthorizedApp`, `WindowRef`, `SnapshotId`, `ElementId`, `RequestId`, `GrantId`. A snapshot belongs to one app/window; a new observation of that target invalidates old elements. Window bounds are included in the observation key, so moving/resizing invalidates coordinates for that screenshot.
3. **One screenshot coordinate contract.** Coordinates always refer to the exact screenshot generation returned to the model. Store original pixel dimensions, model-delivered dimensions, window bounds in native coordinate units, and scaling. Do not mix "global desktop pixels" with window-relative screenshot pixels in the portable API. Keep the legacy Linux tools under explicit legacy names/behavior if compatibility is needed.
4. **Outcome and retry classification.** Mutations return a receipt with `Dispatched`, `RefusedBeforeDispatch`, or `UnknownOutcome`. Only a refusal proven to be before native effect and an explicitly idempotent request may be retried automatically. Timeout/cancel after possible dispatch is unknown and invalidates affected operations. A fresh read may produce a separate `Confirmed` assertion.
5. **Bounds on every layer.** Enforce frame size before allocation, schema/size before parsing huge parameters, request/response byte caps, tree nodes/depth/text size, capture pixels/encoded bytes, clipboard bytes, hold duration, observer/cleanup grace, batch wall-time and result count. The tool model may request lower limits, never higher hard maxima.
6. **Cancellation and cleanup ownership.** Each request has a monotonic deadline and cancellation token. The helper acknowledges cancel or records what already dispatched. Per-connection held resources (if raw APIs ever return) are released in reverse order; unconfirmed cleanup is visible. Portable alpha exposes no cross-call held resources.
7. **Application identity and allowlist.** Use native identity with display name/path/team or package metadata; store canonical identity for grants. Keep session allowlist distinct from OS permissions. Do not grant based on display name/title alone. Revalidate the target process/window identity before high-risk input.
8. **Privacy defaults.** Window-scoped screenshots and tree reads only for allowed apps. Do not persist screenshots by default; if an attachment cache is added, use app data with restrictive ACLs and TTL. Log metadata (request ID, app alias, method, route, outcome, duration, error code), never full typed text, clipboard content, accessibility text, images, or tokens. Let the user opt into a redacted diagnostic bundle.

### How much policy is enough for a personal alpha?

The research recommends SQLite and a permission center for a mature product. Those need not be built before the OS providers work. A workable sequence is:

- **Alpha:** user manually maintains an allowlist of app identities in the local config, read only by the host at startup. Applications must have an entry before discovery returns an authorizing handle, observation, capture, or input. Revocation = remove entry/restart; old handles must die with the process. No model-facing grant API. This is intentionally simpler and less conveniently revocable than the finished product.
- **Beta (daily personal use):** add explicit per-session allow once, persistent allow/deny, "ask again", and revocation generations in a small local store. Choose SQLite when there is a UI or query/audit need; a single actor owning a well-tested atomic store is sufficient before then. If persistent storage is corrupt/unavailable, fail closed rather than silently downgrading.
- **Do not** treat the initial allowlist as prompt-injection-proof against an agent that also has unrestricted shell/filesystem tools. The research calls this ambient authority out separately. Fixing that requires keeping grant changes outside the model's tools and, ideally, a human confirmation that names the app and capability. Document the residual risk for the alpha.

### What not to port into the portable core yet

- `mouse_down`, `mouse_up`, free cross-call held keys, `hold_keys` as an open-ended primitive.
- Desktop-global screenshot as the default capture, annotation overlays, OCR on the whole desktop, and region-based OCR before authorization.
- Human-like cursor arcs/default typing cadence as a core default. They add delay and nondeterminism, are associated with anti-bot evasion rather than reliability, and are poor defaults for a personal tool. Keep them opt-in or drop them from the new provider.
- Clipboard-backed typing with automatic restoration, broad clipboard reads, and long batches that can retry.
- Live previews, animations, code mode, diff subscriptions, UI onboarding, multi-agent scheduling, and an auto-updater.

Keep OCR/zoom/SoM and batching on the roadmap as **high-level host features**: OCR is useful for Windows custom canvases and macOS; native macOS Vision and Windows OCR are options, but they should run over an already-authorized window screenshot after the core path is trustworthy. They are not part of the first Windows observe slice.

## 9. Implementation roadmap and acceptance gates

### Phase 0 — make the shared contract real before adding an OS

Do this against the existing Linux backend, not a fresh rewrite:

1. Fix the confirmed P0 errors: remove unsafe generic batch retry, introduce freshness for element handles, stop implicit clipboard mutation, quarantine raw held-input tools, and ensure all reads/capture/input pass one app authorization gate.
2. Introduce portable core types and an executor boundary. Keep native Linux functions as an adapter behind a provider trait/interface; do not move every tool at once. Every public tool, including each `actions` step, must go through the same executor.
3. Add a deterministic fake provider and cross-platform tests for: unapproved target never reaches native; a second tree read rejects old element; cancel-before-dispatch has no effect; timeout/cancel after dispatch is unknown; no auto-retry after unknown; helper exit invalidates handles; batch stops rather than replaying; size/node/deadline limits.
4. Split the binary's startup/platform modules so shared crates compile without `ashpd`, `zbus`, `reis`, Unix file modes, or Linux desktop shell commands. Keep Linux available behind its target provider. Start CI compilation/tests for a Windows host with the fake provider and macOS with Swift test target if introduced.

**Exit gate:** on Linux the app still has its useful read/wait/batch behavior, but no mutation can bypass the executor; a fake-provider test suite passes on Windows and macOS; `cargo check` reaches only OS-provider crates on each target. No further OS UI work is required yet.

### Phase 1 — Windows read-only alpha (recommended first)

Implement the smallest Windows helper and provider for an explicitly allowlisted app:

- Helper handshake (`version`, protocol, helper digest/expected identity), supported capability report, clean exit, parent-owned lifecycle; current-user only; no network listener.
- Enumerate running apps/windows and return opaque authorized handles after allowlist match. Use native executable/AUMID identity, not label matching.
- Read one bounded UIA tree for an authorized window (nodes/depth/text/time limits, partial/unreadable markers, stable error codes).
- Capture only that window, with pixels/dimensions/bounds/scale and a generation. Return exact delivered-image metadata and enforce encoded/pixel caps.
- Optional wait_for on the new observation model; no input methods.

**Exit gate:** a human pre-approves Notepad and one Chromium window; the agent can inspect their tree and window screenshot, but an unlisted app cannot be selected/read/captured; moving/resizing between screenshot and a later request makes old coordinates invalid; helper kill invalidates handles and a new selection starts cleanly. Repeat on 100/125/150/200% scaling and a second monitor. Do not claim universal UIA coverage.

### Phase 2 — Windows controlled-input alpha

- Add AX invoke/set-value on supported controls. These still require an app grant and current snapshot even though they do not use the physical mouse/keyboard.
- Add atomic click/drag/type/key-tap through a **separate system-input opt-in**, off for new providers by default. Validate allowed foreground/target and recheck after any wait in the same actor turn; implement a simple quiet-period guard before enabling full input. Never silently focus another app.
- Add dispatch receipts, post-call fresh-observation guidance, error recovery text, and no automatic retry. Add helper cancel/ack for queued/in-progress requests; test helper death at each stage.
- Do not expose free-form held input until cleanup ownership and user-visible failure handling exist.

**Exit gate:** UIA action works without moving the real pointer; system keyboard/mouse refuses when disabled; foreground change/user activity before dispatch has no effect; a timeout after input is reported as unknown; fresh UI state, not a hash heuristic, confirms the intended effect; clipboard does not change as a hidden consequence of typing.

### Phase 3 — macOS permission and observation spike, then alpha

First make a throwaway signed helper app bundle and validate the four unknowns on the actual target Mac/version:

1. Which bundle/TCC identity gets prompts and grants for Accessibility, Screen Recording, and post-event access under the real launch path?
2. Does window-scoped ScreenCaptureKit capture return usable pixels for normal, occluded, minimized, multi-display, and Retina cases? Record point bounds versus pixel dimensions.
3. Can AX reads return bounded partial trees/actions for a simple native app and a Chromium window without wedging the helper? How is timeout/abort handled around an unresponsive AX call?
4. Does a stable local signing identity preserve grants across ordinary rebuilds/restarts? Test the documented reset/re-consent path.

Only after that, implement read-only authorized app selection, AX tree observation, and window capture through the same host/provider contract as Windows. A Swift helper is acceptable and probably faster here; the helper still reports the same domain-level results and errors.

**Exit gate:** same authorization/freshness behavior as Windows read-only; TCC status is accurate per capability; screenshots use window pixels with a tested point/pixel scale; denied/unresponsive apps fail with a clear state; no target Mac grant is inferred from a Windows capability.

### Phase 4 — macOS input and daily-use hardening

- AX actions first; explicit post-event input only with separate opt-in, target/foreground validation, and a clear explanation that it is system input. `CGEvent` key mapping must respect keyboard layout and handle Unicode/text separately.
- Helper crash/restart, cancel before/after dispatch, sleep/wake/display changes, lock screen, permission revoked while running, and process exit handling.
- Metadata-only local audit plus a simple diagnostics command; retention/clear controls only if screenshots are ever persisted.
- Stable bundle/signing identity documented. Notarization/installer polish only when distributing to another person's Mac.

**Exit gate:** same no-bypass/no-blind-retry outcome tests as Windows; native permission revocation invalidates access without a helper restart race; no stuck input on normal cancellation/error paths; forced-kill limitation and secure-input restrictions are documented.

### Phase 5 — optional parity and comfort features

After both new providers survive real daily tasks: restore higher-level OCR/zoom/wait/batch features over authorized window observations, evaluate native OCR, add a lightweight personal UI or tray if genuinely needed, add persistent grant/revocation management, then signing/updater and optionally code mode. Linux keeps working behind the same provider contract; avoid making all 29 current tools a compatibility requirement for Windows/macOS.

## 10. Personal project scope: what "done" should mean

This does not need to satisfy the bundle's commercial "mature product" checklist to be valuable. A realistic personal definition of done is:

- One person can install/launch the MCP server on their Windows PC and Apple Silicon Mac and run a small, clearly reported set of observe/control tools.
- Every read/capture/input requires a human-owned app allowlist; OS permission and product app consent are displayed as different concepts.
- The model can query truthful platform capabilities and gets stable errors that say whether to re-observe or stop.
- No batch/automatic retry repeats a possibly effective action; a helper crash does not silently reuse old handles.
- System input is explicitly enabled for the new providers and can be left off for a read-only agent. Raw held input is absent until cleanup is credible.
- Retina/HiDPI and multi-monitor coordinates are tested; screenshots are window-scoped and bounded.
- Logs do not contain screenshots, accessibility dumps, clipboard text, or typed secrets. There is no claim of universal compatibility or universal cleanup.
- The Linux backend still passes its existing tests; a fake provider host suite runs in CI on Windows and macOS; real desktop smoke tests are recorded manually on each target because hosted CI cannot grant interactive TCC/UIA access reliably.

Explicitly **not** required now: accounts, cloud services, billing, multi-user tenancy, organization audit, a plugin ecosystem, remote control, code-mode REPL, always-on service, app-store distribution, or feature parity across every existing Linux tool.

## 11. Open decisions before coding

1. **First target machine:** Windows is recommended first because the research evidence exists; if the Mac is the daily driver, do macOS Phase 3 immediately after Phase 0.
2. **Minimum OS versions:** recommend a concrete baseline such as Windows 11 x64 and Apple Silicon macOS 14+ to avoid supporting old capture APIs and Intel hardware initially. Confirm the actual hardware before committing; picking macOS 14+ permits the single-frame ScreenCaptureKit path, but a stream fallback is still needed for some cases.
3. **Helper language:** Rust Windows helper is the default; Swift macOS helper is the pragmatic default. Do not start both native providers before the shared fake-provider suite passes.
4. **Alpha consent mechanism:** manually edited local allowlist is the smallest safe starting point. A native/host-evaluated consent prompt can replace it in beta; do not expose a model-callable grant tool in the meantime.
5. **At most one agent at a time initially.** This removes multi-client helper and cross-agent fairness work without weakening the per-operation authority checks.

## 12. Bottom line

The project does not need a rewrite and should not chase full DSH parity. Its strongest assets are its Rust MCP surface and visual/semantic perception ideas. Its largest weakness is not missing Windows or macOS APIs; it is that the current architecture treats "a tool can reach the OS" as "the agent may perform this action." Porting that directly would multiply the weakness.

Build the small, shared authority/outcome layer and fake-backend tests first. Then let a narrow Windows helper prove observation, followed only by separately gated input. Use the same contract for a deliberately small macOS helper after validating TCC, AX, and ScreenCaptureKit on real hardware. Keep the Linux extras as optional reach, not the blueprint.
