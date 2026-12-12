# Superpower Desktop MCP vs Cutefish MCP: Feature Comparison & Plan

## 1. Side-by-Side Feature Comparison

| Feature Area | `cutefish-computer-use` (Current Baseline) | **Superpower Desktop MCP** (Planned) | Why It Surpasses Cutefish |
| :--- | :--- | :--- | :--- |
| **OS / Compositor Support** | Cutefish OS only (`cutefish_computer_control_v1`) | **Cross-distro Wayland**: Ubuntu/GNOME, KDE Plasma, Sway/Hyprland (via XDG Portals + `libei`, wlroots, `ydotool`) + X11 fallback | Works anywhere on Linux, not locked to one custom compositor |
| **UI Perception** | Pixels only (`screenshot`, `zoom`) | **3-tier perception**: 1) **AT-SPI2 Semantic Tree** (`get_ui_tree`, `find_element`), 2) **Set-of-Mark (SoM) annotated screenshot** (numbered interactive boxes), 3) **Raw `screenshot` / `zoom` / OCR (`find_text`)** | Eliminates pixel-guessing errors (like hitting Chrome's bookmarks bar instead of address bar) and slashes vision tokens by 70–90% |
| **Targeting & Clicking** | Raw `(x, y)` coordinates only (`click`, `drag`) | **Semantic + Coordinate hybrid**: `click_element(id/name/role)`, `type_into(target, text)`, plus exact `(x, y)` fallback | Zero-miss targeting even when windows resize, move, or scale |
| **Focus & Input Reliability** | `type_text` blindly sends keys to whatever is focused | **Auto-focus verification**: `type_into` / `click_element` verifies target window focus first; `focus_and_act` guarantees keys never leak to the wrong terminal/app | Prevents accidental typing into wrong windows |
| **Clipboard** | `set_clipboard` only (write-only) | **`get_clipboard` + `set_clipboard`** (text & MIME awareness) | Agent can copy & read data out of apps directly instead of OCR-ing screenshots |
| **Waiting & Timing** | Fixed `delay` (0–30s) on `screenshot` | **Smart waits**: `wait_for_window`, `wait_for_text`, `wait_for_ui_idle` (frame-diff stability check) | Faster when UI responds quickly; never captures half-loaded pages |
| **Batching (`actions`)** | Sequential steps; stops only on API error | **Resilient workflows**: `actions` with optional **assertions** (`assert_focused`, `assert_text_visible`, `retry_on_miss`) | Catches missed clicks mid-batch instead of blindly running 5 wrong steps |
| **Capture Performance** | Re-captures full frame every call | **Persistent PipeWire stream cache** + **perceptual frame diffing** + **WebP/JPEG tuning** | Near-instant frames (<15ms) and skips sending redundant unchanged screenshots |
| **Safety & Guardrails** | Cutefish status bar Stop + pause on user input | **XDG Portal native consent** + **configurable safety policy** (read-only mode, protected areas/sudo prompt block, global emergency hotkey, pause-on-human-input detection) | Safe by default across every Linux desktop |
| **App & Window Control** | `list_applications`, `open_application`, `list_windows`, `activate_window`, `set_window_frame`, `close_window` | Full parity **plus** window-scoped element trees (`get_ui_tree(window=...)`) and `.desktop` metadata search | Works uniformly across GNOME, KDE, and tiling WMs |

---

## 2. Proposed Toolset Design (Clean, LLM-Friendly API)

To keep context/tool overhead tight while surpassing Cutefish's 22 tools, group tools cleanly:

1. **Perception & Inspection**
   - `get_ui_tree(window?, max_depth?, interactive_only?)` — Compact semantic tree with short element IDs (e.g., `@e12 [button] "Download" (120,398 240x36)`).
   - `find_elements(query, role?, window?)` — Search buttons/inputs/links by text or role.
   - `screenshot(window?, annotate?, region?, delay?, format?)` — Supports **Set-of-Mark (`annotate=true`)** overlay numbering every interactive AT-SPI element, region cropping (replaces separate `zoom` or keeps `zoom` alias), and fast WebP/JPEG output.
   - `find_text(text, window?)` — OCR fallback for non-accessible apps (e.g., Blender viewport, canvas, games).
2. **Semantic + Raw Interaction**
   - `click_element(element_id)` / `type_into(element_id, text, submit?)` — Focuses window, uses AT-SPI `DoAction` or computes center `(x, y)` automatically.
   - `click(x, y, button?, count?, modifiers?)`, `move_pointer`, `drag`, `mouse_down`, `mouse_up`, `scroll`, `cursor_position` — Full raw pointer parity with Cutefish.
   - `type_text(text, target_window?)`, `press_keys(keys, repeat?)`, `hold_keys(keys, seconds)` — With optional `target_window` focus guard.
3. **Clipboard**
   - `get_clipboard()` & `set_clipboard(text)`
4. **Windows, Apps & Smart Waits**
   - `list_applications()`, `open_application(name, wait?)`, `open(target)`
   - `list_windows()`, `activate_window(window)`, `set_window_frame(window, x, y, width, height)`, `close_window(window)`
   - `wait_for(condition, value, timeout?)` — `window_open`, `text_visible`, `ui_idle`.
5. **Batching & Safety**
   - `actions(steps, stop_on_assertion_fail?)` — Batch execution with optional focus/text assertions.

---

## 3. Phased Development Plan (Before Touching Code)

### Phase 1: Core Architecture & Universal Input/Capture MVP
- Set up project skeleton in `src/` (assuming **Python + `FastMCP`**, or **Rust + `rmcp`** pending user confirmation).
- Implement **Backend Abstraction Layer**:
  - `PortalBackend` (XDG `ScreenCast` PipeWire + `RemoteDesktop` `libei`) for Ubuntu/GNOME & KDE.
  - `YdotoolBackend` (fallback input via `/dev/uinput`) + `WlrootsBackend` (`grim`/`hyprctl`/`swaymsg`).
- Implement baseline Cutefish-parity tools (`screenshot`, `click`, `type_text`, `press_keys`, `list_applications`, `open_application`, `open`, `get/set_clipboard`, `actions`).

### Phase 2: The Reliability Superpower (AT-SPI2 + SoM + Focus Guards)
- Add `AtspiInspector` (`gi.repository.Atspi` / D-Bus) to dump compact interactive UI trees with bounding boxes.
- Implement `click_element`, `type_into`, `find_elements`, and Set-of-Mark (`annotate=true`) bounding-box overlays on screenshots.
- Add `target_window` focus verification before keystrokes.

### Phase 3: Performance, Smart Waits & OCR Fallback
- Replace one-shot screenshot spawns with a **persistent PipeWire ring-buffer** + frame diffing (`ui_idle` detection).
- Add lightweight local OCR (`find_text`) for canvas-heavy apps (Blender, games, remote VMs).
- Add window management adapters for GNOME Shell, KDE KWin, Sway, and Hyprland.

### Phase 4: Safety, Guardrails & Packaging
- Detect user physical mouse/keyboard activity to auto-pause automation.
- Protect sensitive prompts (e.g., sudo/polkit/password fields flagged via AT-SPI `password text` role).
- Package with one-command setup (`uvx` / `pipx` / `.deb` or single binary) + automatic MCP config generator for Antigravity, Claude Code, and Codex.

---

## 4. Locked-In Decisions & Architecture Strategy
1. **Language:** **Rust** (`rmcp` + `ashpd` + `reis` + `zbus` + `atspi` + `pipewire` + `image`) — single static/portable binary, lowest latency and memory overhead.
2. **Primary Target:** **Ubuntu (GNOME Wayland)** first, using `xdg-desktop-portal-gnome` (`RemoteDesktop` + `ScreenCast`) + `libei` (`reis`).
3. **1-Time Setup (`superpower-mcp setup`):** Built-in CLI onboarding command that verifies Ubuntu portal/AT-SPI2 readiness, runs the 1-time GNOME consent prompt to save the `restore_token`, and auto-writes `~/.gemini/config/mcp_config.json` (plus optional Claude/Codex configs).
4. **Dense-UI & Blender Strategy (Reliability + Low Tokens):**
   - **Standard apps (Chrome, VS Code, Settings, GTK/Qt/Electron):** Text-first **AT-SPI2 semantic tree** (~100–300 tokens vs ~1,500+ per image) + `click_element` / `type_into`.
   - **Custom-canvas / dense-button apps (Blender, Krita, CAD):** AT-SPI2 sees almost nothing inside OpenGL/Vulkan canvases. Handled via **local OCR (`find_text`)** to locate labeled buttons/menus without vision tokens, **keyboard-shortcut-first** (`F3` search menu, `G`/`R`/`S`, etc.), **region `zoom`**, and **`actions` batching with assertions** (`wait_for_ui_idle`, focus verification).
