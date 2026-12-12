# X11 Support Development Chores (Linux Mint & Non-Wayland Linux)

**Goal:** Add first-class **X11 / Xorg** support (targeting **Linux Mint** Cinnamon/MATE/XFCE and other non-Wayland Linux distros) behind the existing traits in [`src/src/backend/traits.rs`](../../src/src/backend/traits.rs), without regressing Ubuntu GNOME Wayland or KDE Plasma 6.

---

## 1. Linux Mint Setup & Runtime Prerequisites

- [ ] **Install Rust & build tools** (on fresh Linux Mint):
  ```bash
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
  ```
- [ ] **Install X11 & perception runtime dependencies**:
  ```bash
  sudo apt update
  sudo apt install -y \
    xclip \
    tesseract-ocr \
    at-spi2-core
  ```
  *(Note: Using pure-Rust `x11rb` avoids needing `libx11-dev` / `libxtst-dev` C headers at build time.)*
- [ ] **Verify session environment**:
  - `echo "$XDG_SESSION_TYPE"` → `x11`
  - `echo "$DISPLAY"` → `:0` (or similar)
  - Confirm AT-SPI2 accessibility bus is active (`gsettings get org.gnome.desktop.interface toolkit-accessibility`).

---

## 2. Architecture & Crate Chores

- [ ] **Add `x11rb` dependency** in [`src/Cargo.toml`](../../src/Cargo.toml):
  - Enable pure-Rust features: `["allow-unsafe-code", "randr", "shm", "xtest"]` (or non-SHM `GetImage` first, then `shm` for speed).
- [ ] **Decouple `SuperpowerServer` from `UbuntuBackend`** in [`src/src/mcp/server.rs`](../../src/src/mcp/server.rs):
  - Introduce a `DesktopBackend` enum or trait-object bundle (`UbuntuBackend` vs `X11Backend`).
  - Auto-select backend at startup:
    - `XDG_SESSION_TYPE == "wayland"` (or `WAYLAND_DISPLAY` set) → `UbuntuBackend` (GNOME/KDE Wayland)
    - `XDG_SESSION_TYPE == "x11"` (or `DISPLAY` set without `WAYLAND_DISPLAY`) → `X11Backend`

---

## 3. `X11Backend` Implementation Chores (`src/src/backend/x11/`)

### 3.1 Screen Capture (`ScreenCapture` trait)
- [ ] Create `x11/capture.rs` implementing `ScreenCapture`:
  - Capture root window via `GetImage` (ZPixmap) or `XShmGetImage` for lower latency.
  - Convert BGRA/BGRX X11 pixel data to `image::RgbaImage` / `CapturedFrame`.
  - Support `region` cropping directly via `GetImage(x, y, width, height)`.
  - Query `Xrandr` (`get_screen_resources` / `get_output_info` / `get_crtc_info`) to populate monitor bounds and `CoordMapper` for multi-monitor setups.

### 3.2 Mouse & Keyboard Input (`InputDriver` trait)
- [ ] Create `x11/input.rs` implementing `InputDriver`:
  - **Pointer:** `xtest::fake_input` (`MOTION_NOTIFY`, `BUTTON_PRESS`, `BUTTON_RELEASE`) + `query_pointer` for `cursor_position`.
  - **Scroll:** Map vertical/horizontal scroll to X11 buttons `4`/`5` (up/down) and `6`/`7` (left/right).
  - **Keys / Shortcuts (`press_keys`, `hold_keys`):** Map key names/XKB keysyms to X11 keycodes via `GetKeyboardMapping` and inject via `xtest::fake_input` (`KEY_PRESS` / `KEY_RELEASE`).
  - **Unicode `type_text`:**
    - Use active keymap for ASCII/mapped characters.
    - Handle unmapped Unicode characters cleanly (e.g., temporary unused-keycode keysym remap or clipboard-paste fallback).

### 3.3 Window Management (`WindowManager` trait)
- [ ] Create `x11/windows.rs` implementing `WindowManager` using standard **EWMH / ICCCM** properties (works across Cinnamon Muffin, XFWM4, Marco, i3, GNOME/KDE on X11):
  - `list_windows`: Read `_NET_CLIENT_LIST`, `_NET_WM_NAME` / `WM_NAME`, `WM_CLASS`, `_NET_WM_PID`, `_NET_ACTIVE_WINDOW`, and `get_geometry` + `translate_coordinates` for window frame `Rect`.
  - `activate_window`: Send `_NET_ACTIVE_WINDOW` ClientMessage to root window.
  - `set_window_frame`: Send `_NET_MOVERESIZE_WINDOW` ClientMessage (or `configure_window`).
  - `close_window`: Send `_NET_CLOSE_WINDOW` ClientMessage.

### 3.4 Clipboard, Guardrails & Session Health
- [ ] **Clipboard:** Reuse `DesktopClipboard` ([`clipboard.rs`](../../src/src/backend/clipboard.rs)) — it already falls back to `xclip` / `xsel` when no Wayland portal is attached.
- [ ] **Guardrails:** Wire [`safety/guardrails.rs`](../../src/src/safety/guardrails.rs) (`read_only`, `blocked_apps`, `block_password_fields`, `target_window` focus check) into `X11Backend`.
- [ ] **Health check:** Report `backend: "x11"` and `capabilities_ready` accurately in `health_check`.

---

## 4. CLI (`setup` & `doctor`) Chores

- [ ] Update [`src/src/setup.rs`](../../src/src/setup.rs):
  - When `XDG_SESSION_TYPE=x11`, skip `xdg-desktop-portal` `RemoteDesktop` consent (not needed on X11) and proceed directly to MCP client registration + self-test.
- [ ] Update `run_doctor` in [`src/src/main.rs`](../../src/src/main.rs):
  - Check `DISPLAY`, `XTest` extension availability, `xclip`/`xsel`, `tesseract`, and AT-SPI2 bus when running on X11.

---

## 5. Verification & Precision Follow-up

- [ ] Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`.
- [ ] Verify MCP `stdio` JSON-RPC handshake (`initialize`, `tools/list`, `health_check`) on Linux Mint.
- [ ] Live E2E test on Linux Mint:
  - `screenshot` + `zoom` + `find_text` (OCR)
  - `get_ui_tree` + `click_element` on Cinnamon/GTK apps
  - `list_windows`, `activate_window`, `set_window_frame`, `close_window`
  - `click`, `drag`, `type_text`, `press_keys`, `get_clipboard`/`set_clipboard`
- [ ] **Next phase (after X11 works):** Precision improvements (HiDPI/fractional scaling calibration, click/OCR coordinate accuracy, and AT-SPI2 element center/focus refinement).
