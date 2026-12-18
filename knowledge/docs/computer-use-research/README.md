# Computer Use Research Bundle

**Purpose:** a self-contained research and implementation-reference bundle for improving a Rust-based personal agent project toward a mature Computer Use product.

**Research snapshot:** 2026-12-18. The reference implementation inspected was the installed **DeepSeek Harness (DSH) 0.3.0-rc.4** on Windows. DSH's Computer Use implementation is **TypeScript on Node.js with a C#/.NET Windows helper**; every Rust-specific recommendation in this bundle is a translation or engineering recommendation, not a claim about DSH's source language.

> **How to read evidence tags used in this bundle**
>
> - **DSH fact** — read from the installed DSH documentation or source at the version above.
> - **Observed** — seen while actually using DSH Computer Use (for example, during a Chrome search-and-download task).
> - **Recommendation** — suggested design for a new or maturing Rust product. Not measured or implemented by DSH.
> - **Unverified** — plausible, but not inspected or benchmarked in this research.

The research was based on the installed packages and their documentation and source. It did not include web benchmarking, load tests, a full macOS-provider audit, or the C# helper's source. See [09-source-notes-and-gaps.md](09-source-notes-and-gaps.md).

## Executive summary

DSH Computer Use is a layered desktop-automation platform, not a single vision model or click function.

```text
LLM or external agent
    -> tool / code-mode / MCP surface
        -> shared host runtime: typed operations, object handles, consent, snapshots, screenshots, cleanup
            -> per-Agent NativeClient: JSONL RPC, deadlines, cancellation, byte limits
                -> platform provider: capabilities, helper supervision, input policy
                    -> long-lived native desktop helper: UI Automation, capture, input, clipboard
                        -> Win32 / UI Automation / Shell APIs
```

The most transferable ideas for a Rust product are architectural invariants, not the specific Node/C# implementation:

1. **Authority lives outside the model.** Host code and the native helper enforce consent, target validity, resource limits, and revocation.
2. **Selection, observation, authorization, and input are separate operations.** An app is not a window; a window is not a snapshot; a snapshot ID is not a durable element reference.
3. **Never report dispatch as proof of effect.** Return a receipt and require fresh observation before dependent input.
4. **Make uncertain outcomes explicit.** After a possible side effect, cancellation or timeout produces `OutcomeUnknown`/invalidated state, not an automatic retry.
5. **Use a long-lived native helper in the interactive user session.** Keep its lifecycle, credentials, and desktop state isolated from the model-facing host.
6. **Every operation and every resource is bounded.** Time, bytes, tree depth, screenshot size, held-button duration, queue wait, and cleanup wait all need explicit limits.
7. **Consent is application-scoped and independently revocable.** System keyboard/mouse access is a separate, higher-risk capability and should be off by default.
8. **Screenshots are sensitive attachments with a coordinate contract.** Resizing, DPI, window movement, and window resizing belong in a host-owned coordinate model.
9. **User disruption is a cost.** Prefer background accessibility and background window messages; restore or focus only when necessary; use the system input queue only with permission.
10. **Prompt/skill guidance is not an enforcement boundary.** Skills and tool descriptions improve behavior, but deterministic policy checks must still block forbidden actions.

## Files in this bundle

| File | What it contains | Best used for |
|---|---|---|
| [README.md](README.md) | Orientation, reading order, shared vocabulary | Loading context first |
| [01-ui-ux-research.md](01-ui-ux-research.md) | Human-facing and model-facing UX of DSH Computer Use, plus usability requirements for a mature Rust product | Permission flows, activity UI, errors, settings, model ergonomics |
| [02-architecture-research.md](02-architecture-research.md) | Detailed DSH architecture, responsibilities, request flows, protocol, lifecycle, concurrency | Architecture reviews and ADRs |
| [03-tech-stack-research.md](03-tech-stack-research.md) | DSH's actual stack and a pragmatic Rust stack comparison | Choosing crates, UI framework, IPC, storage, packaging |
| [04-rust-implementation-blueprint.md](04-rust-implementation-blueprint.md) | Concrete Rust crate layout, types, trait boundary, state machines, helper design, implementation hints | Turning the research into code |
| [05-security-permissions-privacy.md](05-security-permissions-privacy.md) | Threat model, consent model, prompt-injection risks, screenshots/logging privacy, supply chain | Security review and policy design |
| [06-reliability-testing-observability.md](06-reliability-testing-observability.md) | Failure taxonomy, deadlines, cancellation/cleanup, telemetry, test matrix, release gates | Hardening and QA |
| [07-product-roadmap-and-acceptance.md](07-product-roadmap-and-acceptance.md) | Maturity levels, staged roadmap, prioritized tasks, acceptance checklist, risk register | Planning work and defining done |
| [08-agent-playbook.md](08-agent-playbook.md) | Copy-paste prompts and operating rules for a coding AI agent working on the project | Delegating audits and implementation to an AI agent |
| [09-source-notes-and-gaps.md](09-source-notes-and-gaps.md) | Evidence inventory, source paths, observed-behavior notes, what was not verified | Checking claims and refreshing the research |

## Recommended reading order

### For the human owner

1. This README.
2. [01-ui-ux-research.md](01-ui-ux-research.md) for the product experience.
3. [02-architecture-research.md](02-architecture-research.md) for the system shape.
4. [07-product-roadmap-and-acceptance.md](07-product-roadmap-and-acceptance.md) for sequencing.

### For a coding AI agent

1. This README.
2. [08-agent-playbook.md](08-agent-playbook.md) for operating rules and the task prompt.
3. The relevant deep-dive files for the current task.
4. Inspect the actual project before proposing edits; never assume the project already follows DSH's boundaries.

Suggested first prompt is in [08-agent-playbook.md](08-agent-playbook.md). It asks the agent to audit the repository and produce a gap report before writing code.

## Shared vocabulary

| Term | Meaning in this bundle |
|---|---|
| **CUA** | Computer Use. In DSH this is the whole feature: tool surface, host policy/runtime, provider, and native helper. |
| **Host** | The long-running agent application process that owns the model conversation and calls the CUA runtime. |
| **Agent** | One reasoning/acting agent instance with its own session, tool calls, native connection, and handles. |
| **Native helper** | Separate platform-specific process that performs UI Automation, screenshots, and input. DSH ships a C#/.NET Windows helper. |
| **Provider** | DSH package that adapts one platform to the shared CUA API and declares its capabilities. |
| **App / Window handle** | Opaque provider-issued identifier bound to an authorized application or admitted window. Not a raw HWND in the public API. |
| **Snapshot** | Result of one accessibility-tree read. Its element IDs are valid only against that latest snapshot for the owning application handle. |
| **AX / UIA** | Accessibility tree / Windows UI Automation. The structured control tree used for elements, names, patterns, and actions. |
| **Background input** | Input posted to a specific window without bringing it to the foreground or using the system input queue. Works only for some frameworks. |
| **System input** | Real keyboard/mouse input through the desktop input queue. Requires foreground/pointer target checks and explicit permission. |
| **Dispatched** | The OS/provider accepted or queued an action. Evidence that an attempt was made, not proof of the intended result. |
| **Unknown outcome** | An operation may have taken effect but acknowledgement was lost or cancellation was not confirmed. Requires fresh observation; never automatic retry. |
| **PTC** | Program/code tool calling. DSH's `cua_run_code` is a persistent TypeScript REPL exposing a `cua` object. |
| **MCP** | Model Context Protocol. DSH can expose CUA through a stdio MCP adapter. |

## What "mature" means in this bundle

A mature implementation is not merely one that can click accurately.

- It lets a person understand **which app and window** the agent can access.
- It separates **one-time permission**, **session access**, and **persistent rules**, and makes revocation effective.
- It reports **what happened and what is uncertain** without overclaiming success.
- It degrades gracefully on **locked desktops, permission denial, missing image support, stale snapshots, moved windows, and helper failures**.
- It is **bounded and observable**: no operation can run forever, no response can grow forever, and every failure has a code and next action.
- It has a **repeatable release process**: signed helper, verified artifact hash, versioned protocol, compatibility checks, and documented limitations.

See [07-product-roadmap-and-acceptance.md](07-product-roadmap-and-acceptance.md) for measurable gates.

## Scope and assumptions

- Primary target: a Rust-based agent product controlling a Windows desktop.
- The bundle is platform-portable in its concepts, but Windows is the concrete provider discussed because that is what was verified.
- "Browser support" in DSH's base CUA capability is `false`; DSH here is desktop/window automation, not a DOM/DevTools browser tool. A separate browser integration could coexist with a Rust CUA product.
- The bundle does not prescribe a UI framework or rewrite an existing project stack. It gives options and a default recommendation.
- The code snippets are architectural sketches, not drop-in compiled libraries. Validate them in the project and pin current dependency versions at implementation time.

## Workspace hygiene

This bundle is research and planning material. No project code was changed, no packages were installed, and the temporary source-inspection helper used while researching was removed.
