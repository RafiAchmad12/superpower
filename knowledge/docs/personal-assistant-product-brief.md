# Personal AI Assistant: Product Brief and UI/Interaction Contract

**Status:** proposed direction, agreed 2026-12-18

**Scope:** product requirements and interface contract; no implementation is implied by this document.

This brief records the project's revised goal. It is the product-direction companion to the [cross-platform assessment](cross-platform-improvement-plan.md). Where older wording in that assessment treats Superpower as only a desktop-control tool or defers the interface, this brief takes precedence.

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

## 2. Product parts and ownership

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

## 3. Human-visible state model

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

## 4. Trusted events drive the interface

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

## 5. Fail-safe controls and toggleable autonomy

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

## 6. First proof, then breadth

The first end-to-end assistant demo should be deliberately narrow but real:

1. The harness takes one owner-requested task and arms a small envelope.
2. A native capability performs actual work—for example, a laptop health check or one bounded application action.
3. Real executor events drive white → blue → verified completion/white, with orange and red demonstrated by controlled failure cases, not just mocked colour changes.
4. The owner can toggle a capability off and see the next operation refused before it happens; pause and stop visibly work.
5. The harness passes the verified result and local artifact to the separate report platform or a stub handoff. Superpower MCP never contains chat-specific code.

Only after that should the assistant broaden to scheduled Node/WSL jobs, news research, document creation and additional applications. Every new capability must be a reusable family operation, not a one-off recipe that makes the architecture less general.

The implementation gates and current-code gap analysis are in the [cross-platform assessment](cross-platform-improvement-plan.md). Windows is the first native provider. Once macOS passes the same daily-use gates on the owner's Mac, the Windows provider can be moved to an optional legacy build and eventually removed without taking the assistant harness, report platform or reusable host contract with it.
