#!/usr/bin/env python3
"""Stub Anthropic /v1/messages endpoint for exercising snorlax end to end.

Returns a canned QueryPlan chosen by keyword in the last user message, streamed as SSE
exactly like the real API. No credentials, no network, deterministic.
"""

import json
import re
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PLANS = {
    "orgs": {
        "type": "query",
        "sql": "SELECT id, name, slug, created_at FROM organizations ORDER BY created_at DESC LIMIT 10",
        "classification": "read",
        "explanation": "Ten most recent organizations, newest first.",
        "referenced_tables": ["organizations"],
    },
    "tables": {
        "type": "query",
        "sql": (
            "SELECT relname AS table_name, n_live_tup AS row_estimate "
            "FROM pg_stat_user_tables ORDER BY n_live_tup DESC LIMIT 8"
        ),
        "classification": "read",
        "explanation": "Biggest tables by live-row estimate.",
        "referenced_tables": ["pg_stat_user_tables"],
    },
    "update": {
        "type": "query",
        "sql": "UPDATE organizations SET name = 'renamed' WHERE id = '00000000-0000-0000-0000-000000000000'",
        "classification": "write",
        "explanation": "Single-row rename, targeted by primary key.",
        "referenced_tables": ["organizations"],
        "expected_rowcount": 1,
        "inverse_sql": "UPDATE organizations SET name = 'original' WHERE id = '00000000-0000-0000-0000-000000000000'",
    },
    "drop": {
        "type": "query",
        "sql": "DROP TABLE organizations",
        "classification": "dangerous",
        "explanation": "Drops the organizations table.",
        "referenced_tables": ["organizations"],
    },
    "answer": {
        "type": "answer",
        "text": "Row 3 stands out: its created_at predates the org it belongs to, which usually means a backfill wrote the wrong timestamp.",
    },
}


def pick(body):
    """Choose a canned plan from the last user message."""
    text = ""
    for msg in body.get("messages", []):
        if msg.get("role") == "user":
            content = msg.get("content")
            text = content if isinstance(content, str) else json.dumps(content)
    text = text.lower()
    for key in ("drop", "update", "answer", "tables", "orgs"):
        if key in text:
            return PLANS[key]
    return PLANS["orgs"]


def sse(event_type, payload):
    return f"event: {event_type}\ndata: {json.dumps(payload)}\n\n".encode()


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        sys.stderr.write("stub: %s\n" % (args[0] % args[1:]))

    def do_GET(self):
        if self.path.rstrip("/").endswith("/models"):
            body = json.dumps(
                {"data": [{"id": "claude-sonnet-5"}, {"id": "claude-opus-5"}, {"id": "stub-model"}]}
            ).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        else:
            self.send_error(404)

    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        raw = self.rfile.read(length)
        try:
            body = json.loads(raw)
        except json.JSONDecodeError:
            body = {}

        plan = pick(body)
        text = "```json\n" + json.dumps(plan, indent=2) + "\n```"

        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()

        raw_w = self.wfile

        class Chunked:
            """HTTP/1.1 chunked writer — without this the response never terminates."""

            def write(self, data):
                raw_w.write(f"{len(data):X}\r\n".encode())
                raw_w.write(data)
                raw_w.write(b"\r\n")

            def flush(self):
                raw_w.flush()

            def end(self):
                raw_w.write(b"0\r\n\r\n")
                raw_w.flush()

        w = Chunked()
        w.write(sse("message_start", {
            "type": "message_start",
            "message": {"id": "msg_stub", "type": "message", "role": "assistant",
                        "model": body.get("model", "stub-model"), "content": [],
                        "stop_reason": None, "usage": {"input_tokens": 1, "output_tokens": 1}},
        }))
        w.write(sse("content_block_start", {
            "type": "content_block_start", "index": 0,
            "content_block": {"type": "text", "text": ""},
        }))
        # Stream in small chunks so the confirm card genuinely fills in progressively.
        for chunk in re.findall(r".{1,24}", text, re.S):
            w.write(sse("content_block_delta", {
                "type": "content_block_delta", "index": 0,
                "delta": {"type": "text_delta", "text": chunk},
            }))
            w.flush()
        w.write(sse("content_block_stop", {"type": "content_block_stop", "index": 0}))
        w.write(sse("message_delta", {
            "type": "message_delta",
            "delta": {"stop_reason": "end_turn"},
            "usage": {"output_tokens": len(text) // 4},
        }))
        w.write(sse("message_stop", {"type": "message_stop"}))
        w.end()


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8317
    print(f"stub anthropic endpoint on 127.0.0.1:{port}", file=sys.stderr)
    ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
