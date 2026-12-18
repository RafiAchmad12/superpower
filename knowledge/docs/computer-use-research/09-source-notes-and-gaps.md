# Source Notes, Evidence, and Research Gaps

## 1. Scope and method

- **Date of research:** 2026-12-18 (Asia/Jakarta runtime clock).
- **Reference installation:** DeepSeek Harness Desktop profile on Windows, DSH **0.3.0-rc.4**. Running version verified via the Host `Runtime.getVersion` inspection API and `@deepseek-ai/dsh/package.json`.
- **Method:** read-only inspection of installed package manifests, README documentation, and selected TypeScript source under the Desktop `app.asar`; plus ordinary observed behavior while using DSH Computer Use for a quick task. No product code or DSH configuration was changed. A temporary Node helper used to list ASAR contents was deleted.
- **No external web research** was required or performed for this bundle. Rust crate names/versions and Windows API guidance are engineering recommendations from experience; verify current crate versions/docs before using them.
- **Not a source-code license audit:** no DSH code was copied into the deliverables. The notes describe interfaces and patterns for independent implementation.

## 2. Installed source inventory

Paths are under:

`C:\Users\Rafi\AppData\Local\Programs\DeepSeek Harness\resources\app.asar\dsh\node_modules\@deepseek-ai\`

| Package / file | Evidence used |
|---|---|
| `dsh-cua\README.md` | Shared object API, consent, code mode, NativeClient design, screenshot admission, events, limitations |
| `dsh-cua\src\index.ts` | `installCua`, `CuaBackend`, per-Agent `NativeClient` map, request submission/events, screenshot pipeline, tool execution, UI preference exposure |
| `dsh-cua\src\native-client.ts` | JSONL request/reply/control codec, single active request, deadlines/cancel/cleanup state |
| `dsh-cua\src\access.ts`, `application-access.ts`, `permission-store.ts`, `held-inputs.ts`, `coordinates.ts` | Host authorization, permission lifecycle, cleanup/coordinates (read selectively; README summary used for full policy details) |
| `dsh-cua-windows\README.md` | Windows discovery/identity, AX semantics, screenshot behavior, input routing, input gap, release signing, documented limitations |
| `dsh-cua-windows\src\index.ts` | Static Windows capability matrix, helper preparation, `installCua` wiring |
| `dsh-cua-windows\src\native-runtime.ts` | Helper supervisor, readiness verification, per-Agent pipe/channel setup, hello configuration, lifecycle |
| `dsh-cua-windows\src\native-transport.ts` | Named pipe vs WSL stdio bridge |
| `dsh-cua-windows\src\input-gap.ts` | Quiet interval defaults |
| `dsh-cua-windows\native\bin\win-x64\` | Packaged .NET/C# helper payload (`dsh-cua-windows.exe`, `CuaProtocol.dll`, etc.); native source C# not packaged/audited |
| `dsh-cua-mcp\README.md`, `src\index.ts` | MCP stdio surface, one Agent per connection, consent forwarding, implementation notes |
| `dsh\package.json` | DSH version and packages/dependency inventory |
| `dsh-agent-preset\skills\dsh-doc\references\locate-docs.md` | Method for reading installed docs/source inside ASAR |
| `dsh-cua\assets\computer-use.md` | Model-facing Computer Use skill/rules (loaded during the Chrome task) |

### Selected line references

These line numbers were valid at 0.3.0-rc.4 and may move after upgrades.

- `dsh-cua\README.md`
  - lines 10–14: overview and default surfaces
  - lines 25: consent UI, icons, approval presentation
  - lines 32–64: usage, object API, screenshot, permissions, input methods
  - lines 66–97: action rows, settings/permission controls, system-input pref, warnings
  - lines 113–164: implementation, hooks, storage, events, NativeClient, code-mode runtime
  - lines 215–226: known limitations
- `dsh-cua-windows\README.md`
  - lines 26–30: helper packaging/lifecycle/defaults
  - lines 35–43: app discovery and identity
  - lines 45–71: selection, snapshots, screenshots, permissions attributes
  - lines 76–101: input gap, activity watch, interaction rules and routes
  - lines 106–110: signing/release constraints
  - lines 139–154: known limitations
- `dsh-cua\src\native-client.ts`
  - lines 112–155: connection ownership and constructor
  - lines 168–263: `request`, `send`, deadlines, cancellation, cleanup behavior
  - lines 396–462: frame accumulation, reply validation, control frames
- `dsh-cua\src\index.ts`
  - lines 261–303: `installCua`
  - lines 370–403: `cua/operation-submit` and prepare observation
  - lines 405–518: `callNative` normalization/screenshot path
  - lines 519–585: model tool and execution wrapper
- `dsh-cua-windows\src\native-runtime.ts`
  - lines 97–205: helper supervisor startup/readiness/stop
  - lines 207–367: per-Agent channel transport, hello/ready, cleanup acknowledgement
  - lines 369–415: runtime connection sharing/disposal

## 3. How DSH facts were verified

### 3.1 Runtime version

`Runtime.getVersion` returned:

```json
{"version":"0.3.0-rc.4"}
```

The CLI manifest also reports `name: "@deepseek-ai/dsh"`, `version: "0.3.0-rc.4"`.

### 3.2 Installed Windows helper evidence

The package `dsh-cua-windows/package.json` declares Windows/Linux OS markers, an optional dependency/package layout, and bundled native output. Directory inspection showed:

```text
dsh-cua-windows\native\bin\win-x64\
  dsh-cua-windows.exe
  CuaProtocol.dll
  CuaProtocol.pdb
  ... .NET runtime support assemblies ...
  cs, de, es, fr, it, ja, ko, pl, pt-BR, ru, tr, zh-Hans, zh-Hant (resource assemblies)
```

The README states source builds use the .NET 10 SDK and installed win-x64 includes the signed helper. Package metadata calls it "Windows C# computer use through shared application and window objects". The .NET source files were not present in the installed package, so the internal C# implementation is not audited beyond behavior documented/source-visible from TS.

### 3.3 Observed behavior in the Chrome task

During the preceding Chrome task in this session:

- `cua.getCapabilities()` reported `windows`, `systemInput: false`, `keyboard: ['window']`, accessibility and screen-recording permission fields.
- `cua.listApps()` returned running applications including Chrome with `identity: null`.
- `cua.getApp('Chrome')` returned an app object; `getWindows()` returned one window with title/bounds. No consent card was visible, consistent with the running session's configuration/grants.
- A new tab was opened using the window's background `invoke` on the New Tab button, then `setValue` and window-directed `pressKey` were used to search `calico cat` in the new tab without touching existing tabs.
- Accessibility tree reads returned merged content, and a screenshot exposed modal/browser chrome not fully represented in the tree; this illustrated why both observation modes exist.
- The system delivered a notice when the user/automation changed the window, after which the state was re-read before continuing.
- A download succeeded after selecting the original-resolution file from Wikipedia; file existence, dimensions, and visual integrity were checked on disk. This is ordinary task use, not a benchmark.

These observations are anecdotal and not a substitute for the automated/integration tests proposed in [06-reliability-testing-observability.md](06-reliability-testing-observability.md).

## 4. Claim classification

### DSH facts in this bundle

- DSH uses TypeScript/Node host packages and a C#/.NET Windows helper.
- DSH provides both raw `cua` and persistent REPL `cua_run_code` surfaces (depending on Agent/preset), plus an MCP stdio adapter.
- The helper is a shared long-lived service; each Agent has its own `NativeClient` connection.
- Requests/replies are newline-delimited JSON over named pipe (or stdio bridge for WSL), with single active request per connection, byte limits, deadlines, cancel/dispatch control frames, optional prepare frames, and cleanup ack.
- Helper readiness/hello verification uses executable SHA-256 runtime key plus launcher/instance IDs.
- Host object facade keeps current snapshot per app handle; reads invalidate old snapshot; AX and screenshots are separate.
- Permission store and UI behaviors: fixed consent presentation independent of session tool approval, session/persistent allow/deny, Ask again, system input default off, first-use intro, action rows and Session activity statuses.
- Documented Windows limitations and support matrix cited in the architecture/security files.
- Defaults in the table in [06-reliability-testing-observability.md](06-reliability-testing-observability.md) are from DSH docs/source.

### Recommendations, not DSH facts

All Rust crate choices, Cargo examples, trait/type sketches, SQLite schema, Tauri recommendation, signing tooling suggestions, stronger publisher identity checks, human-input preemption, screenshot masking/TTL defaults, policy engine for high-impact actions, and proposed metrics/SLOs are engineering recommendations. They were not implemented or benchmarked in DSH.

## 5. What was not verified

| Area | Status / why it matters |
|---|---|
| macOS provider source/behavior | Not installed/audited; do not treat this bundle as a macOS porting guide |
| C# helper internals | Source not packaged; behavior inferred from README, TS provider and observed results |
| Full DSH client React implementation | Only docs and selected remote/event surfaces read; UI details in [01-ui-ux-research.md](01-ui-ux-research.md) are documented behavior unless labeled observed |
| DSH test suite/coverage | Not inspected; testing recommendations are proposed, not claims about what DSH tests |
| Performance benchmarks | No latency/CPU/memory measurements beyond anecdotal task timing |
| App framework matrix | Not independently tested beyond Chrome; limitations from docs |
| Current crate versions and API signatures | Rust examples use illustrative versions/APIs; check current docs and compile |
| Windows Graphics Capture vs GDI/BitBlt in Rust | Not spiked; choose after measuring on target Windows versions/hardware |
| Security properties of UIA/AUMID grouping | Docs explicitly call attributes non-authenticated; strengthening identity is a recommendation |
| Public GitHub repository current state | Not consulted; findings reflect installed 0.3.0-rc.4 only |
| User's personal project | Workspace was empty; no project code was available to tailor recommendations to an existing codebase |

## 6. Refresh procedure when DSH updates

1. Query `Runtime.getVersion` or read `dsh/package.json`.
2. Re-read `dsh-cua\README.md` and `dsh-cua-windows\README.md` sections listed above.
3. Diff `native-client.ts`, `native-runtime.ts`, `dsh-cua\src\index.ts`, `dsh-cua-windows\src\index.ts` against this snapshot.
4. Recheck known limitations and defaults (they may change).
5. Update this bundle and note version/date. Do not silently mix newer DSH facts into older findings.

## 7. Research integrity notes

- Claims are separated into observed vs documented vs recommended to help an AI agent avoid presenting proposals as upstream facts.
- DSH's docs candidly list real limitations. This bundle preserves them rather than implying universal desktop control.
- The recommended Rust architecture adopts DSH's strongest invariants (host authority, per-Agent connections, bounded RPC, snapshot ownership, explicit cleanup) while deliberately simplifying/strengthening where appropriate (SQLite policy, typed Rust state machines, stricter revalidation, outcome enum).
