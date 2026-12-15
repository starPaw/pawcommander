#!/usr/bin/env python3
"""Receive opt-in installation heartbeats and report aggregate usage."""
import argparse
from contextlib import closing, contextmanager
from datetime import date, timedelta
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
import re
import sqlite3

INSTALLATION = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}")
VERSION = re.compile(r"[0-9]{1,6}\.[0-9]{1,6}\.[0-9]{1,6}")


@contextmanager
def connect(path):
    # The connection's own context manager commits or rolls back, but leaves it open.
    with closing(sqlite3.connect(path)) as db, db:
        db.execute("""
            CREATE TABLE IF NOT EXISTS installations (
                id TEXT PRIMARY KEY, version TEXT NOT NULL, last_seen TEXT NOT NULL
            )
        """)
        db.execute("CREATE INDEX IF NOT EXISTS by_last_seen ON installations(last_seen)")
        yield db


def since(today, days):
    return (today - timedelta(days=days - 1)).isoformat()


def ingest(path, body, today):
    row = json.loads(body)
    if not isinstance(row, dict) or set(row) != {"installation", "version"}:
        raise ValueError("Invalid heartbeat")
    installation, version = row["installation"], row["version"]
    if not isinstance(installation, str) or not INSTALLATION.fullmatch(installation):
        raise ValueError("Invalid installation ID")
    if not isinstance(version, str) or not VERSION.fullmatch(version):
        raise ValueError("Invalid version")
    with connect(path) as db:
        db.execute("""
            INSERT INTO installations VALUES (?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET version = excluded.version, last_seen = excluded.last_seen
            WHERE excluded.last_seen >= installations.last_seen
        """, (installation, version, today.isoformat()))
        db.execute("DELETE FROM installations WHERE last_seen < ?", (since(today, 90),))


def report(path, today):
    with connect(path) as db:
        # All counts must reflect one snapshot, including during incoming updates.
        db.execute("BEGIN")
        active = {
            f"active_{days}d": db.execute(
                "SELECT COUNT(*) FROM installations WHERE last_seen >= ?",
                (since(today, days),),
            ).fetchone()[0]
            for days in (7, 30)
        }
        active["versions_30d"] = dict(db.execute("""
            SELECT version, COUNT(*) FROM installations
            WHERE last_seen >= ? GROUP BY version ORDER BY version
        """, (since(today, 30),)))
    return active


class Receiver(BaseHTTPRequestHandler):
    timeout = 10

    def log_message(self, *_):
        # Keep identifiers, client addresses and request data out of access logs.
        pass

    def do_POST(self):
        if self.path != "/metrics/v1/heartbeat":
            self.send_error(404)
            return
        try:
            length = int(self.headers.get("Content-Length", "0"))
            if not 0 < length <= 256:
                self.send_error(413)
                return
            body = self.rfile.read(length)
            if len(body) != length:
                self.send_error(400)
                return
            ingest(self.server.database, body, date.today())
        except ValueError:
            self.send_error(400)
        except (OSError, sqlite3.Error):
            self.send_error(503)
        else:
            self.send_response(204)
            self.end_headers()


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--db", required=True, help="SQLite database path")
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument("command", choices=["serve", "report"])
    args = parser.parse_args()
    if args.command == "report":
        print(json.dumps(report(args.db, date.today()), indent=2))
    else:
        # Fail at startup if the database cannot be initialized.
        with connect(args.db) as db:
            db.execute("BEGIN IMMEDIATE")
        with ThreadingHTTPServer(("127.0.0.1", args.port), Receiver) as server:
            server.database = args.db
            server.serve_forever()


if __name__ == "__main__":
    main()
