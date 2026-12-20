"""Exercise the server collector without nginx or production data."""
from contextlib import redirect_stdout
from datetime import date, timedelta
import importlib.util
from io import StringIO
from pathlib import Path
import sqlite3
import unittest

script = Path(__file__).resolve().parents[1] / "scripts" / "update-checks.py"
spec = importlib.util.spec_from_file_location("update_checks", script)
checks = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checks)


class CheckTests(unittest.TestCase):
    today = date(2026, 3, 5)
    key = bytes(range(32))

    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        checks.initialize(self.db, self.today - timedelta(days=40))

    def add(self, address, ago=0, version="0.5.0"):
        packet = f"<190>Mar  5 10:11:12 pawcheck: {address} {version}".encode()
        checks.ingest(self.db, self.key, packet, self.today - timedelta(days=ago))

    def test_calendar_boundaries_and_retention(self):
        for ago in (0, 0, 6, 7, 29, 30):
            self.add("192.0.2.1", ago)
        self.add("2001:db8::1", 7)
        self.add("192.0.2.3", 30)
        self.assertEqual(checks.totals(self.db, self.today, 1), (2, 1, 0))
        self.assertEqual(checks.totals(self.db, self.today, 7), (3, 1, 1))
        self.assertEqual(checks.totals(self.db, self.today, 30), (6, 2, 1))
        checks.prune(self.db, self.today)
        self.assertEqual(self.db.execute("SELECT SUM(hits) FROM checks").fetchone(), (6,))
        checks.prune(self.db, self.today + timedelta(days=30))
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM checks").fetchone(), (0,))

    def test_networks_across_versions_and_address_formats(self):
        self.add("192.0.2.1")
        self.add("::ffff:192.0.2.1", version="0.6.0")
        self.add("2001:db8::1")
        self.add("2001:0db8::1", 1)
        self.assertEqual(checks.totals(self.db, self.today, 7), (4, 2, 1))
        output = StringIO()
        with redirect_stdout(output):
            checks.report(self.db, self.today, daily=True, by_ip=True)
        text = output.getvalue()
        self.assertNotIn("192.0.2.", text)
        self.assertNotIn("2001:", text)
        self.assertRegex(text, r"0\.5\.0\s+3\s+2\n")
        self.assertRegex(text, r"2026-03-05\s+3\s+2\n")
        self.assertRegex(text, r"2026-03-03\s+0\s+0\n")
        self.assertRegex(text, r"[a-f0-9]{12}\s+2\s+1\s+2026-03-05\s+0\.5\.0,0\.6\.0")
        self.assertEqual(self.db.execute(
            "SELECT DISTINCT typeof(network), length(network) FROM checks"
        ).fetchall(), [("blob", 16)])

    def test_invalid_messages_and_empty_report(self):
        for packet in (b"", b"bad: 192.0.2.1 0.5.0", b"sys pawcheck: 192.0.2.1 0.5.0 extra",
                       b"sys pawcheck: \xff 0.5.0", b"sys pawcheck: 127.0.0.1 1.0.x"):
            checks.ingest(self.db, self.key, packet, self.today)
        self.assertEqual(checks.totals(self.db, self.today, 30), (0, 0, 0))
        output = StringIO()
        with redirect_stdout(output):
            checks.report(self.db, self.today, daily=True, by_ip=True)
        self.assertIn("No matching update checks", output.getvalue())
        self.assertFalse(self.db.in_transaction)

    def test_restart_preserves_first_day_and_group(self):
        self.add("192.0.2.99", 1)
        checks.initialize(self.db, self.today)
        self.add("192.0.2.99")
        self.assertEqual(checks.totals(self.db, self.today, 7), (2, 1, 1))
        self.assertEqual(self.db.execute("SELECT day FROM started").fetchall(),
                         [((self.today - timedelta(days=40)).isoformat(),)])


if __name__ == "__main__":
    unittest.main()
