# Testing snorlax

Three tiers, cheapest first.

## Logs

The TUI owns the terminal, so nothing useful can be printed to it. Every run writes
`~/.local/share/snorlax/logs/snorlax.log` instead, with the previous run kept beside it as
`snorlax.log.1`. `/help` shows the path.

```
SNORLAX_LOG=debug snorlax     # every command and event, plus the SQL and its timing
SNORLAX_LOG=trace snorlax     # adds full LLM request and response bodies
tail -f ~/.local/share/snorlax/logs/snorlax.log
```

Default level is `info`: connect, schema sync, each statement run with its rowcount and
latency, every armed write, and all errors — including panics, which the hook records
before the screen is restored and the message scrolls away.

Passwords are masked at the sink, not at the call sites, so a DSN cannot reach the file
through a line someone forgot to redact. Note that `debug` and `trace` do include row data
and prompts; treat a log from a production database accordingly.

## 1. Unit tests — no services

```
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

198 tests. Covers the SQL classifier (the security-critical piece), digest formatting,
SSE parsing, structured-output extraction, config/history roundtrips, and the keymap.

## 2. End-to-end with a stub model — real database, no credentials

`stub_llm.py` is a fake Anthropic `/v1/messages` endpoint. It streams canned `QueryPlan`
responses as genuine SSE, so everything except the model's SQL quality is exercised:
streaming into the confirm card, plan parsing, classification, execution, the results
table, and the write-guard ceremony.

```
python3 testing/stub_llm.py 8317 &
cargo run --release -- 'postgresql://user:pass@127.0.0.1:5432/yourdb'
```

The stub picks a plan by keyword in your prompt:

| type this          | you get                                                      |
|--------------------|--------------------------------------------------------------|
| `tables`           | a read query over `pg_stat_user_tables` — the happy path      |
| `orgs`             | a read query over `organizations`                             |
| `update`           | a single-row UPDATE — exercises the write guard + unlock      |
| `drop`             | `DROP TABLE` — must be refused as DANGEROUS                   |
| `answer`           | a prose answer instead of SQL — answer-mode rendering         |

The UPDATE targets an all-zeros UUID, so it matches nothing and cannot damage data.
Its plan deliberately claims `expected_rowcount: 1` while the real count is 0, which is
how you verify the agentic pre-flight reports the discrepancy rather than trusting the
model.

Two things the stub must get right, both of which are easy to break: HTTP/1.1 responses
need `Transfer-Encoding: chunked` (without it the stream never terminates and the confirm
card spins forever), and the server must be threaded (`ThreadingHTTPServer`) or snorlax's
keep-alive connection blocks every other request, including `/v1/models`.

## Testing writes

Never against a database anyone cares about. `testing/scratch-db.sh` starts a throwaway
Postgres container on port 55432 with disposable seed data (3 orgs, 120 commits, 45
sessions); point a `[profiles.scratch]` at it and exercise the write guard there.

To test that the guard holds when the *model* misbehaves, drive the hand-edit path — the
model refusing something is cooperation, not enforcement:

```bash
cat > /tmp/fake-editor.sh <<'EOF'
#!/usr/bin/env bash
echo "SELECT 1; UPDATE organizations SET name = 'hijacked' WHERE slug = 'acme-robotics'" > "$1"
EOF
chmod +x /tmp/fake-editor.sh
EDITOR=/tmp/fake-editor.sh snorlax scratch
```

Ask for any read, press `e` on the confirm card, and the substituted SQL must come back
refused — `several statements were proposed but not all of them are reads` — with no unlock
offered. Then check the table is unchanged.

## 3. Full loop with a real model

Point snorlax at [cliproxyapi](https://github.com/router-for-me/CLIProxyAPI) authenticated
against a Claude subscription:

```
cli-proxy-api -claude-login          # one-time OAuth
cli-proxy-api --config config.yaml   # serves 127.0.0.1:8317
snorlax <profile>
```

Only this tier tests NL→SQL quality; tiers 1 and 2 cover the machinery around it.

## Driving the TUI non-interactively

`tmux` gives the binary a real terminal a test harness can poke:

```
tmux new-session -d -s snorlax-test -x 200 -y 45
tmux send-keys -t snorlax-test "snorlax <dsn>" Enter
tmux send-keys -t snorlax-test "biggest tables" Enter
tmux capture-pane -t snorlax-test -p
```

Note that focus moves to the results table automatically once rows land, so `tab` there
moves *back* to the prompt.
