# Superpower Desktop MCP — Use Cases & User Flow Guide

This guide explains how **Superpower Desktop MCP** (`superpower-mcp`) works end-to-end from a user and AI agent perspective, covering 1-time onboarding, the token-efficient perception/action decision loop, safety guardrails, and practical real-world workflows.

---

## 1. End-to-End User Flow (1-Time Setup to Daily Automation)

```mermaid
flowchart TD
    A["Install superpower-mcp binary or .deb"] --> B["Run superpower-mcp setup --all-clients"]
    B --> C{"Existing restore_token?"}
    C -- No --> D["OS Portal Consent Dialog (1-Time Only)"]
    D --> E["Save rotated restore_token (0600) and policy.json"]
    C -- Yes --> E
    E --> F["Register in Antigravity, Claude Code, and Codex"]
    F --> G["AI Agent calls superpower-mcp serve over stdio"]
    G --> H["Future sessions restore silently without popups"]
```

### What Happens During Each Step
1. **Install:** Place `superpower-mcp` in `~/.local/bin/superpower-mcp` (or `/usr/bin/superpower-mcp` via `.deb`).
2. **1-Time Setup (`superpower-mcp setup`):**
   - Initializes `~/.config/superpower-mcp/state.json` (`0600`) and `policy.json`.
   - Opens a combined `RemoteDesktop` + `ScreenCast` session so you grant desktop control **once**.
   - Auto-registers `superpower-mcp` in `~/.gemini/config/mcp_config.json` (plus `~/.claude.json` and `~/.codex/config.toml` when present or `--all-clients` is passed).
3. **Token Rotation:** Every time a new session starts, the previous `restore_token` is exchanged for a fresh one atomically so automation keeps working across reboots without repeated dialogs.

---

## 2. AI Agent Decision & Execution Flow

To avoid slow, expensive "screenshot-on-every-click" loops, `superpower-mcp` steers AI agents through a **cheapest-first, most-reliable-first** decision tree:

```mermaid
flowchart TD
    Start["Agent receives desktop task"] --> Focus{"Need specific app or window?"}
    Focus -- "Launch app" --> OpenApp["open_application or open"]
    Focus -- "Switch window" --> ListWin["list_windows and activate_window"]
    OpenApp --> CheckUi
    ListWin --> CheckUi
    Focus -- "Already active" --> CheckUi

    CheckUi["Inspect UI via get_ui_tree or find_elements"] --> HasTree{"AT-SPI2 elements found?"}
    HasTree -- Yes --> Semantic["click_element or type_into using @eN ID"]
    HasTree -- "No (Blender, CAD, Game, Canvas)" --> Canvas["Use press_keys shortcuts, find_text OCR, or zoom"]

    Semantic --> Verify["Batch steps with actions and wait_for"]
    Canvas --> Verify
    Verify --> Done["Optional final screenshot for visual confirmation"]
```

---

## 3. Safety & Human-Override Flow

Every mutating action (`click`, `type_text`, `press_keys`, `open`, `set_clipboard`, window moves/closes) passes through `SafetyPolicy` and compositor pause checks before reaching `libei`:

```mermaid
sequenceDiagram
    participant Agent as AI Agent
    participant MCP as superpower-mcp
    participant Guard as Safety Guardrails
    participant Desktop as Wayland Compositor (GNOME/KWin)

    Agent->>MCP: type_into(@e3, text) or click(x, y)
    MCP->>Guard: Check policy.json (read_only, blocked_apps, password_text)
    alt Blocked policy or credential prompt
        Guard-->>MCP: PermissionDenied error
        MCP-->>Agent: Refuse and ask user to enter credentials
    else Allowed
        MCP->>Desktop: Send libei event (HiDPI logical coords)
        opt User stops sharing or pauses remote control
            Desktop-->>MCP: EiEvent::DevicePaused or Session::Closed
            MCP-->>Agent: Abort in-progress drag/type immediately
        end
    end
```

---

## 4. Core Use Cases

### Use Case A: Web Browser & SaaS Automation (Chrome / Firefox)
- **Tools used:** `open_application`, `get_ui_tree`, `find_elements`, `type_into`, `click_element`, `wait_for(ui_idle)`.
- **Why it excels:** Chrome exposes buttons, tabs, links, and address bars via AT-SPI2. The agent targets `@e12` directly instead of guessing pixel coordinates, saving ~70–90% vision tokens and avoiding toolbar misclicks.

### Use Case B: Dense / Custom-Canvas Apps (Blender, Krita, Godot, Games)
- **Tools used:** `press_keys`, `find_text` (local Tesseract OCR), `zoom`, `drag`, `wait_for(text_visible)`.
- **Why it excels:** OpenGL/Vulkan toolbars expose few or no AT-SPI2 nodes. `find_text` automatically inverts dark themes and upscales 2× locally to locate `"Modifiers"`, `"Render"`, or menu labels without sending extra images to the LLM.

### Use Case C: Multi-Step IDE & Terminal Workflows (VS Code, Konsole, Files)
- **Tools used:** `actions` batch runner + `assert_focused` / `assert_text_visible`, `get_clipboard`, `set_clipboard`.
- **Why it excels:** Running focus check → paste (`set_clipboard` + `ctrl+v`) → save (`ctrl+s`) → `wait_for(ui_idle)` in **one `actions` call** prevents keystrokes from leaking into the wrong window and eliminates multi-turn latency.

### Use Case D: Safe Dry-Run & Read-Only Auditing
- **Tools used:** `policy.json` (`"read_only": true`), `health_check`, `get_ui_tree`, `find_text`, `screenshot(annotate=true)`.
- **Why it excels:** Lets you test UI inspection, OCR, and Set-of-Mark overlays with a hard guarantee that zero clicks, keystrokes, or app launches can occur.

---

## 5. Testing Readiness Summary

- **Ready & Verified Now (Automated):**
  - 27 unit tests covering HiDPI `CoordMapper`, `kbvm` keymap parsing, `.desktop` `argv` tokenization (no `sh -c`), `pnmenc` PPM framing, AT-SPI2 filtering, SoM overlay, Tesseract TSV parsing, `policy.json` guardrails, KWin JSON parsing, and client config upserts.
  - 2 real `stdio` JSON-RPC integration tests verifying `initialize`, `tools/list` (29 tools), `health_check`, `actions`, and `read_only` enforcement.
- **Requires Live Session Smoke Test on Target OS:**
  - **Kubuntu 26.x (KDE Plasma 6.6/6.7):** Verify 1-time `xdg-desktop-portal-kde` consent, `libei` input, `pnmenc` PipeWire stream, and `KWinWindowManager` `callDBus` window switching.
  - **Ubuntu 24.04+ (GNOME Wayland):** Verify 1-time `xdg-desktop-portal-gnome` consent, `libei` input, and `tesseract` `find_text`.
