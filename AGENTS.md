# Superpower Project Rules

## 1. Git & Auto-Commit Convention
- After completing any milestone, documentation update, skill/config change, or verified bug fix, automatically stage and commit changes using **Conventional Commits**:
  - `feat:` new tool, backend driver, or user-facing capability
  - `fix:` bug fix or reliability/focus/coordinate correction
  - `docs:` documentation updates under `knowledge/docs/` or `README.md`
  - `chore:` scaffolding, dependencies, `.gitignore`, CI, or skills/rules updates
  - `refactor:` internal restructuring with no behavior change
  - `test:` unit or integration tests
- Never commit build artifacts (`src/target/`), local tokens (`restore_token`), or credentials.

## 2. MCP `stdio` Transport Purity (CRITICAL)
- `superpower-mcp serve` communicates over JSON-RPC on `stdout`.
- **NEVER** use `println!`, `print!`, or write logs to `stdout` in server/library code.
- Route all `tracing` logs and diagnostics strictly to `std::io::stderr`.

## 3. Architecture & Code Quality
- Keep platform backends behind clean traits in `src/src/backend/traits.rs` (`ScreenCapture`, `InputDriver`, `WindowManager`, `Clipboard`) so Ubuntu GNOME (`ashpd`/`reis`/`pipewire`) stays decoupled and testable.
- Keep functions focused and small; avoid duplicating D-Bus or coordinate conversion logic.
- Always run `cargo fmt --check`, `cargo clippy --all-targets`, and `cargo test` before committing Rust changes.
