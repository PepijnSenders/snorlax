# snorlax

An agentic Postgres TUI: a terminal app where natural-language prompts render into SQL you
confirm, results land in a scrollable table, and the whole session is conversational. The lazygit
of postgres — sleeps until you prompt it.

Built in Rust with [ratatui](https://ratatui.rs), talking to Claude through a local
[cliproxyapi](https://github.com/router-for-me/CLIProxyAPI) Anthropic-compatible endpoint.

![A prompt asking for the 5 newest commits and the 5 newest sessions, rendered into two SELECT
statements on the confirm card — classified READ, naming the tables it touches, waiting on
↵](docs/screenshots/confirm-card.png)

## What makes it different

**Postgres enforces the read-only guarantee, not the model.** Sessions open with
`default_transaction_read_only = on`. A write is only possible after you type `unlock`, and even
then it runs inside a transaction that verifies the rowcount the agent predicted and rolls back if
it disagrees. Every statement — generated *or* hand-edited — is re-classified from its parsed AST
before it can run, so `SELECT 1; SELECT set_config('transaction_read_only','off',false)` is refused
rather than smuggled through.

![The write guard holding an UPDATE: blast radius of 1 row, the statement marked reversible with
its inverse spelled out, and the BEGIN → statement → verify rowcount → COMMIT ceremony waiting on
the word unlock](docs/screenshots/write-guard.png)

**It knows which columns are actually empty.** The schema digest carries `pg_stats.null_frac`, so a
column that is null in every row is marked `⌀always-null` and the agent picks one that holds data
instead of writing a perfectly valid query that answers nothing.

**Two questions, two tables.** A prompt asking for unrelated result sets gets several statements
(reads only), each rendered as its own tab with its own columns — no UNION with invented shared
columns.

![Two result sets from a single prompt, tabbed as "1 commits (3) · 2 sessions (3)", the first
showing commit counts per author](docs/screenshots/results-tabs.png)

## Install

Requires Rust 1.85+ and a running cliproxyapi.

```sh
cargo install --path crates/tui     # or: cargo build --release
```

Authenticate cliproxyapi once, then leave it running:

```sh
cli-proxy-api -claude-login
cli-proxy-api                       # serves 127.0.0.1:8317
```

## Usage

```sh
snorlax                             # the default profile
snorlax prod                        # a named profile
snorlax postgres://user@host/db     # one-off, no config needed
```

Type a question, review the SQL on the confirm card, press `↵` to run it. `tab` focuses the results
table, `ctrl+r` opens history, `shift+tab` cycles between confirming every statement and
auto-running reads, `↑` recalls earlier prompts, and `/help` lists the rest.

## Configuration

`~/.config/snorlax/config.toml`, scaffolded on first run:

```toml
default_profile = "local"

[llm]
endpoint = "http://127.0.0.1:8317/v1/messages"
model = "claude-sonnet-5"

[profiles.local]
dsn = "postgres://postgres@127.0.0.1:5432/postgres"

[profiles.prod]
dsn_env = "PROD_DATABASE_URL"   # read from the environment, never stored here
writes = "never"                # disable the unlock flow entirely
mode_ceiling = "confirm"        # shift+tab cannot reach auto-reads
```

Logs go to `~/.local/share/snorlax/logs/snorlax.log` (`SNORLAX_LOG=debug` for per-command detail,
`trace` for full LLM bodies). Passwords are masked at the sink. History lives in
`~/.local/share/snorlax/history.db`.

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
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

See [testing/README.md](testing/README.md) for the three testing tiers — unit tests, a stub model
that exercises the full loop against a real database with no credentials, and the throwaway
container write tests should run against.

## License

MIT. See [LICENSE](LICENSE).
