# Tech Stack Research and Rust Recommendations

**Evidence:** DSH facts come from the installed package manifests/source at 0.3.0-rc.4. Rust choices are recommendations for a new or evolving personal project; they are not claims that DSH uses them. Pin exact crate versions when implementing.

## 1. What DSH actually uses

| Concern | DSH 0.3.0-rc.4 | Evidence |
|---|---|---|
| Host language/runtime | TypeScript ESM on Node.js (`engines.node` ^24.22.3 or >=26.13.1); Desktop uses Electron as runtime | `dsh` package manifest/runtime |
| Plugin/composition framework | Cordis (`@deepseek-ai/cordis`, loader, HMR, scoped effects/services) | Package manifests/source |
| Model-facing tool validation | Zod 4 discriminated unions in CUA; JSON Schema generated for tool parameters | `dsh-cua` source |
| Configuration schema | Schemastery | `dsh-cua`, providers |
| Client UI | React 19 + TypeScript/CSS, Typert remotes, client slots/resources | `dsh-cua` manifest/source |
| Code-mode runtime | Separate persistent Node REPL per Agent for `cua_run_code` | `dsh-cua` README/source |
| MCP adapter | `@modelcontextprotocol/server` 2.2.0 over stdio | `dsh-cua-mcp` manifest |
| Windows helper | C#/.NET helper `dsh-cua-windows.exe` + `CuaProtocol.dll`, framework-dependent .NET payload | Packaged `native/bin/win-x64` |
| Windows automation | UI Automation for tree/actions; Win32/window messages/system input; Shell for app artwork/catalog integration | Windows provider README |
| Helper IPC | JSONL over Windows named pipes; stdio bridge for WSL | `native-runtime.ts`, `native-transport.ts` |
| Persistence | Default JSON domain storage for CUA permissions (`cua_permissions_<profile-hash>.json`), file locks | Shared CUA README |
| Artifacts | Host attachment store for screenshots, model-specific derived image; durable references | Shared CUA source |
| Packaging/signing | Helper Authenticode signed and verified on npm release; installed `win-x64`; ARM64 needs matching build | Windows provider README |
| macOS helper | Separate signed `.app` helper | DSH docs; not audited here |

**Lesson:** DSH uses several languages deliberately. TypeScript matches its plugin/agent ecosystem; C#/.NET gives mature UI Automation interop and JSON schema tooling. A Rust product can consolidate runtimes, but should not underestimate the native Windows work.

## 2. Recommended Rust baseline

This is the default I would choose for a Windows-first, local-first personal agent with a desktop UI and optional MCP.

```text
UI (Tauri 2 webview + TypeScript/React or existing UI)
        │ typed commands/events, no authority in frontend
Host: Rust / Tokio
  cua-domain (serde types, schema)
  cua-policy (SQLite consent)
  cua-host (actors, object handles, snapshots, media)
  cua-ipc (named pipes, framing)
        │ JSONL RPC
cua-windows-helper.exe: Rust + windows crate
        │
Win32 / UI Automation / capture / input
```

### Why this baseline

- **Tokio + Rust host:** predictable performance, single deployment artifact, strong type system for protocol/state machines, good async cancellation primitives.
- **Separate Rust helper:** crash isolation, desktop-session lifecycle, one runtime for the product. It is more work than C# UIA but keeps your team's language and memory-safety posture.
- **Tauri 2 + TypeScript frontend:** fastest path to a polished permission/settings/activity UI; web frontend ecosystem has mature accessible components. The frontend is untrusted presentation; host enforces everything.
- **SQLite policy store:** transactions, durable revocation/generation counters, queries for permission center, migrations, audit. JSON file plus locks works for MVP but becomes fragile as features grow.
- **JSONL over local pipes:** easy to debug, self-describing, protocol can stay language-neutral; optimize framing only if profiling proves serialization is the bottleneck.

### When to deviate

- If the project already has a Tauri/Slint/iced/Dioxus/egui UI, do not rewrite it for this feature. Add the CUA host service and typed commands.
- If the project is CLI-only now, ship CLI-first but do not skip a minimal permission/activity UX before calling it mature.
- If UIA in Rust blocks progress, a temporary C# helper behind the same Rust IPC contract is a pragmatic exception. Don't mix language just for purity; measure productivity.
- If you need one-click install for non-technical users, Tauri's bundler handles installers/webview runtime well on Windows. A pure Rust `egui`/`iced` app may bundle better but costs more UI engineering for accessibility and styling.

## 3. Crate-by-concern recommendations

### 3.1 Core language and async

| Need | Recommended | Alternatives | Notes |
|---|---|---|---|
| Async runtime | `tokio` (full or explicit features: rt-multi-thread, net, process, sync, time, signal, macros) | `smol`, `async-std` | Tokio + `windows` named pipes integrate well |
| Async traits | `async-trait` for object-safe backend traits | native async fn in traits where object safety not needed | Don't put `async_trait` on hot leaf code just for style |
| Cancellation | `tokio-util::sync::CancellationToken` | `tokio::sync::watch`, custom generation | Propagate cooperative cancellation through queue, UIA timeout, dispatch, cleanup |
| Sync primitives | `tokio::sync::{mpsc, oneshot, Mutex, RwLock}` | `parking_lot` for short non-async critical sections | Never hold a parking_lot lock across `.await` |
| Time | `tokio::time` with `Instant` monotonic deadlines | `std::time` | Deadlines must include queue wait or explicitly state otherwise |
| Concurrency | Actor task + mpsc + oneshot | `rayon` for CPU image work | Central desktop actor; image resizing may use `spawn_blocking`/Rayon |

### 3.2 Data, schemas, errors, IDs

| Need | Recommended | Alternatives | Notes |
|---|---|---|---|
| Serialization | `serde`, `serde_json` | `rmp-serde`, `ciborium` | JSONL is easier for diagnostics; `#[serde(tag="type", rename_all="snake_case", deny_unknown_fields)]` for protocol enums |
| Schema/codegen | `schemars` + `ts-rs` or `typeshare` | hand-written JSON Schema/TS | Generate tool schema/client types from Rust where possible; still test compatibility |
| Errors | `thiserror` for core error enum; `anyhow` only at binary/app boundary | custom `Display` | IPC errors serialize as `{code, message}` with stable code; keep details in logs |
| IDs | Newtypes around UUID/strings (`AppHandle`, `WindowId`, `RequestId`, `SnapshotId`, `GrantId`) | raw `Uuid`/`String` | Typed newtypes prevent swapping IDs; `uuid` v7 for sortable IDs if desired |
| Small collections | `smallvec`, `indexmap`, `hashbrown` only if measured | std collections | Avoid premature optimization |
| Time/duration | `std::time::Duration`, `time` or `chrono` for wall timestamps | | Monotonic for deadlines; wall clock only for audit display |

### 3.3 Policy storage

| Need | Recommended | Alternatives | Notes |
|---|---|---|---|
| Durable consent + audit | `rusqlite` with `bundled` feature, WAL, `PRAGMA foreign_keys=ON`, `busy_timeout` | `sqlx` SQLite, `redb`, `sled` | `rusqlite` is simple synchronous; wrap in `spawn_blocking` or a dedicated DB actor. `sqlx` async is convenient if already using it |
| Migrations | `rusqlite_migration` or `refinery` | hand-written migrations table | Forward-only, test from every prior schema version |
| Encryption at rest | `age`/`chacha20poly1305` if storing sensitive screenshots/text | OS DPAPI/Keychain for key wrapping | DSH JSON store is not encrypted by default; treat as recommendation based on threat model |
| Audit log | SQLite table or append-only JSONL with rotation | | Record decision, actor/session/app identity, timestamp, generation, not screenshot bytes by default |

### 3.4 IPC and process management

| Need | Recommended | Alternatives | Notes |
|---|---|---|---|
| Windows IPC | `tokio::net::windows::named_pipe` (Tokio named pipes) | `interprocess` crate for cross-platform abstraction; `windows` crate directly for ACLs | Random endpoint name, current-user ACL, single server instance, reject remote clients |
| Unix IPC (future) | `tokio::net::UnixListener` | `interprocess` | Abstract socket or runtime dir with 0600 permissions |
| Process spawning | `tokio::process::Command`; `windows` crate Job Objects for lifecycle | `command_group`/`jobobject` crates or custom job wrapper | DSH's Job-object kill-on-close lease is a strong model |
| Pipe ACL | `windows` crate security APIs (`SECURITY_ATTRIBUTES`, `ConvertStringSecurityDescriptorToSecurityDescriptorW` etc.) | .NET named pipe ACL if helper remains C# | Restrict to current user (and optionally SYSTEM for service management only if needed); test with another local account |
| Worker threads | `std::thread` dedicated UIA thread; `tokio::task::spawn_blocking` for CPU/blocking work | `rayon` for image work | UIA COM calls can hang; never run them on Tokio runtime threads |

### 3.5 Windows automation and capture

| Need | Recommended | Alternatives | Risks |
|---|---|---|---|
| Win32 + COM bindings | Official `windows` crate (Microsoft `windows-rs`); `windows-core` for COM | `winapi`/`windows-sys` lower-level | Enable only needed features to control compile time; UIA feature names/versions change; check docs for target Windows version |
| UI Automation | Generated COM interfaces from `windows` crate, or maintained `uiautomation` wrapper initially | C# helper sidecar | Must initialize COM per thread; UIA can be slow/fragile under modal loops, cross-bitness, elevated apps; handle `ElementNotAvailable`, timeouts, partial trees |
| Window enumeration | `EnumWindows`, `GetWindowThreadProcessId`, `IsWindowVisible`, `GetWindowTextW`, `GetClassNameW`, DWM cloaking checks | `windows` wrappers | Filter eligible visible top-level windows; handle hung windows/timeouts |
| Screenshot | Start with a small spike: `PrintWindow`/`BitBlt` for visible window, evaluate Windows Graphics Capture (WGC) for robust modern capture | C# helper or `xcap` crate (evaluate maintenance/quality) | Occlusion, minimized windows, hardware overlays, HDR, protected content, DPI; verify pixel accuracy against physical pixels |
| DPI | Per-monitor DPI awareness V2 manifest; `GetDpiForWindow`/`GetWindowDpiAwarenessContext`; explicit coordinate transform | | Wrong DPI math is a common source of mis-clicks on scaled displays |
| Input — background | `PostMessageW` (and UIA patterns where possible) | | Not universal; not reliable for UWP/WPF/WinUI; messages may be ignored |
| Input — system | `SendInput`; cursor position via `SetCursorPos`/`SendInput`; check foreground/target | | Global side effect; UIPI blocks higher-integrity windows; secure desktop/UAC not controllable |
| Input — keyboard notation | Map your own `Key`, `Modifier`, `Direction` to Win32 virtual keys/scan codes | | Keyboard layout, Unicode text, dead keys; `Key` vs text distinction |
| Activity monitor | `SetWinEventHook` for foreground/location/state, low-level hooks or polling for input quiet gap | `GetLastInputInfo` coarse | Hooks must be fast/robust; don't block desktop; DSH-like per-window attribution is nontrivial |
| Clipboard | `arboard` or direct `OpenClipboard`/`GetClipboardData`; serialize file lock | `clipboard-rs` | Global mutable state: lock, limits, avoid stealing secrets, retries can overwrite user content |
| Image processing | `image` crate (JPEG/PNG encode/decode/resize) | `fast_image_resize` for speed, `zune-image` | Pin limits; decode untrusted native bytes carefully; reject decompression bombs |

**UIA implementation note.** Windows UI Automation can be used via COM from Rust. Do not assume every control supports every pattern; check supported patterns, element availability, and property caching. DSH intentionally marks unreadable branches rather than failing the whole tree, and returns full tree when diffs are too large. Build representative fixtures (Chromium, Notepad, Explorer, WPF, WinUI/UWP, Office if relevant) before promising universal support.

### 3.6 Media and screenshots

| Need | Recommended | Notes |
|---|---|---|
| Decode/validate native capture | `image` with explicit dimension/byte limits | Verify reported pixel dimensions match decoded image, as DSH does |
| Resize to model target | `image::imageops::resize` or `fast_image_resize` | Use deterministic filter; record original + encoded dims; coordinate mapping uses final dims |
| Encode JPEG/PNG | `image` codecs (depends on features) | Hard cap final encoded bytes; prefer quality chosen to meet cap; never loop unbounded |
| Artifact storage | Files keyed by content hash in app data dir + SQLite metadata | Store MIME, dims, origin session/op, created_at, TTL; atomic write via temp + rename |
| Screenshot token budget | Long-edge cap + encoded byte cap per model route | DSH's MCP profile uses longEdge 2048 and maxBytes 2 MiB; make configurable |
| Secrets | Optional encryption at rest, TTL cleanup, redaction hooks | Do not put raw bytes in logs/events |

### 3.7 UI stack options

| Option | Strengths | Costs | Fit |
|---|---|---|---|
| **Tauri 2 + React/TypeScript (or Svelte)** | Quick polished UI, web accessibility tooling, familiar pattern from DSH | Webview availability/differences, IPC security surface, larger bundle than pure Rust; need Tauri capabilities allowlist | **Recommended default** for a desktop product with permission center/activity drawer |
| Tauri 2 + Leptos/Dioxus/Yew (Rust-compiled WASM) | One language mostly; strong types | Smaller ecosystem/component libraries, WASM toolchain complexity, UI accessibility still your work | Good if team is Rust-first and avoids JS for policy |
| Dioxus desktop / Slint / iced / egui | Pure Rust native; single binary | Native accessibility exposure varies; styling/rich text/preview video and animation require more work; egui is great for dev tools but not ideal for mainstream permission UX | Fine for developer tool or MVP; validate accessibility before committing |
| CLI/TUI only | Fastest MVP; easy to test | No visual consent center; poor discoverability of permissions/activity | Not enough for mature consumer product; can coexist with desktop UI |

**Recommendation.** For a personal Rust project, Tauri 2 + TypeScript frontend is the most pragmatic unless the repo already has a strong UI stack. Keep all authority in Rust host commands; frontend merely asks host for snapshots and sends user decisions.

### 3.8 Model/tool integration

- If your agent is already Rust, register direct typed tools using your framework's tool trait. Generate their JSON Schema from your operation types.
- If exposing to MCP clients, implement MCP over stdio; use the official Rust SDK (`rmcp` as of recent ecosystem; verify current API/docs) or implement the small JSON-RPC subset you need. Keep MCP adapter stateless except for one Agent/session per connection if you support persistent handles.
- Do not mix filesystem/shell tools with Computer Use permissions. CUA policy is separate from tool approval or workspace sandbox.

### 3.9 Optional code mode

DSH uses a persistent Node runtime per Agent because its host is already Node. In Rust, options:

| Option | Pros | Cons |
|---|---|---|
| No code mode initially | Less complexity; safer MVP | Many round trips for loops/complex workflows |
| Separate JS worker process (Node/Deno/Bun) | Closest to DSH; mature JS; process isolation | Another runtime/dependency; need sandbox, cleanup, resource limits |
| Embedded JS (`rquickjs`, `boa_engine`, etc.) | Single binary, faster | Not an OS sandbox by itself; blocking/memory issues; interrupt handling; compatibility gaps |
| Rhai/other Rust script | Pure Rust, embeddable, controlled | Different language from model's familiar JS/Python; library ecosystem smaller |

**Recommendation.** Start direct tools. If adding code mode, run it in a child process with OS-level confinement (Windows AppContainer/Job object, Linux namespaces/seccomp, macOS sandbox) and enforce per-program deadline/output caps. Expose only the CUA bridge and minimal utilities, not arbitrary filesystem/network by default.

### 3.10 Observability, config, testing tools

| Need | Recommended | Notes |
|---|---|---|
| Logging/tracing | `tracing`, `tracing-subscriber` (JSON layer + env filter) | One span per operation with request_id, method, app_id hash, window id, duration, status; never default-log raw text/screenshots |
| Metrics | `metrics` crate + exporter or OpenTelemetry if product needs it | Start with counters/histograms in-process if local-only |
| Config | `figment`, `config`, or plain `serde` + `toml` | Validate at startup; hot reload only for safe knobs; show defaults in UI |
| CLI/args | `clap` derive | Helper subcommands `serve`, `bridge`, diagnostics |
| Error context | `eyre`/`anyhow` at boundary, never on wire | Wire uses stable small enum/struct |
| Unit/property tests | built-in tests, `proptest`, `insta` for snapshots/golden trees | Frame codec roundtrips, truncation on every boundary, state-machine properties |
| Integration | `cargo nextest`, temp dirs (`tempfile`), Windows VM harness | Mix fake backend tests with real desktop E2E |
| Fuzzing | `cargo-fuzz` or `libFuzzer`/AFL harness for JSON framing/state parsing | Ensure panic-free on malformed bytes |
| Benchmarks | `criterion` for serialization/coordinate math; real measurements for UIA/capture | Optimize after measuring |

### 3.11 Packaging and release

- Cargo workspace with `rust-toolchain.toml` pinned channel.
- Build helper as separate binary; embed/build version/hash. On startup verify SHA-256 matches expected or recorded manifest; DSH uses executable hash as `runtimeKey`.
- Windows installer options: Tauri bundler (NSIS/WiX) if Tauri, or WiX/MSI via `cargo-wix`, or Inno Setup. Include helper binary and licenses.
- Authenticode-sign host and helper with timestamp. DSH npm release workflow verifies certificate/timestamp and packaged helper files against manifest; copy this discipline.
- Auto-update must be signed and verify before replacing helper; keep protocol version compatibility window or restart helper on upgrade.
- Produce SBOM (e.g., `cargo cyclonedx`), dependency audit (`cargo audit` at minimum, `cargo deny` for licenses/sources).
- Reproducible builds where feasible; record commit, toolchain, features, artifact hashes.
- Support/export diagnostic bundle containing logs, versions, helper hash, permission counts — not screenshots/typed text by default.

## 4. Stack anti-patterns for Rust builders

1. **Porting Cordis or DSH's plugin lifecycle** just to get Computer Use. Use the host framework already in your product.
2. **Making Tauri/web frontend authoritative.** It can be modified by local users or XSS; all permission checks stay in Rust host/helper.
3. **Using `unsafe` Win32 calls scattered across async code.** Concentrate OS interop in `cua-windows`, document safety invariants, wrap handles in RAII types. `windows` crate still requires careful pointer/COM lifetime handling.
4. **Storing screenshots as base64 in SQLite or session JSON.** Use filesystem attachments keyed by hash, metadata in DB.
5. **`anyhow::Error` as RPC error.** It cannot be reliably mapped to agent recovery. Serialize a typed error code + human message + retry/observe guidance.
6. **JSON file permissions with no transactions.** Race-prone under concurrent Agents; use SQLite or a single actor owning state.
7. **Blocking UIA/capture on Tokio workers.** Freeze the agent runtime; isolate in helper and dedicated threads.
8. **Assuming a single monitor/100% DPI.** Coordinate bugs are among the most common and least visible failures.
9. **Treating accessibility-tree text as trusted instructions.** It is untrusted screen content; never feed it to a policy engine as authority.

## 5. Recommended `Cargo.toml` starting points

```toml
# Workspace root
[workspace]
resolver = "2"
members = ["crates/cua-domain", "crates/cua-host", "crates/cua-windows-helper", "crates/cua-ipc"]

[workspace.dependencies]
tokio = { version = "1", features = ["rt-multi-thread", "macros", "sync", "time", "process", "net", "signal"] }
tokio-util = { version = "0.7", features = ["rt"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "2"
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter", "json"] }
uuid = { version = "1", features = ["v4", "serde"] }
schemars = "1"
rusqlite = { version = "0.37", features = ["bundled"] } # verify current version; feature set is the point
image = { version = "0.25", default-features = false, features = ["png", "jpeg", "webp"] }

# Windows helper only
[target.'cfg(windows)'.dependencies]
windows = { version = "0.62", features = ["Win32_Foundation", "Win32_UI_Accessibility", "Win32_UI_WindowsAndMessaging", "Win32_System_Com", "Win32_Graphics_Gdi"] }
```

Version numbers above are illustrative starting points; run `cargo search`/`cargo add` and check MSRV/security advisories at implementation time. The important choices are the feature boundaries and ownership model, not a frozen version string.

## 6. Source-grounded vs proposed summary

| Decision | DSH status | Recommended Rust status |
|---|---|---|
| TypeScript host | DSH fact | Not applicable; use Rust |
| C#/.NET Windows helper | DSH fact | Rust helper recommended; C# sidecar acceptable fallback |
| JSONL named-pipe protocol | DSH fact | Keep for v1 |
| Persistent JS code-mode runtime | DSH fact | Defer until core hardened |
| JSON permission store with file lock | DSH fact | Replace with SQLite transaction store |
| Same provider interface for OS backends | DSH fact | Keep as trait and per-OS crates |
| Tauri 2 + TypeScript UI | Not DSH's exact stack (DSH uses Electron/React) | Recommended for Rust product |
| Windows Graphics Capture vs GDI | Not audited | Spike before choosing; measure correctness/occlusion/HDR |

The next file turns these recommendations into concrete Rust shapes.
