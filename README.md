# snorlax

An agentic Postgres TUI: a Claude Code-style terminal app where natural-language prompts render
into SQL you confirm, results land in a scrollable table, and the whole session is conversational.
The lazygit of postgres — sleeps until you prompt it. Built in Rust with ratatui, talking to Claude
through a local [cliproxyapi](https://github.com/router-for-me/CLIProxyAPI) Anthropic-compatible
endpoint. Postgres itself enforces read-only sessions; writes require a typed `unlock` and run
inside a verified transaction.

See [SPEC.md](SPEC.md) for the full design, and `docs/mockup.html` for the UX reference.

## Layout

```
crates/core   snorlax-core   shared types + the SQL classifier (no async, no I/O)
crates/db     snorlax-db     tokio-postgres: connection, introspection, execution, write guard
crates/llm    snorlax-llm    reqwest: streaming /v1/messages, tool loop, structured output
crates/store  snorlax-store  rusqlite history + config.toml / profile resolution
crates/tui    snorlax        the binary: ratatui Elm loop, widgets, keymaps
```

## Development

```sh
cargo check --workspace
cargo test --workspace
cargo clippy --workspace -- -D warnings
cargo fmt --all
```
