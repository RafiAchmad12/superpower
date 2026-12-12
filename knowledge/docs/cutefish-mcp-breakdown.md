# Cutefish OS MCP (`cutefish-computer-use`) Breakdown

> **Source analyzed:** `/usr/bin/cutefish-computer-use` (ELF 64-bit binary, stripped, 1.5 MB) and its 22 MCP tool schemas + `instructions.md` under `~/.gemini/antigravity-cli/mcp/cutefish-computer-use/`, plus live testing on Cutefish OS.

---

## 1. Architecture & Internals

- **Transport & Runtime:** Native Rust binary (`Edition 2021`) communicating over MCP `stdio` (JSON-RPC). Uses `wayland-client` / `wayland-protocols`, `memmap2`, `serde_json`, `png`, and `jpeg-encoder`.
- **Compositor Coupling:** Binds directly to `cutefish-compositor` private/newer Wayland interfaces:
  - `cutefish_computer_control_v1` — pointer movement, clicks, drags, keystrokes, window list/focus/frame, app launching.
  - `ext_image_copy_capture` — fast compositor-level frame capture (desktop or single window).
- **Security & Trust Model:**
  - Compositor restricts access to the trusted binary path (`/usr/bin/cutefish-computer-use`).
  - Prompts the user explicitly before the first control action.
  - Shows a persistent **Stop** button in the top status bar while active.
  - Automatically pauses agent input whenever physical mouse or keyboard input is detected.

---

## 2. Complete Tool Inventory (22 Tools)

### A. Perception (2 tools)
| Tool | Parameters | Behavior & Notes |
| :--- | :--- | :--- |
| `screenshot` | `delay` (0–30s), `window` (int id) | Captures full desktop (all displays as one image) or a single window frame. All subsequent coordinates map to pixels of the **latest screenshot**. |
| `zoom` | `x`, `y`, `width`, `height` | Re-captures the screen and crops to the specified region at up to full display resolution for reading small text. Coordinates of other tools still reference the full screenshot. |

### B. Pointer / Mouse Control (7 tools)
| Tool | Parameters | Behavior & Notes |
| :--- | :--- | :--- |
| `click` | `x`, `y`, `button` (`left`/`right`/`middle`), `count` (1–3), `modifiers` (`ctrl`/`shift`/`alt`/`super`) | Moves pointer and clicks. |
| `move_pointer` | `x`, `y` | Moves pointer (hover). |
| `drag` | `start_x`, `start_y`, `end_x`, `end_y`, `button` | Presses at start, moves to end, releases. |
| `mouse_down` | `button`, optional `x`, `y` | Holds button down (auto-released if user provides input). |
| `mouse_up` | `button`, optional `x`, `y` | Releases button. |
| `scroll` | `horizontal` (int), `vertical` (int), optional `x`, `y` | Wheel clicks (positive = right/down). |
| `cursor_position` | *(none)* | Returns current pointer `(x, y)` in latest screenshot pixels. |

### C. Keyboard & Clipboard (5 tools)
| Tool | Parameters | Behavior & Notes |
| :--- | :--- | :--- |
| `type_text` | `text` | Types into whichever window currently has keyboard focus (`\n` -> Enter, `\t` -> Tab). |
| `press_keys` | `keys` (string chord e.g. `"Return"`, `"ctrl+s"`), `repeat` (1–50) | Presses key or modifier chord (`ctrl`, `shift`, `alt`, `super`). |
| `hold_keys` | `keys` (string), `seconds` (0–10) | Holds key/chord down for a duration then releases. |
| `keyboard_shortcuts` | *(none)* | Reports whether apps use `Command` (`super`) or `Ctrl` and lists system shortcuts. |
| `set_clipboard` | `text` | Writes text to clipboard (recommended over `type_text` for long/multi-line text). **Note:** No `get_clipboard` tool exists. |

### D. Window & Application Management (7 tools)
| Tool | Parameters | Behavior & Notes |
| :--- | :--- | :--- |
| `list_applications` | *(none)* | Lists installed apps by display name and desktop ID (e.g., `google-chrome`, `com.microsoft.VSCode`). |
| `open_application` | `name` (name or id) | Starts app and waits a few seconds for its window; returns window ID, title, and frame. |
| `open` | `target` (path, `~/...`, or URL) | Opens file, folder, or URL with the default handler. |
| `list_windows` | *(none)* | Lists windows across all desks (MRU order) with IDs and frames in screenshot pixels. |
| `activate_window` | `window` (int id) | Restores if minimized, switches desk, brings to front, gives keyboard focus. |
| `set_window_frame` | `window`, `x`, `y`, `width`, `height` | Moves/resizes window (un-maximizes if needed). |
| `close_window` | `window` (int id) | Sends close request (like clicking close button). |

### E. Batching / Performance (1 tool)
| Tool | Parameters | Behavior & Notes |
| :--- | :--- | :--- |
| `actions` | `steps` (1–50 steps of `{tool, arguments}`) | Executes multiple tools sequentially in a single MCP round-trip; stops on first error; returns only the last `screenshot`/`zoom` image. |

---

## 3. Strengths Observed in Live Testing

1. **Zero X11 hacks:** Native compositor capture & input injection work cleanly on Wayland.
2. **Low round-trip overhead (`actions`):** Batching click + type + Enter + screenshot saves multiple LLM turns.
3. **Human-friendly safety:** Permission dialog + status bar Stop button + instant yield on human input.
4. **Window-aware helpers:** `list_applications`, `open_application`, and `activate_window` avoid fragile desktop icon hunting.

---

## 4. Weaknesses & Reliability Gaps Observed

1. **Cutefish-only lock-in:** Depends on `cutefish_computer_control_v1` and `/usr/bin/cutefish-computer-use`. Cannot run on Ubuntu (GNOME), KDE Plasma, Sway, or Hyprland.
2. **Purely pixel-based targeting (No Accessibility Tree / OCR):**
   - Agent must take full screenshots, visually guess `(x, y)` coordinates, and click blindly.
   - In live testing, a slight coordinate offset (`y=108` vs `y=83` in Chrome) hit the bookmarks bar instead of the address bar, silently dropping typed text.
   - High token usage and latency for vision models on every UI step.
3. **Blind focus & silent input loss:**
   - `type_text` and `press_keys` do not verify which window holds focus. In live testing, opening Chrome left the terminal window focused in front, causing `type_text` to type `"andro"` into the terminal instead of Chrome.
4. **No smart wait / state verification:**
   - Fixed `delay` (e.g., `delay: 3`) is either too slow (wasting 3s when a page loads in 0.3s) or too short (capturing a blank/loading page).
   - No `wait_for_change`, `wait_for_idle`, or `wait_for_window` primitive.
5. **Missing read/inspection tools:**
   - Has `set_clipboard` but **no `get_clipboard`** (agent cannot copy text from an app and read it cleanly).
   - No UI element search, no OCR text search (`find_text`), and no Set-of-Mark (SoM) visual overlay.
6. **Batch `actions` lacks assertions:**
   - `actions` stops only on tool execution failure (e.g., invalid window ID), not when focus didn't change or a click missed its target.
7. **Screenshot-per-call overhead:**
   - No persistent screen stream or frame diffing; every `screenshot` or `zoom` triggers a fresh capture and full image transfer.
