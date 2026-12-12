---
name: rust-mcp-dev
description: >-
  Use this skill when building, modifying, or testing Rust MCP tools in
  superpower-mcp (rmcp stdio server, schemars tool schemas, tracing to stderr,
  and JSON-RPC stdio verification).
---

# Rust MCP Server Development (`rmcp`)

## Key Conventions
1. **Transport safety:** Never write anything to `stdout` except `rmcp` JSON-RPC frames. Configure `tracing_subscriber::fmt().with_writer(std::io::stderr)` in `serve` mode.
2. **Tool schemas:** Derive `serde::Deserialize` and `schemars::JsonSchema` on every tool parameter struct, with concise `///` doc comments so LLMs receive clear parameter descriptions without bloating tokens.
3. **Token efficiency:** Return compact structured text or short summaries; only return base64 images from `screenshot` / `zoom` / `actions` when requested or when frames changed.

## Verification Steps
1. Run formatting & lints in `/home/rafi/Projects/superpower/src`:
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
2. Run tests:
   - `cargo test`
3. Verify `stdio` JSON-RPC handshake directly:
   - Pipe an MCP `initialize` + `notifications/initialized` + `tools/list` request into `superpower-mcp serve` and confirm clean JSON responses on `stdout` with zero non-JSON lines.
