# Product Roadmap, Priorities, and Acceptance Criteria

This roadmap assumes a Rust project that wants to grow from a working automation demo into a trustworthy Computer Use product. It intentionally favors a narrow reliable vertical slice over broad but unsafe feature coverage.

## 1. Maturity levels

| Level | Name | What exists | What is still missing |
|---|---|---|---|
| **0** | Prototype | One script can screenshot/click/type on one app; no persistence, no policy, no cancellation | Not safe for user's real desktop |
| **1** | Usable alpha | Helper process, typed tools, per-session app consent, screen tree + screenshot + atomic input, clear errors, activity log | Persistent grants, robust cleanup, broad app coverage, polish |
| **2** | Private beta | Persistence, revoke/generations, system-input gate, cancellation/cleanup ack, multi-Agent isolation, settings/activity UI, signed helper | Scale, code mode, advanced diff/preview, long soak |
| **3** | Mature personal product | All beta items hardened, docs/known limitations, fault injection/soak, recovery runbooks, updates signed/rollback, polished accessible UI, release/versioning discipline | Organization-scale features not needed for personal project |
| **4** | Platform/fleet | Cross-platform, remote orchestration, multi-tenant policy, enterprise audit, plugin ecosystem | Different product scope; don't jump here early |

The jump from Level 1 to Level 3 is mostly reliability, security, and UX rather than new methods.

## 2. Phase 0 — establish guardrails (before more automation code)

**Goal:** understand the existing Rust project and freeze design decisions that will be expensive to change later.

| ID | Task | Output / done signal |
|---|---|---|
| P0-01 | Repository audit | Map existing crates, process model, UI framework, config, persistence, test commands, existing tool registration |
| P0-02 | Write threat model | Assets, trust boundaries, app consent/system input defaults, non-goals |
| P0-03 | Decide process boundary | Host-in-process runtime + separate desktop helper; document why |
| P0-04 | Decide IPC/versioning | Named pipe/JSONL v1, handshake fields, max frame sizes |
| P0-05 | Decide policy ownership | Host holds grants; helper validates targets; UI presents only |
| P0-06 | Decide UI surface | At minimum: health banner, consent modal, saved-app page, activity list; framework chosen |
| P0-07 | Define error code taxonomy | Stable codes with `before_dispatch`, `may_have_effect`, `cleanup` categories |
| P0-08 | Define artifact policy | Screenshot storage/TTL, secrets masking, logs metadata-default |
| P0-09 | Set architecture decision record folder | ADRs for above decisions, linked in project docs |

**Do not** start by implementing every DSH method. Start with the smallest safe set.

## 3. Phase 1 — vertical slice (usable alpha)

**Goal:** one Agent can operate one approved Windows app using accessibility and screenshots, with honest outcomes.

### Scope in

- Helper process with ready/hello handshake and graceful shutdown.
- Methods:
  - `get_capabilities`
  - `list_apps`, `find_apps`
  - `get_app`
  - `app.get_windows`
  - `window.get_accessibility_tree`
  - `window.get_screenshot`
  - `invoke` (or equivalent default action) and/or `set_value`
  - `type_text`, `press_key`
  - atomic `click` (background or explicit system route depending capability)
- Window-scoped UIA tree: bounded nodes/depth, opaque element IDs, stale snapshot invalidation.
- Per-session app consent prompt/CLI confirmation; no persistent grants yet.
- One in-flight request per Agent connection; deadlines; cancel before dispatch.
- Append-only local audit of method/outcome/error code/timestamp.
- Basic CLI/UI action log showing target/action/status.
- Fake backend test harness + first real Notepad test.

### Scope out for this phase

- Cross-turn held keyboard/mouse (`sendKeyEvent` down, `toggleMouse` down).
- Persistent allow/deny management UI.
- Code mode / REPL.
- XState-like complex previews/animations.
- Background-message input for WPF/UWP beyond a lab experiment.
- Full-desktop screenshots, remote control, mobile/macOS.
- MCP adapter.

### Alpha acceptance

- [ ] From a clean session, Agent can list running apps, select Notepad, read its tree, screenshot it, type into a document, and verify text with a fresh tree.
- [ ] Agent cannot read/capture/type to an unselected/unconsented app.
- [ ] After a second tree read on same app, old element ID fails with stale-snapshot error; no click occurs.
- [ ] Invalid arguments/malformed replies produce typed errors; host/helper do not panic.
- [ ] On a 2000+ node/deep tree, read returns within configured bound and flags truncation.
- [ ] If caller cancels before dispatch, helper never performs operation.
- [ ] Helper kill mid-request invalidates handles; next call does not silently reuse old state.
- [ ] Human activity during system input wait yields a no-effect busy response.
- [ ] Logs contain no raw typed text or screenshot bytes.

## 4. Phase 2 — product hardening (private beta)

**Goal:** safe to leave running with real personal apps under normal mistakes and restarts.

### Workstreams and tasks

#### A. Policy and permissions

| ID | Task | Done when |
|---|---|---|
| P2-A1 | SQLite permission store + migrations | Persistent allow/deny survives restart; corrupt DB fails clearly |
| P2-A2 | Consent scope model: allow once/session, Always allow/deny, Ask again | UI can create/remove decisions and scope is visible |
| P2-A3 | Grant generations + handle binding | Revoked handles fail deterministically; old messages rejected |
| P2-A4 | Subagent/session sharing rules | Delegated agent shares root session access; unrelated session cannot reuse it |
| P2-A5 | Application identity review | Attributes/path/AUMID stored and displayed; documented limitations; high-assurance signing option evaluated |
| P2-A6 | System-input setting separate, off by default | System route unavailable unless enabled/approved; turning off updates tool schema/guidance |
| P2-A7 | Permission UI states | Allowed/denied/checking/unknown/error remain distinct; refresh on entry/focus/reconnect |

#### B. Native reliability and safety

| ID | Task | Done when |
|---|---|---|
| P2-B1 | Window/target validation before every dispatch | Moving/closing/changing target yields safe refusal; geometry rechecked after waits |
| P2-B2 | Input-gap + activity watch | User typing pauses activation/system input; external touch triggers reminder/refresh |
| P2-B3 | Cancellation ack and unknown-outcome state | Timeout/unacked cancel marks unknown and invalidates; no auto replay |
| P2-B4 | Held input tracking/release OR atomic-only API | If held APIs exposed, cleanup and reminders verified; otherwise keep atomic-only and document |
| P2-B5 | Helper panic/exit recovery | Host restarts lazily; error includes bounded diagnostic; cleanup leases end on Job close |
| P2-B6 | DPI and multi-monitor coordinate tests | 100/125/150/200%, mixed monitors, moved/resized window pass |
| P2-B7 | Screenshot byte/dimension limits and errors | Oversized/corrupt/protected captures fail safely; model sees exact final dimensions |
| P2-B8 | Clipboard serialization/limits if paste exposed | Concurrent paste doesn't corrupt; byte cap enforced |
| P2-B9 | User-visible health checks | Locked desktop, capture unavailable, helper failure, permission incomplete surfaced with recovery text |

#### C. UX and model ergonomics

| ID | Task | Done when |
|---|---|---|
| P2-C1 | Consent card with app icon/name, scope, risks disclosure | Keyboard/screen-reader test passes; persistence explicit |
| P2-C2 | Computer use settings/permission center | Session and persistent grants separated; revoke/Ask again works; statuses accurate |
| P2-C3 | Activity rows + session app status | Sent/Confirmed/Needs check distinct; failed rows show outcome/instruction |
| P2-C4 | Error message catalog | Every code has human text + model guidance; UI technical details optional |
| P2-C5 | Model guidance + optional skill | Capabilities first, least disruption, no blind retry, confirm risky actions, privacy |
| P2-C6 | Previews/animations optional | Toggle independent of policy; reduced motion respected |
| P2-C7 | Typed text masking option | Sensitive typed content can be hidden in activity/logs while still auditable metadata |
| P2-C8 | CLI/UI paused/stop control visible when active | User can stop current program; held inputs released best-effort |

#### D. Release engineering

| ID | Task | Done when |
|---|---|---|
| P2-D1 | Authenticode signing host/helper + timestamp | CI verifies signature; installer runs signed binaries |
| P2-D2 | Helper manifest/hash verification | Runtime compares expected hash/protocol; mismatch refuses with clear error |
| P2-D3 | Protocol version tests | Older/newer helper incompat rejected cleanly; upgrade path documented |
| P2-D4 | Artifact cleanup/TTL | Expired screenshots deleted; clear-history works; atomic metadata/file handling |
| P2-D5 | Documentation | README quickstart, permission explanation, known limitations, security/privacy notes |
| P2-D6 | Basic metrics/health page | Local counters/latency; no sensitive content; exporter optional |

### Beta exit criteria

- [ ] Permission acceptance checklist in [05-security-permissions-privacy.md](05-security-permissions-privacy.md) passes.
- [ ] Reliability release gates in [06-reliability-testing-observability.md](06-reliability-testing-observability.md) pass for beta.
- [ ] UX acceptance checklist in [01-ui-ux-research.md](01-ui-ux-research.md) passes.
- [ ] Windows integration matrix covers Chromium, Notepad, one WinUI/UWP app; limitations recorded.
- [ ] 8-hour soak with disconnect cycles shows no leaked pipes/threads/memory.
- [ ] Helper crash while input held produces visible warning and recovery instructions.
- [ ] No known P0/P1 security defects.

## 5. Phase 3 — polish and maturity (mature personal product)

| ID | Task | Value |
|---|---|---|
| P3-01 | Bounded UIA diff notifications (`showDiff`) with full-tree fallback | Lower token/latency cost for changing pages |
| P3-02 | Live window previews and operation animations (optional, privacy-conscious) | User trust/visibility; purely presentational |
| P3-03 | Operation `prepare` observer hook with bounded wait and revalidation | Previews/animations can follow actual impending action without blocking helper |
| P3-04 | Diagnostics bundle/export with redaction preview | Faster support and bug reports |
| P3-05 | Update/rollback channel with helper compatibility matrix | Safe evolution |
| P3-06 | Advanced policy: high-impact action confirmation rules | Stronger prompt-injection defense |
| P3-07 | App compatibility profiles/fixtures | Honest per-framework support, graceful fallback |
| P3-08 | Multi-Agent fairness/priority and human override | Reliable shared desktop use |
| P3-09 | Protocol fuzzing/soak in CI and scheduled fuzzing | Confidence in hardening |
| P3-10 | MCP adapter (direct tools first, code mode optional) | Interop with other harnesses |
| P3-11 | Optional code-mode worker with OS sandbox | Efficient multi-step automation; only after core is solid |
| P3-12 | Optional macOS/Linux provider behind same trait | Cross-platform reach; separate native research required |

## 6. What to build first: thin-slice checklist

If the project currently has "a bunch of tools", the coding agent should reorganize around this thin slice rather than rewrite everything:

```text
[ ] Introduce typed Operation/Error/Capabilities types
[ ] Add one host executor/proxy around existing native functions
[ ] Add per-Agent handle table + authorization stub (session in-memory)
[ ] Route all app/window operations through it; no direct native calls from model tools
[ ] Add snapshot IDs and stale checks to existing AX operations
[ ] Add native helper process boundary if not already separate
[ ] Add JSONL RPC + one active request + timeout + before-dispatch cancel
[ ] Add structured logs/action rows from executor events
[ ] Add fake backend tests for stale/cancel/crash
[ ] Only then add persistent permissions and richer UI
```

**Warning:** If existing tools directly call OS APIs from model-facing handlers, do not add more methods first. Put the policy/executor boundary in front of what already exists. It gets exponentially harder once UI, logs, and other features depend on direct calls.

## 7. Prioritization framework for later ideas

Score each proposed feature 0–3 on:

| Criterion | 0 | 1 | 2 | 3 |
|---|---|---|---|---|
| Safety improvement | No security/control value | Small edge case | Closes meaningful failure | Prevents major leak or unintended action |
| User-visible trust | Invisible | Minor status | Clear permission/activity gain | Major control/recovery gain |
| Core capability reach | No new tasks | Niche app only | Common workflow enabled | Major capability unlocked |
| Reliability risk | High risk/no mitigation | Complex risky | Manageable with tests | Low risk/well-isolated |
| Implementation cost (reverse: 3 is cheap) | Months/architecture rewrite | Weeks, cross-cutting | Days, localized | Hours, contained |
| Testability | Hard to verify | Manual only | Fake backend possible | Deterministic automated tests |

Prioritize high safety/trust/reach with contained cost. Defer anything requiring a new runtime/sandbox until policy/cancellation are done.

## 8. Suggested ADR backlog

Create these as short Markdown ADRs in the project, each with context/decision/alternatives/consequences:

1. ADR-001: Rust host runtime and Tokio concurrency model.
2. ADR-002: Separate desktop helper process and lifecycle (Job object / pipe lease).
3. ADR-003: JSONL named-pipe protocol v1 and versioning policy.
4. ADR-004: Per-Agent handle/snapshot ownership and grant generations.
5. ADR-005: Permission scopes, defaults, and identity attributes.
6. ADR-006: Outcome model (`Dispatched` vs confirmed vs unknown).
7. ADR-007: Screenshot media target, coordinate system, retention.
8. ADR-008: UI framework and host/frontend trust boundary.
9. ADR-009: Atomic-only input first; held-input API later (or accepted).
10. ADR-010: When/whether code mode is added and its sandbox model.

## 9. Risk register

| Risk | Likelihood | Impact | Mitigation / trigger |
|---|---|---|---|
| UIA in Rust consumes schedule | High | High | Timebox spike; prototype one UIA window read; if blocked, keep Rust host and use C# helper temporarily behind protocol |
| Screenshot coordinate mismatches on DPI/multi-monitor | High | High | Make coordinate model explicit; visual overlay/debug mode; automated DPI matrix |
| Background input unreliable across apps | High | Medium | Set expectations per framework; AX-first; system-input explicit fallback; don't claim universal |
| Agent acts on stale tree | Medium | High | Snapshot generations; re-observe guidance; tests; UI "Needs check" |
| Helper cleanup fails/held input stuck | Medium | High | Held registry, bounded cleanup, visible warning, disable further input, human inspection |
| Permission bypass via prompt injection | Medium | High | Host policy; high-impact confirmations; untrusted-content labeling; never grant from model |
| Local IPC spoofing/pipe hijack | Medium | High | User ACL, random endpoint, hash verification, signing, no network listener |
| Sensitive screenshot/log leak | Medium | High | Metadata-only logs, redaction, TTL, local storage permission, opt-in diagnostics |
| Helper crash/restart loop on update | Medium | Medium | Job lifetime, protocol version, log tail, backoff, manual reload, rollback |
| Scope creep into code mode/cross-platform | High | Medium | Enforce phase gates; complete beta exit criteria first |

## 10. Definition of done for the product

A release is "mature enough for my daily desktop" when:

- A new user can install it, understand what it can do, approve an app, watch the Agent work, revoke access, and recover from a helper failure without reading source code.
- A security reviewer can point to the host-side permission check for every app-scoped operation and the isolated system-input gate.
- A reliability reviewer can kill the helper at any point and show that handles are invalidated, no input is auto-replayed, and recovery is clear.
- A test engineer can run fake-backend tests locally and Windows integration/soak tests in a disposable VM.
- A user can verify that screenshots and typed text are handled per the documented retention/redaction policy.
- The project documentation includes known limitations and does not overpromise universal control.
