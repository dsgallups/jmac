"""Tests for pkgserver.py. Run: /usr/bin/python3 -I tests/test_pkgserver.py (offline, < 10 s)."""

import hashlib
import http.client
import importlib.util
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "pkgserver.py")
spec = importlib.util.spec_from_file_location("pkgserver", TOOL)
ps = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ps)


def sha(b):
    return hashlib.sha256(b).hexdigest()


BINS = os.urandom(200_000)          # bins_win64 zipvz variant (on disk)
UI = b"steamui package bytes\n" * 1000
ROW = b"steamrow bootstrapper package"  # served under two names (realm package and alias)
MOVIES_PLAIN = b"movies, no zipvz variant"

MANIFEST = """// comment line, like some SteamTracking dumps
"win64"
{
\t"version"\t\t"1791918634"
\t"bins_win64"
\t{
\t\t"file"\t\t"bins_win64.zip.0ed6"
\t\t"size"\t\t"999"
\t\t"sha2"\t\t"%(nope)s"
\t\t"zipvz"\t\t"bins_win64.zip.vz.62fe_200000"
\t\t"sha2vz"\t\t"%(bins)s"
\t}
\t"steamui_websrc_all"
\t{
\t\t"file"\t\t"steamui_websrc_all.zip.1025"
\t\t"sha2"\t\t"%(ui)s"
\t}
\t"steamui_websrc_movies_all"
\t{
\t\t"file"\t\t"steamui_websrc_movies_all.zip.40e7"
\t\t"sha2"\t\t"%(movies)s"
\t}
\t"steam_win64"
\t{
\t\t"steamrow"
\t\t{
\t\t\t"file"\t\t"steam_win64_steamrow.zip.df4f"
\t\t\t"sha2"\t\t"%(nope)s"
\t\t\t"zipvz"\t\t"steam_win64_steamrow.zip.vz.ac16_29"
\t\t\t"sha2vz"\t\t"%(row)s"
\t\t\t"IsBootstrapperPackage"\t\t"1"
\t\t}
\t\t"file"\t\t"steam_win64.zip.df4f"
\t\t"sha2"\t\t"%(nope)s"
\t\t"zipvz"\t\t"steam_win64.zip.vz.ac16_29"
\t\t"sha2vz"\t\t"%(row)s"
\t}
}
"kvsignatures"
{
\t"win64"\t\t"4233abc \\"quoted\\""
}
""" % {"nope": "0" * 64, "bins": sha(BINS), "ui": sha(UI), "movies": sha(MOVIES_PLAIN), "row": sha(ROW)}


def make_dir(root, manifest=MANIFEST, skip=()):
    d = os.path.join(root, "pkgs")
    os.makedirs(d)
    files = {
        "bins_win64.zip.vz.62fe_200000": BINS,
        "steamui_websrc_all.zip.1025": UI,
        "steamui_websrc_movies_all.zip.40e7": MOVIES_PLAIN,
        "steam_win64_steamrow.zip.vz.ac16_29": ROW,
    }
    for name, data in files.items():
        if name not in skip:
            with open(os.path.join(d, name), "wb") as f:
                f.write(data)
    with open(os.path.join(d, ps.MANIFEST_NAME), "w", encoding="utf-8", newline="") as f:
        f.write(manifest)
    return d, sha(manifest.encode())


class VdfTests(unittest.TestCase):
    def test_nested_comments_escapes(self):
        t = ps.parse_vdf(MANIFEST)
        self.assertEqual(ps.manifest_version(t), "1791918634")
        self.assertEqual(t["kvsignatures"]["win64"], '4233abc "quoted"')
        self.assertEqual(t["win64"]["steam_win64"]["steamrow"]["IsBootstrapperPackage"], "1")
        pkgs = dict(ps.manifest_packages(t))
        self.assertEqual(
            sorted(pkgs),
            ["win64/bins_win64", "win64/steam_win64", "win64/steam_win64/steamrow",
             "win64/steamui_websrc_all", "win64/steamui_websrc_movies_all"],
        )
        self.assertEqual(len(pkgs["win64/bins_win64"]), 2)
        self.assertEqual(len(pkgs["win64/steamui_websrc_all"]), 1)

    def test_errors(self):
        for bad in ['"a" {', '"a" { "b" }', "}", '"a" "b" "c"', '"unterminated']:
            with self.assertRaises(ps.VdfError, msg=bad):
                ps.parse_vdf(bad)
        with self.assertRaises(ps.VdfError):
            ps.manifest_version(ps.parse_vdf('"x" { "y" "z" }'))

    def test_real_pinned_manifest_if_present(self):
        p = os.path.join(os.environ.get("HOME", ""), "Library/Application Support/wintomac-dev/downloads/"
                         "steam-client-pinned/1791918634/steam_client_win64")
        if not os.path.exists(p):
            self.skipTest("pinned manifest not staged on this machine")
        with open(p, encoding="utf-8") as f:
            t = ps.parse_vdf(f.read())
        self.assertEqual(ps.manifest_version(t), "1791918634")
        self.assertEqual(len(list(ps.manifest_packages(t))), 20)


class CatalogTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_routes_aliases_and_unrouted(self):
        d, msha = make_dir(self.tmp)
        os.symlink("/etc/hosts", os.path.join(d, "steam_win64.zip.vz.ac16_29"))  # never followed
        c = ps.Catalog(d, "1791918634", msha.upper())
        self.assertEqual(c.version, "1791918634")
        self.assertEqual(c.packages, 5)
        self.assertEqual(c.missing, [])
        self.assertEqual(
            sorted(c.routes),
            sorted([ps.MANIFEST_NAME, "bins_win64.zip.vz.62fe_200000", "steamui_websrc_all.zip.1025",
                    "steamui_websrc_movies_all.zip.40e7", "steam_win64_steamrow.zip.vz.ac16_29",
                    "steam_win64.zip.vz.ac16_29"]),
        )
        self.assertEqual(c.routes["steam_win64.zip.vz.ac16_29"], os.path.join(d, "steam_win64_steamrow.zip.vz.ac16_29"))
        self.assertEqual(c.aliases, [("steam_win64.zip.vz.ac16_29", "steam_win64_steamrow.zip.vz.ac16_29")])
        self.assertIn("bins_win64.zip.0ed6", c.unrouted_names)
        self.assertIn("missing_packages=0", c.summary())

    def test_refuses_wrong_pin_or_version(self):
        d, msha = make_dir(self.tmp)
        with self.assertRaises(SystemExit):
            ps.Catalog(d, "1791918634", "f" * 64)
        with self.assertRaises(SystemExit):
            ps.Catalog(d, "1792618285", msha)

    def test_missing_package_reported(self):
        d, msha = make_dir(self.tmp, skip=("steamui_websrc_all.zip.1025",))
        c = ps.Catalog(d, "1791918634", msha)
        self.assertEqual(c.missing, ["win64/steamui_websrc_all"])

    def test_tampered_package_is_not_routed(self):
        d, msha = make_dir(self.tmp)
        with open(os.path.join(d, "bins_win64.zip.vz.62fe_200000"), "r+b") as f:
            f.write(b"X")
        c = ps.Catalog(d, "1791918634", msha)
        self.assertNotIn("bins_win64.zip.vz.62fe_200000", c.routes)
        self.assertEqual(c.missing, ["win64/bins_win64"])

    def test_unsafe_name_refused(self):
        bad = MANIFEST.replace('"steamui_websrc_all.zip.1025"', '"../steamui_websrc_all.zip.1025"')
        d, msha = make_dir(self.tmp, manifest=bad)
        with self.assertRaises(SystemExit):
            ps.Catalog(d, "1791918634", msha)


class ServeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp()
        d, msha = make_dir(cls.tmp)
        cls.manifest_bytes = MANIFEST.encode()
        cls.log = os.path.join(cls.tmp, "server.log")
        cls.srv = ps.Server(0, ps.Catalog(d, "1791918634", msha), cls.log)
        cls.port = cls.srv.server_address[1]
        cls.th = threading.Thread(target=cls.srv.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        cls.th.start()

    @classmethod
    def tearDownClass(cls):
        cls.srv.shutdown()
        cls.srv.server_close()
        shutil.rmtree(cls.tmp)

    def conn(self):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        self.addCleanup(c.close)
        return c

    def test_binds_loopback_only(self):
        self.assertEqual(self.srv.server_address[0], "127.0.0.1")

    def test_http11_keepalive_two_requests_one_connection(self):
        c = self.conn()
        c.request("GET", "/steam_client_win64")
        r = c.getresponse()
        body = r.read()
        self.assertEqual((r.status, r.version), (200, 11))
        self.assertEqual(r.getheader("Content-Length"), str(len(self.manifest_bytes)))
        self.assertEqual(body, self.manifest_bytes)
        self.assertIsNone(r.getheader("Connection"))  # no 'close': the connection stays open
        sock_before = c.sock
        c.request("GET", "/bins_win64.zip.vz.62fe_200000")
        r = c.getresponse()
        self.assertEqual(r.status, 200)
        self.assertEqual(r.read(), BINS)
        self.assertIs(c.sock, sock_before)
        c.close()

    def test_alias_serves_verified_bytes(self):
        c = self.conn()
        c.request("GET", "/steam_win64.zip.vz.ac16_29")
        r = c.getresponse()
        self.assertEqual((r.status, r.read()), (200, ROW))

    def test_head(self):
        c = self.conn()
        c.request("HEAD", "/steamui_websrc_all.zip.1025")
        r = c.getresponse()
        self.assertEqual(r.status, 200)
        self.assertEqual(r.getheader("Content-Length"), str(len(UI)))
        self.assertEqual(r.read(), b"")

    def test_not_allowlisted_paths_404(self):
        for path in ["/steam_client_win32", "/", "/../steam_client_win64", "/%2e%2e/steam_client_win64",
                     "/pkgs/steam_client_win64", "/bins_win64.zip.0ed6", "//etc/hosts", "/steam_win64.zip.df4f"]:
            c = self.conn()
            c.request("GET", path)
            r = c.getresponse()
            r.read()
            self.assertEqual(r.status, 404, path)

    def test_query_string_ignored_for_routing(self):
        c = self.conn()
        c.request("GET", "/steam_client_win64?t=123")
        r = c.getresponse()
        self.assertEqual((r.status, r.read()), (200, self.manifest_bytes))

    def test_ranges(self):
        c = self.conn()
        c.request("GET", "/bins_win64.zip.vz.62fe_200000", headers={"Range": "bytes=100-199"})
        r = c.getresponse()
        self.assertEqual(r.status, 206)
        self.assertEqual(r.getheader("Content-Range"), "bytes 100-199/%d" % len(BINS))
        self.assertEqual(r.read(), BINS[100:200])
        c.request("GET", "/bins_win64.zip.vz.62fe_200000", headers={"Range": "bytes=-10"})
        r = c.getresponse()
        self.assertEqual((r.status, r.read()), (206, BINS[-10:]))
        c.request("GET", "/bins_win64.zip.vz.62fe_200000", headers={"Range": "bytes=999999-"})
        r = c.getresponse()
        r.read()
        self.assertEqual(r.status, 416)
        c.request("GET", "/bins_win64.zip.vz.62fe_200000", headers={"Range": "bytes=0-1,5-6"})
        r = c.getresponse()
        self.assertEqual((r.status, len(r.read())), (200, len(BINS)))

    def test_parse_range_unit(self):
        self.assertIsNone(ps.parse_range(None, 10))
        self.assertIsNone(ps.parse_range("items=0-1", 10))
        self.assertEqual(ps.parse_range("bytes=0-", 10), (0, 9))
        self.assertEqual(ps.parse_range("bytes=5-100", 10), (5, 9))
        self.assertEqual(ps.parse_range("bytes=-3", 10), (7, 9))
        self.assertEqual(ps.parse_range("bytes=10-", 10), "invalid")
        self.assertEqual(ps.parse_range("bytes=-0", 10), "invalid")
        self.assertEqual(ps.parse_range("bytes=4-2", 10), "invalid")

    def test_requests_are_logged_as_json(self):
        c = self.conn()
        c.request("GET", "/steam_client_win32", headers={"User-Agent": "Valve/Steam HTTP Client 1.0"})
        c.getresponse().read()
        recs = ps.load_log(self.log)
        hit = [r for r in recs if r.get("path") == "/steam_client_win32" and (r.get("ua") or "").startswith("Valve")]
        self.assertTrue(hit)
        self.assertEqual(hit[-1]["status"], 404)
        self.assertEqual(hit[-1]["note"], "not-allowlisted")


class StatsTests(unittest.TestCase):
    def test_stats(self):
        recs = [
            {"event": "start", "port": 1},
            {"method": "GET", "path": "/steam_client_win64", "status": 200, "bytes": 7379, "ts": "a", "ua": "wintomac-preflight"},
            {"method": "GET", "path": "/steam_client_win32", "status": 404, "bytes": 16, "ts": "b", "ua": "Valve"},
            {"method": "GET", "path": "/steam_client_win64", "status": 200, "bytes": 7379, "ts": "c", "ua": "Valve"},
            {"method": "GET", "path": "/bins.zip.vz.1", "status": 200, "bytes": 1000, "ts": "d", "ua": "Valve"},
            {"method": "GET", "path": "/bins.zip.vz.1", "status": 206, "bytes": 10, "ts": "e", "ua": "Valve"},
        ]
        out = ps.log_stats(recs)
        self.assertIn("requests=4", out)
        self.assertIn("served=3", out)
        self.assertIn("not_found=1", out)
        self.assertIn("bytes_served=8389", out)
        self.assertIn("manifest_requests=1", out)
        self.assertIn("packages_served=1", out)
        self.assertIn("not_found_path=steam_client_win32", out)
        self.assertIn("first_request=b", out)


class CliTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.d, self.msha = make_dir(self.tmp)

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def run_cli(self, *args, **kw):
        return subprocess.run([sys.executable, "-I", TOOL] + list(args), capture_output=True, text=True, timeout=30, **kw)

    def test_verify_exit_codes(self):
        r = self.run_cli("verify", "--dir", self.d, "--expect-version", "1791918634", "--expect-sha256", self.msha)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("routes=6", r.stdout)
        os.remove(os.path.join(self.d, "steamui_websrc_all.zip.1025"))
        r = self.run_cli("verify", "--dir", self.d, "--expect-version", "1791918634", "--expect-sha256", self.msha)
        self.assertEqual(r.returncode, 1)
        r = self.run_cli("serve", "--dir", self.d, "--expect-version", "1791918634", "--expect-sha256", self.msha,
                         "--deadline", "5")
        self.assertEqual(r.returncode, 1)
        self.assertIn("refusing", r.stderr)

    def _start(self, deadline):
        pf = os.path.join(self.tmp, "port")
        log = os.path.join(self.tmp, "log")
        p = subprocess.Popen([sys.executable, "-I", TOOL, "serve", "--dir", self.d, "--expect-version", "1791918634",
                              "--expect-sha256", self.msha, "--port-file", pf, "--log", log, "--deadline", str(deadline)],
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.addCleanup(p.stderr.close)
        self.addCleanup(p.stdout.close)
        self.addCleanup(lambda: p.poll() is None and (p.kill(), p.wait()))
        t0 = time.monotonic()
        while not os.path.exists(pf):
            self.assertIsNone(p.poll(), p.stderr.read() if p.poll() is not None else "")
            self.assertLess(time.monotonic() - t0, 10)
            time.sleep(0.05)
        with open(pf) as f:
            return p, int(f.read()), log, t0

    def test_deadline_stops_server(self):
        p, port, log, t0 = self._start(1.5)
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        c.request("GET", "/steam_client_win64")
        self.assertEqual(c.getresponse().status, 200)
        c.close()
        self.assertEqual(p.wait(timeout=10), 0)
        self.assertLess(time.monotonic() - t0, 8)
        events = [r.get("event") for r in ps.load_log(log)]
        self.assertEqual(events[0], "start")
        self.assertEqual(ps.load_log(log)[-1], {**ps.load_log(log)[-1], "event": "stop", "reason": "deadline"})
        with self.assertRaises(OSError):
            socket.create_connection(("127.0.0.1", port), timeout=1)

    def test_sigterm_stops_server(self):
        p, port, log, _ = self._start(60)
        p.send_signal(signal.SIGTERM)
        self.assertEqual(p.wait(timeout=10), 0)
        self.assertEqual(ps.load_log(log)[-1]["reason"], "sigterm")
        self.assertIn("port=%d" % port, p.stdout.read())


if __name__ == "__main__":
    unittest.main(verbosity=1)
