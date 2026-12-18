# Rust Implementation Blueprint

This is the implementation-facing translation of [02-architecture-research.md](02-architecture-research.md). The code is intentionally illustrative; adapt names to the existing project and verify crate APIs before compiling.

## 1. Target shape

For a Windows-first Rust project, start with a workspace containing:

```text
my-agent/
├─ crates/
│  ├─ cua-domain/            # IDs, operations, results, capabilities, stable error codes
│  ├─ cua-policy/            # SQLite consent store, identity, revocation generations
│  ├─ cua-host/              # per-Agent runtime, handles/snapshots, media, UI event feed
│  ├─ cua-ipc/               # versioned JSONL framing, Unix/Windows transport abstractions
│  ├─ cua-windows-helper/    # helper binary; Win32/UIA/capture/input
│  ├─ cua-windows-provider/  # optional host-side adapter for helper supervision
│  └─ cua-mcp/               # optional MCP stdio adapter
├─ apps/desktop/             # Tauri/UI host if applicable
└─ docs/                     # ADRs, protocol version, known limitations
```

If this feels heavy for MVP, collapse `domain + host + policy` into one crate initially but keep modules and dependency direction:

```text
domain <- policy? <- host <- app/ui
windows-helper depends on domain/ipc only (not on policy/db/UI)
ipc depends on domain/serde, not on UI
```

The helper does not need to know full user permission records; it enforces native target checks and per-connection config. The host enforces app/session policy. Both validate.

## 2. Domain types

Use typed newtypes so IDs cannot be swapped accidentally:

```rust
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AppHandle(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WindowId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SnapshotId(pub Uuid);

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RequestId(pub Uuid);

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GrantId(pub Uuid);
```

`AppHandle` and `WindowId` should be opaque provider-issued strings, not raw HWND integers. The helper may maintain `HashMap<WindowId, HWND>` internally.

### Capabilities

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capabilities {
    pub platform: Platform,
    pub methods: Vec<Method>,
    pub app_level_accessibility: bool,
    pub system_input: bool,
    pub keyboard: Vec<KeyboardScope>, // e.g. Window
    pub browser: bool,
    pub coordinate_space: CoordinateSpace, // ScreenshotPixels
    pub session_locked: Option<bool>,
    pub capture_available: Option<bool>,
    pub elevated: Option<bool>,
}
```

Keep static provider capabilities and runtime observations separate internally, then merge when answering `get_capabilities`. This prevents a runtime check from falsely advertising methods the build cannot perform.

### Operations

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "camelCase")]
pub enum Operation {
    GetCapabilities,
    ListApps,
    FindApps { query: Option<String>, max_matches: Option<u32> },
    GetApp { selector: String },
    ListWindows { app_handle: AppHandle },
    GetState { app_handle: AppHandle, window_id: WindowId, max_elements: Option<u32>, max_depth: Option<u32>, show_diff: Option<bool> },
    Screenshot { app_handle: AppHandle, window_id: WindowId },
    Invoke { app_handle: AppHandle, window_id: WindowId, element_id: String },
    SetValue { app_handle: AppHandle, window_id: WindowId, element_id: String, value: String },
    Click { app_handle: AppHandle, window_id: WindowId, target: ClickTarget, button: Option<MouseButton>, modifiers: Vec<Modifier>, hold_ms: Option<u64>, use_system_input: Option<bool> },
    TypeText { app_handle: AppHandle, window_id: WindowId, text: String, use_system_input: Option<bool> },
    PressKey { app_handle: AppHandle, window_id: WindowId, key: Key, modifiers: Vec<Modifier>, use_system_input: Option<bool> },
    SendKeyEvent { app_handle: AppHandle, window_id: WindowId, key: Key, direction: KeyDirection, use_system_input: Option<bool> },
    ToggleMouse { app_handle: AppHandle, window_id: WindowId, button: MouseButton, direction: ButtonDirection, use_system_input: Option<bool> },
    MouseMove { app_handle: AppHandle, window_id: WindowId, x: f64, y: f64, use_system_input: Option<bool> },
    Scroll { app_handle: AppHandle, window_id: WindowId, x: f64, y: f64, dx: i32, dy: i32 },
    Drag { app_handle: AppHandle, window_id: WindowId, from: Point, to: Point, modifiers: Vec<Modifier>, use_system_input: Option<bool> },
    Activate { app_handle: AppHandle, window_id: Option<WindowId> },
    Show { app_handle: AppHandle, window_id: Option<WindowId> },
    // Extend as capabilities grow; do not add an untyped catch-all.
}
```

Adapt exact fields to your API. The important points:

- Operations are typed; invalid variants/fields fail before any native dispatch.
- Separate element-target input from raw coordinates.
- Input route is explicit (`InputRoute::Background`, `InputRoute::System`) after policy resolution.
- Keep host-only metadata (timeouts, max hold, screenshot target) out of the model's request type unless intended for callers.

### Errors and receipts

```rust
#[derive(Debug, thiserror::Error)]
pub enum CuaError {
    #[error("APP_ACCESS_DENIED: {0}")]
    AppAccessDenied(String),
    #[error("APP_ACCESS_REQUIRED: select an application before using its handles")]
    AppAccessRequired,
    #[error("STALE_SNAPSHOT: {0}")]
    StaleSnapshot(String),
    #[error("WINDOW_CHANGED: {0}")]
    WindowChanged(String),
    #[error("SCREENSHOT_REQUIRED: {0}")]
    ScreenshotRequired(String),
    #[error("USER_ACTIVE: {0}")]
    UserActive(String),
    #[error("NATIVE_TIMEOUT: {0}")]
    NativeTimeout(String),
    #[error("NATIVE_CANCELLED: {0}")]
    NativeCancelled(String),
    #[error("NATIVE_CLEANUP: {0}")]
    NativeCleanup(String),
    #[error("NATIVE_PROTOCOL: {0}")]
    NativeProtocol(String),
    #[error("INVALID_ARGUMENT: {0}")]
    InvalidArgument(String),
    // ...
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum InputOutcome {
    Dispatched { receipt: DispatchReceipt },
    RefusedBeforeDispatch { code: String, message: String },
    UnknownOutcome { code: String, message: String },
}
```

The actual wire error should be a simple struct/enum with stable code string + short message; `CuaError` maps to it. Avoid serializing arbitrary `anyhow::Error` chains across IPC. Add a `category`/`retry_guidance` helper for UI and agent docs, but do not let the model auto-retry unknown outcomes.

### Dispatch receipt

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchReceipt {
    pub request_id: RequestId,
    pub method: Method,
    pub route: InputRoute,
    pub window_id: WindowId,
    pub foreground_changed: Option<bool>,
    pub hover_route: Option<InputRoute>,
    pub system_pointer_moved: Option<bool>,
    pub dispatched_at_unix_ms: i64,
    // Deliberately no `success: bool` meaning "UI reacted".
}
```

## 3. Backend trait and host layering

```rust
#[async_trait::async_trait]
pub trait DesktopBackend: Send + Sync + 'static {
    fn capabilities(&self) -> Capabilities;

    async fn list_apps(&self, query: AppQuery) -> Result<Vec<AppInfo>, CuaError>;
    async fn get_app(&self, selector: &str) -> Result<AppInfo, CuaError>;
    async fn list_windows(&self, app: &AppHandle) -> Result<Vec<WindowInfo>, CuaError>;
    async fn ax_snapshot(&self, app: &AppHandle, window: &WindowId, limits: AxLimits) -> Result<AxSnapshot, CuaError>;
    async fn screenshot(&self, app: &AppHandle, window: &WindowId) -> Result<Frame, CuaError>;
    async fn dispatch(&self, app: &AppHandle, window: &WindowId, op: InputOp, route: InputRoute) -> Result<DispatchReceipt, CuaError>;
    async fn release_held(&self, app: &AppHandle, window: &WindowId, resource: HeldResource) -> Result<(), CuaError>;
}
```

But the model-facing executor should sit above this trait because it also needs policy and snapshots. Suggested layering:

```text
Tool/MCP adapter
  -> CuaHost::execute(agent_ctx, Operation)
       -> validate schema + agent limits
       -> authorize app handle / decide system input policy
       -> normalize relative coords -> screenshot pixels
       -> per-Agent actor
            -> authorize again against fresh generation
            -> translate operation to provider call
            -> backend.dispatcher / native RPC
       -> admission/store/normalize reply
       -> emit operation events
```

**Do not** let `DesktopBackend` call the policy DB or make consent decisions. A worker helper should not decide what an app is allowed to reveal; that belongs in trusted host state. Conversely, backend must not blindly dispatch to invalid native targets even if host approved.

## 4. Host actor and ownership

Recommended runtime objects:

```rust
struct AgentCuaState {
    agent_id: AgentId,
    connection: NativeClient,              // one in-flight request
    handles: HashMap<AppHandle, AuthorizedApplication>,
    snapshots: HashMap<AppHandle, Snapshot>,
    coordinates: CoordinateModel,
    held_inputs: HeldInputs,
}
```

All mutation of an Agent's CUA state goes through one Tokio task (actor). Requests arrive via a bounded `mpsc` carrying `{operation, cancellation token, reply: oneshot}`. The actor:

- refuses if stopping/revoked;
- ensures one in-flight native operation;
- shares a global desktop queue only inside helper (not a global lock in host);
- checks cancellation before dispatch and before forwarding reply;
- clears handles/snapshots on connection invalidation;
- emits structured status to UI.

A global `DashboardState`/event bus can subscribe, but should not own permission. UI reads snapshots from host; user decisions go back through host commands.

### Handle contents

```rust
struct AuthorizedApplication {
    app_handle: AppHandle,
    app_id: String,                  // native identity for logging/policy
    display_name: String,
    grant_id: GrantId,
    grant_generation: u64,
    scope: ConsentScope,
}
```

A handle is valid only while `grant_generation` matches current store and connection is alive. On revocation, invalidate affected actors/handles; the next call fails with access error or `NATIVE_DISPOSED`. Never silently recreate a handle after revocation.

## 5. Snapshot and coordinate model

```rust
#[derive(Debug, Clone)]
struct Snapshot {
    id: SnapshotId,
    app_handle: AppHandle,
    window_id: WindowId,
    nodes: HashMap<ElementId, ElementRecord>,
    truncated: bool,
    has_unreadable_elements: bool,
    captured_at: Instant,
}

#[derive(Debug, Clone)]
struct ElementRecord {
    role: String,
    name: Option<String>,
    value: Option<String>,
    enabled: Option<bool>,
    bounds: Option<RectI>,
    supported_actions: Vec<String>,
}
```

Rules:

- `get_accessibility_tree()` creates a new `SnapshotId`; previous snapshot for that `appHandle` is dropped/invalid.
- Element operations require the current snapshot and exact element ID. If missing/stale: `STALE_SNAPSHOT`.
- Accessing a snapshot does not grant permission; permission check precedes every native call.
- For tree diffs, start simple; full bounded snapshots are enough for MVP. Add UIA event diff only after baseline reliability.
- The backend returns partial markers rather than passing raw COM exceptions into model text. Host converts to structured `AxReadResult` with flags.

Coordinate model:

```rust
struct CoordinateModel {
    latest_screens_by_window: HashMap<(AppHandle, WindowId), ScreenshotMapping>,
}

struct ScreenshotMapping {
    snapshot_id: Option<SnapshotId>,
    screenshot_pixel_width: u32,
    screenshot_pixel_height: u32,
    window_bounds: WindowRect,
    captured_at: Instant,
    generation: u64,
}
```

- Model coordinates in screenshot pixels. Convert to native window coordinates only at dispatch using the latest mapped screenshot.
- When image is resized for the model, mapping must use the final image dimensions the model saw; keep original pixel dims separately.
- `relative: true` is optional convenience: validate integer 0..=999 after appropriate observation, scale into window bounds, clamp.
- Window moved/resized → old mapping no longer valid (`WINDOW_CHANGED`); new screenshot needed. Window-only move should not silently reuse stale geometry.
- DPI scaling: manifest per-monitor DPI aware; use physical pixel coordinates consistently. Add tests for 125%, 150%, 200% and multiple monitors.

## 6. Wire protocol v1

Keep the version explicit at the top level. Example messages (JSONL, UTF-8, one object per line):

```jsonc
// Helper -> host readiness on stdout
{"type":"ready","protocol":1,"runtimeKey":"<sha256>","instanceId":"<id>","endpoint":"\\\\.\\pipe\\...","launcherId":"<id>"}

// Host -> helper on each per-Agent pipe
{"type":"hello","protocol":1,"runtimeKey":"<sha256>","config":{"timeoutMs":60000,"screenshotTimeoutMs":60000,"axTimeoutMs":60000,"maxRequestBytes":...,"maxResponseBytes":...,"maxClickHoldMs":5000,"inputGap":{...}}}

// Helper -> host accepting hello
{"type":"ready","protocol":1,"runtimeKey":"<sha256>","instanceId":"<id>"}

// Normal request/reply
{"id":"<uuid>","method":"screenshot","params":{"appHandle":"...","windowId":"..."}}
{"id":"<uuid>","result":{"windowId":"...","pixelWidth":1280,"pixelHeight":720,"bounds":{...},"mimeType":"image/png","data":"..."}}

// Error reply
{"id":"<uuid>","error":{"code":"STALE_SNAPSHOT","message":"window root changed"}}

// Host control
{"type":"cancel","id":"<uuid>"}
{"type":"dispatch","id":"<uuid>"}

// Optional pre-action observation (helper -> host)
{"type":"prepare","requestId":"<uuid>","wait":true,"pointer":{"x":10,"y":20,"gesture":{"kind":"click","count":1,"holdMs":0}}}

// Cleanup acknowledgement
{"type":"closed"}
```

### Rust message sketch

```rust
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HelperFrame {
    Ready { protocol: u32, runtime_key: String, instance_id: String },
    Reply { id: RequestId, result: serde_json::Value },
    Error { id: RequestId, error: WireError },
    Prepare { request_id: RequestId, wait: bool, pointer: Option<PreparePointer> },
    Diagnostic { request_id: RequestId, stage: String, elapsed_ms: u64, error_code: Option<String> },
    Closed,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostFrame {
    Hello { protocol: u32, runtime_key: String, config: HelperConfig },
    Request { id: RequestId, method: String, params: serde_json::Value, prepare: bool },
    Cancel { id: RequestId },
    Dispatch { id: RequestId },
}
```

`#[serde(tag=...)]` on an enum with variant fields `id` may work differently; sketch is conceptual. Defining separate structs per method or internally tagged enums is fine; test round trips. Do not silently ignore unknown fields in security-sensitive frames unless `#[serde(flatten)] extra` is deliberately audited.

### Codec requirements

- Buffer reads incrementally; enforce max frame bytes **before** accumulating unbounded memory.
- Reject invalid UTF-8 JSON and frames lacking newline beyond limit.
- Validate strict schema for control frames; permit a typed extensible map for provider `result` payloads.
- Request IDs unique per connection; reply/error must match the one active request. Unknown or mismatched reply = protocol failure → invalidate connection.
- Keep control frames ordered relative to requests on same pipe.
- Protocol version negotiated; helper rejects incompatible version with stable error and exits/cleans up.
- Fuzz decoder and state machine with arbitrary splits (1 byte at a time, multi-request coalescing).

## 7. Operation state machine

Make side-effect status explicit. Suggested states:

```text
Received
  -> Rejected (schema / busy / unauthorized)                 [no effect]
  -> Queued
       -> CancelledBeforeDispatch                             [no effect]
       -> ValidatedTarget
            -> PrepareDelayed -> Revalidate
                 -> CancelledBeforeDispatch                   [no effect]
                 -> Dispatching
                      -> Acked
                      -> ErrorBeforeDispatch                   [no effect]
                      -> TimeoutOrCancelUnacked               -> OutcomeUnknown
                      -> Acked + LaterCleanupFailure          -> DispatchedCleanupFailed
```

For read-only operations (`getState`, `screenshot`, list apps, windows) a timeout/cancel usually has no desktop side effect; still discard stale replies and re-read. The critical distinction is for input/dispatch: once the helper may have sent an OS input event, an unacknowledged cancellation/timeout is **UnknownOutcome**.

Pseudo-code for a single request:

```rust
async fn request(&self, req: Request, token: CancellationToken) -> Result<Reply, CuaError> {
    ensure_no_active()?;
    if token.is_cancelled() { return Err(CuaError::CancelledBeforeDispatch); }
    self.write_request(&req)?;
    let deadline = Instant::now() + self.timeout_for(&req.method);
    tokio::select! {
        biased;
        _ = token.cancelled() => {
            self.write_cancel(req.id)?;
            match self.wait_for_ack_or_cleanup(req.id, self.grace).await {
                Ack => Err(CuaError::Cancelled { uncertain: self.may_have_effect(&req.method) }),
                _ => { self.invalidate_transport(); Err(CuaError::UnknownOutcome) }
            }
        }
        _ = sleep_until(deadline) => {
            self.write_cancel(req.id)?;
            self.wait_for_ack_or_invalidate(req.id).await
        }
        msg = self.read_frame() => self.handle(msg, req.id),
    }
}
```

Actual implementation must handle races: response arriving simultaneously with cancel; a cancel timeout must not accept a late reply as success if caller already observed failure. Once invalidated, drop/ignore late frames and require reconnection/new handles.

## 8. Native helper design

### 8.1 Process and threading

- `cua-windows-helper.exe` modes: `serve` (primary), `bridge` (WSL stdio bridge), maybe `--version`/`--diagnose`.
- On startup: initialize logging to bounded file (stderr also captured by supervisor), generate readiness only after pipe server ready. Validate `instance-id`/`runtime-key` arguments, join kill-on-close Job if native Windows.
- Named pipe server supports multiple per-Agent client connections. Each connection is a tokio task reading JSONL frames and handing commands to a central actor.
- **Desktop actor**: single async task owning authoritative desktop validation and dispatch sequence, so pointer/keyboard operations cannot interleave. Reads of cached activity can bypass desktop lock where safe, as DSH does.
- **UIA thread**: dedicated OS thread(s) with COM initialized (usually MTA for general UIA; check COM apartment requirements for patterns). Receive commands via channel; use timeouts/cancellation where UIA supports them. If COM call wedges beyond bound, recycle helper/reconnect; never block tokio runtime indefinitely.
- **Capture worker(s)**: separate blocking thread(s); bounded concurrency. Validate image dimensions.
- **Input activity**: quiet-gap sampler and hooks on dedicated thread; publish recent-activity snapshot to actor. Keep callbacks non-blocking.
- **Held-input registry** per connection: key/button, press route, owning HWND/foreground info. On cleanup, release in reverse order and report which releases were acknowledged.
- On pipe disconnect: cancel in-flight request, run cleanup, drop connection resources. If cleanup can't be confirmed, helper may mark connection unusable; host will invalidate anyway.

### 8.2 Native safety gates before dispatch

Every mutating operation should pass, in order where applicable:

1. **Connection alive / hello accepted / config parsed.**
2. **Payload size & argument shape** already checked by host; recheck cheap native invariants (coordinate finite, bounds).
3. **App/window mapping**: handle belongs to this connection; HWND valid; window still associated with selected app.
4. **Permission recheck by host** (`access.run`) and if design allows revocation mid-call, a final cheap generation check before dispatch.
5. **System-input policy**: for route=System, foreground/target window checks; for background, target still valid.
6. **Input gap** (quiet period) for activate/system input; release desktop queue while waiting; after wait reacquire and revalidate geometry/foreground. If user input arrives, `USER_ACTIVE`.
7. **Optional `prepare` event observer wait**, then revalidate again.
8. **Dispatch**. Record pre-effect timestamp/receipt. Return ack code.

Some operations (e.g., UIA Invoke) cause effects inside the UIA call itself; they are still input operations and must go through target/policy gates. Treat them as `may_have_effect`.

### 8.3 DPI and window capture pitfalls

- Use a Per-Monitor DPI Aware V2 manifest and test scaling.
- `GetWindowRect` vs client rect: decide coordinate basis and be consistent. DSH docs call coordinates relative to window screenshots in pixels; your API should state whether title bar/borders included.
- Window may be minimized, cloaked, on another virtual desktop, occluded, zero-size, or DPI changed. Return structured errors (`WINDOW_NOT_FOUND`, `WINDOW_CHANGED`, `CAPTURE_UNAVAILABLE`, `SESSION_LOCKED`).
- Screenshot of explicit window; do not fall back silently to full-desktop capture. If full-screen capture is added, make it a separate capability and permission.
- Protected content/DRM/UAC secure desktop will fail or be black; do not loop retries.

### 8.4 Background vs system input matrix

| Operation | Background route | System route |
|---|---|---|
| AX invoke/set value/select text | Preferred when supported | Rarely needed |
| Click/drag/move | Post window messages; limited by framework | Foreground/target checks; user-visible |
| Key press/text/paste | Post messages for Chromium-like apps; UWP unreliable | `SendInput`; layout/key mapping needed |
| Scroll | Not supported on Windows in DSH | Always system input; no separate approval path in DSH |
| Mouse down/up across calls | Track route; up follows original press | Requires foreground/pointer on down; up goes to desktop |

For MVP, implement robust AX + system input fallback; add background message input incrementally with per-app quirks. Do not advertise background input as universal.

## 9. Screenshot and attachment pipeline in Rust

1. Helper captures raw window image (PNG/JPEG) with `pixel_width`, `pixel_height`, `window_id`, window bounds, capture time.
2. Host checks response window identity equals request. It decodes image bounds and verifies dimensions before admitting.
3. Store original in attachment store keyed by SHA-256; metadata: MIME, dims, source session/op, created_at.
4. Determine model target: route's max long edge and max encoded bytes, or fixed debug/MCP target.
5. Resize/encode on blocking pool if needed, under hard byte cap. If cannot meet cap after bounded quality/dimension attempts, return structured `SCREENSHOT_TOO_LARGE` rather than exceeding.
6. Store derived attachment if bytes differ. Record mapping from returned image dimensions to window coordinates.
7. Return `Image`/attachment reference to model; only explicit `inspect` in code-mode emits it to model history.
8. On session end or TTL, delete files per retention policy and DB rows atomically-ish (mark deleted first).

## 10. Permissions and policy in Rust

### Suggested schema

```sql
CREATE TABLE app_grants (
  grant_id TEXT PRIMARY KEY,
  profile_id TEXT NOT NULL,
  app_key TEXT NOT NULL,              -- native identity key or hash
  display_name TEXT NOT NULL,
  executable_path TEXT,
  decision TEXT NOT NULL CHECK (decision IN ('allow','deny')),
  scope TEXT NOT NULL CHECK (scope IN ('session','persistent')),
  session_id TEXT,
  attributes_json TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  last_matched_at INTEGER
);
CREATE UNIQUE INDEX ... -- enforce one active persistent decision per app identity/profile
CREATE TABLE app_grant_attributes (
  grant_id TEXT NOT NULL REFERENCES app_grants(grant_id) ON DELETE CASCADE,
  attr_key TEXT NOT NULL,             -- e.g. cua.aumid, cua.exe_path
  attr_value TEXT NOT NULL,
  PRIMARY KEY (grant_id, attr_key, attr_value)
);
CREATE TABLE grant_generations (
  profile_id TEXT NOT NULL,
  app_key TEXT NOT NULL,
  generation INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (profile_id, app_key)
);
CREATE TABLE audit_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts INTEGER NOT NULL,
  session_id TEXT,
  agent_id TEXT,
  app_key TEXT,
  method TEXT,
  decision TEXT,
  error_code TEXT,
  request_id TEXT
);
```

For simplified MVP: one table per scope, attributes normalized. Use a transaction when saving persistent decision plus attribute matches; bump generation on revoke. Do not store raw screenshots/typed secrets in audit.

### Policy decision flow

```text
resolve_app(selector) -> native AppIdentity candidate
  -> check saved persistent deny? -> deny/stop
  -> check saved persistent allow? -> handle bound to that grant
  -> check session refusal? -> deny
  -> check session grant? -> handle
  -> else ask user (consent prompt)
       Allowed(scope) -> persist atomically if persistent, create grant, bump generation, return handle
       Denied(remember?) -> store per scope, return APP_ACCESS_DENIED
  -> handle stores grant_id + generation
```

`SystemInput` policy should be evaluated separately on each explicit request; default deny/block. Do not let an app grant imply system input.

## 11. UI/MCP architecture on top of Rust host

- **Host commands/events:** Tauri `#[tauri::command]` or your RPC layer:
  - `cua_get_state() -> CuaUiState { enabled, health, permissions, apps, session_activity }`
  - `cua_set_persistent_decision(app_id, decision)`
  - `cua_ask_again(grant_id)` / `cua_revoke(grant_id)`
  - `cua_answer_consent(request_id, decision, remember)`
  - `cua_set_system_input_enabled(bool)` (UI pref; provider config may override)
  - `cua_set_preview_enabled(bool)`, `cua_set_animation_reduced(bool)`
- **Events:** host emits `cua://permission-changed`, `cua://operation-updated`, `cua://health-changed`; UI never infers security state from local cache.
- **MCP adapter:** one stdio connection owns one hosted Agent/tool registry. Tools: `cua_run_code`, `cua_reset`, `cua_get_api_reference` if you expose code mode. For direct tools, expose typed list; translate MCP tool calls to host `execute`, forward result blocks with images only after admission. Map consent to MCP elicitation if supported; otherwise require explicit `allow` env/opt-in or fail closed. Do not log MCP stdin raw contents containing secrets.

## 12. Minimum config struct

```rust
pub struct CuaConfig {
    pub timeout_ms: u64,                // per normal op, e.g. 60_000
    pub connect_timeout_ms: u64,        // helper start/connect, e.g. 600_000
    pub screenshot_timeout_ms: u64,     // e.g. 60_000
    pub ax_timeout_ms: u64,             // per AX call/read, e.g. 60_000
    pub native_grace_ms: u64,           // wait for cancel/cleanup ack, e.g. 60_000
    pub max_request_bytes: usize,
    pub max_response_bytes: usize,
    pub max_clipboard_bytes: usize,
    pub max_click_hold_ms: u64,         // e.g. 5_000; 0 may be invalid for handshake if protocol requires positive
    pub default_max_elements: u32,      // e.g. 2_000
    pub default_max_depth: u32,         // e.g. 25
    pub screenshot_max_bytes: usize,    // e.g. 2 MiB encoded for MCP
    pub screenshot_long_edge: u32,      // e.g. 2048
    pub input_gap: InputGapPolicy,
    pub recent_activity_window_ms: Option<u64>,
}
```

Validate ranges at startup. Surface effective limits in tool guidance and diagnostics. Do not let model override hard maxima by passing a parameter.

## 13. Suggested implementation increments

### Increment A — fake end-to-end under real interfaces

- Define `Operation`, errors, `Capabilities`.
- Implement in-process fake `DesktopBackend` with one text box, a fake tree, and fake screenshot.
- Build host actor + snapshot invalidation + model tool.
- Test stale ID, window resize, cancel before/after dispatch.
- This de-risks state machine before Windows COM work.

### Increment B — helper IPC and lifecycle

- Implement `cua-ipc` frame codec + named pipe server/client.
- Helper `--serve`: ready frame, hello, one method (`getCapabilities`).
- Job object kill-on-close and hash verification.
- Tests for truncated/oversized/out-of-order frames, helper crash, reconnect.

### Increment C — Windows observation

- Window enumeration and app discovery.
- Protected `getApp` handshake (stub consent in CLI first).
- UIA read -> normalized tree with bounds/depth/truncation.
- Screenshot with DPI/bounds metadata.
- Model tool loop: get tree/screenshot -> no input yet.

### Increment D — safe input and consent UX

- Element invoke/setValue, click/key/system route, foreground/quiet-gap checks.
- Per-app consent UI/CLI, session grants, revoke.
- Held input tracking and cleanup.
- Activity rows and error code mapping.

Then follow [07-product-roadmap-and-acceptance.md](07-product-roadmap-and-acceptance.md).

## 14. Rust-specific review checklist

- [ ] No `unwrap`/`expect` on user, pipe, or OS input paths; errors mapped to stable codes.
- [ ] No blocking `std::thread::sleep`/sync COM inside Tokio tasks.
- [ ] Every queue/channel bounded; backpressure or immediate `BUSY` as appropriate.
- [ ] Every request has deadline covering queue wait if documented.
- [ ] Cancellation token propagated; helper ack required; uncertain outcome invalidates.
- [ ] Request IDs typed/unique; no reply accepted for superseded request.
- [ ] Frame decoder limits length before allocation and handles partial reads.
- [ ] `unsafe` Win32/COM blocks have `// SAFETY:` comments and are centralized.
- [ ] Handles cannot outlive grant generation/connection.
- [ ] No screenshot/typed text in default tracing fields.
- [ ] Temp files atomically renamed; file permissions restricted; cleanup on startup for partial artifacts.
- [ ] Backend trait object-safe if dynamic provider selection is needed.
- [ ] Protocol can add fields compatibly; version mismatch gives clear error.
