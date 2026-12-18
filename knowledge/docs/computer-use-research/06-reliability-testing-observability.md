# Reliability, Testing, and Observability

A Computer Use system acts on a live desktop that the user and other programs are changing concurrently. Reliability therefore means more than "the helper returns quickly." It means every operation has a known outcome, or explicitly says the outcome is unknown.

## 1. Failure taxonomy

| Failure | Typical code(s) in DSH | Side effect possible? | Safe caller action |
|---|---|---:|---|
| Bad arguments/schema | validation error, `INVALID_ARGUMENT` | No | Fix arguments; no retry loop |
| No/past app authorization | `APP_ACCESS_REQUIRED`, `APP_ACCESS_DENIED`, `APP_APPROVAL_UNAVAILABLE` | No | Stop/request access through root agent or user |
| Snapshot no longer current | `STALE_SNAPSHOT` | No for read; no dispatch | Take fresh AX snapshot; rebuild element target |
| Window moved/resized; coordinate mapping invalid | `WINDOW_CHANGED`, `SCREENSHOT_REQUIRED` | No | Fresh screenshot, recompute coordinates |
| User actively typing/using desktop | `USER_ACTIVE`, `INPUT_GAP_TIMEOUT` | No (helper admits before effect) | Wait/ask; do not immediately retry focus change |
| Desktop queue wait too long | `DESKTOP_QUEUE_TIMEOUT` | No | Back off; inspect other agent/helper activity; don't spam |
| Helper not responding/crashed | `NATIVE_TIMEOUT`, `NATIVE_EXITED`, `NATIVE_IO`, `NATIVE_EOF`, `NATIVE_CLEANUP` | Maybe after dispatch | Invalidate handles; inspect desktop; reconnect/select again |
| Caller cancelled/timed out before or after dispatch | `NATIVE_CANCELLED`, `NATIVE_TIMEOUT`, `UnknownOutcome` | Maybe | Never blind retry; fresh observation |
| Desktop locked | `SESSION_LOCKED` | No | Stop input; ask user to unlock |
| Model cannot consume image | `MODEL_DOES_NOT_SUPPORT_IMAGES` | No capture | Use AX or switch model/configure fixed target |
| App window disappeared | `WINDOW_NOT_FOUND`, `WINDOW_CHANGED`, `STALE_SNAPSHOT` | Generally no | Re-enumerate windows |
| Native protocol violation/invalid reply | `NATIVE_PROTOCOL` | Possibly if mid-operation | Invalidate connection; inspect desktop; report diagnostic |
| Cleanup failed | `NATIVE_CLEANUP`, cleanup aggregate | Unknown | Disable further input for task until resolved/inspection |

**Rule:** only failures proven to occur before first native effect are safe for automatic re-observation/retry of read operations. Mutating operations should always be re-decided by the model or user after fresh state, even if safe retry seems tempting.

## 2. Outcome contract

Use three high-level outcomes for mutating calls:

```rust
pub enum MutationOutcome {
    /// Provider/OS accepted the dispatch. Not proof the UI reacted.
    Dispatched(DispatchReceipt),
    /// Proven no side effect occurred.
    RefusedBeforeDispatch { code: CuaErrorCode, message: String },
    /// Side effect may have occurred; result not acknowledged.
    UnknownOutcome { code: CuaErrorCode, message: String },
}
```

A higher-level verifier may later turn this into `Confirmed` after a fresh observation, but that confirmation is a separate result. Do not hide the distinction in UI.

Examples:

- `click` returns `Dispatched`; then `getAccessibilityTree` shows button changed from "Save" to "Saving…": can report **Confirmed** only if your verification logic maps that change to the intended effect.
- `click` returns after 60 s timeout with no helper cancel ack → `UnknownOutcome`.
- `click` refused because latest snapshot no longer matches → `RefusedBeforeDispatch(StaleSnapshot)`; safe to reobserve and rebuild target, not to resend same old element ID.

## 3. Deadlines and bounds

**DSH documented defaults for Windows** (use as calibration, not universal truth):

| Parameter | DSH default | Purpose |
|---|---:|---|
| Normal operation timeout | 60,000 ms | End-to-end native request |
| Screenshot timeout | 60,000 ms | Capture including queue wait |
| AX/system call timeout | 60,000 ms | Per individual Accessibility API call |
| Connect/helper startup timeout | 600,000 ms | First run may build/start helper on source checkouts |
| Cleanup grace | 60,000 ms | Wait for cancellation/cleanup acknowledgement and pipe closure |
| AX nodes | 2000 | Default tree read cap |
| AX depth | 25 | Default tree read depth |
| Max click hold | 5000 ms (must be positive in handshake) | Held-button safety bound |
| `activate` quiet gap | 1000 ms quiet, 4000 ms max wait, `keyboard` events | Avoid stealing focus mid-typing |
| System input quiet gap | 500 ms quiet, 1000 ms max wait, `all` events | Avoid collision with user input |
| Recent activity watch | 30,000 ms | Remind model to recheck externally touched windows |
| Max diff notifications | 50 distinct `(event type, RuntimeId)` pairs | Bound diff output |

**Recommendations:**

- Start with explicit defaults, expose them in settings/diagnostics, and state them in tool guidance as DSH does.
- Separate `timeout` (operation) from `queue_wait` if your implementation can queue behind other agents; otherwise ensure operation timeout includes queue wait as documented.
- Use monotonic deadlines; never compare wall-clock timestamps for timeout.
- For each timeout, decide and document post-state: reads safe to retry after reconnect; writes maybe unknown.
- Bound:
  - request/response bytes;
  - IPC buffers;
  - AX nodes/depth/text length;
  - screenshot original/encoded bytes and pixels;
  - clipboard bytes;
  - click hold;
  - drag duration/steps;
  - batch results and diagnostics;
  - observer wait;
  - cleanup wait;
  - log file size/rotation.
- If a limit is reached, return a stable error/partial result (`AX_TRUNCATED`, `DIFF_TOO_LARGE`) rather than crashing or silently returning partial data as complete. DSH tree partial markers and full-tree fallback are good examples.

## 4. Cancellation and cleanup protocol

### 4.1 Required guarantees

1. **Before dispatch:** cancellation prevents any native effect and returns `CancelledBeforeDispatch`.
2. **During dispatch/after possible effect:** cancellation sends a cancel signal; wait bounded grace for helper acknowledgment.
3. **Acknowledged:** helper stops future work and reports what already occurred. Caller gets cancelled/unknown depending on phase and side-effect possibility.
4. **Not acknowledged:** invalidate the Agent connection and all its handles. Late replies are ignored. Caller receives a clear code saying operation may have taken effect.
5. **Cleanup resources:** held keys/buttons recorded per connection are released in reverse press order where possible.
6. **Cleanup failure:** report separately from original error; do not bury it. Disable further CUA input for that task until resolved/inspected (DSH docs).
7. **Normal turn ending with intentionally held input:** DSH preserves held state across calls/turns and includes reminders. A product can simplify by using atomic gestures only (no held input across calls) for MVP, then add explicit held APIs later.

### 4.2 Cleanup order

```text
program/tool ends (success or failure)
  -> stop accepting new nested calls for that owner
  -> release held inputs/resources for that connection
  -> acknowledge release or mark cleanup failed
  -> close native connection
  -> report original error + cleanup error if both
```

On provider unload: drain owned programs and close all connections. On agent disposal: abort its open turn/program signal, settle cleanup, then dispose native connection. Never orphan background tasks that can still send desktop input.

### 4.3 Race cases to test explicitly

- Reply and cancellation become ready simultaneously.
- Timeout fires just before helper writes "dispatched".
- Caller aborts while waiting for previous cleanup.
- Helper sends `closed` ack twice or unexpected ack when not closing.
- Pipe closes immediately after request was written, before any reply.
- Helper dies after receiving click but before replying.
- `toggleMouse down` succeeds, then program panics; release tries matching `up`.
- Permission revoked while a queued operation is waiting behind the desktop actor.
- A `prepare` observer is slow and window moves before it resumes.
- Two agents press different keys concurrently; one disconnects.
- `cancel` arrives after operation completed and connection was already reused.

## 5. Concurrency model and fairness

### DSH facts

- One active request per `NativeClient` connection.
- Multiple Agents have separate connections to shared helper.
- Helper serializes desktop-level validation/dispatch via desktop slot; a waiting `prepare` observer releases the slot and rechecks after wait.
- `NativeClient` refuses second request while one active (`NATIVE_BUSY`).
- Some operations use separate locks/queues: clipboard has file lock; session panels track active apps; permission store has its own lock.

### Recommendations

- Per-Agent sequential operations; expose queue semantics to model via `BUSY` or host queue with explicit deadline.
- Central desktop actor enforces a short critical section: validate + dispatch. Long operations (waiting for UIA reply, screenshot, observer wait, input gap wait) should not starve other Agents.
- For waiting for quiet gap, release queue between retries (as DSH describes) so other connections can proceed.
- Bound every queue. If full, reject with `BUSY`/`DESKTOP_QUEUE_TIMEOUT` rather than growing memory.
- Respect priority: explicit user-requested stop/permission/revoke should preempt queued automation; heartbeat/poll reads lower priority.
- Avoid holding DB lock while awaiting native. Authorize, close transaction, then dispatch.
- Use cancellation-aware queue: queued request whose token is cancelled must never reach native dispatch.

## 6. Observability

### 6.1 Tracing/span model

One span per high-level operation, with child spans for stages:

```text
cua.operation (trace_id, request_id, session_id, method, app_alias, window_alias)
  ├─ validate_args
  ├─ authorize (grant_id, scope, decision)
  ├─ queue_wait
  ├─ ipc.write
  ├─ helper.admit (maybe observed via diagnostics)
  ├─ input_gap_wait
  ├─ dispatch
  ├─ ipc.read
  ├─ screenshot.decode/resize/store
  └─ cleanup (if needed)
```

Never default-log:

- raw typed/pasted text;
- clipboard contents;
- screenshot bytes or uncropped accessibility tree text;
- executable/user paths if logs may be shared;
- passwords/tokens that appeared on screen.

Use hashes or aliases for sensitive identifiers where correlation is enough. Add debug-only opt-in content logging with clear warning and redaction.

### 6.2 Metrics worth tracking (recommendation)

| Metric | Type | Why |
|---|---|---|
| `cua_operations_total{method,outcome}` | counter | Overall success/error mix |
| `cua_operation_duration_ms{method}` | histogram | Latency SLOs, slow methods |
| `cua_queue_wait_ms` | histogram | Desktop contention |
| `cua_timeouts_total{method}` | counter | Native responsiveness |
| `cua_cancellations_total{stage}` | counter | User/agent cancellation behavior |
| `cua_cleanup_failures_total` | counter | Critical safety alert |
| `cua_stale_snapshots_total` | counter | Model behavior/UI volatility |
| `cua_ax_nodes_read`, `cua_ax_read_ms` | histogram | Tree size/performance |
| `cua_ax_partial_reads_total` | counter | UIA robustness |
| `cua_screenshots_total{result}` / bytes | counter/histogram | Media pipeline health |
| `cua_permissions_denied_total`, `revokes_total` | counter | Policy/product insight |
| `cua_helper_restarts_total`, `cua_helper_ready_ms` | counter/histogram | Stability |
| `cua_held_cleanup_attempts_total{outcome}` | counter | Input safety |

Do not include raw window titles/app names in high-cardinality labels; use bounded provider IDs or hashed labels and keep display names in logs/UI only.

### 6.3 Health/diagnostics endpoint or UI

Surface:

- host version, helper version, helper SHA-256, protocol version;
- helper state (starting/ready/failing/restarting), last error timestamp;
- latest check of desktop lock, capture availability, elevation mismatch;
- active per-Agent connections count (not raw IDs in UI), in-flight operation count, queue depth;
- permission store health/migration version;
- last screenshot/artifact cleanup time;
- log file location and "export diagnostics" with redaction preview.

### 6.4 Alerts worth having in a local product

At least show visible warnings for: helper crash-loop, repeated cleanup failure, unacknowledged input after timeout, permissions store corrupt/unavailable, signature/hash mismatch. These are safety conditions, not just logs.

## 7. Testing strategy

### 7.1 Unit tests

- Serde roundtrip for every protocol/host type; reject unknown fields where intended.
- Error code/status mapping; stable message prefix not relied on as machine code.
- Policy transitions: allow/deny, session vs persistent, Remember checkbox, Ask again, attribute grouping, expiry.
- Grant generation/revocation; old handle invalid.
- Coordinate conversions: absolute/relative, screenshot resize, window move, multi-DPI.
- Image target selection: long edge, encoded-byte cap, dimension parity.
- Key/modifier mapping and Unicode text.
- Input gap policy merged defaults and overrides.
- Held-input registry tracking/release order.

### 7.2 Property tests

- Frame decoder with arbitrary segmentation: every split of valid frame must decode same; extra length must reject; oversized declared lengths must reject before alloc.
- State machine under arbitrary sequences of request/cancel/timeout/reply: never dispatch after cancellation-before-dispatch; never emit two replies for one request; invalid state leads to invalidated connection.
- Policy matcher symmetry/associativity for attributes as designed.
- Coordinate transforms for random rectangles/DPI/resizing stay in bounds and invert where expected.
- JSON schema/DTO compatibility for optional fields.

### 7.3 Fake backend/end-to-end host tests

Create `FakeDesktop` mimicking Windows behavior, not just returning success:

- accessibility tree changing between calls → `STALE_SNAPSHOT`;
- window rect changes → `WINDOW_CHANGED`;
- screenshot bytes/pixel dimensions and model-resized mapping;
- slow operation → cancel before/after dispatch;
- helper sends partial frames, diagnostics, invalid replies;
- permission prompt accepted/denied/timeout/revoked mid-call;
- simulated user typing → `USER_ACTIVE`;
- held down then tool error → cleanup invocation and reminder;
- crash helper → all handles invalidated, next selection reconnects.

Run host/model-tool logic tests against fake backend without needing desktop privileges.

### 7.4 Windows integration tests

Run in disposable Windows VM/session with helper signed or test-signed:

| Area | Cases |
|---|---|
| App discovery | Running windows, StartApps catalog, missing/inaccessible entries, duplicate labels different IDs, app path selection, stopped app launch |
| Window enumeration | Minimized, hidden, multiple windows per app, multiple processes, window closed mid-read |
| UI Automation | Notepad, Chromium browser, Explorer, WPF, WinUI/UWP, DataGrid/virtualized lists, menus/popups/dialogs, modal loops, busy apps, hung apps |
| Tree bounds | >2000 nodes, depth >25, unreadable/disappearing siblings, huge text values, non-ASCII names, RTL |
| Screenshot | Occluded window, minimized, partly off-screen, secondary monitor, mixed DPI, window move/resize between capture/input, HDR/protected content failure paths |
| Background input | Chromium known-good; UWP/WinUI expected limitations; modifier combos; paste; scroll always system |
| System input | Foreground changes, user active during wait, target under pointer, overlay on drag path, click-hold timeout/cancel, keyboard layout, Win key, Unicode text |
| Session/OS | Lock/unlock, fast user switch, RDP/headless, sleep/resume, UAC secure desktop (should fail safely) |
| Multi-agent | Two Agents same window, different windows, simultaneous screenshot/input, cancellation fairness |
| Permissions | Saved allow/deny denied after revoke; concurrent first requests for same app; session-only not visible persistent; denied subagent root guidance |
| Helper lifecycle | Kill helper mid-op, restart/reconnect, hash mismatch, missing helper, update while old host alive, log tail on failure |
| Clipboard | Large payload limit, contention, clipboard changed externally, paste cancel/timeout |
| Code mode (later) | State persists per agent, reset kills state only, nested calls logged/policy checked, output/image limits, cancel program cleans held inputs |
| MCP adapter | tool list stability, invalid args, consent elicit/deny/allow mode, client cancellation, stdin EOF shutdown |

### 7.5 Fault injection/chaos

- Kill helper/pipe at each protocol phase.
- Pause helper thread; check host deadline/cancel behavior.
- Return malformed JSON/UTF-8/unknown IDs/duplicate replies.
- Simulate UIA exceptions and very slow element property reads.
- Simulate screenshot decode failure or huge dimensions.
- Force filesystem full/permission denied for artifacts/policy DB.
- Inject delays into model image admission.
- Repeated start/stop cycles for handle/thread leaks.

### 7.6 Performance/soak

- Measure native helper startup/readiness p50/p95/p99.
- AX read latency by tree size and win.
- Capture→resize→store total, memory peak at 4K/8K screenshots.
- Sustained idle + periodic capability polling CPU usage; timers/hook cleanup.
- 8-hour soak with repeated app select/read/input/close and periodic forced disconnect.
- Many sessions/connections (bounded) to confirm no fd/pipe/thread/handle leak.

## 8. Error presentation and recovery runbooks

**Helper failed to start**

1. Show "Computer Use helper unavailable" with version/arch/hash short diagnostic.
2. Check service/log, signature/AV quarantine, missing .NET or VC runtime (if applicable), conflicting helper from update.
3. CUA tools should be withdrawn or calls fail with clear code; app consent stays stored.
4. Retry manual reload button; auto-backoff if restart loop.

**Helper crashed mid-task**

1. Mark affected connections/handles invalid.
2. Any in-flight mutating operation → unknown outcome warning.
3. Best-effort held input release status; if unknown, notify user to inspect keyboard/mouse.
4. User/agent re-select app after restart; never auto replay last input.

**UI Automation tree stale/partial**

1. Use fresh snapshot ID; retry only as a new model decision after re-reading.
2. If partial tree missing target, take screenshot and inspect; maybe re-read after waiting for page load.
3. If app is hung, report rather than looping ax timeout.

**Desktop locked**

1. Fail reads/capture/input with `SESSION_LOCKED`; no loop.
2. Do not type unlock passwords; ask user to unlock. Resume only with fresh observation.

**Permission revoked**

1. Close/invalidate affected connection/handles; stop pending operations before dispatch.
2. Remove active app status; show permission page update.
3. No automatic re-prompt unless user chooses to grant again.

## 9. Quality/release gates

Before calling a build "beta":

- Every operation has a deadline and cancellation test.
- Frame/schema validation is fuzzed; no panics on malicious/malformed local input.
- All mutating operations classify outcomes before/after possible effect.
- Helper crash test passes; handles invalidated; no orphan input tasks.
- Permission grant/revoke/generation tests pass across restart.
- At least Notepad + Chromium + one WinUI/UWP app matrix recorded with known limitations.
- Mixed-DPI/multi-monitor acceptance passes.
- Logs redact raw text/screenshots by default; retention documented.
- Installer includes signed host/helper; version/hash handshake verified; upgrade/uninstall tested.
- Documentation warns about background input limitations, locked desktop, elevated windows, forced-kill held input risk.

Before calling it "mature":

- Soak/fault-injection suite stable.
- UX acceptance checklist from [01-ui-ux-research.md](01-ui-ux-research.md) passes.
- Security acceptance checklist from [05-security-permissions-privacy.md](05-security-permissions-privacy.md) passes.
- Support runbook and local diagnostics exist.
- No known P0/P1 safety or data-leak defects.
- Metrics and release rollback process are in place.
- Protocol version compatibility/update path is defined.

## 10. Observability of model behavior (without surveillance)

For product improvement, track aggregate/non-sensitive outcomes:

- stale snapshot rate per app/framework indicates model difficulties;
- timeouts per method reveal native reliability problems;
- percentage of `OutcomeUnknown` and post-timeout recovery states;
- user override/deny rates signal trust issues;
- average screenshot bytes/tokens per task if measurable locally.

Do not build covert keystroke or screen history. Store only what the user expects for the feature, give a clear data policy, and let the user inspect/delete local history.
