# Language & Cross-Distro Wayland Architecture Research

## 1. Cross-Distro Wayland Reality Check (Ubuntu, KDE, wlroots, Cutefish)

Wayland intentionally isolates applications for security: no global `XGetImage` and no global `XTest`/`xdotool` input injection. To support **every major Wayland desktop** (starting with Ubuntu/GNOME, KDE Plasma, Sway/Hyprland, and optionally Cutefish/X11), the server must abstract three layers behind a clean **Backend Driver Interface**:

| Capability | Universal / Portal Standard (GNOME, KDE, Ubuntu) | wlroots (Sway, Hyprland, Niri) | Universal Kernel Fallback |
| :--- | :--- | :--- | :--- |
| **Screen Capture** | **XDG Desktop Portal** (`ScreenCast` via PipeWire + `Screenshot` via D-Bus) | `ext-image-copy-capture` / `wlr-screencopy` (`grim`) | Portal `ScreenCast` (if supported by compositor) |
| **Input Injection** | **XDG `RemoteDesktop` Portal** + **`libei` / `reis`** (Emulated Input) | `libei` (if supported) or `wlr-virtual-pointer` / `virtual-keyboard` | **`ydotool` / `uinput`** (works on *all* compositors & X11) |
| **UI Semantics (Reliability Leap)** | **AT-SPI2** over D-Bus (`org.a11y.atspi`) — works on GTK, Qt, Electron, Firefox/Chrome (with a11y enabled) | **AT-SPI2** over D-Bus | **OCR fallback** (Tesseract / PaddleOCR / RapidOCR) |
| **Window Management** | GNOME Shell D-Bus / KWin D-Bus (`org.kde.KWin`) + `xdg-foreign` / Portal | `hyprctl` / `swaymsg` / `wlr-foreign-toplevel-management` | `xdg-desktop-portal` + desktop heuristics |
| **App Launching** | XDG `.desktop` scanner + `gio launch` / `gtk-launch` / `xdg-open` | Same (`.desktop` + `xdg-open`) | Same |
| **Clipboard (Read & Write)** | `wl-copy` / `wl-paste` (`ext-data-control` / `zwlr_data_control_v1`) | `wl-copy` / `wl-paste` | `xclip` / `xsel` (X11) |

### Key Takeaway on Wayland Backends
- **Primary Modern Stack:** **XDG Desktop Portal (`ScreenCast` + `RemoteDesktop`) + `libei`** is the official Red Hat / GNOME / KDE / FreeDesktop standard for Ubuntu 24.04+ and KDE Plasma 6+. It provides **one-time or persistent native OS permission prompts** and zero-root input injection.
- **Persistent Screen Stream:** Using PipeWire (`ScreenCast` portal) keeps a live frame buffer in memory instead of spawning a new screenshot process on every tool call — cutting capture latency from ~150–400ms down to **<15ms**.
- **Hybrid Reliability Layer (AT-SPI2 + Vision):** Querying the **AT-SPI2 accessibility tree** gives exact bounding boxes, roles, names, and `DoAction` triggers for buttons/inputs without pixel guessing, falling back to Vision/OCR for custom canvases (Blender, games, WebGL).

---

## 2. Programming Language Evaluation

Evaluating against the project requirements:
1. **Accessible Development:** Easy to read, contribute to, debug, and extend (plugins/backends).
2. **Performance & Latency:** Fast MCP startup, low-latency frame capture/compression, fast AT-SPI tree filtering.
3. **Linux/Wayland Ecosystem Support:** First-class bindings for D-Bus, XDG Portals, `libei`, PipeWire, AT-SPI2, and MCP SDK.
4. **Distribution & Packaging:** Easy to install on Ubuntu, Fedora, Arch, etc.

### Scorecard Comparison

| Criterion | **Python (3.11+)** | **Rust** | **TypeScript (Node/Bun)** | **Go** |
| :--- | :--- | :--- | :--- | :--- |
| **Accessible Development** | **5/5** — Most readable, massive contributor base, fast iteration | **2.5/5** — Steep borrow-checker/async/FFI learning curve | **4.5/5** — Very accessible for web/AI devs | **4/5** — Simple syntax, easy concurrency |
| **Official MCP SDK** | **5/5** — Official `mcp` (`FastMCP`), schema auto-gen from type hints | **4/5** — Official `rmcp` + `rmcp-macros` | **5/5** — Official `@modelcontextprotocol/sdk` | **3.5/5** — Community / newer official SDK |
| **Wayland / `libei` / Portals** | **4/5** — `dasbus`/`dbus-next` + PyGObject (`gi.repository.Xdp`, `Gst`, `Atspi`) or `libei` bindings | **5/5** — `ashpd` (Portals), `reis` (pure-Rust `libei`), `zbus` (D-Bus), `pipewire-rs` | **2/5** — Weak native `libei`/PipeWire/AT-SPI bindings; must shell out | **2.5/5** — `godbus` exists, but no native `libei`/AT-SPI2/PipeWire ecosystem |
| **AT-SPI2 Accessibility** | **5/5** — `pyatspi` / `gi.repository.Atspi` is the **reference Linux a11y API** | **3.5/5** — `atspi` crate exists (`odilia-app/atspi`), less mature docs | **1.5/5** — Must spawn Python/CLI subprocesses | **1.5/5** — Must spawn subprocesses or use CGO |
| **Image / Frame Performance** | **4/5** — C-backed (`Pillow`, `numpy`, `pyvips`, `cv2`, `GStreamer`) handles heavy pixels in C | **5/5** — Native zero-copy, SIMD, minimal RAM (~5–15 MB) | **3/5** — `sharp` is fast, IPC overhead for PipeWire | **3.5/5** — Fast binary, weaker image/GPU ecosystem |
| **Packaging / Install** | **4/5** — Pre-installed on Ubuntu/Linux; `uvx` / `pipx` makes install 1 command (or PyGObject system deps) | **5/5** — Single static/dynamic binary (`cutefish-computer-use` is 1.5 MB) | **3/5** — Requires Node/Bun runtime + native `.node` addons | **4.5/5** — Single binary (unless CGO needed for libei/PipeWire) |

---

## 3. Recommended Language & Architecture Choice

### Option A: **Python-First (Best for Accessible Development + Fast Iteration)**
- **Stack:** `mcp` (`FastMCP`) + `dasbus` / `dbus-next` + `PyGObject` (`Atspi`, `GStreamer` for PipeWire `pipewiresrc`) + `Pillow` (WebP/JPEG) + `python-libei` / `ydotool` fallback.
- **Why it wins for your requirements:**
  - `/usr/bin/python3` is already installed on Ubuntu and almost every Linux distro.
  - **AT-SPI2** (`gi.repository.Atspi` / `pyatspi`) is natively designed around Python/GObject — inspecting UI trees is 10x easier to write and maintain than in Rust or Node.
  - Heavy work (PipeWire video stream via GStreamer, JPEG/WebP encoding via Pillow/libjpeg-turbo, OCR via RapidOCR/ONNX) executes in **C/C++ libraries**, so runtime speed stays very fast while the MCP codebase remains clean and hackable.
  - Anyone can contribute a new compositor adapter (e.g., Hyprland, GNOME, KWin) in ~50 lines of readable Python.

### Option B: **Rust Core (Best if Single-Binary & Minimal Latency are #1 Priority)**
- **Stack:** `rmcp` + `ashpd` (Portals) + `reis` (pure-Rust `libei`) + `zbus` + `atspi` + `pipewire` + `image`.
- **Why consider it:** Produces a 2–5 MB standalone binary with sub-millisecond overhead and no Python virtualenv/GObject system dependency issues — matching `cutefish-computer-use`'s packaging simplicity, while expanding to all Wayland compositors.
- **Trade-off:** Significantly harder for contributors to hack on (`pipewire-rs` lifetimes, `zbus` async traits, `atspi` D-Bus proxies).

### Option C: **Updated Recommendation for Ubuntu-First + Persistent Control**

Since both **Rust (`~/.cargo/bin/cargo`)** and **Python (`3.13.5`)** are available on this machine, here is the direct overall performance & engineering comparison for an **Ubuntu GNOME Wayland + 1-time persistent `RemoteDesktop` + `ScreenCast` + `libei`** MCP server:

| Dimension | **Rust (`rmcp` + `ashpd` + `reis` + `zbus`)** | **Python (`FastMCP` + `PyGObject` + `dasbus`)** |
| :--- | :--- | :--- |
| **Cold Start Time** | **~5–15 ms** | ~150–400 ms (imports + GI bindings) |
| **Idle / Active RAM** | **~10–25 MB** | ~50–120 MB (Python + GStreamer/Pillow) |
| **Frame Capture & Diff** | **<5–10 ms** (zero-copy PipeWire + native SIMD diff/encode) | ~15–40 ms (GStreamer/Pillow C-backed, Python orchestration overhead) |
| **AT-SPI2 Tree Walk** | **~2–10 ms** (async `zbus` + `atspi` crate) | ~15–50 ms (`pyatspi` / `gi.repository.Atspi` synchronous calls) |
| **Ubuntu `RemoteDesktop` + `libei` Persistence** | **First-class:** `ashpd` natively supports `RemoteDesktop` + `ScreenCast` combined session, `PersistMode::ExplicitlyRevoked`, `restore_token`, and `ConnectToEIS` -> `reis` (pure-Rust `libei`). | **Fragile/Manual:** No pure-Python `libei` equivalent to `reis`; requires manual D-Bus calls + CFFI/ctypes to `libei.so` or falling back to `ydotool`. |
| **Distribution on Ubuntu** | **Single binary** (drop into `~/.local/bin/`, works on any Ubuntu version without venvs). | Requires Python venv + `apt` system packages (`python3-gi`, `gir1.2-atspi-2.0`, `gstreamer1.0-pipewire`). |
| **Developer Accessibility** | Moderate–High barrier (Rust borrow checker & async lifetimes). | **Low barrier** (fast prototyping, easy for beginners to edit). |

### Ubuntu 1-Time Persistent Permission Flow (`xdg-desktop-portal-gnome`)
To achieve **grant once -> total persistent control across restarts**:
1. Call `RemoteDesktop.CreateSession()` -> `SelectDevices(types=Keyboard|Pointer, persist_mode=2, restore_token=saved_token)`.
2. Attach `ScreenCast.SelectSources()` to the **same session** (do **not** pass `persist_mode` on `ScreenCast`; `RemoteDesktop` governs both).
3. Call `RemoteDesktop.Start()` -> Ubuntu GNOME shows the permission dialog **only on the first run** (or if revoked/display layout changes).
4. Save the returned `restore_token` immediately (each use rotates the token) to `~/.config/superpower-mcp/token`.
5. Call `ConnectToEIS()` and speak `libei` (`reis`) directly to GNOME Mutter for input—no root, no `ydotool` daemon needed.

**Verdict:** For **overall performance + reliability + native Ubuntu `RemoteDesktop`/`libei` persistence**, **Rust** is the clear technical winner (and matches `cutefish-computer-use`'s architecture while surpassing it). Choose **Python** only if ease of editing by non-Rust developers outweighs native `libei` support and binary portability.
