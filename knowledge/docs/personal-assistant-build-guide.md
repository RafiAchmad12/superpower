# Personal AI Assistant: Build Guide for AI Coding Agents

**Status:** implementation guide, revision 1, 2026-12-18

**Audience:** an AI coding agent asked to implement any part of this project.

**Purpose:** turn the agreed product direction into small, testable changes without losing the authority, honesty, or UI guarantees that make the assistant trustworthy.

This guide is normative with the [product brief](personal-assistant-product-brief.md). The brief defines the product and requirement IDs; this guide defines how to build and verify it. The [cross-platform assessment](cross-platform-improvement-plan.md) records the current-code evidence, risks, and phase order.

## 1. Read first and follow the source order

Before editing, read:

1. This entire guide.
2. The [personal assistant product brief](personal-assistant-product-brief.md), especially its specification sheet, four-state model, trusted events, and fail-safe controls.
3. The [cross-platform assessment](cross-platform-improvement-plan.md), especially the current architecture, confirmed P0/P1 problems, target design, and gates.
4. Repository [AGENTS.md](../../AGENTS.md) and the current code/configuration relevant to the assignment.
5. Only when native implementation details are needed, the relevant documents in the [Computer Use research bundle](computer-use-research/README.md). The bundle is reference material, not the product spec. Its DSH facts are Windows-only evidence, and its Rust choices are recommendations.

If documents conflict, the order is: **the owner's current instruction → this guide and the product brief → the assessment → the research bundle → current behavior**. If a proposed instruction would materially violate a guardrail or does not resolve a product decision, stop and explain the conflict instead of silently choosing a weaker behavior. Record durable design decisions in the repository's ADR/decision notes rather than burying them in code comments.

## 2. What you are building, in one paragraph

Build a **general personal AI assistant for the owner's own laptops**, usable first on Windows and later natively on macOS. A dedicated harness and visible interface let the owner delegate work while away. The assistant composes reusable capabilities—system health, local workloads and schedules, files/documents, information research, desktop applications, and report handoff—and prefers direct structured capabilities over GUI control. Superpower MCP supplies the native desktop capability, Rust host/executor, and trusted events. A separate report platform handles delivery. The owner can see and interrupt the work through an honest four-state interface and enforceable fail-safe controls.

The result is **not** a general-purpose product for everyone, a multi-tenant service, a DSH clone, or just a collection of desktop-control tools. It is also not limited to Node.js, cron, laptop health, news, or browser work. Those are acceptance examples for the capability families.

### Current implementation reality

- The repository's working, feature-rich baseline is Linux/Wayland. Preserve that behavior behind a platform provider while adding the shared contract.
- There is no complete Windows or macOS provider yet.
- The existing MCP server is an in-process Linux backend with direct tool calls. It does not yet meet the product-level authority, freshness, outcome, UI-event, or fail-safe requirements.
- Do not attempt a big-bang rewrite. Introduce the contract in front of the existing backend, fix the violations, and then add the Windows provider.

## 3. Non-negotiable build guardrails

The requirement IDs below refer to the [brief's specification sheet](personal-assistant-product-brief.md#2-specification-sheet-and-guardrails).

1. **Keep the product general (`PR-02`, `PR-04`).** Add reusable capability families and an orchestrating harness, not one bespoke code path per example task. Use a typed local capability before opening a terminal or browser UI; use UIA/AX before pixels; use system input last.
2. **Keep ownership separated (`PR-03`).** The harness owns task intent, workflow state, scheduling, visible state, fail-safe controls and report handoff. The Superpower host owns desktop authorization, handles, snapshots, outcomes, bounds and trusted native events. The helper owns native APIs and validates its targets. The report platform owns delivery and destinations. Do not move chat/report code into the MCP or helper.
3. **One execution boundary for every operation (`SC-01`, `SC-02`, `SC-03`).** Every public tool and every batch step goes through the same executor. No frontend, prompt, batch helper, or model-callable shortcut may call native functions directly.
4. **No authorization inferred from the wrong thing (`SC-01`).** An XDG portal token, macOS TCC permission, Windows ability to access UIA, or a broad local policy is not per-application product consent. Every read, capture, OCR/tree observation and input needs an allowlisted app identity. A model cannot grant it.
5. **No stale handles or stale geometry (`SC-02`).** A fresh observation invalidates prior elements for that target. A window move/resize invalidates the old screenshot coordinate contract. Never act on a cached center or old ID just because it still exists.
6. **No success without evidence (`UX-02`, `SC-03`).** `Dispatched` means only “the provider/OS accepted the attempt.” `Confirmed` is a separate fresh observation. Never turn a pixel hash, an `Ok`, or an animation into proof that the user's intended outcome happened.
7. **No retry after possible effect (`SC-03`, `FS-04`).** Remove generic batch retry semantics. Only a proven pre-effect refusal or an explicitly idempotent operation may be retried, and only under the documented policy. Unknown outcome stops in red and waits for a human.
8. **Every operation is bounded (`SC-04`).** Deadlines include queue wait; request, event, frame, response, tree, OCR, clipboard, hold, batch and cleanup limits are enforced before unbounded allocation or waiting. Propagate cancellation and own cleanup. Never hold a lock across unrelated slow native calls.
9. **Default to less authority (`SC-05`, `FS-01`, `FS-02`).** New providers start disarmed and with system input and clipboard disabled unless the current envelope explicitly enables them. Prevent the next actual operation when a toggle turns off. There are no free cross-call mouse/key holds in the portable alpha.
10. **The visible interface must tell the truth (`UX-01`–`UX-05`).** White idle, blue breathing work, orange needs attention, red blocked/error. Derive state from real host/workflow events. The overlay is click-through, excluded from captures and accessibility, follows real window geometry, never fakes a cursor, and cannot be the enforcement mechanism.
11. **The owner controls safety, not the model (`FS-01`–`FS-04`).** The model cannot grant apps, enlarge budgets, edit toggles, dismiss orange/red, or reset an unknown outcome. Pause, stop, inspect/reset and a local emergency control are independent of the model.
12. **Privacy is a default (`SC-07`).** No screenshots, full typed text, clipboard content, full trees or credentials in logs/events. No screenshot persistence unless explicitly designed with a retention/clear policy. Use metadata-only records.
13. **One step at a time.** Do not begin a later gate's native work before its dependency gate passes. Do not implement multiple providers or half the harness at once. The gate order is in section 5.
14. **Do not weaken the product to make a test pass.** If something cannot be enforced, show the true blocked state and report the limitation. Update the spec by explicit owner decision, not by silently editing a guardrail.
15. **Preserve the Linux baseline.** Do not delete useful Linux features, but do not port their unsafe direct-call design. Windows first; macOS later; Windows becomes optional legacy only at the gate in section 5.

### Stop and report instead of guessing

Stop before implementing if the assignment would require one of these unresolved product decisions:

- changing who owns authorization, events, report handoff or task state;
- letting a model or frontend make a security decision;
- introducing a new native provider before the shared contract/fake-provider gate;
- changing the four colour meanings or allowing a false success/idle indicator;
- making the assistant multi-user/commercial or adding a large new domain;
- adding arbitrary shell execution through the CUA helper;
- deleting or moving Windows to legacy before the macOS gate passes.

For narrower implementation choices, choose the smallest option consistent with the guardrails, record the decision briefly, and proceed.

## 4. Contracts to implement

The following are required behaviors. Exact type names, crate names and serialization spellings can be chosen during implementation, but the semantics may not be diluted. Use typed IDs/newtypes and enums rather than raw strings and booleans wherever authority or freshness matters.

### 4.1 Application scope and object freshness

- An **app identity** comes from a native stable identifier plus useful display metadata: Windows executable/package/AUMID; macOS bundle/signing identity. Display name/window title alone is never an authorization key.
- An **authorized app handle** is opaque, scoped to an owner/task/session grant, and must fail after the grant is revoked or the connection is lost.
- A **window reference** belongs to that app and is resolved to native geometry only inside the host/helper. The model never receives raw durable native pointers as authority.
- An **observation** has a fresh generation ID for the target. It records at least the app/window scope, exact captured/screenshot dimensions and coordinate basis, native window bounds, DPI/scale, and a monotonic time. A new observation of the same target invalidates old element IDs and old coordinate mappings. A geometry mismatch returns `STALE_SNAPSHOT`, `WINDOW_CHANGED` or equivalent stable code without native input.
- Reads, screenshots, OCR, element actions and system input all check the same app authorization. "Read-only" is not "unauthenticated."
- An allowlist read at harness start is acceptable for the personal alpha, provided it is human-owned and no model-facing tool can change it. The system must fail closed for an unlisted app or an unavailable/corrupt grant store.

### 4.2 Outcomes, errors and retry

Use a small stable error-code taxonomy and return actionable next steps. At minimum distinguish:

- `InvalidArgument`, `AuthorizationRequired` / `AccessDenied`, `CapabilityUnavailable`, and policy refusal;
- stale snapshot/window/coordinates, user activity, session locked, helper unavailable/crashed;
- unsupported input, clipboard refusal, limit exceeded, cancellation before dispatch;
- timeout/cancel/transport loss after dispatch may have occurred.

For every mutating operation the contract must distinguish:

| Outcome | Meaning | Required UI/control behavior |
|---|---|---|
| **Refused before dispatch** | Proven no native/local side effect occurred | Report the block truthfully. Retry only after the cause is fixed and a new request is made; do not auto-loop. |
| **Dispatched** | The provider may have performed the action; not proof of the intended effect | Task remains working while active. If no fresh confirmation is obtained, end in orange “Needs check”, not completed. |
| **Unknown outcome** | Timeout, cancellation or transport loss after effect was possible | Stop/latch red, invalidate affected handles, no automatic retry, name what a human must inspect. |
| **Verified/confirmed** | A subsequent fresh observation or deterministic postcondition supports the intended result | Return the current indicator to white and write a durable completion record/report. This is not a synonym for `Dispatched`. |

Avoid plain-string success results for mutations. Every tool result, batch log and emitted event must preserve enough code/route/outcome information for the harness to classify it. Error messages are for humans/models; status must not depend on parsing prose.

### 4.3 Operation events and four-state mapping

The host/executor emits authoritative operation events. Harness workflow logic emits task-level state transitions for non-desktop capabilities (health check, job runner, research, file work, report handoff). Events must be ordered/versioned, local-only, bounded and secret-free, with enough fields to render without querying screen contents:

- task ID, optional operation ID, monotonically increasing sequence, timestamp, producer/version;
- task state and display label; operation kind/route (`accessibility`, `system_input`, `local_capability`, `report_handoff` etc.);
- display-safe target name and native bounds/display identity when a desktop target is active (not raw secrets);
- status/outcome: queued, started, dispatched, verifying, verified, needs-check, refused, unknown, failed;
- short redacted reason and the human next action when blocked/attention is needed.

The **reducer** from events to visible state is part of the product contract. Required mapping:

| Situation | Visible state |
|---|---|
| No active task; startup/reset complete; verified completion just recorded | **White** idle/waiting. No border. A completion record may remain visible. |
| Owner starts a task or a pre-armed schedule becomes due; capability is executing/queued/verifying | **Blue**, slow breathing; target border only when a trusted active desktop target exists |
| Human input/decision/authentication is required, target is ambiguous, confirmation is pending, or an action is dispatched without confirmation at a stopping point | **Orange** needs attention; **no new mutating operation dispatches**; existing queued mutations held/cancelled per policy until explicit resume |
| Policy denial, revoked permission, helper failure, hard error, or unknown outcome after possible effect | **Red** blocked/error/human intervention; stop new work, cancel queued mutation, invalidate relevant handles, no automatic retry |
| Human resolves orange and explicitly resumes | Blue, only if the active envelope still permits it |
| Human inspects and resets red | White; continuing requires a new task/new explicit decision, never replaying the uncertain action automatically |

Rules for the reducer:

- Event ordering is explicit. A sequence gap, stale task ID, unknown version or disconnected event stream is **red / status unavailable** until resynchronized. Do not optimistically keep showing blue or auto-infer completion.
- `Dispatched` does not set completed. A verification pending keeps a still-active task blue; if the task ends without confirmation, the harness maps it to orange or red according to whether the outcome is uncertain.
- Green is not a state. Completion text/icon/history may be shown alongside white; the colour indicator returns to white.
- Moving/resizing a target updates the border from real geometry events; closing it removes the border and causes the next operation to fail cleanly. Never leave a stale ring around a new window.
- A system-input operation may show the real cursor path corresponding to actual native movement. An accessibility/UIA/AX action does not move the system cursor and must not animate one; use a short element/target cue and a label such as “Activated control.”

### 4.4 Autonomy envelope and fail-safe enforcement

Every unattended task must have an explicit envelope created by the owner or by a pre-armed schedule. At minimum it contains:

- task identity, owner-visible purpose and whether it is interactive or scheduled;
- allowed capability families, with system input and clipboard separately off unless explicitly included;
- allowed app identities, filesystem locations, workload/service/schedule names, and any external destination;
- maximum duration, action count and any data/output limit;
- report handoff destination/policy owned by the report-platform boundary;
- start/expiry/renewal rule. Expired or restarted work is not silently resumed.

Required fail-safe behavior:

- **Startup/restart:** idle/disarmed. Scheduling arms only the specific pre-approved schedule when due.
- **Toggle off:** executor observes the change before the next native/local operation and refuses it. Turning a capability off is not merely a UI state; if enforcement cannot be confirmed, go red.
- **Pause:** stops dispatching new mutation and holds/cancels queued mutation; shows orange while waiting. Read-only observation can remain safe, but state stays explicit.
- **Stop:** cancels the task, queued operations and owned handles; asks the helper to clean resources. It must not kill unrelated user processes or persistent schedules unless the task owns them. Say clearly when a launched background job keeps running.
- **Emergency control:** local and always available even if the overlay is hidden, the agent is stuck, or the network/report platform is unavailable.
- **Inspect/reset:** required for red. It explains possible effects, what is unconfirmed, and what to inspect. Reset is not a retry.
- **Uncertainty latch:** after possible effect, cancel/timeout/crash/unconfirmed cleanup latches; no automatic retry at any layer (native client, batch, harness or report delivery).
- **Ownership:** local workload services started by the assistant have an explicit owner. Stopping assistant control does not silently stop a persisted scheduled job; the user is told which lifetime applies.

### 4.5 Capability families and routes

Use a common capability contract (describe/check capability, parameters, risk/side-effect class, outcome, bounds, cancellation, evidence). Add families without hard-coding example applications:

- **System health:** read CPU, memory, disk, battery/thermal, network/ports, service health and recent failures. Prefer native structured metrics; return concise structured data and a report artifact, not a plan that opens Task Manager.
- **Local workloads and schedules:** job runner for approved processes/services/tests and schedules, with logs and idempotent start/check/stop semantics. WSL today for Node/cron workloads; native scheduling later on macOS. Do not route this through a synthetic terminal keystroke sequence.
- **Files and documents:** typed read/write/edit/verify of approved artifacts. The report/note can be saved as a document here; GUI-only apps use CUA when no suitable direct capability exists.
- **Information:** host search/fetch/browser automation, source-aware results. CUA may operate a logged-in desktop browser only when necessary.
- **Desktop applications:** the Superpower provider; semantic observation/action first, OCR/screenshot fallback, explicit system input last.
- **Report handoff:** a structured adapter from the harness to the separate report platform. Superpower MCP has no chat/delivery implementation. A stub handoff is enough for the first vertical slice.

Capability implementations must return evidence of what they observed/did. For a test runner, that includes an exit status and a log/artifact reference; for a server, a health check; for research, sources and saved file; for an app action, a fresh observation. “The command returned” is not the same as “the job worked.”

### 4.6 Helper and platform boundaries

- Shared Rust domain/host/IPC crates contain no Linux-only dependencies. Platform modules and their dependencies are target-selected; shared tests compile on Windows and macOS.
- Start with one lazily started, current-user, non-elevated helper per CUA host over current-user private pipes/stdio. Windows uses a kill-on-close Job object where applicable. No network listener and no always-on multi-tenant service.
- The helper protocol is versioned, length-bounded before allocation, strict on control frames, validates IDs and one active request per connection, and supports cancellation acknowledgement. Request IDs are unique; late/unknown replies never satisfy a new request.
- Helper identity/version/digest checks catch mismatched or stale artifacts. Without signatures they are compatibility checks, not protection from a same-user attacker who can replace both files and manifest. macOS TCC stability needs a stable signed app-bundle identity and a launch-path spike.
- The Windows provider is first. Once macOS passes the Phase 4 gate on the owner's actual Mac, move Windows into an optional legacy provider/crate excluded from default builds. Do not move the harness, shared host, report boundary or WSL job runner there.

## 5. Build in gated slices

Do not attempt the whole product in one task. Each implementation task must name a single slice and report its gate status. Gates are cumulative: passing a later demo does not excuse a failed earlier invariant.

### Phase 0 — contract, safety and fake-provider gates

**Start here.** Work in front of the existing Linux backend; do not write a Windows helper yet.

Required results:

- portable domain types, operation/capability/outcome/error model and a single executor through which every tool and batch step passes;
- app-scoped authorization (human-owned allowlist is sufficient for alpha), opaque app/window/element/snapshot IDs and freshness/geometry invalidation;
- replacement of generic batch retry, implicit clipboard typing, raw cross-call held input and static capability claims with the product contract;
- an event contract/reducer with deterministic tests for white/blue/orange/red, sequence gaps, unknown latches and overlay-independent safety;
- bounded operations, deadlines, cancellation and cleanup classification; fake-provider tests on all applicable targets;
- platform-dependent code/dependencies moved behind target providers enough that shared crates compile without Linux-only crates on Windows/macOS.

**Gate:** negative tests prove an unlisted app never reaches the provider; stale elements/coordinates cannot dispatch; a timeout/cancel after potential effect becomes unknown/latched with no replay; batch never repeats post-effect failures; fail-safe disable works before the next call; fake-provider tests pass across targets. Existing Linux read/wait/batch behavior still works through the boundary.

### Phase 1 — Windows read-only provider

Required results:

- real Windows helper handshake/lifecycle and allowlisted app/window enumeration;
- bounded UIA tree observation with stable error/partial-result semantics;
- window-scoped screenshot with exact pixel dimensions, native bounds, DPI/scale and generation;
- target-selection/lifecycle events with real geometry for later overlay use;
- no input routes advertised or reachable in this slice.

**Gate:** the owner can pre-approve Notepad and a Chromium window and inspect each, while an unlisted app cannot be selected/read/captured. Moving/resizing makes old coordinates unusable; helper kill invalidates handles; scaling 100/125/150/200% and a second monitor are checked. State exactly which integrations are manual rather than automated.

### Phase 2 — Windows controlled input and first visible assistant slice

Required results:

- semantic UIA actions on supported controls, with app grant and fresh snapshot;
- atomic system click/drag/type/key-tap behind a separate system-input opt-in, off by default, with allowed foreground/target revalidation and a quiet-period guard;
- cancellation, cleanup ownership and honest dispatch/unknown results; no free-form held input;
- the dedicated harness's view of trusted events with **white idle, breathing blue work, orange pause/attention, red blocked/error**, real target borders, real cursor only on system input, and semantic cues for accessibility actions;
- enforceable owner toggles, default-disarmed restart, envelope, pause/stop/reset/emergency control and uncertain-outcome latch;
- one real personal task through the harness using a direct capability plus a local artifact and a report-platform handoff/stub, and a second different family to show general composition. Do not special-case the workflow in MCP.

**Gate:** UIA action works without moving the pointer; system input refuses when off; human activity before dispatch causes no effect; post-input timeout is red/unknown with no retry; fresh evidence confirms results; clipboard does not change hiddenly; all four UI states occur from real events and failure injection; toggling off stops the next actual operation. Report what is mocked/fake and what is real; the UI gate requires real Windows operations for at least the primary workflow.

### Phase 3 — macOS permission and observation spike, then alpha

Before building the full provider, run a throwaway signed helper/app-bundle spike on the actual target Mac:

1. which bundle/TCC identity receives Accessibility, Screen Recording and post-event grants under the real harness launch path;
2. whether window-scoped ScreenCaptureKit gives usable pixels for normal, occluded, minimized, multiple-display and Retina cases, recording points vs pixels;
3. whether AX reads/actions return bounded/partial results and time out without wedging the helper;
4. whether a stable local signing identity preserves grants across ordinary rebuilds/restarts.

Then implement read-only allowlisted AX observation and window capture through the same host/event contract. A small Swift helper is acceptable and usually pragmatic; do not claim a Rust crate's existence as proof of production readiness.

**Gate:** same authorization/freshness/limits as Windows read-only; per-capability TCC status is accurate; point/pixel conversion is tested; denial/unresponsive app states are clear. Passing on Windows is not evidence for macOS.

### Phase 4 — macOS control, daily use and Windows legacy gate

Add AX actions first and explicitly gated post-event input; same harness states, fail-safe and truthful cursor semantics. Test permission revocation, helper crash/restart, sleep/wake, lock screen, screen/display changes and process exit.

**Gate:** same no-bypass/no-blind-retry outcome and UI/fail-safe checks as Windows; a real delegated task completes through the harness on the Mac; permission revocation invalidates access without a race; normal cancellation/error paths do not stick input; forced-kill and secure-input limitations are documented. Only after this gate may Windows become optional legacy, with its code/limitations retained until macOS has proven daily use.

### Phase 5 — breadth and polish after daily reliability

Only then add optional parity features such as OCR/zoom/wait/batch over authorized window observations, native OCR evaluation, more reusable capability families, richer harness history/artifacts, persistent grant management, packaging/update polish and optionally code mode. Avoid making the old 29-tool Linux surface a compatibility target for new providers.

## 6. Tests and evidence expected from every implementation task

At minimum, tests must cover the behavior changed, its boundary, and at least one uncertain/failure path. The following are required before the relevant gates can pass:

| Guardrail | Required test/evidence |
|---|---|
| App authorization | Unlisted app and stale/revoked handles never reach provider for read, capture or input. |
| Freshness | Re-read invalidates old elements; move/resize invalidates old coordinates; old handles refused without native effect. |
| Outcomes/retry | Timeout/cancel/helper-crash after effect returns unknown and latches; batch with `retries` cannot repeat it. |
| Boundedness | Oversized frame/response/tree/capture/clipboard, hung native call, full queue, expired deadline and cancellation all fail safely without unbounded allocation. |
| Cleanup | No owned key/button remains down after normal error/cancel; helper death gives visible uncertainty, not false cleanup. |
| Defaults/privacy | New provider refuses system input and clipboard until armed; typing has no hidden clipboard side effect; logs/events do not contain sample secrets. |
| Fail-safe | Restart is disarmed; turning off a capability blocks the next actual call; pause stops new mutation; stop affects only owned work; red needs explicit inspect/reset. |
| Truthful UI | Event-driven state tests cover all four states and transitions; fake cursor never appears for AX/UIA; verified completion returns white with record; stale/disconnected event stream becomes red/unavailable. |
| Overlay isolation | Capturing/reading the desktop with overlay shown is no different for the agent than with it hidden; overlay does not take focus and failure falls back without changing safety. |
| Platform | Fake-provider suite on all targets; real Windows manual/automated checks recorded; macOS checks recorded only after running on macOS. Never use Linux/Windows success as proof of a macOS requirement. |

Run the affected formatter, linter, build and test commands actually available in the current project. Existing command shape is recorded in the repository README and `AGENTS.md`; workspace changes may add per-crate commands. Report exact commands and results, including failures. A test not run is “not run,” not “passed.” Real interactive Windows/macOS tests normally need a human-accessible session, so manual checks must be listed separately from hosted CI.

## 7. Required behavior examples for the first assistant slice

- **Idle:** harness starts/restarts → white, no target border, no queued mutation. A previous verified completion remains in history.
- **Task starts:** owner asks for a health check → blue. If it uses a direct health capability, no fake app border appears. If it acts in an app, the border surrounds the app's actual current window.
- **Semantic action:** the harness marks the target element and says “Activated control”; the system cursor does not move.
- **System input:** owner explicitly enabled it for the envelope; the real cursor motion corresponds to actual native input. Turning it off shows the next pointer/key attempt refused before dispatch.
- **Dispatched, not confirmed:** task remains blue while verification is pending; if work stops unverified, state becomes orange “Needs check,” not completion.
- **Unknown:** helper dies after a possible click → red, handles invalid, explanation that the click may have happened, no auto-retry. Reset starts a new decision, not a replay.
- **Attention:** login/CAPTCHA/ambiguity/confirmation → orange; no new mutation proceeds. Owner resolves and explicitly resumes → blue.
- **Blocked:** policy denies an app or permission is revoked → red; no native call; reason + next action visible.
- **Overlay failure:** overlay is hidden or cannot draw → state remains available in the harness status/history; authorization, pause/stop and safe refusal still work.
- **Report handoff:** verified result/artifact is passed to the separate report platform adapter. If delivery is uncertain, that uncertainty is reported; it is not converted into a desktop-action retry loop.

## 8. Work protocol and handoff report

For each implementation task:

1. Inspect git status, recent commits, relevant docs and source. Do not overwrite the owner's changes or unrelated work.
2. State in 5–10 lines which slice/gate you are implementing, files/modules likely touched, contract changes, and what is explicitly out of scope.
3. If the slice changes a durable contract (authority, event/state schema, protocol, persistence), write a short ADR/decision note before code.
4. Implement only that slice. Add tests for success, boundaries and uncertain/failure behavior. Update docs that describe changed behavior.
5. Run verification. Do not claim a manual platform check you did not perform.
6. Report in this shape:

```text
## Summary
- What changed and why

## Files changed
- Path — change

## Contract and gate impact
- Requirement IDs advanced; schema/protocol changes; gate still open

## Verification
- Command — result
- Manual Windows/macOS checks — result or “not run: reason”

## Known limitations and next slice
- Concrete follow-ups, including any guardrail that is not yet met
```

Do not proceed to the next phase unless the owner asks or the gate is demonstrably satisfied. Do not hide an unverified limitation behind a green summary.

## 9. Copy-paste prompt for the implementation agent

Use the prompt below for a new agent session. Replace `{{TASK}}` with one slice from section 5. If it is left as written, the default assignment is the first Phase 0 slice.

```text
You are the implementation agent for my personal AI assistant project at {{PROJECT_ROOT}}.

First read, in full and in this order:
1. knowledge/docs/personal-assistant-build-guide.md
2. knowledge/docs/personal-assistant-product-brief.md
3. knowledge/docs/cross-platform-improvement-plan.md
4. AGENTS.md
Then inspect the relevant current source, tests and git status.

The product is my personal general-purpose AI assistant for my laptop(s), not a commercial product. Windows is first, macOS comes later behind the same contract, and Windows becomes optional legacy only after macOS passes the daily-use gate. Use the capability families and product boundaries in the brief; do not hard-code Node, cron, health or news outside the general harness design.

Assignment:
{{TASK}}

If no task is supplied, use: “Phase 0, first safe slice — introduce the portable operation/outcome/error contract and fake provider, begin fixing the unsafe retry and stale-handle behavior, and add the deterministic state/event tests. Do not start the Windows native helper yet.”

Before editing, state your slice, intended files, contract impact and out-of-scope boundaries. If the assignment conflicts with a guardrail or requires an unresolved product decision, stop and explain instead of weakening the requirement.

Non-negotiable rules:
- Every read/capture/input goes through the host executor and application authorization. No model, prompt, frontend or batch shortcut is an authority.
- Never show dispatched as success; fresh evidence is required for confirmation. Unknown outcome latches red and is never auto-retried.
- Visible state is white idle, breathing blue working, orange needs attention, red blocked/error requiring human intervention, driven by real events. No fake cursor for accessibility/UIA/AX actions.
- System input, clipboard and risky local workloads are off unless explicitly in the owner’s armed envelope. Toggles remove real authority before the next operation. The model cannot change grants, budgets or safety controls.
- Keep harness, Superpower MCP/host, native helper and separate report platform boundaries. No report/chat code in the helper or MCP.
- Preserve existing unrelated behavior and user changes. Work on one gate/slice at a time.
- Add tests for success, boundary and uncertain/failure paths. Run available formatters/linters/tests. Distinguish mock/fake-provider checks from real Windows/macOS manual checks, and do not claim unfinished gates.

Finish with the handoff report format from section 8: summary, files, contract/gate impact, verification actually run, limitations and next slice. Do not start the next gate unless asked.
```

## 10. Final checklist before calling a slice done

- [ ] The change belongs to one named slice/gate; no opportunist architecture rewrite.
- [ ] Authority is enforced in Rust host/helper, not only in prompts, UI or tests.
- [ ] All new reads/captures/inputs use fresh scoped handles and correct default permissions.
- [ ] Outcome, retry, cancellation and cleanup behavior are explicit and tested.
- [ ] Any visible state is derived from trusted events and matches the white/blue/orange/red contract.
- [ ] Fail-safe toggles affect the next actual operation and cannot be changed by the model.
- [ ] Bounds, error codes, privacy and logging defaults satisfy the brief.
- [ ] Tests and manual checks reported honestly; docs changed where behavior changed.
- [ ] Unrelated user changes, Linux baseline and the report-platform boundary remain intact.
