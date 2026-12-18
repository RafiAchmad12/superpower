# Superpower Desktop MCP (`superpower-mcp`)

Cross-distro Wayland desktop automation MCP server built in **Rust**—supporting **Ubuntu GNOME Wayland** and **Kubuntu / KDE Plasma 6 (6.6/6.7)** with **1-time persistent permissions**, **AT-SPI2 semantic UI inspection**, **local OCR for custom-canvas apps** (Blender, CAD, editors, games), **smart waits**, and **token-efficient batching**.

---

## Key Advantages

- **1-Time Persistent Permission (Ubuntu GNOME Wayland):** Uses `xdg-desktop-portal` (`RemoteDesktop` + `ScreenCast`) with `PersistMode::ExplicitlyRevoked` (`2`) and automatic `restore_token` rotation—approve once, then automate across restarts without repeated popups.
- **Native `libei` Input (`reis` + `kbvm`):** Fast, rootless pointer/keyboard/scroll/drag injection with pure-Rust XKB keymap resolution.
- **Semantic-First Perception (70–90% Fewer Vision Tokens):** Reads interactive AT-SPI2 UI trees (`get_ui_tree`, `find_elements`, `click_element`, `type_into`) with short `@eN` IDs before falling back to vision.
- **Any Visual / Non-Accessible App:** Local OCR (`find_text` with dark-UI inversion & 2× upscaling) + `zoom` + Set-of-Mark overlays (`screenshot(annotate=true)`) + shortcuts handle Blender, Godot, Wine apps, and custom canvases.
- **Focus Guards & Safety Policy:** Verifies `target_window` focus before typing, pauses when the user/compositor pauses EIS (`DevicePaused`), blocks password/polkit dialogs by default, and supports `read_only` mode via `~/.config/superpower-mcp/policy.json`.

---

## Ubuntu / Kubuntu Quickstart

### 1. Install Runtime Dependencies
```bash
sudo apt update
# Ubuntu GNOME: use xdg-desktop-portal-gnome
# Kubuntu / KDE Plasma 6: use xdg-desktop-portal-kde
sudo apt install -y \
  xdg-desktop-portal-gnome \
  pipewire \
  gstreamer1.0-pipewire \
  gstreamer1.0-plugins-base \
  gstreamer1.0-plugins-good \
  tesseract-ocr \
  wl-clipboard
```

### 2. Build & Run 1-Click Setup
```bash
# Option A: Automated installer (builds release binary, installs to ~/.local/bin, runs setup)
./packaging/install-ubuntu.sh

# Option B: Manual build & setup
cargo build --manifest-path src/Cargo.toml --release
install -Dm755 src/target/release/superpower-mcp ~/.local/bin/superpower-mcp
~/.local/bin/superpower-mcp setup --all-clients
```

`superpower-mcp setup` will:
1. Initialize `~/.config/superpower-mcp/state.json` (`0600`) and `policy.json`.
2. Prompt you **once** for Ubuntu RemoteDesktop + ScreenCast access and save the `restore_token`.
3. Register `superpower-mcp` in Antigravity (`~/.gemini/config/mcp_config.json`), plus Claude Code (`~/.claude.json`) and Codex (`~/.codex/config.toml`) if present or `--all-clients` is passed.

### 3. Verify Diagnostics
```bash
~/.local/bin/superpower-mcp doctor
```

---

## Configuration & Safety Policy

Runtime files live in `~/.config/superpower-mcp/`:
- `state.json` (`0600`) — stores the rotating XDG `restore_token`.
- `policy.json` — customizable safety policy:
  ```json
  {
    "read_only": false,
    "block_password_fields": true,
    "pause_on_human_override": true,
    "blocked_apps": ["1password", "bitwarden", "keepassxc"]
  }
  ```

> **Window Focus & Resize Notes:**
> - **KDE Plasma 6 (Kubuntu 26.x):** Window listing, activation, resizing, and closing work natively out of the box via `org.kde.kwin.Scripting` (`callDBus` bridge). Set `QT_ACCESSIBILITY=1` (or enable Accessibility in System Settings) if Qt apps don't expose AT-SPI2 trees.
> - **Ubuntu GNOME Wayland:** Listing windows works out of the box via AT-SPI2; for full programmatic window focus/move/resize (`activate_window`, `set_window_frame`, `target_window`) on stock GNOME, installing the GNOME **Window Calls** extension (`org.gnome.Shell.Extensions.Windows`) is recommended.

---

## MCP Tool Reference (29 Tools)

| Category | Tools |
| :--- | :--- |
| **Diagnostics** | `health_check` |
| **Visual Perception** | `screenshot` (`delay`, `region`, `format`, `annotate` SoM), `zoom`, `find_text` (local OCR) |
| **Semantic UI (AT-SPI2)** | `get_ui_tree`, `find_elements`, `click_element`, `type_into` |
| **Mouse & Pointer** | `click`, `move_pointer`, `drag`, `mouse_down`, `mouse_up`, `scroll`, `cursor_position` |
| **Keyboard** | `type_text` (`target_window` guard), `press_keys` (`target_window` guard), `hold_keys` |
| **Clipboard** | `get_clipboard`, `set_clipboard` |
| **Apps & Windows** | `list_applications`, `open_application`, `open`, `list_windows`, `activate_window`, `set_window_frame`, `close_window` |
| **Timing & Batching** | `wait_for` (`ui_idle`, `window_open`, `window_focused`, `element_visible`, `text_visible`), `actions` (1–50 steps + inline assertions & retries) |

---

## Packaging & Development

- **Build `.deb` package:** `./packaging/build-deb.sh` (outputs `dist/superpower-mcp_<version>_amd64.deb`)
- **Run tests & lints:**
  ```bash
  cd src
  cargo fmt --check
  cargo clippy --all-targets -- -D warnings
  cargo test
  ```
- **Personal Assistant Direction & UI Contract:** See the [Product Brief](knowledge/docs/personal-assistant-product-brief.md) for the definition, normative specification sheet, guardrails, four-state visible interface, toggleable fail-safe, and trusted-event contract.
- **AI Agent Build Guide:** See the [Build Guide](knowledge/docs/personal-assistant-build-guide.md) for the required contracts, gated implementation slices, verification evidence, and copy-paste handoff prompt.
- **Windows/macOS Assessment & Gates:** See the [Cross-Platform Assessment](knowledge/docs/cross-platform-improvement-plan.md) for the gap analysis, capability families, phased build gates, and Windows-to-legacy path.
