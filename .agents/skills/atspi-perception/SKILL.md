---
name: atspi-perception
description: >-
  Use this skill when building or tuning semantic UI tree inspection (AT-SPI2),
  @eN element ID caching, focus guards, Set-of-Mark overlays, or local OCR
  fallback (find_text) for custom-canvas apps like Blender.
---

# Semantic UI Perception & Token-Efficiency Runbook

## Perception Priority (Cheapest & Most Reliable First)
1. **AT-SPI2 Tree (`get_ui_tree` / `find_elements`):**
   - Query active or specified window via `zbus`/`atspi`.
   - Prune invisible, zero-size, and non-interactive wrapper nodes.
   - Assign short ephemeral refs (`@e1`, `@e2`, ...) mapped to `(window_id, bounds, role, name)` for `click_element` and `type_into`.
2. **Focus Verification:**
   - Before `type_text`, `press_keys`, or `type_into`, verify the target window holds active focus so keystrokes never leak into the terminal or background apps.
3. **Custom-Canvas Fallback (Blender, Krita, CAD, Games):**
   - AT-SPI2 exposes little inside OpenGL/Vulkan viewports.
   - Prefer **local OCR (`find_text`)** to resolve labeled tabs/buttons without spending LLM vision tokens, combined with keyboard shortcuts and region `zoom`.
4. **Set-of-Mark (`screenshot(annotate=true)`):**
   - Overlay numbered badges on interactive bounding boxes only when visual layout context is genuinely required.
