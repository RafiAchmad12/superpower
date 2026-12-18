# Architecture Research: DSH Computer Use 0.3.0-rc.4

This file describes the architecture that was verified in the installed DSH packages. It is the primary reference for the Rust translation in [04-rust-implementation-blueprint.md](04-rust-implementation-blueprint.md).

## 1. Context and containers

DSH is a plugin-composed agent host. Computer Use spans several packages rather than one monolith:

| Package | Role in this design | Implementation facts |
|---|---|---|
| `@deepseek-ai/dsh-computer-use` | Minimal exclusive provider registration/registry concept | Shared contract; no native operations |
| `@deepseek-ai/dsh-cua` | Shared CUA application objects, host execution, consent, NativeClient, client UI | TypeScript; React 19 in client package metadata; Zod request parsing; Typert Remotes |
| `@deepseek-ai/dsh-cua-windows` | Windows provider, helper supervision, Windows/WSL transport, input policy, guidance | TypeScript host adapter plus packaged C#/.NET helper (`dsh-cua-windows.exe`, `CuaProtocol.dll`) |
| `@deepseek-ai/dsh-cua-mcp` | Exposes Computer Use via MCP stdio for external harnesses | TypeScript; official MCP server library; one Agent per connection |

DSH also has a macOS provider package, but it is not installed/audited on this Windows machine.

### Deployment view

```text
+-------------------------------------------------------------+
| DSH / agent application process(s)                          |
|                                                             |
|  Agent loop  +  tool registries  +  cua_run_code runtime     |
|       |                  |                    |             |
|       +----------> shared CUA runtime <--------+             |
|                    |  policy | handles | media  |             |
|                    +----------------------------+             |
|                                  |                            |
|                      per-Agent NativeClient                   |
|                                  |                            |
|                    provider: WindowsNativeRuntime             |
+----------------------------------|--------------------------+
                                   | local named pipes (JSONL)
                                   | or stdio bridge if Host is WSL
+----------------------------------v--------------------------+
| dsh-cua-windows.exe (C#/.NET) — shared native helper        |
|  helper service, connection state, desktop queue             |
|  UI Automation, capture, window/input operations             |
+----------------------------------|--------------------------+
                                   | Win32, UIA, Shell, clipboard
                              Desktop session
```

### Why the helper is a separate process

**DSH fact.** The Windows provider launches `dsh-cua-windows.exe --serve --instance-id <id> --runtime-key <sha256> ...`. The helper returns readiness on stdout with `protocol`, `runtimeKey`, `instanceId`, `endpoint` (named pipe), and `launcherId`. The host verifies hash and instance identities before connecting. The helper is a shared service: the provider owns the process supervisor/lease, while each Agent gets its own connection.

**DSH fact.** The helper joins a named kill-on-close Job before accepting connections. Windows ends the service when the last handle to that Job closes, including when a custom `helperPath` is outside the installation directory. A `--serve` connector starts the service with explicit breakaway from the connector's subprocess Job. A helper without connections exits after `connectTimeoutMs`.

**Why this matters for a product.**

- Native desktop APIs and COM are isolated from the agent/LLM host.
- The service can run in the interactive user session even if the host runs under WSL.
- Multiple agents and host processes can share one desktop helper without sharing their per-Agent handles and access state.
- Startup identity, version, hash, and lifecycle are explicit instead of implicit child-process assumptions.

## 2. Responsibility and state ownership

| State/resource | Owner | Notes |
|---|---|---|
| Model conversation and tool call | Agent/host | Model decides intent; it is not trusted for authority |
| CUA operation schema and result parsing | Shared `dsh-cua` runtime | Zod union and result schemas validate both host inputs and native replies |
| Application consent policy | Shared host (`ApplicationAccess`/permission store) | Durable JSON/domain store in DSH; lock per profile |
| Per-Agent connection and handles | Shared `dsh-cua` executor + `NativeClient` | One connection per Agent; one active request at a time |
| Current accessibility snapshot | Object facade / `CuaCoordinates` | Per `appHandle`; new observation invalidates old element IDs |
| Screenshot attachment and model-resized image | Host attachment system | Native reply has base64 bytes + dimensions + window identity; host stores and may resize |
| Helper process and shared transport | Windows provider (`WindowsNativeRuntime`) | Helper supervisor owned by provider, not Agent |
| Desktop serialization / target validation / input | Native helper | Authoritative OS-level checks and dispatch |
| Held keys/buttons | Native helper per connection, projected by shared host | Cleanup and reminders are connection-owned |
| Application/process/catalog discovery | Native helper | Catalog enumeration + visible top-level window aggregation on Windows |
| Session activity list shown in UI | Host remote service (`CuaAccess`) | Derived from `cua/operation-submit` events; live-only, not persisted |

A central design principle: **the model-facing object layer stores handles and snapshots; the helper stores OS-level resources; the policy layer stores consent.** Do not merge these lifetimes.

## 3. Operation pipeline

### 3.1 Tool surfaces

Two DSH registration shapes exist:

- `cua`: direct typed operation tool. DSH's default preset behavior registers raw `cua` for the matching `agentPreset` (default `ptc`) and registers `cua_run_code` for other Agents where program runtime services are available. `agentPreset: false` registers raw `cua` globally.
- `cua_run_code`: a private PTC registry entry per program-mode Agent with its own isolated persistent Node environment. A provider initializer installs the `cua` object once per new process. Private nested `cua` calls stay policy-checked, logged, cancellable, and screenshot-enabled.

The model's direct list excludes the private nested operation tool; it sees only the program entry where applicable. This avoids exposing duplicate competing tools to the model while retaining fine-grained control inside the program.

### 3.2 Host validation and authorization

For each raw or nested call, the shared executor:

1. Aborts immediately if the caller/lifetime/owner signal is already cancelled.
2. Parses arguments with the authoritative operation schema. Invalid input rejects with method/field/requirement diagnostics before native dispatch.
3. Gets or creates the Agent's `NativeClient`.
4. Requires a connected/authorized app for operations carrying `appHandle`; otherwise returns `APP_ACCESS_REQUIRED`.
5. Resolves input route and system-input policy for input methods.
6. Converts model/window coordinates into provider parameters via `CuaCoordinates`.
7. Runs the request through `access.run(nativeClient, appHandle, signal, dispatch, ...)`, so policy/consent/revocation wrap dispatch.
8. Submits a native request, normalizes/validates the result, and returns it.

For screenshot operations, the order is more involved (see below). For `getApp`, first-use consent and selection happen in the host around the native result. For `getCapabilities`, the host merges static provider capabilities with runtime data.

### 3.3 NativeClient request lifecycle

```text
caller                NativeClient                     native pipe/helper
  |  request(method, params, signal) --->                    |
  |                        validate byte size                  |
  |                        serialize JSON line                 |
  |                        assign/use callId                   |
  |                        write ------------------------------>|  admission checks
  |                        await result                        |  optional prepare frame
  |                        <--------------------------- prepare |  (observer maybe waits)
  |                        write dispatch control ------------>|
  |                        <-------------------------- result   |
  |<---- resolved value ---|                                   |
```

**DSH facts from the implementation:**

- Wire messages are newline-delimited JSON (`\n`), decoded as strict UTF-8.
- Requests look like `{id, method, params, prepare?}`. Replies are `{id, result}` or `{id, error:{code,message}}`.
- One active request is allowed per `NativeClient`; a second gets `NATIVE_BUSY`.
- Request bytes are checked before write against `maxRequestBytes`; accumulated replies are bounded by `maxResponseBytes`.
- Each request has a deadline: normal `timeoutMs`; captures use `min(timeoutMs, screenshotTimeoutMs)`.
- On caller abort or timeout, client sends `{type:"cancel", id}` and waits up to `graceMs` for helper acknowledgement. If it does not get acknowledgement, the connection is invalidated with `NATIVE_CLEANUP` because the operation may already have taken effect.
- A native refusal (`APP_ACCESS_DENIED` etc.) preserves the connection; transport/protocol errors invalidate it.
- Cleanup callbacks can be registered on the connection. During graceful disposal, they run before the pipe closes; after forced failure they receive `canRequest: false`.
- `prepare` frames are optional diagnostics sent by the helper only when the client requests observation. If `wait` is true, the helper holds dispatch until the host sends `{type:"dispatch",id}`. Host listeners receive a `cua/operation-prepare` event. The helper checks again after the wait.
- `screenshot` diagnostics are bounded to 8 KiB and include stages/timings, not the screenshot bytes. Errors include these diagnostics.

### 3.4 DSH Windows helper connection setup

`WindowsNativeRuntime.connect()` creates a `WindowsChannel` referencing one lazily started supervisor (`WindowsHelper`). The helper startup flow:

1. Compute SHA-256 of helper executable → `runtimeKey`.
2. Generate `instanceId`.
3. Spawn `helperPath --serve --instance-id ... --runtime-key ... --connect-timeout-ms ... --grace-ms ...` with `--host-pid` on native Windows.
4. Read first newline-delimited readiness frame from stdout within connect timeout; validate `runtimeKey` and `launcherId`.
5. Host opens named pipe to `endpoint`.
6. Per-Agent channel sends `{type:"hello", protocol:1, runtimeKey, config:{maxRequestBytes,maxResponseBytes,axTimeoutMs,textEventIntervalMs,screenshotTimeoutMs,timeoutMs,graceMs,pollIntervalMs,maxClickHoldMs,maxDiffNotifications,recentActivityWindowMs,activityReadKey,inputGap}}` plus newline.
7. Helper replies `{type:"ready", protocol:1, runtimeKey, instanceId}`.
8. Channel merges a final `{"type":"closed"}` cleanup acknowledgement and otherwise streams JSONL replies to its `NativeClient`.

Under WSL, each channel spawns `helperPath --bridge ...` and uses its stdin/stdout as the framed stream. The Windows provider retains a hashed copy of the helper in a Windows-visible cache for WSL.

### 3.5 Native reply and local observation normalization

The shared host validates raw replies with provider-agnostic schemas. Some native fields are private and used only to update coordinate/watch state before the public result is returned (`native-observation.ts`). For `getState`/`listWindows`, the host normalizes window observation data via `observeNativeWindows`; for screenshot, it verifies `windowId` matches and stored/decoded dimensions agree.

**Lesson:** do not pass arbitrary native JSON straight to the model. Validate, redact private fields, attach metadata, and return a documented public result shape.

## 4. Major operation families

### 4.1 Application discovery and selection

**DSH fact — Windows discovery.**

- `cua.listApps()` aggregates applications from eligible visible top-level windows in the current interactive Windows session.
- `cua.findApps(query)` searches installed applications from the StartApps catalog (AppsFolder) plus running-window information. An empty string/null returns all discovery-scope apps without max-match cutoff; a nonempty query is literal case-insensitive substring matching on names, IDs, and known executable paths. Too many matches returns `AMBIGUOUS_APP`; default max matches is 20.
- Windows IDs come from an explicit AUMID, package-process AUMID, or executable path; identical ID strings merge, case-sensitively. Labels do not determine identity. Windows returns provider-issued IDs without PIDs.
- `getApp(selector)` can accept a returned ID or existing absolute `.exe` path. For a stopped app, launch is requested through Explorer after consent. `app.getWindows()` returns current windows for that app; one app can span multiple processes. Previously admitted HWND-like window IDs remain listed while valid, including hidden windows.
- Application and window selection are separate from reading accessibility or taking screenshots.

**DSH fact — permission attributes.** Windows selection provides an authorization digest plus optional AUMIDs and executable paths. Permission matching groups records by matching attributes (AUMIDs/paths). The docs explicitly warn these attributes **group permissions, not authenticate publishers**; names, icons, signatures, and ancestry are not attributes.

**Product takeaway.** Treat app identity as a policy decision with its own identity model, not as an opaque string used only for display.

### 4.2 Accessibility observation

**DSH fact — Windows.**

- Accessibility is window-scoped; `appLevelAccessibility=false`.
- `window.getAccessibilityTree()` explicitly reads UI Automation. Defaults: `maxElements=2000`, `maxDepth=25`; caller may override per read.
- Element IDs are opaque strings from the current application accessibility snapshot. A new read on any window of that same App replaces the facade's snapshot; old IDs must not be reused.
- If an element disappears during read, its row becomes an indented `[One child could not be read.]` without ID. If sibling enumeration cannot continue, output ends with `[Child list incomplete.]`. Raw result sets `hasUnreadableElements`; a disappearing root fails with `STALE_SNAPSHOT`.
- `showDiff:true` subscribes to UIA structure/property/text notifications for one window. Initial read or first after cancellation returns full tree. Changing window/options, reaching traversal limit, or unreadable elements also returns full tree. Distinct event count is capped (`maxDiffNotifications`, default 50); when exceeded or summary too large, it says `Diff too large. Showing the current tree instead.` and returns current tree.
- `getActionSchema(action)` returns parameter schema; `performAction` and `invoke` map to UIA/default patterns.

**Product takeaway.** Treat accessibility trees as versioned snapshot documents with bounded size, not DOM nodes that survive across calls.

### 4.3 Screenshot pipeline

```text
Agent asks window.getScreenshot()
  -> host checks app authorization
  -> host resolves attachment store + model image target (or configured fixed target)
  -> NativeClient request screenshot
  -> helper captures explicit window, returns bytes + mime + pixel dims + windowId
  -> host validates window identity + decoded dimensions
  -> admitEncodedImages(attachments, [{data, mediaType}])
  -> attachments.readImageRequest(attachment, target) for model-appropriate size/encoding
  -> if resized: save derived image as attachment
  -> coordinates.screenshot(appHandle, windowId, bounds, finalImage)
  -> render latency diagnostics, return metadata + image attachment to model
```

**DSH fact.** Screenshot returns are separate from AX state. A failed accessibility read does not prevent a screenshot from being attempted and vice versa. Screenshot coordinate errors retain stage/attachment codes. The native screenshot has a pixel size; resizing invalidates mappings to old screenshots. If the model route cannot accept images and no fixed screenshotTarget is configured, capture is refused before dispatch with `MODEL_DOES_NOT_SUPPORT_IMAGES`.

**Product takeaway.** Separate raw capture from model-presentation derivatives. Keep exact pixel dimensions, window bounds, DPI context, and the attachment the model saw.

### 4.4 Input routing and window validation

**DSH fact — Windows.**

- Methods include `mouseMove`, `toggleMouse`, `click`, `drag`, `pressKey`, `sendKeyEvent`, `typeText`, `paste`, `scroll`, plus AX element operations.
- Background input posts window messages without changing foreground. UWP keyboard lacks AttachThreadInput support; UWP/WPF/WinUI pointer input with mouse-in-pointer enabled is unsupported. Chromium-based apps are known to work with window messages.
- Explicit `useSystemInput:true` uses system keyboard/mouse queue; it requires the intended foreground window (and for pointer, target under pointer).
- `typeText`, `paste`, and `scroll` always use system input on Windows and follow the system-input policy. `scroll` has no window-message route or `useSystemInput` option.
- `mouseMove` reports route taken and whether system pointer moved. `show` returns windowId/foregroundChanged. Click/drag accept `holdMs`/modifiers; hold max `maxClickHoldMs` default 5000.
- `toggleMouse` down chooses route; matching up follows original press route through original Window object, enabling explicit release.
- Drag checks topmost window only at its starting point; overlay along path can capture drop.
- Windows validates app association at first admission, then trusts window ID while valid for later observations/input; native geometry checks happen before dispatch.

**Product takeaway.** Make input route a first-class type (`Background` vs `System` vs `FollowPress`) rather than an optional bool scattered through code. Each route has different eligibility and validation.

### 4.5 Clipboard operations

**DSH fact.** `paste` writes/sends clipboard text; Windows helper config has `maxClipboardBytes`, `pasteReadTimeoutMs`, `pasteText` wait observation; shared executor uses a file lock named `dsh-cua-system-clipboard` around paste because the system clipboard is shared across processes. The Windows README notes `pasteReadTimeoutMs` is currently unused on Windows; paste does not wait for clipboard consumption.

**Product takeaway.** Treat clipboard as global mutable state: serialize access and respect byte/time limits. Do not silently retry a paste after cancellation.

### 4.6 Held keyboard/mouse input

**DSH fact.** Shared host tracks held keys/buttons only when the provider opts into `heldInputState`. DSH's helper tracks each connection's held resources. When a `cua_run_code` program or turn succeeds with input still held, a system reminder lists the held keys/buttons with target and input mode. On program failure, cancellation, environment reset, or provider disposal, cleanup releases owned inputs in reverse press order where possible. A helper tracks a window press only when Windows queued the message; cleanup removes the record even if control vanished or post failed.

**Limits DSH documents.** Another connection can use different keys/buttons simultaneously. If the user presses the same key while helper holds it, helper cleanup `up` can interrupt that press. Forced helper termination cannot guarantee release. System cleanup releases go to the desktop; original window may no longer receive them. Explicit release follows saved route and does not recheck foreground/lock.

**Product takeaway.** Track and release held state explicitly; never leave a down event implicit. Treat OS-level forced death as an acknowledged residual risk, not solved by cleanup code.

## 5. Permissions and revocation architecture

**DSH fact — storage.** `CuaPermissionStore` uses `storageDomain` over configured backend. Default JSON backend writes `$DSH_HOME/storages/cua_permissions_<sha256>.json`, digest of canonical profile directory. Each authorization check opens fresh state under profile file lock and closes its domain; native dispatch uses separate application lock. Hosts on different machines/PID namespaces must not share files/lock.

**DSH fact — records.** Records hold authorization key, optional `attributes` from provider (AUMIDs/paths), matched `cua.id` set, display metadata (name, executable path, icon target). A handle stays bound to the decision selected at selection time, preferring saved denial, saved grant, session refusal, then session grant. Clearing a saved decision updates connected attribute groups in one transaction. Session grants require conversation context; durable grants require persistent storage and reusable identity. If persistence unavailable, storage failures reject access rather than substituting ephemeral permission.

**DSH fact — system input control.** `SystemInputControl` is created only when provider supports system input and profile allows it. If blocked by config/preference, tool schema/guidance remove the capability and requests fail before consent/native input. On platforms with UI countdown support, approval timeout defaults 30000 ms; without visible UI countdown it waits. System input approvals are independent from app access.

**DSH fact — delegated agents.** A delegated subagent shares the root conversation's session decision. If it tries to select an app not approved by its root session, it fails with `APP_APPROVAL_UNAVAILABLE` and is guided to message the root Agent so the root requests approval. Forked/side/other conversations need their own consent.

**Recommendation for Rust.** Use a single policy service with explicit `ConsentScope { Request, Session, Persistent }`, identity rows, and grant generations. Store in SQLite (WAL) and return a `GrantId`/`generation`; every handle references one. Revocation bumps generation and closes or marks affected channels invalid. Keep per-profile DB path scoped by user/profile.

## 6. Events, client decoupling, and authority

**DSH fact.** Host plugins can observe CUA through events:

- `cua/operation-submit` — emitted once per native request, including outside turns, after app consent admits an app-handle operation and before native dispatch. Carries `sessionId`, `method`, optional `target {appId, appName, windowId?}`, optional `useSystemInput`, and a `finished` promise resolving when native request settles. Listener errors logged, do not affect operation.
- `cua/operation-prepare` — emitted through helper `prepare` frame only when listener present. Carries about-to-send input (pointer/key/text) and is parallel; listeners may delay dispatch up to bounded time. If window changed during wait, helper rechecks and refuses.
- `CuaAccess` listens to submit events to update Session panel activity and track app icons; state lives in memory and clears on agent disposal.
- Client permission UI is a remote presentation layer; browser owns no authority. Host permission queries/actions go through Remote service; read-only icons are separate from decisions; revocation is host action.

**Product takeaway.** Event bus makes previews, animations, audit UIs, and live activity possible without coupling them into native operations. Preserve the rule: observers are advisory, failures are logged, policy remains on host.

## 7. Capabilities, guidance, and configuration

**DSH fact.** Provider startup capabilities are fixed at install: platform, methods, app-level AX, system input, keyboard scopes, browser, coordinate space. Native `getCapabilities` RPC reports runtime permission/lock state. Host merges both. Guidance is generated by provider for raw vs code-mode kinds and then augmented with shared held-input/system-input/AX defaults/max hold text. Config includes operation timeouts, connect timeout, AX defaults, screenshot target, max request/response bytes, clipboard bytes, drag duration/steps, click hold, grace, approval timeout, recent activity window, input gaps. DSH defaults important values include 60 s operation deadline, 60 s AX timeout, 60 s screenshot timeout, 600 s connect timeout, 60 s grace, 5000 ms max hold, 2000 nodes/25 depth, 30 s recent-activity watch.

**Product takeaway.** Put all limits in one typed config with validation by the same schema the UI/docs read. Do not bury magic numbers.

## 8. Architecture lessons, not implementation baggage

### Keep

- Explicit slow-changing service boundaries.
- Per-Agent connection/handle ownership with shared helper service.
- Host-owned typed schema/policy/snapshots/screenshot admission.
- Versioned local IPC with negotiated/bounded config frames.
- Prepared observer hooks for preview/animation before action.
- Cleanup protocol and invalidation semantics.
- Provider capability declarations and platform guidance.

### Replace or improve in Rust

- Replace TypeScript/Zod/Cordis types with `serde` enums/newtypes and generated schemas; no need for Cordis.
- Replace JSON permission storage with transactional SQLite; add migration, integrity constraints, and audit queries.
- Replace manual Node stream frame parsing with a reusable `cua-ipc` frame codec with property/fuzz tests.
- Replace C#/.NET helper with Rust + `windows` crate if you want one runtime; budget time for UIA COM and capture quirks. Alternatively keep a C# helper as a deliberate exception while Rust owns host/product.
- Revalidate window/process identity more strongly before high-risk actions if your threat model requires it. DSH explicitly admits it trusts an admitted HWND while valid.
- Prefer `Unknown` outcome state over retry logic everywhere.

### Do not couple

- Do not put UI/React components in the core helper crate.
- Do not expose raw `HWND`, COM pointers, or pipe handles as long-lived model-facing objects.
- Do not let a clipboard lock, UI preview, or telemetry listener block the native request queue indefinitely.
- Do not treat one native helper process as permission authority for all sessions; keep per-Agent grants separate.

## 9. Reference sequence: safe click with recovery

```text
1. capabilities = getCapabilities()
2. app = getApp("Notepad")                  # approved, handle returned
3. windows = app.getWindows()               # pick windowId
4. win = app.getWindow(windowId)            # no native read yet
5. tree = win.getAccessibilityTree()        # snapshot S
6. click(tree.elementId("Save"))            # dispatch through host policy
7. result = {dispatched:true}               # NOT proof saved
8. fresh = win.getAccessibilityTree()       # new snapshot S+1
9. success only if fresh state supports it
   OR if click error is STALE_SNAPSHOT/WINDOW_CHANGED:
       re-observe, rebuild target, decide anew
   OR if NATIVE_TIMEOUT/NATIVE_CLEANUP unknown:
       inspect desktop; never automatically replay click
```

A Rust implementation can rename operations, but it should preserve this state contract.
