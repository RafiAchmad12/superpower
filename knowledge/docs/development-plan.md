# Superpower Desktop MCP — End-to-End Development Plan (Scratch to v1.0)

**Target:** Cross-distro Wayland Desktop MCP server (Ubuntu/GNOME Wayland primary), written in **Rust**, surpassing `cutefish-computer-use` in **reliability, token efficiency, latency, and zero-hassle 1-time setup**.

---

## 1. Crate & Directory Architecture (`src/`)

```text
src/
├── Cargo.toml
├── tests/
│   └── mcp_stdio.rs          # E2E stdio JSON-RPC integration tests (29 tools + policy)
└── src/
    ├── main.rs               # CLI entrypoint: `serve` (MCP stdio), `setup`, `doctor`
    ├── setup.rs              # 1-click portal consent + Antigravity/Claude/Codex registration
    ├── config.rs             # ~/.config/superpower-mcp/ (state.json 0600, policy.json)
    ├── mcp/
    │   ├── server.rs         # rmcp stdio server (29 tools), shared exec_* helpers
    │   ├── schema.rs         # Strongly-typed tool inputs (schemars/serde)
    │   └── batch.rs          # `actions` engine with assertions, retries & smart waits
    ├── backend/
    │   ├── traits.rs         # ScreenCapture, InputDriver, WindowManager, Clipboard, CoordMapper
    │   ├── portal_session.rs # ashpd RemoteDesktop + ScreenCast + Clipboard + restore_token
    │   ├── capture.rs        # Persistent PipeWire GStreamer (pnmenc) stream + Portal fallback
    │   ├── ei_input.rs       # reis (libei) pointer/keyboard/scroll + DeviceResumed/Paused gate
    │   ├── keymap.rs         # Pure-Rust kbvm XKB inverter (Shift/AltGr) + QWERTY fallback
    │   ├── clipboard.rs      # Portal Clipboard transfer server + wl-clipboard/xclip fallback
    │   ├── apps.rs           # XDG .desktop scanner + gio/gtk-launch/xdg-open launcher
    │   ├── windows_gnome.rs  # KWin Plasma 6 -> GNOME Window Calls -> AT-SPI2 fallback
    │   ├── windows_kde.rs    # KDE Plasma 6 KWin scripting + callDBus callback bridge
    │   └── ubuntu.rs         # UbuntuBackend coordinator, session Closed watcher, HiDPI mapping
    ├── perception/
    │   ├── atspi_tree.rs     # Async AT-SPI2 (zbus) pre-pruned tree walk + @eN ref cache
    │   ├── som_overlay.rs    # Pure-Rust Set-of-Mark numbered bounding box renderer
    │   ├── ocr.rs            # Local Tesseract OCR fallback (`find_text`) + dark-UI inversion
    │   └── image_codec.rs    # Fast crop + JPEG/PNG/WebP encoding + strided FNV-1a diff
    └── safety/
        └── guardrails.rs     # read_only, password/polkit blocking, DevicePaused override
```

---

## 2. Milestone Roadmap

### Milestone 0 — Project Skeleton & CLI Foundation
**Goal:** Buildable Rust crate with MCP `stdio` handshake and CLI structure.
- Initialize `Cargo.toml` (`tokio`, `rmcp`, `serde`, `serde_json`, `schemars`, `clap`, `tracing` logging strictly to `stderr` so `stdout` stays clean for JSON-RPC).
- Implement CLI subcommands:
  - `superpower-mcp serve` (starts MCP `stdio` server)
  - `superpower-mcp setup` (interactive 1-time onboarding)
  - `superpower-mcp doctor` (diagnostics for portals, PipeWire, AT-SPI2, GNOME)
- Add `config.rs` for atomic read/write of `~/.config/superpower-mcp/state.json` (storing `restore_token` with `0600` file permissions).
- **Exit Criteria:** `superpower-mcp serve` connects cleanly to Antigravity CLI over `stdio` and lists a stub `health_check` tool.

---

### Milestone 1 — Ubuntu Portal + PipeWire + `libei` Core (Raw Parity)
**Goal:** 1-time permission persistence, fast screen capture, and full mouse/keyboard control on Ubuntu GNOME Wayland.
- **Portal Session (`portal_session.rs`):**
  - Open combined `ashpd::desktop::remote_desktop::RemoteDesktop` + `ScreenCast` session.
  - Pass `persist_mode = PersistMode::ExplicitlyRevoked` (`2`) and cached `restore_token` on `RemoteDesktop::select_devices` (never on `ScreenCast`).
  - On `start()`, immediately persist the newly rotated `restore_token`.
  - Call `connect_to_eis()` to obtain the `libei` Unix socket FD.
- **Persistent Frame Buffer (`pipewire_stream.rs`):**
  - Attach `pipewire-rs` to the `ScreenCast` stream node ID and maintain the latest frame in memory (lock-free/RwLock swap) so `screenshot` / `zoom` return in **<15 ms** without spawning external processes.
  - Encode fast WebP/JPEG (configurable quality/resolution) and compute a fast frame hash/diff flag (`changed: bool`).
- **Emulated Input (`ei_input.rs`):**
  - Connect `reis` to the EIS socket; handle seat capabilities, XKB keymap resolution (so `"Return"`, `"ctrl+s"`, Unicode characters, and layouts map accurately), relative/absolute pointer, clicks (1–3x + modifiers), drag, `mouse_down`/`mouse_up`, scroll, and `cursor_position`.
- **MCP Tools Delivered:** `screenshot`, `zoom`, `click`, `move_pointer`, `drag`, `mouse_down`, `mouse_up`, `scroll`, `cursor_position`, `type_text`, `press_keys`, `hold_keys`.
- **Exit Criteria:** On Ubuntu GNOME Wayland, user grants permission **once**, restarts the MCP server, and `screenshot` + `click` + `type_text` work with **zero extra dialogs**.

---

### Milestone 2 — Apps, Windows & Bidirectional Clipboard
**Goal:** Launch apps, manage windows reliably, and read/write clipboard without guessing UI.
- **App Launcher (`apps.rs`):**
  - Parse XDG `.desktop` entries (`/usr/share/applications`, `~/.local/share/applications`, Flatpak/Snap paths) for `list_applications` & `open_application(name, wait)`.
  - Implement `open(target)` for files/folders/URLs via `gio open` / `xdg-open`.
- **Window Management (`windows_gnome.rs`):**
  - Implement `WindowManager` trait for GNOME Shell (with clean trait boundaries so KDE KWin / Hyprland / Sway adapters plug in later).
  - Support `list_windows` (ID, title, app_id, bounding box, `is_focused`), `activate_window`, `set_window_frame`, and `close_window`.
- **Clipboard (`clipboard.rs`):**
  - Implement both `set_clipboard` and `get_clipboard` (Wayland clipboard protocol / `wl-clipboard` bridge) so agents can extract text cleanly without OCR.
- **Exit Criteria:** Agent can launch Chrome or VS Code by ID, focus it, resize it, copy text out of it, and read it via `get_clipboard`.

---

### Milestone 3 — The Reliability & Token Superpower (AT-SPI2 + Focus Guards + SoM)
**Goal:** Cut token usage by 70–90% and eliminate pixel-miss / wrong-window typing bugs.
- **AT-SPI2 Inspector (`atspi_tree.rs`):**
  - Walk the active (or specified) window's accessibility tree asynchronously via `zbus`/`atspi`.
  - Filter noise (invisible/empty layout containers) and assign ephemeral short IDs (`@e1`, `@e2`, …) with role, label/name, state (`focused`, `enabled`, `editable`), and screen bounding box.
  - Expose `get_ui_tree(window?, max_depth?, interactive_only?)` and `find_elements(query, role?, window?)`.
- **Semantic Actions + Focus Guards:**
  - `click_element(id)` — verifies window focus, invokes AT-SPI `DoAction` or clicks element center via `libei`.
  - `type_into(id, text, submit?)` — focuses window + element, clears/types or pastes reliably, optional Enter submit.
  - Add optional `target_window` guard on `type_text` & `press_keys` so keys **never leak into the wrong window**.
- **Set-of-Mark (`som_overlay.rs`):**
  - `screenshot(annotate=true)` draws crisp numbered badges (`[1]`, `[2]`, …) over interactive elements for ambiguous UIs where vision + semantics work best together.
- **Exit Criteria:** Agent opens Chrome, finds the address bar via `find_elements`/`get_ui_tree` (zero vision pixels needed), navigates, and clicks links with 100% precision.

---

### Milestone 4 — Dense/Canvas Apps (Blender), Smart Waits & Batch Engine
**Goal:** Handle non-accessible apps (Blender, Krita, CAD, games) and replace brittle `sleep()` delays.
- **Local OCR (`ocr.rs`):**
  - `find_text(query, window?, region?)` runs local OCR on the in-memory PipeWire frame (using Tesseract / `ocrs` pure-Rust or ONNX crate) and returns matching text + exact `(x, y)` click coordinates—no LLM vision tokens spent just to locate a tab or menu label.
- **Smart Waits (`wait_for`):**
  - `window_open` (polls `list_windows`)
  - `text_visible` (polls AT-SPI2 or OCR)
  - `ui_idle` (uses PipeWire frame diffing until screen stabilizes within threshold)
- **Resilient Batch Engine (`batch.rs`):**
  - Upgrade `actions(steps, stop_on_assertion_fail?)` to support inline assertions (`assert_focused`, `assert_text_visible`, `wait_for_ui_idle`) and automatic single-step retries.
- **Exit Criteria:** Agent launches Blender, opens the `F3` search menu or locates `"Render"` / `"Modifiers"` via `find_text` + shortcuts, and verifies UI changes in 1 batch call.

---

### Milestone 5 — Safety Guardrails & 1-Click `setup` / `doctor`
**Goal:** Safe autonomous operation and zero-hassle E2E installation.
- **Safety & Human-Override (`safety/`):**
  - Detect AT-SPI `password text` role / polkit / sudo auth dialogs and refuse automated typing into credential prompts (prompting the user instead).
  - Detect physical human input / emergency stop hotkey to yield control cleanly.
  - Optional policy flags in `~/.config/superpower-mcp/config.toml` (e.g., allowed/blocked apps, read-only test mode).
- **1-Time Onboarding (`superpower-mcp setup`):**
  1. Checks system dependencies (`xdg-desktop-portal-gnome`, `pipewire`, AT-SPI2 D-Bus availability).
  2. Launches the 1-time GNOME `RemoteDesktop` + `ScreenCast` consent prompt and saves `restore_token`.
  3. Auto-configures `~/.gemini/config/mcp_config.json` (and optionally Claude Code / Codex MCP configs).
  4. Runs a quick self-test (`screenshot` + `get_ui_tree`) and reports pass/fail.

---

### Milestone 6 — Testing, Agent Instructions & Distribution
**Goal:** Production-ready v1.0 release.
- **Automated Tests:**
  - Unit tests for coordinate scaling, frame diffing, `.desktop` parser, batch assertion engine, and AT-SPI tree pruning (with mocked backend traits).
  - Live Ubuntu GNOME Wayland E2E test suite covering: Chrome search/click, VS Code file edit, Terminal command, Clipboard round-trip, and Blender shortcut + OCR interaction.
- **Agent Prompting (`instructions.md`):**
  - Concise, high-signal decision tree shipped with the MCP:
    1. Prefer `get_ui_tree` / `find_elements` + `click_element` / `type_into` (fastest, cheapest).
    2. For dense custom UIs (Blender/games), use shortcuts (`press_keys`) + `find_text` (OCR) + region `zoom`.
    3. Batch multi-step sequences with `actions` + `wait_for_ui_idle`.
    4. Use `get_clipboard` / `set_clipboard` for data transfer instead of reading long text from screenshots.
- **Packaging:**
  - Release binaries via GitHub Releases + `.deb` package for Ubuntu (`amd64` / `arm64`) + `cargo install` instructions.

---

## 3. Milestone Implementation Status (v1.0 Complete & Hardened)
- **Milestone 0 (`fc032c4`):** Rust `rmcp` stdio server, `serve`/`setup`/`doctor` CLI, private `0600` state store, backend traits — **Done**.
- **Milestone 1 (`eb19ad7`):** `ashpd` combined `RemoteDesktop` + `ScreenCast` `PersistMode::ExplicitlyRevoked` (`restore_token` rotation), PipeWire/Portal capture, pure-Rust `reis` (`libei`) + `kbvm` input — **Done**.
- **Milestone 2 (`992258b`):** XDG `.desktop` app launcher, GNOME Shell / AT-SPI2 zero-setup window manager, bidirectional Portal/Wayland clipboard — **Done**.
- **Milestone 3 (`64c22b4`):** AT-SPI2 semantic UI inspector (`@eN` refs, `click_element`, `type_into`), `target_window` focus guards, pure-Rust Set-of-Mark overlays — **Done**.
- **Milestone 4 (`ddc30d6`):** Local OCR (`find_text` with dark-UI inversion & upscaling), `wait_for` smart waits (`ui_idle`/window/element/text), resilient `actions` batch engine — **Done**.
- **Milestone 5 (`f48be89`):** Safety guardrails (`policy.json`, password/polkit blocking, `DevicePaused` human override), 1-click `superpower-mcp setup` for Antigravity/Claude/Codex — **Done**.
- **Milestone 6 (`5636841`):** E2E `stdio` integration tests, `README.md`, `install-ubuntu.sh`, `build-deb.sh`, and GitHub Actions CI — **Done**.
- **Post-Audit Hardening (`6457477`):** `CoordMapper` HiDPI screenshot→logical coordinate scaling, EIS `DeviceResumed` startup gate + instant mid-loop pause abort + `AltGr`/Unicode fallback, dynamic `pnmenc` PipeWire framing + `AbortHandle` cleanup, `Session::receive_closed()` reconnect watcher, AT-SPI2 pre-pruning + timeouts, verified `ensure_focused`, and `read_only` enforcement on app launchers — **Done**.
- **KDE Plasma 6 & Security Audit:** Added `KWinWindowManager` (`org.kde.kwin.Scripting` + `callDBus` bridge) for Kubuntu 26.x, eliminated `sh -c` in `.desktop`/CLI execution, atomic `0600` temp file creation (`create_new`), PPM OOM caps, `Clipboard` listener lifecycle cleanup, `spawn_blocking` OCR/encoding offload, HiDPI SoM/window-OCR coordinate scaling, and `AssertTextVisible` AT-SPI2→OCR fallback — **Done** (27 unit + 2 E2E tests passing).
- **v1.1 Precision, Low-Token Harness & UX Status Bar (`7c33c70`, `c7889e5`):** Added pixel ruler grid + live cursor crosshair overlay (`render_ruler_overlay`), 1×–4× nearest-neighbor zoom (`upscale_nearest`), `max_width` downscaling (~55% vision token savings with full-desktop ruler coordinates), `skip_if_unchanged` diff-skip, `--profile compact` (11 core tools, ~62% schema token savings), `verify_changed` post-action frame-diff verification + `AssertScreenChanged`, built-in `human_like` cursor interpolation and typing cadence, fuzzy app suggestions (`suggest_applications`), floating GTK4 `"Agent is working with MCP"` status pill (`superpower-mcp status-bar` + `Pause`/`Resume`), and enhanced `doctor` (`gst-inspect-1.0` + `toolkit-accessibility`) — **Done** (31 unit + 2 E2E tests passing; verified live on Ubuntu GNOME Wayland).
- **Upcoming — X11 / Linux Mint Support & Status Bar Polish:** See [X11 Development Chores](x11-development-chores.md) (planned next; `setup` uses `packaging/install-ubuntu.sh` only for now, `.deb` release deferred).
