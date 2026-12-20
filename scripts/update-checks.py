#!/usr/bin/python3 -I
"""Count PawCommander Sparkle checks and report approximate network activity."""
import argparse
from contextlib import closing, redirect_stdout
from datetime import datetime, timedelta, timezone
import hmac
from io import StringIO
import ipaddress
import os
from pathlib import Path
import re
import secrets
import socket
import sqlite3

STATE = Path("/var/lib/pawcommander-checks")
DATABASE = STATE / "checks.sqlite3"
MESSAGE = re.compile(rb"([0-9a-fA-F.:]+) ([0-9]{1,6}(?:\.[0-9]{1,6}){2})")


def utc_day():
    return datetime.now(timezone.utc).date()


def since(today, days):
    return (today - timedelta(days=days - 1)).isoformat()


def initialize(db, today):
    with db:
        db.execute("""CREATE TABLE IF NOT EXISTS checks (
            day TEXT, network BLOB, version TEXT, hits INTEGER NOT NULL,
            PRIMARY KEY(day, network, version)
        ) WITHOUT ROWID""")
        db.execute("CREATE TABLE IF NOT EXISTS started (day TEXT PRIMARY KEY)")
        db.execute("INSERT INTO started SELECT ? WHERE NOT EXISTS (SELECT 1 FROM started)",
                   (today.isoformat(),))


def prune(db, today):
    with db:
        db.execute("DELETE FROM checks WHERE day < ?", (since(today, 30),))


def ingest(db, key, packet, today):
    # nginx's syslog header ends in the configured tag. Discard malformed packets
    # without logging their contents, even if they came from another local process.
    _, tag, message = packet.partition(b" pawcheck: ")
    match = MESSAGE.fullmatch(message)
    if not tag or not match:
        return
    try:
        address = ipaddress.ip_address(match[1].decode("ascii"))
    except ValueError:
        return
    if isinstance(address, ipaddress.IPv6Address) and address.ipv4_mapped:
        address = address.ipv4_mapped
    network = hmac.digest(key, address.packed, "sha256")[:16]
    with db:
        db.execute("""
            INSERT INTO checks VALUES (?, ?, ?, 1)
            ON CONFLICT(day, network, version) DO UPDATE SET hits = hits + 1
        """, (today.isoformat(), network, match[2].decode("ascii")))


def listen():
    if os.getenv("LISTEN_PID") != str(os.getpid()) or os.getenv("LISTEN_FDS") != "1":
        raise SystemExit("Start the collector with pawcommander-checks.socket")
    key_path = STATE / "grouping.key"
    if not DATABASE.exists() and not key_path.exists():
        with key_path.open("xb") as file:
            file.write(secrets.token_bytes(32))
    key = key_path.read_bytes()
    if len(key) != 32:
        raise SystemExit("Invalid grouping key")
    with socket.socket(fileno=3) as sock, closing(sqlite3.connect(DATABASE)) as db:
        sock.settimeout(60)
        initialize(db, utc_day())
        last_pruned = None
        while True:
            today = utc_day()
            if last_pruned != today:
                prune(db, today)
                last_pruned = today
            try:
                packet = sock.recv(512)
            except socket.timeout:
                continue
            ingest(db, key, packet, utc_day())


def totals(db, today, days):
    return db.execute("""
        SELECT COALESCE(SUM(hits), 0), COUNT(*), COUNT(*) FILTER (WHERE days >= 2)
        FROM (
            SELECT SUM(hits) AS hits, COUNT(DISTINCT day) AS days
            FROM checks WHERE day BETWEEN ? AND ? GROUP BY network
        )
    """, (since(today, days), today.isoformat())).fetchone()


def print_tables(db, today, daily, by_ip):
    start = db.execute("SELECT day FROM started").fetchone()[0]
    print(f"PawCommander · Sparkle · UTC through {today} · collecting since {start}")
    print("Period      Checks    Unique IPs    IPs on 2+ days")
    for days in (1, 7, 30):
        hits, unique, repeat = totals(db, today, days)
        returning = str(repeat) if days > 1 else "-"
        print(f"{days:>2}d     {hits:>9} {unique:>13} {returning:>17}")

    window = (since(today, 30), today.isoformat())
    if not hits:
        print("\nNo matching update checks in the last 30 days.")
        return
    print("\nVersion (30d)        Checks    Unique IPs")
    for version, hits, unique in db.execute("""
        SELECT version, SUM(hits), COUNT(DISTINCT network)
        FROM checks WHERE day BETWEEN ? AND ? GROUP BY version ORDER BY 2 DESC, 1
    """, window):
        print(f"{version:<20} {hits:>6} {unique:>13}")

    if daily:
        print("\nDay (UTC)      Checks    Unique IPs")
        rows = {day: (hits, unique) for day, hits, unique in db.execute("""
            SELECT day, SUM(hits), COUNT(DISTINCT network)
            FROM checks WHERE day BETWEEN ? AND ? GROUP BY day
        """, window)}
        for days in range(1, 31):
            day = since(today, days)
            if day < start:
                break
            hits, unique = rows.get(day, (0, 0))
            print(f"{day} {hits:>10} {unique:>13}")

    if by_ip:
        print("\nIP label (30d)    Checks    Days    Last UTC      Versions")
        for label, hits, days, last, versions in db.execute("""
            SELECT lower(substr(hex(network), 1, 12)), SUM(hits), COUNT(DISTINCT day),
                   MAX(day), GROUP_CONCAT(DISTINCT version)
            FROM checks WHERE day BETWEEN ? AND ? GROUP BY network
            ORDER BY 3 DESC, 2 DESC, 4 DESC, 1
        """, window):
            print(f"{label} {hits:>11} {days:>7}    {last}    {versions}")
    print("\nOne IP can represent multiple devices. One device can use multiple IPs.")


def report(db, today, daily=False, by_ip=False):
    # Release the read snapshot before writing to a possibly slow SSH terminal.
    output = StringIO()
    with db, redirect_stdout(output):
        db.execute("BEGIN")
        print_tables(db, today, daily, by_ip)
    print(output.getvalue(), end="")


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--listen", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--daily", action="store_true", help="Show daily counts in UTC")
    parser.add_argument("--by-ip", action="store_true", help="Group checks by pseudonymous IP label")
    args = parser.parse_args()
    if args.listen:
        listen()
    else:
        with closing(sqlite3.connect(f"file:{DATABASE}?mode=ro", uri=True)) as db:
            report(db, utc_day(), args.daily, args.by_ip)


if __name__ == "__main__":
    main()
