---
name: milestone-release
description: >-
  Use this skill when finishing a development milestone in superpower-mcp to run
  verification checks, sync documentation, and create conventional git commits.
---

# Milestone Completion & Auto-Commit Checklist

1. Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` inside `src/`.
2. Run a functional smoke test for the milestone's new CLI/MCP capabilities (e.g., `stdio` handshake for Milestone 0, portal round-trip for Milestone 1).
3. Update `knowledge/docs/development-plan.md` if any architectural detail or milestone status changed.
4. Stage all intended files (verifying `git status` excludes `target/` and any `state.json` / `restore_token`) and commit with a clear Conventional Commit message (`feat:`, `fix:`, `docs:`, `chore:`, `refactor:`, `test:`).
