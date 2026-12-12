---
name: ubuntu-wayland-portal
description: >-
  Use this skill when implementing or debugging Ubuntu GNOME Wayland screen
  capture, 1-time persistent RemoteDesktop permissions, PipeWire streams,
  or libei/reis input injection via xdg-desktop-portal-gnome.
---

# Ubuntu GNOME Wayland Portal & `libei` Runbook

## 1-Time Persistence Rules (`ashpd` + `xdg-desktop-portal-gnome`)
1. Always open a **combined** `RemoteDesktop` + `ScreenCast` session when capturing and controlling together.
2. Set `persist_mode = PersistMode::ExplicitlyRevoked` (`2`) and pass `restore_token` **only** on `RemoteDesktop::select_devices` — **never** on `ScreenCast::select_sources`.
3. Immediately after `RemoteDesktop::start()` succeeds, extract and atomically save the returned `restore_token` (`0600` perms in `~/.config/superpower-mcp/state.json`), because GNOME invalidates the previous token once consumed.
4. Keep `Arc<Session<RemoteDesktop>>` alive for the full session lifetime and monitor `receive_closed()` to trigger clean reconnects if the user stops sharing.
5. Use `connect_to_eis()` + `reis` (`libei`) for input injection; wait for `EiEvent::DeviceResumed` before considering the input driver ready, and convert physical screenshot pixels to logical compositor coordinates via `CoordMapper` on HiDPI displays.

## Diagnostics Checklist
- Verify portal backend: `dpkg -l | grep xdg-desktop-portal-gnome`
- Verify PipeWire & Wayland session: `echo "$XDG_SESSION_TYPE"` and `systemctl --user status pipewire`
- Never log `restore_token` values in `tracing` output.
