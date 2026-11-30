"""Tests for bootlog.py. Run: /usr/bin/python3 -I tests/test_bootlog.py (offline).

Fixtures are trimmed copies of the Steam client's own logs (package lines thinned):
  fresh-live/   spike 03 r1: fresh `SteamSetup /S` install, first run WITHOUT the override (live build)
  override-r6/  spike 03 r6: already-bootstrapped install, override serving 1791918634
  fresh-pin/    WP-0R.4: fresh install, first run WITH the override (added from the real run)
"""

import importlib.util
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "bootlog.py")
FIX = os.path.join(HERE, "fixtures")
spec = importlib.util.spec_from_file_location("bootlog", TOOL)
bl = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bl)


class FreshLiveTests(unittest.TestCase):
    """Without the override every stage uses Valve's baked-in hosts: the case the pin must avoid."""

    def setUp(self):
        self.d = bl.summarize(os.path.join(FIX, "fresh-live"))

    def test_three_stages(self):
        d = self.d
        self.assertEqual(d["sessions"], 3)
        self.assertEqual(d["session.1.updater"], "May 20 2024 14:26:54")
        self.assertEqual(d["session.2.updater"], "Jan 29 2026 14:35:32")
        self.assertEqual(d["session.3.updater"], "Oct 21 2026 14:10:53")

    def test_stage1_host_is_baked_in_cdn(self):
        d = self.d
        self.assertEqual(d["stage1.hosts"], "https://cdn.steamstatic.com/client/ (baked in)")
        self.assertEqual(d["stage1.manifest_url"], "https://cdn.steamstatic.com/client/steam_client_win32")
        self.assertEqual(d["stage1.manifest_host"], "cdn.steamstatic.com")
        self.assertEqual(d["stage1.used_override"], "no")
        self.assertEqual(d["session.1.manifest_versions"], "1769731672")
        self.assertEqual(d["session.1.package_hosts"], "cdn.steamstatic.com:2")

    def test_live_fallback_is_detected(self):
        d = self.d
        self.assertEqual(d["override_sessions"], 0)
        self.assertEqual(d["cdn_win64_manifest_fetches"], 1)
        self.assertEqual(d["last_manifest_version"], "1792618285")
        self.assertEqual(d["client_versions"], "1792618285")

    def test_timings(self):
        d = self.d
        self.assertEqual(d["session.1.secs"], 21)
        self.assertEqual(d["session.1.update_complete"], "2026-11-01 19:31:38")
        self.assertEqual(d["login_window_at"], "2026-11-01 19:32:08")
        self.assertEqual(d["secs_to_login_window"], 51)  # = spike 03's "51 s on the first run"

    def test_routine_hosts_file_message_is_not_a_failure(self):
        self.assertEqual(self.d["session.1.failures"], "")


class OverrideR6Tests(unittest.TestCase):
    def setUp(self):
        self.d = bl.summarize(os.path.join(FIX, "override-r6"))

    def test_override_session(self):
        d = self.d
        self.assertEqual(d["sessions"], 1)
        self.assertEqual(
            d["session.1.hosts"],
            "http://127.0.0.1:18080/ (-overridepackageurl); https://client-update.steamstatic.com/ (baked in)",
        )
        self.assertEqual(d["override_sessions"], 1)
        self.assertEqual(d["override_manifest_fetches"], 1)
        self.assertEqual(d["cdn_win64_manifest_fetches"], 0)
        self.assertEqual(d["session.1.package_hosts"], "127.0.0.1:18080:2")
        self.assertEqual(d["last_manifest_version"], "1791918634")
        self.assertEqual(d["client_versions"], "1791918634")
        self.assertEqual(d["stage1.used_override"], "yes")
        self.assertEqual(d["secs_to_login_window"], "")  # no webhelper.txt in this fixture


class SyntheticTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def write(self, name, text):
        with open(os.path.join(self.tmp, name), "w", encoding="utf-8") as f:
            f.write(text)

    def test_failures_suppression_and_garbage(self):
        self.write("bootstrap_log.txt", "\n".join([
            "garbage before any session",
            "[2026-11-01 10:00:00] Startup - updater built May 20 2024 14:26:54",
            "[2026-11-01 10:00:00] 1. http://127.0.0.1:5, /, Realm 'steamglobal', weight was 999, source = '-overridepackageurl'",
            "[2026-11-01 10:00:00] 2. https://cdn.steamstatic.com, /client/, Realm 'steamglobal', weight was 1, source = 'baked in'",
            "[2026-11-01 10:00:00] Downloading manifest: http://127.0.0.1:5/steam_client_win32",
            "[2026-11-01 10:00:01] Download failed: http error 404",
            "[2026-11-01 10:00:01] Downloading manifest: https://cdn.steamstatic.com/client/steam_client_win32",
            "not a log line \xff",
            "[2026-11-01 10:00:09] Startup - updater built Oct 21 2026 14:10:53",
            "[2026-11-01 10:00:09] Suppressing Steam update",
        ]) + "\n")
        d = bl.summarize(self.tmp)
        self.assertEqual(d["sessions"], 2)
        self.assertEqual(d["session.1.failures"], "Download failed: http error 404")
        self.assertEqual(d["stage1.manifest_url"], "http://127.0.0.1:5/steam_client_win32")
        self.assertEqual(d["stage1.used_override"], "yes")
        self.assertEqual(d["session.1.manifest_urls"].split(), [
            "http://127.0.0.1:5/steam_client_win32", "https://cdn.steamstatic.com/client/steam_client_win32"])
        self.assertEqual(d["session.2.suppressed"], "yes")
        self.assertEqual(d["client_versions"], "")

    def test_cli_key_value_and_json(self):
        r = subprocess.run([sys.executable, "-I", TOOL, "summary", os.path.join(FIX, "fresh-live")],
                           capture_output=True, text=True, timeout=30)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(sum(1 for l in r.stdout.splitlines() if l == "cdn_win64_manifest_fetches=1"), 1)
        r = subprocess.run([sys.executable, "-I", TOOL, "summary", "--json", os.path.join(FIX, "override-r6")],
                           capture_output=True, text=True, timeout=30)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn('"override_sessions": 1', r.stdout)


@unittest.skipUnless(os.path.isdir(os.path.join(FIX, "fresh-pin")), "fresh-pin fixture not recorded yet")
class FreshPinTests(unittest.TestCase):
    """The WP-0R.4 answer, frozen: on a fresh install the override pins the non-live build."""

    def setUp(self):
        self.d = bl.summarize(os.path.join(FIX, "fresh-pin"))

    def test_acceptance_properties(self):
        d = self.d
        self.assertIn("1791918634", d["client_versions"].split())
        self.assertGreaterEqual(d["override_sessions"], 1)
        self.assertEqual(d["cdn_win64_manifest_fetches"], 0)
        self.assertEqual(d["last_manifest_version"], "1791918634")

    def test_stage1_answer_matches_the_report(self):
        with open(os.path.join(FIX, "fresh-pin", "EXPECT"), encoding="utf-8") as f:
            expect = dict(l.strip().split("=", 1) for l in f if "=" in l and not l.startswith("#"))
        for k, v in expect.items():
            self.assertEqual(str(self.d[k]), v, k)


if __name__ == "__main__":
    unittest.main(verbosity=1)
