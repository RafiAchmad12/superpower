# Personal AI Assistant: Product Brief and UI/Interaction Contract

**Status:** proposed direction, agreed 2026-12-18

**Scope:** product requirements and interface contract; no implementation is implied by this document.

This brief records the project's revised goal. It is the product-direction companion to the [cross-platform assessment](cross-platform-improvement-plan.md). Where older wording in that assessment treats Superpower as only a desktop-control tool or defers the interface, this brief takes precedence.

**Normative language:** MUST, MUST NOT, REQUIRED, SHOULD, and MAY are used as requirements. Requirement IDs in the specification sheet are the vocabulary used by the [AI agent build guide](personal-assistant-build-guide.md). The [assessment](cross-platform-improvement-plan.md) records the current-code gaps and gate order.

## 1. What we are building

**A personal AI agent assistant for the owner's own laptops, able to do real work through the same interfaces a person uses.** The owner can delegate a task and leave; the assistant keeps working within a pre-approved scope, reports useful results, and visibly shows when it is working, waiting, or blocked.

It is not a product for everyone. It does not need multi-tenant accounts, a plugin marketplace, fleet operations, a commercial onboarding funnel, or parity with every feature of another agent product. It also is not limited to cron jobs, Node.js, browser research, or health checks. Those are early examples of a general capability set that can grow to other local and online work.

The target is **general personal computing assistance**. The assistant harness understands a requested outcome and composes the right capabilities; it must not hard-code a separate program for every example workflow.

### The first intended tasks

- Manage or check a local Node server, a WSL job, a future native service, and the tests around them.
- Inspect laptop health and report a concise, useful summary.
- Research current topics through available information tools, save a document, and hand a report to the owner.
- Operate a desktop application when a native API or direct system capability is not available.

These tasks share one pattern: **understand a goal → use the least invasive capable mechanism → verify the result → report through the separate interface**.

## 2. Specification sheet and guardrails

This sheet defines what the product is. A build that lacks any `MUST` item is not ready to be called the personal assistant described here.

| ID | Requirement | Acceptance evidence |
|---|---|---|
| **PR-01** | The product is a personal assistant for the owner's own laptop(s), not a multi-user or commercial platform. | No account, billing, tenant or marketplace work is needed to pass the first gates. |
| **PR-02** | The assistant MUST be general: the harness composes reusable capability families rather than a separate hard-coded program for Node, cron, health checks or news. | At least two different capability families complete through the same harness and contract; adding an example workflow requires no new bespoke branch in the MCP server. |
| **PR-03** | The harness, Superpower MCP host, native helper and separate report platform MUST keep their ownership boundaries in section 3. | Report delivery/accounts are not implemented inside the MCP helper; frontend does not enforce native authority. |
| **PR-04** | Use the least invasive capable route: a typed local capability or direct API before CUA; UIA/AX semantics before pixel input; system input last. | A health/job operation works without opening a terminal UI; accessible controls are used without moving the cursor. |
| **PR-05** | Within an explicitly pre-armed envelope, a delegated task can continue while the owner is away and hand a verified result/artifact to the separate report platform. | One real delegated task completes and produces a durable report without per-step prompts; failure/delivery uncertainty is visible. |
| **UX-01** | The human-visible task state MUST be white idle/waiting, slow-breathing blue working, orange needs-attention, or red blocked/error requiring intervention, as defined in section 4. | Literal labels, icons and all four states can be observed; state comes from trusted events. |
| **UX-02** | Completion MUST NOT be shown as green or as a bare dispatched acknowledgement. A verified completion returns the indicator to white and leaves a durable completion record/report. | A dispatched-but-unverified action shows “Needs check”; an unknown outcome stops red; no green state exists. |
| **UX-03** | Target borders, cursor feedback and operation labels MUST reflect actual trusted executor/workflow state. Do not fake a cursor for UIA/AX work or claim work is happening when no task is active. | Compare events with rendered UI on real operations; accessibility actions show an element cue rather than a moving system pointer. |
| **UX-04** | The overlay is click-through, non-focusing, absent from captures/accessibility trees used by the agent, follows real target geometry, and its failure never changes authority or safety enforcement. | Overlay present and absent during a capture yields the same image/coordinates; overlay failure falls back to ordinary status UI with control unchanged. |
| **UX-05** | State MUST be conveyed by label and icon as well as colour; motion is optional under reduced-motion preferences; events/UI do not expose typed secrets or full sensitive content. | Reduced-motion/accessibility check passes; a secret text sample never appears in status/events. |
| **FS-01** | After harness start/restart, automation MUST be disarmed until the owner starts a task or a pre-armed schedule becomes due. Every task has a bounded autonomy envelope. | Restart shows idle and refuses unattended work until armed; an out-of-envelope app/action/budget stops for attention. |
| **FS-02** | Master and per-capability toggles MUST remove real authority in the host/executor before the next native or local operation. The model MUST NOT change its envelope, permissions or safety controls. | Turning off system input, clipboard, desktop access or a local workload makes the next call refuse before dispatch; no model tool edits toggles. |
| **FS-03** | Pause, stop, inspect/reset and an always-available local emergency control MUST exist and behave as specified in section 6. Stop affects work owned by the task, not unrelated user services. | Pause prevents new dispatch; stop cancels/invalidates owned work; red requires explicit inspection/reset; unrelated jobs stay running. |
| **FS-04** | A timeout/cancel after possible effect, helper crash during mutation, or unconfirmed cleanup MUST latch as unknown/needs-human; never auto-retry a possibly applied action. | Fault-injection tests show no replay, red state, invalidated handles and a clear human next action. |
| **SC-01** | Every application read, capture and input MUST require a human-owned application authorization. An OS permission, portal token or app allowlist for a different purpose is not a grant. | Unlisted apps cannot be selected, observed, captured or controlled; negative tests inspect the provider boundary. |
| **SC-02** | App/window/element/screenshot references MUST be opaque, scoped and freshness-checked. A new observation invalidates old elements; moved/resized windows invalidate coordinates; revoked/stale handles fail closed. | Old element after re-read fails `STALE_SNAPSHOT`; old screenshot coordinates after move/size fail without native input. |
| **SC-03** | Mutating results MUST distinguish `RefusedBeforeDispatch`, `Dispatched`, and `UnknownOutcome`; `Confirmed` is a separate fresh observation. No automatic retry after a possible effect. | Fake-provider and real-operation tests prove batch and transport do not repeat a post-effect failure. |
| **SC-04** | Every operation and queue MUST be bounded: deadlines covering queue+native work, frame/request/response/tree/screenshot/clipboard/input limits, cancellation, cleanup acknowledgement and bounded batch wall time. | Oversized/malformed/slow/hung cases fail with stable codes, no unbounded allocation and no orphaned task. |
| **SC-05** | On new providers system mouse/keyboard is off until explicitly enabled; clipboard access is off by default; free cross-call held input is absent until cleanup ownership is credible. | New-provider default refuses system input/clipboard; typing does not silently overwrite/restore the clipboard without explicit authorization. |
| **SC-06** | Native work runs in a separate current-user, non-elevated helper over local-only bounded IPC. Protocol version/helper identity are checked; the helper never decides product-level grants. | Missing/mismatched helper refuses clearly; no network listener; helper kill invalidates handles and no late reply is accepted. |
| **SC-07** | Logs/events/audit MUST be metadata-only by default: no screenshots, full typed text, clipboard content, full AX tree or credentials. Opt-in diagnostics are redacted and bounded. | Sample-secret scans and log inspection find no secret content; retention/cleanup is documented. |
| **PL-01** | Windows is the first native provider. WSL jobs/schedules are handled by the harness/job runner, not by typing into a terminal via CUA. macOS comes next behind the same host/event contract. | Windows slice passes its gate before macOS is required; WSL job is checked through the job runner while only chat/app use needs CUA. |
| **PL-02** | Move the Windows provider to optional legacy only after macOS passes the daily-use gate on the owner's real Mac. Do not move the harness, report boundary or shared host contract to legacy with it. | A macOS real task passes all state/fail-safe/authority gates; default macOS build no longer requires the Windows provider. |
| **QA-01** | Deterministic fake-provider tests MUST cover the authority, snapshot, outcome, cancellation, bounds and UI-state invariants on every applicable target. Real Windows/macOS acceptance and manual checks are reported separately. | Tests named in the build guide pass; reports say exactly what was run and what remains manual/not run. |

### Guardrails

**The implementing agent MUST:**

- treat this brief, the [build guide](personal-assistant-build-guide.md), and the [assessment](cross-platform-improvement-plan.md) as the source of truth, in that order after the owner's current instruction;
- preserve the existing Linux/background capabilities while introducing the shared contract, rather than starting with a parallel rewrite;
- derive visible state from actual executor/workflow events and make every authority check enforceable in Rust host/helper code;
- choose the least invasive capable mechanism and verify work through fresh evidence;
- keep each implementation change inside the current phase gate, with tests and honest reporting.

**The implementing agent MUST NOT:**

- broaden the product into a commercial service, multi-tenant fleet product, universal computer-use clone, code-mode platform or plugin marketplace;
- let a model grant access, change an autonomy envelope, disable safety controls, dismiss orange/red, or define its own “success”;
- display fake work, fake pointer travel, a fabricated target, or green completion for a dispatched-but-unverified action;
- silently retry an action that may have taken effect, infer app consent from an OS grant, or bypass the host executor from a batch/tool/harness shortcut;
- place report delivery, chat accounts, destination credentials or task planning inside the native helper;
- implement all example workflows as special cases instead of general capability families;
- claim a gate passed using mocked events alone, skipped tests, or only one platform's compile as evidence for another.

## 3. Product parts and ownership

The assistant is a composition, not one monolithic MCP process:

```text
Dedicated assistant harness and human interface
  tasks, planning, schedules, workflow state, report format
  state surfaces, target border, cursor indicator, pause/stop/reset
  fail-safe controls and autonomy policy
        │
        ├── ordinary agent capabilities where they are better suited:
        │     web search/fetch, filesystem/document tools, shell or a WSL job runner
        │
        ├── Superpower MCP: typed desktop operations and results
        │     Rust CUA host/executor: authorization, snapshots, outcomes, budgets, events
        │     native helper: Windows UIA/Win32 now; macOS AX/ScreenCaptureKit/CGEvent later
        │
        └── separate report platform and its dedicated harness integration
              delivery, destination accounts, formatting service, retention
```

| Part | Owns | Must not own |
|---|---|---|
| Dedicated assistant harness | Task intent, workflow orchestration, schedule, visible state, fail-safe controls, report handoff | Native UIA/AX policy, raw OS calls scattered through its UI, delivery credentials embedded in Superpower |
| Superpower MCP host | Application grants for desktop access, object/snapshot validity, operation limits, native routing, trusted operation events | Chat delivery, destination accounts, general agent planning, whether the user has approved an unrelated report platform |
| Native helper | Target validation, UI Automation/AX, bounded window work, dispatch and cleanup acknowledgement | Product-level app permission, task scheduling, report formatting, visual status authority |
| Separate report platform | Delivery, destination/channel configuration, report archive, delivery retry rules | Desktop UI control, deciding whether a desktop action is safe |

The **overall product** becomes a general assistant when the harness can compose these capability families. A desktop-only MCP or a Linux automation server is not yet that assistant by itself.

### Capability families, not hard-coded workflows

| Family | What the assistant may need to do | Preferred route |
|---|---|---|
| System health | CPU, memory, disk, battery/thermal, network, port and service checks, recent failures | Native structured system APIs or a typed local diagnostics capability |
| Local workloads | Start/check/stop an owned process or service; configure a one-off or scheduled test; read logs and health endpoints | Job/process runner with explicit ownership, idempotency and a schedule. WSL today for the owner's Node/cron workloads; native scheduling on macOS later |
| Files and documents | Create, update, organize and verify reports, notes, scripts and other artifacts | Filesystem and document tools; CUA only for an app with no suitable direct interface |
| Information | Research, compare sources, gather current facts, monitor a topic | Web search/fetch/APIs first; a logged-in desktop browser through CUA only when necessary |
| Desktop applications | Use an app's visible controls and content where no direct capability exists | UIA/AX semantic actions first; window screenshots/OCR and explicit system input as fallback |
| Report handoff | Give the separate report platform a structured result, artifacts and an explicit delivery request | Dedicated harness ↔ report-platform integration. Superpower MCP does not embed chat-provider code |

This is deliberately broader than “cron jobs and Node.js”. Node, WSL jobs, browser research and health checks are acceptance examples for the generic capability families—not the limits of the product.

## 4. Human-visible state model

The interface must make the real task state obvious without turning the screen into a dashboard. The primary persistent indicator is a compact assistant status surface. A target-window border can appear when a desktop target is active; it is not drawn around arbitrary windows while idle.

These four states are a **product contract**, not a color theme:

| State | Color and motion | Meaning | Automation and input behaviour | Leaves state when |
|---|---|---|---|---|
| **Idle / waiting** | **White**, steady; no breathing | Ready for a command; no task is active. A recently verified completion can remain in history as “Completed” while the indicator returns to white | No queued or in-flight mutating work. No target border | Owner starts a task, or a pre-armed scheduled task begins → blue |
| **Working** | **Blue**, slow breathing pulse | A task is active, including local thinking, tool calls, queued work and a running operation | Work proceeds only inside the active autonomy envelope. The breathing target border follows the actual current app/window when desktop work is involved | Fresh verification completes → white with a completion record; user action is needed → orange; hard block/error/unknown outcome → red |
| **Needs attention** | **Orange**, gentle pulse or static if motion is reduced | Progress is paused because a person must decide, supply input, or check an ambiguous result | No new mutating operation is dispatched while waiting. Examples: ambiguous target, login/CAPTCHA, confirmation, a dispatched result that is not yet confirmed | User resolves and explicitly resumes → blue; cannot continue → red; cancels → white |
| **Blocked / error** | **Red**, steady or subtle pulse; always paired with a plain-language reason | Automation cannot safely continue and needs human intervention | Stop new work, cancel queued mutation, invalidate affected handles, and never auto-retry a possibly applied action | Human inspects and explicitly resets/restarts. A new permission decision starts a new task from white |

**Completion is not green and is not a continuous fifth state.** A verified completion returns the home indicator to idle white while leaving a durable completion record and report. “Dispatched” alone is not shown as completed: if an action may have had an effect but the result is not confirmed, the task becomes orange “Needs check”; if the outcome is genuinely unknown, it becomes red and stops for human inspection.

Colour is never the only signal. Every state also has an icon and text label, and state changes are announced through accessible status text. A reduce-motion preference removes breathing/pulsing without removing the blue/orange/red meaning. The white idle state is not a claim that every permission is granted—only that no task is active.

### What the visual layer may show

- **Target border:** a slow breathing border in the task's current state colour around the exact window reported by the trusted executor. It follows real window geometry and disappears or changes state when the task leaves that target. It must never cover or alter the target's content.
- **System cursor:** show the real cursor moving only when the system pointer/keyboard route is actually used and the auxiliary cursor is needed for visibility. It follows actual input geometry, not an invented animation.
- **Accessibility action cue:** for a UIA/AX action that invokes a control without moving the pointer, show a brief semantic highlight on the affected element or window and a label such as “Activated control”. Do **not** draw a fake cursor travelling to an AX action that did not happen through system input.
- **Task status text:** a short action label (`Reading window`, `Running health check`, `Researching`, `Waiting for you`, `Needs check`, `Stopped`). No model-authored status is treated as fact; labels come from executor events and harness workflow state.

The blue breathing border means **“the assistant is doing actual work here”**, not “success is coming”. Orange and red must be as visually clear as blue.

### Overlay constraints

- The overlay is a harness feature, not code injected into the target application. It uses a click-through, non-focusing, always-on-top surface on the active display.
- It must remain absent from desktop captures and accessibility trees used by the agent; screenshots and click coordinates must never see the assistant's own overlay.
- It must not prevent the user from clicking or typing and must not steal focus. If a full-screen exclusive app prevents an overlay, the harness's status surface still communicates state.
- An overlay failure must not change authorization or stop safe control logic. The assistant continues and reports state through the fallback UI/history.
- The overlay can show permitted metadata only—task/action label, app/window display name, state, elapsed time, short error summary. It does not display typed secrets, full clipboard content, full accessibility text, or screenshot previews by default.
- No magic motion is required to make state legible: colour + label + icon + state transition provide the meaning; motion is optional polish.

## 5. Trusted events drive the interface

The visible state is produced by the **host/executor**, not by model self-report, screenshots of the UI, or an animation API controlled by the model. The harness subscribes to a local operation stream (alongside ordinary MCP tool results) with information such as:

```text
task_id, operation_id, sequence, timestamp
task_state: idle | working | needs_attention | blocked
display_label, target app/window display name and native bounds
operation kind, route: accessibility | system_input | local_capability
operation status: queued | started | dispatched | verifying | verified
                  | needs_check | refused | unknown | failed
optional redacted error summary and next human action
```

The exact transport can be a harness-owned local side channel rather than changing standard MCP semantics. The contract is more important than the transport: **sequence-numbered, authoritative, bounded, local-only, and secret-free**.

State is derived from actual lifecycle, not one tool return value. For example, a task stays blue while it is still working after an action is dispatched; a successful fresh observation can move it toward a verified completion, while an unconfirmed effect moves it to orange. The visual layer never turns a dispatch into a green success. A helper crash with a possibly effective action makes the task red and invalidates old handles.

## 6. Fail-safe controls and toggleable autonomy

The interface should include real controls, not just status colours. The guiding rule is **safe by default, explicitly armed by the owner, always interruptible, and never re-armed by the model**.

### Arming and scope

- After harness start or restart the assistant is **idle and disarmed** until the owner starts a task or a pre-armed schedule is due. The UI states exactly what is armed and until when.
- Starting a task creates an **autonomy envelope**: task description, allowed capability families, allowed apps/destinations/paths, maximum wall time and action count, optional schedule, and report handoff. Work outside that envelope stops for attention.
- An unattended scheduled task is armed in advance by the owner. The harness turns it on at the due time; it does not inherit an unrelated interactive task's scope.
- The model may request a capability. It cannot toggle safety controls, change its own budget, add an allowed app/destination, or dismiss orange/red states. Those actions require the owner's harness UI or a human-owned local configuration.

### Toggles and fail-safe actions

These controls apply to real authority in the host—not just to whether the UI draws a button:

| Control | Default | Effect when off / activated |
|---|---|---|
| Master “Allow local automation” for the current envelope | Off until explicitly armed | No new mutating native or local-workload operation dispatches; queued actions are cancelled or held. Observation-only tasks can have their own read-only envelope |
| Desktop observation | Only for selected authorized apps | No tree read, window capture, OCR or accessibility action on other apps |
| Semantic actions (UIA/AX) | Allowed only inside the active app/task envelope | Control invocation and value writes stop before the next native call |
| System mouse and keyboard | **Off** on the new providers unless explicitly enabled | No synthetic desktop events; AX-only work may continue where supported |
| Clipboard read / write / paste | **Off** by default | No clipboard access, mutation or disguised paste-as-typing |
| Local workloads, services and schedules | Off until included in the envelope | No process/service start, stop, schedule change or test execution outside the selected scope |
| Filesystem/document writes | Only under selected output locations | Report/research content becomes draft-only; no writes outside approved locations |
| Report delivery | Separate harness/platform setting, off by default | The assistant produces a local result/report draft; it does not deliver or retry through the report platform |

Also always present while relevant:

- **Pause:** stops dispatching new work, holds/cancels queued actions and shows orange until the user resumes. Wait/observation is not a side effect and may be ignored when safe, but the state remains explicit.
- **Stop:** cancels the current task and its queued operations, invalidates handles, and asks the helper to release resources it owns. It must not terminate unrelated user processes or schedules that were not created/owned by this task.
- **Inspect / Reset:** the only way out of red. It names what may have happened, what was not confirmed, and what the user should inspect. Resuming a red task never silently retries the uncertain action.
- **Local emergency control:** an always-available pause/stop control (and, if practical, a local hotkey) that does not depend on the model, network, or report platform. It should remain reachable if the overlay is hidden or the agent is not responsive.
- **Uncertain-outcome latch:** a timeout/cancel after possible dispatch, a helper crash during mutation, or an unconfirmed cleanup cannot be “retried until it works”. It becomes a visible red/needs-check state until a human decides.

Controls can be arranged as a small set of grouped switches and one prominent pause/stop control; the list above defines authority, not necessarily nine visible checkboxes. A toggle turning off must be observed by the executor before the next native/local call, not only update local UI state. If a control cannot be enforced (for example, helper connection lost), the state must be red rather than showing a reassuring toggle.

### Preemption and failure posture

- A local human action that conflicts with an active plan pauses or stops agent dispatch. The assistant does not race the owner for the pointer or keyboard.
- A helper crash, permission revocation, stale target, policy denial or anomalous state halts new actions. If an action may already have applied, the task records unknown outcome and remains visibly blocked.
- The failure UI explains what happened in plain language, what the assistant will not do automatically, and what the user can do next.
- Removing or hiding the visual overlay must never weaken enforcement; hiding is a display preference only.
- Fail-safe controls cover the harness's own work. A user-scheduled background job may continue after the interactive agent stops if it is explicitly owned/persisted as a schedule; the report clearly says so rather than pretending “Stop” reversed a server launch.

## 7. First proof, then breadth

The first end-to-end assistant demo should be deliberately narrow but real:

1. The harness takes one owner-requested task and arms a small envelope.
2. A native capability performs actual work—for example, a laptop health check or one bounded application action.
3. Real executor events drive white → blue → verified completion/white, with orange and red demonstrated by controlled failure cases, not just mocked colour changes.
4. The owner can toggle a capability off and see the next operation refused before it happens; pause and stop visibly work.
5. The harness passes the verified result and local artifact to the separate report platform or a stub handoff. Superpower MCP never contains chat-specific code.

Only after that should the assistant broaden to scheduled Node/WSL jobs, news research, document creation and additional applications. Every new capability must be a reusable family operation, not a one-off recipe that makes the architecture less general.

The implementation gates and current-code gap analysis are in the [cross-platform assessment](cross-platform-improvement-plan.md). Windows is the first native provider. Once macOS passes the same daily-use gates on the owner's Mac, the Windows provider can be moved to an optional legacy build and eventually removed without taking the assistant harness, report platform or reusable host contract with it.
