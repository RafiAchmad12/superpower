# AI Coding Agent Playbook

**Purpose:** hand this bundle to a coding AI agent so it can improve an existing Rust Computer Use project without turning the work into an unbounded rewrite.

Replace `{{PROJECT_ROOT}}` and any project-specific names before use. The prompts are intentionally strict about inspecting the repository first, making small verified changes, and preserving existing behavior.

## 1. Rules for the coding agent

Copy these into the agent's persistent instructions for this task:

1. **Read the repository before proposing code.** Identify languages, crates, process boundaries, UI framework, storage, tests, and existing CUA/native tools. Do not assume it is empty or identical to DSH.
2. **Treat this research bundle as a reference, not a specification to copy verbatim.** DSH is TypeScript + C#/.NET; the target is the user's Rust project. DSH facts and Rust recommendations are labeled in the bundle.
3. **Do not attempt a big-bang rewrite** unless the project has no working Computer Use code at all. Prefer a thin adapter/boundary in front of existing tools.
4. **Preserve user changes and unrelated behavior.** Do not delete features or change UX outside the scoped task without documenting why.
5. **No authority in the model or frontend.** Any permission, target validation, timeout, or cancellation rule must be enforced in Rust host/helper code, not only in prompts or UI.
6. **Make changes in small vertical increments.** Each increment has a testable outcome, tests, and updated docs.
7. **Run formatting, clippy, unit tests, and relevant integration tests after edits.** If Windows desktop integration cannot run in the environment, say exactly what was not verified.
8. **Never claim a Computer Use action succeeded just because a function returned `Ok` or `dispatched=true`.** Distinguish dispatch from verified effect; unknown outcome must not auto-retry.
9. **Do not introduce unbounded operations**: timeouts, byte/frame limits, AX node/depth limits, screenshot caps, queue bounds, cleanup grace, and held-input bounds are required for new/modified operations.
10. **Do not log raw screenshots, typed text, clipboard, tokens, or credentials by default.**
11. **Use stable machine-readable error codes plus actionable human/model messages.**
12. **Stop before large architectural decisions** only if the existing repo makes the decision ambiguous; otherwise choose the smallest option consistent with this bundle, record an ADR, and continue.

## 2. First-run prompt: audit and plan (no edits)

Copy this as the first task:

```text
You are a senior Rust systems engineer and Computer Use architecture reviewer working on my personal project at {{PROJECT_ROOT}}.

Context:
- My project is Rust-based. The files under ./computer-use-research are a research bundle based on DeepSeek Harness 0.3.0-rc.4. Read README.md, 08-agent-playbook.md, 02-architecture-research.md, 04-rust-implementation-blueprint.md, 05-security-permissions-privacy.md, and 06-reliability-testing-observability.md before judging the code.
- Research findings and recommendations are labeled. Do not assume we should copy DSH's Node/Cordis/.NET stack. We want the best Rust implementation for this existing project.

Task A - repository audit (READ ONLY):
1. Map the repository: crates/modules, binaries, process boundaries, tokio usage, existing tools, OS/Windows integration, UI/frontend, storage, config, tests.
2. Trace one existing Computer Use-ish flow end-to-end from model/tool call to OS effect and back. List exact file paths and functions.
3. Score the project against these 10 invariants:
   - host-side app permission enforced before native call
   - session vs persistent grant and revocation
   - separate system-input gate, off by default
   - opaque app/window handles and per-Agent ownership
   - AX snapshot generation/stale-ID invalidation
   - screenshot coordinate/DPI mapping and limits
   - one/ bounded in-flight operations and deadlines
   - cancellation/cleanup ack and unknown-outcome semantics
   - helper process isolation/lifecycle/hash/signature
   - structured events/logging/UI state without sensitive content
   Use score 0 (missing), 1 (ad hoc), 2 (partial), 3 (solid). Give file evidence for each.
4. Identify the top 5 safety/reliability risks, top 3 UX gaps, and top 3 opportunities (with impact/effort).
5. Propose an incremental plan for the next 3 vertical slices. Each slice must be small, preserve current behavior, include tests, and state which files/modules it touches.
6. State what you could not verify (e.g. Windows-only integration not runnable here).

Output format:
- Repository map
- Current architecture diagram (ASCII)
- Trace of one real call path
- Invariant scorecard table (score, evidence, gap)
- Top risks/gaps
- Proposed 3-slice plan with acceptance criteria and test commands
- Open questions/uncertainties

Do not modify files yet.
```

The human should review this gap report before letting the agent implement. If the report is shallow or has no file evidence, ask it to redo the audit with exact paths/lines.

## 3. Second prompt: implement one vertical slice

```text
Implement only Slice {{N}} from the audit plan: {{SLICE_SUMMARY}}.

Before editing:
- Re-read the relevant repo files.
- State the intended files and any API/protocol compatibility concerns in 5–10 lines.
- If a decision would materially change process boundaries, persistence schema, or public tool API, write a short ADR under docs/adr/ first.

Implementation rules:
- Preserve existing unrelated behavior; no broad refactor beyond what this slice needs.
- Put all authorization/target/timeout/cancellation enforcement in the Rust host/helper, not only in prompts or the frontend.
- Use typed IDs/DTOs and stable error codes. Avoid `unwrap`/`expect` on user, pipe, or OS input.
- Bound every new queue, buffer, timeout, tree read, and media operation.
- Do not treat dispatched as success; for mutating calls expose before-dispatch vs possible-effect/unknown semantics.
- Add tests for success, boundary/limit, and at least one failure/uncertain path.
- Update docs that describe the behavior or known limitation.

After editing:
1. Run formatting/lint/build/unit tests and the relevant integration tests.
2. Report the final diff summary with exact file paths and line references where helpful.
3. Report tests actually run and their results; clearly separate not-run/blocked tests.
4. Explain any known limitation or unrelated failure encountered.
5. Do not proceed to the next slice unless asked.
```

Suggested slices if the agent needs direction:

- **Slice 1:** typed `Operation`/error/capability model + host executor boundary in front of existing native calls.
- **Slice 2:** app handle + session consent + per-Agent connection + stale snapshot IDs.
- **Slice 3:** separate helper IPC + deadline/cancel/cleanup with fake backend; then add Windows observation/input.
- **Slice 4:** persistent permissions SQLite + revoke/generations + settings UI.
- **Slice 5:** system input quiet-gap/foreground validation + activity events + error UX.
- **Slice 6:** screenshot pipeline bounds/DPI + artifact retention.
- **Slice 7:** signing/hash manifest/protocol compatibility + soak/fault tests.

## 4. UX review prompt

```text
Review the current Computer Use UI and model-facing API against ./computer-use-research/01-ui-ux-research.md.

Inspect real UI components/routes and tool descriptions. Produce a table with columns:
Area | Current behavior (file evidence) | Expected mature behavior | Severity (P0-P3) | Minimal fix.

Cover at least:
- app consent card: target app, scope, risk disclosure, persistent checkbox, expiry/denial copy
- session vs persistent permissions, Ask again/revoke
- system-input toggle off by default and status when policy read-only
- settings/permission status: checking/allowed/denied/unknown/error, not static guesses
- activity rows: target/action/time, Sent vs Confirmed vs Needs check, failure code/guidance
- locked desktop/helper failure/no image support recovery
- first-use onboarding and how to stop
- model guidance: capabilities first, least disruption, re-observe after dispatch/errors
- keyboard/screen-reader/high-DPI/reduced-motion basics for the UI

Do not only give abstract advice. Point to actual component names/routes/strings in this repo, then implement the P0/P1 visual fixes in a separate requested task.
```

## 5. Security review prompt

```text
Perform a defensive security review of the Rust Computer Use implementation using ./computer-use-research/05-security-permissions-privacy.md as the threat model checklist.

Look for:
- native app/window operations reachable without host authorization or on stale/revoked handles
- persistent consent without explicit remember choice; deny/timeout incorrectly persisted
- system input reachable by default or bypassable through background/other method wrappers
- missing foreground/target revalidation after waits or before dispatch
- named pipe exposed to other users/remote clients; missing helper hash/protocol/instance verification
- oversized frames/allocations before limits; panics from malformed local input
- screenshots/typed text/clipboard in logs/events or insecure temp paths
- auto-retry after timeout/cancel/unacknowledged dispatch
- prompt-injection path where model or screen text can grant itself permission or trigger unconfirmed high-impact actions

For each finding provide: severity, attack preconditions, exact file/line, impact, minimal remediation, and a test to prove the fix. Separate "confirmed" from "needs runtime verification". Do not modify files in the review-only pass.
```

## 6. Reliability audit prompt

```text
Audit the Rust Computer Use implementation against ./computer-use-research/06-reliability-testing-observability.md.

For every tool/native operation list:
- timeout budget and start point of deadline
- max request/response/tree/screenshot bounds
- cancellation behavior before dispatch and after possible dispatch
- cleanup behavior for held keys/buttons/resources
- result classification (refused / dispatched / unknown)
- structured logging fields and whether any sensitive data leaks

Then inspect tests for fake-backend and real Windows coverage. Identify the highest-risk untested races/state transitions and write a prioritized list of tests with exact commands to add/run. If asked to implement, add only the top 3 highest-value tests first and show they fail before the fix when feasible.
```

## 7. Architecture refactor prompt for existing direct-call tools

Use this if the project already has working tools that call Win32/UIA directly:

```text
We have existing Computer Use tools, but they call native operations too directly. Do not rewrite the native wrappers yet.

Goal: introduce a thin host execution boundary in front of existing tools so every model-facing app/window call passes through one place. The boundary must own:
- argument validation and typed Operation/Error mapping
- per-Agent connection/state and app handle -> native target mapping
- permission hook (start with a clearly marked session-in-memory allowlist if persistent storage is not yet available)
- AX snapshot generations and stale-ID checks
- timeout/cancellation wrapping around existing native calls
- operation events for activity UI/logging

Keep existing native functions behind a small backend trait/adapter. Do not change UI behavior except where needed to continue working. Add tests with a fake backend proving old element IDs fail after a new read, unauthorized app calls never reach backend, and cancelled-before-dispatch calls never reach backend. List any existing direct calls that still bypass the boundary as follow-up tasks.
```

## 8. Agent output format for implementation reports

Require the coding agent to end each task with:

```markdown
## Summary
- What changed and why (2–5 bullets)

## Files changed
- path — what changed

## Architecture / contract impact
- New/changed types, protocol fields, state transitions, migrations; or "none"

## Verification
- Command — result
- Manual Windows checks — result or not run with reason

## Known limitations / follow-ups
- Concrete items with priority
```

## 9. Guardrails against common AI-agent failure modes

| Failure mode | Instruction to enforce |
|---|---|
| Rewriting everything into a giant framework | "Preserve existing architecture unless an ADR explicitly replaces it; make the smallest vertical change." |
| Adding policy only to prompts | "Every protected action must be unreachable in Rust without passing the host check; add a negative test." |
| Implementing lots of methods before lifecycle | "No new mutating method counts as done until timeout, cancel, and error classification tests exist." |
| Guessing Windows APIs | "Verify signatures/features against crate docs and compile; if not runnable on Windows, flag untested code." |
| Overfitting DSH internals | "Use DSH for invariants and patterns, not for Node/Cordis/C# details or branding." |
| Saying tests passed when skipped | "Report exact commands/results; explicitly list not-run Windows-only tests." |
| Silently swallowing errors | "Map errors to stable codes; log diagnostics without sensitive content; surface cleanup failures separately." |
| Huge final diff with no rollback | "Small slices, typed interfaces, feature flags where needed, update docs alongside." |

## 10. Quick assignment cheat-sheet

| If project is... | Start with... |
|---|---|
| Just an idea/no CUA code | [04-rust-implementation-blueprint.md](04-rust-implementation-blueprint.md) Increment A fake backend, then helper IPC |
| Working demo with direct OS calls | Architecture refactor prompt above; add host boundary + session permissions + stale snapshots |
| Working alpha with session consent | Phase 2 policy store + cancellation/cleanup + settings/activity UX |
| Already robust Windows backend | Focus on UX polish, telemetry/redaction, signing/update, fuzz/soak, optional diff/preview/MCP |
| Wants macOS/Linux | Do not port macOS from this bundle; only Windows provider was researched. Extract platform trait and research each OS separately |
| Wants code-mode quickly | Finish direct-tool lifecycle/hardening first; code-mode multiplies cancellation/sandbox/cleanup complexity |

## 11. Minimal context pack for an AI agent with limited memory

If your coding agent cannot load the whole bundle, give it this 12-line compact version plus the relevant deep-dive for the task:

```text
We are improving a Rust Computer Use project toward a mature desktop automation product.
Reference: ./computer-use-research (DSH 0.3.0-rc.4 research). DSH facts and Rust recommendations are labeled.
Invariants: host enforces app consent + system-input policy; model/screen/frontend are untrusted.
Objects: AppHandle -> WindowId -> SnapshotId -> ElementId; new AX read invalidates old IDs; resize invalidates old coordinates.
Input: background-first; explicit system input off by default; quiet-gap/foreground checks; track held inputs.
Reliability: one in-flight op per Agent; deadlines and byte/AX/screenshot bounds; cancel with cleanup ack; unacked after possible effect = UnknownOutcome; never auto-retry.
Security: current-user local pipe; helper hash/protocol/instance verification; signed artifacts; no raw screenshots/typed secrets in logs.
UX: clear consent with risk disclosure and explicit remember choice; permission center with revoke; activity rows Sent/Confirmed/Needs check; recoverable error text.
Rust stack default: Tokio host, serde/schemars types, SQLite policy, separate Rust helper using windows crate/UIA, Tauri2+TS UI if no existing UI.
Process: inspect repo first, produce evidence-based gap report, then implement one small tested vertical slice. Do not rewrite or add policy only in prompts.
Full detail: README.md, 02-architecture-research.md, 04-rust-implementation-blueprint.md, 05-security-permissions-privacy.md, 06-reliability-testing-observability.md, 07-product-roadmap-and-acceptance.md.
```
