"""WP-0R.4: localhost HTTP/1.1 package server for `steam.exe -overridepackageurl`.

    /usr/bin/python3 -I pkgserver.py verify --dir DIR --expect-version N --expect-sha256 HEX
    /usr/bin/python3 -I pkgserver.py serve  --dir DIR --expect-version N --expect-sha256 HEX \
        [--port 0] --port-file FILE --log FILE --deadline SECS
    /usr/bin/python3 -I pkgserver.py stats  --log FILE

DIR holds a pinned `steam_client_win64` manifest (Valve's signed text VDF, served byte for byte)
and package files fetched from client-update.steamstatic.com. Before serving anything:
  * the manifest's sha256 must equal --expect-sha256 and its "version" must equal --expect-version;
  * every regular file in DIR is hashed, and a manifest name (`file` or `zipvz`) is routable only
    when some file in DIR has exactly that name's sha256 (`sha2` or `sha2vz`). Routing is
    content-addressed, so an alias such as `steam_win64.zip.vz.<h>` (same bytes as the realm's
    `steam_win64_steamrow.zip.vz.<h>`) is served from the one verified file;
  * every manifest package must have at least one routable variant, or the server refuses to start.

Serving: binds 127.0.0.1 only, speaks HTTP/1.1 with keep-alive and exact Content-Length (Steam's
bootstrapper fails with `http error 0` against an HTTP/1.0 server, spike 03 r4), GET and HEAD only,
single byte ranges. Any path that is not exactly `/<routable name>` gets 404 and is logged, so the
log shows every request the bootstrapper made, including ones we deliberately do not answer
(e.g. `/steam_client_win32`). The server exits on its own after --deadline seconds or on SIGTERM.
Each request is one JSON line in --log.

Python 3.9 compatible, standard library only. Run with `python3 -I`.
"""

import argparse
import hashlib
import http.server
import json
import os
import re
import signal
import socketserver
import stat
import sys
import threading
import time
import urllib.parse

MANIFEST_NAME = "steam_client_win64"
SAFE_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
CHUNK = 1 << 20


class VdfError(ValueError):
    pass


def _tokens(text):
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        if c in " \t\r\n":
            i += 1
        elif c == "/" and text.startswith("//", i):
            j = text.find("\n", i)
            i = n if j < 0 else j + 1
        elif c in "{}":
            yield c, c
            i += 1
        elif c == '"':
            out = []
            i += 1
            while True:
                if i >= n:
                    raise VdfError("unterminated string")
                c = text[i]
                if c == "\\" and i + 1 < n:
                    nxt = text[i + 1]
                    out.append({"n": "\n", "t": "\t", "\\": "\\", '"': '"'}.get(nxt, "\\" + nxt))
                    i += 2
                elif c == '"':
                    i += 1
                    break
                else:
                    out.append(c)
                    i += 1
            yield "s", "".join(out)
        else:
            j = i
            while j < n and text[j] not in ' \t\r\n{}"':
                j += 1
            yield "s", text[i:j]
            i = j


def parse_vdf(text):
    """Parse Valve's text KeyValues into nested dicts. Duplicate keys keep the first value."""
    root = {}
    stack = [root]
    key = None
    for kind, val in _tokens(text):
        if kind == "s":
            if key is None:
                key = val
            else:
                stack[-1].setdefault(key, val)
                key = None
        elif kind == "{":
            if key is None:
                raise VdfError("'{' without a key")
            child = {}
            existing = stack[-1].setdefault(key, child)
            stack.append(existing if isinstance(existing, dict) else child)
            key = None
        else:
            if key is not None:
                raise VdfError("key %r without a value before '}'" % key)
            if len(stack) == 1:
                raise VdfError("unbalanced '}'")
            stack.pop()
    if key is not None or len(stack) != 1:
        raise VdfError("unexpected end of input")
    return root


def manifest_version(tree):
    for v in tree.values():
        if isinstance(v, dict) and isinstance(v.get("version"), str):
            return v["version"]
    raise VdfError("manifest has no version")


def manifest_packages(tree):
    """Yield (package_path, [(name, sha256), ...]) for every block with `file` and `sha2`."""

    def walk(node, path):
        if "file" in node and "sha2" in node:
            variants = [(node["file"], node["sha2"].lower())]
            if "zipvz" in node and "sha2vz" in node:
                variants.append((node["zipvz"], node["sha2vz"].lower()))
            yield "/".join(path), variants
        for k, v in node.items():
            if isinstance(v, dict):
                yield from walk(v, path + [k])

    for k, v in tree.items():
        if isinstance(v, dict) and "version" in v:
            yield from walk(v, [k])


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while True:
            b = f.read(CHUNK)
            if not b:
                break
            h.update(b)
    return h.hexdigest()


class Catalog:
    """The verified route table: request name -> absolute file path."""

    def __init__(self, directory, expect_version, expect_sha256):
        self.dir = os.path.abspath(directory)
        mpath = os.path.join(self.dir, MANIFEST_NAME)
        st = os.lstat(mpath)
        if not stat.S_ISREG(st.st_mode):
            raise SystemExit("refusing: %s is not a regular file" % mpath)
        self.manifest_sha256 = sha256_file(mpath)
        if self.manifest_sha256 != expect_sha256.lower():
            raise SystemExit(
                "refusing: manifest sha256 %s != pinned %s" % (self.manifest_sha256, expect_sha256)
            )
        with open(mpath, encoding="utf-8") as f:
            tree = parse_vdf(f.read())
        self.version = manifest_version(tree)
        if self.version != str(expect_version):
            raise SystemExit("refusing: manifest version %s != pinned %s" % (self.version, expect_version))

        by_sha = {}
        for name in sorted(os.listdir(self.dir)):
            path = os.path.join(self.dir, name)
            if name == MANIFEST_NAME or name.startswith(".") or name.endswith(".part"):
                continue
            if not stat.S_ISREG(os.lstat(path).st_mode):  # no symlinks out of DIR
                continue
            by_sha.setdefault(sha256_file(path), path)

        self.routes = {MANIFEST_NAME: mpath}
        self.aliases = []
        self.packages = 0
        self.missing = []
        self.unrouted_names = []
        used = set()
        for pkg, variants in manifest_packages(tree):
            self.packages += 1
            routed = False
            for name, sha in variants:
                if not SAFE_NAME.match(name):
                    raise SystemExit("refusing: unsafe package name %r in manifest" % name)
                path = by_sha.get(sha)
                if path is None:
                    self.unrouted_names.append(name)
                    continue
                self.routes[name] = path
                used.add(path)
                routed = True
                if os.path.basename(path) != name:
                    self.aliases.append((name, os.path.basename(path)))
            if not routed:
                self.missing.append(pkg)
        self.unused_files = sorted(os.path.basename(p) for p in set(by_sha.values()) - used)
        self.bytes = sum(os.path.getsize(p) for p in set(self.routes.values()))

    def summary(self):
        return [
            "manifest_version=%s" % self.version,
            "manifest_sha256=%s" % self.manifest_sha256,
            "packages=%d" % self.packages,
            "routes=%d" % len(self.routes),
            "aliases=%d" % len(self.aliases),
            "missing_packages=%d" % len(self.missing),
            "unused_files=%d" % len(self.unused_files),
            "bytes_routable=%d" % self.bytes,
        ] + ["alias=%s -> %s" % a for a in self.aliases] + ["missing=%s" % m for m in self.missing]


def parse_range(header, size):
    """Return (start, end_inclusive), None for 'serve the whole file', or 'invalid' for 416."""
    if not header or not header.startswith("bytes=") or "," in header:
        return None
    spec = header[6:].strip()
    m = re.match(r"^(\d*)-(\d*)$", spec)
    if not m or (m.group(1) == "" and m.group(2) == ""):
        return None
    if m.group(1) == "":
        n = int(m.group(2))
        if n == 0:
            return "invalid"
        return max(0, size - n), size - 1
    start = int(m.group(1))
    end = int(m.group(2)) if m.group(2) else size - 1
    if start >= size or end < start:
        return "invalid"
    return start, min(end, size - 1)


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "wintomac-m0r-pkgserver/1"
    sys_version = ""

    def log_message(self, fmt, *args):  # silence stderr; we log JSON ourselves
        pass

    def _log(self, status, sent, t0, note=None):
        rec = {
            "ts": time.strftime("%Y-%m-%dT%H:%M:%S", time.localtime()),
            "method": self.command,
            "path": self.path,
            "status": status,
            "bytes": sent,
            "ms": int((time.monotonic() - t0) * 1000),
            "range": self.headers.get("Range"),
            "ua": self.headers.get("User-Agent"),
        }
        if note:
            rec["note"] = note
        self.server.write_log(rec)

    def _plain(self, status, body, t0, extra=None, note=None):
        data = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)
        self._log(status, 0 if self.command == "HEAD" else len(data), t0, note)

    def _serve(self):
        t0 = time.monotonic()
        name = urllib.parse.unquote(urllib.parse.urlsplit(self.path).path)
        if not name.startswith("/"):
            return self._plain(400, "bad request\n", t0)
        path = self.server.catalog.routes.get(name[1:])
        if path is None:
            return self._plain(404, "not served here\n", t0, note="not-allowlisted")
        size = os.path.getsize(path)
        rng = parse_range(self.headers.get("Range"), size)
        if rng == "invalid":
            return self._plain(416, "bad range\n", t0, {"Content-Range": "bytes */%d" % size})
        start, end = (0, size - 1) if rng is None else rng
        length = end - start + 1 if size else 0
        self.send_response(200 if rng is None else 206)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(length))
        self.send_header("Accept-Ranges", "bytes")
        if rng is not None:
            self.send_header("Content-Range", "bytes %d-%d/%d" % (start, end, size))
        self.end_headers()
        sent = 0
        if self.command != "HEAD":
            with open(path, "rb") as f:
                f.seek(start)
                left = length
                while left > 0:
                    b = f.read(min(CHUNK, left))
                    if not b:
                        break
                    self.wfile.write(b)
                    sent += len(b)
                    left -= len(b)
        self._log(200 if rng is None else 206, sent, t0)

    def do_GET(self):
        self._serve()

    def do_HEAD(self):
        self._serve()


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, port, catalog, log_path):
        self.catalog = catalog
        self._log_lock = threading.Lock()
        self._log_f = open(log_path, "a", encoding="utf-8") if log_path else None
        super().__init__(("127.0.0.1", port), Handler)

    def write_log(self, rec):
        if self._log_f is None:
            return
        with self._log_lock:
            self._log_f.write(json.dumps(rec, sort_keys=True) + "\n")
            self._log_f.flush()

    def server_close(self):
        super().server_close()
        if self._log_f is not None:
            self._log_f.close()


def write_atomic(path, text):
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(text)
    os.replace(tmp, path)


def cmd_verify(a):
    cat = Catalog(a.dir, a.expect_version, a.expect_sha256)
    print("\n".join(cat.summary()))
    return 1 if cat.missing else 0


def cmd_serve(a):
    cat = Catalog(a.dir, a.expect_version, a.expect_sha256)
    print("\n".join(cat.summary()), flush=True)
    if cat.missing:
        print("refusing: %d manifest packages have no verified file" % len(cat.missing), file=sys.stderr)
        return 1
    srv = Server(a.port, cat, a.log)
    port = srv.server_address[1]
    srv.write_log({"ts": time.strftime("%Y-%m-%dT%H:%M:%S"), "event": "start", "port": port,
                   "version": cat.version, "routes": len(cat.routes), "deadline_s": a.deadline})

    def stop(reason):
        srv.write_log({"ts": time.strftime("%Y-%m-%dT%H:%M:%S"), "event": "stop", "reason": reason})
        threading.Thread(target=srv.shutdown, daemon=True).start()

    timer = threading.Timer(a.deadline, stop, args=("deadline",))
    timer.daemon = True
    timer.start()
    signal.signal(signal.SIGTERM, lambda *_: stop("sigterm"))
    signal.signal(signal.SIGINT, lambda *_: stop("sigint"))
    if a.port_file:
        write_atomic(a.port_file, "%d\n" % port)
    print("port=%d" % port, flush=True)
    try:
        srv.serve_forever(poll_interval=0.2)
    finally:
        timer.cancel()
        srv.server_close()
    return 0


def load_log(path):
    recs = []
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if line:
                recs.append(json.loads(line))
    return recs


def log_stats(recs, ignore_ua=("wintomac-preflight",)):
    reqs = [r for r in recs if "method" in r and (r.get("ua") or "") not in ignore_ua]
    ok = [r for r in reqs if r["status"] in (200, 206)]
    names = lambda rs: sorted({urllib.parse.urlsplit(r["path"]).path.lstrip("/") for r in rs})
    out = [
        "requests=%d" % len(reqs),
        "served=%d" % len(ok),
        "not_found=%d" % sum(1 for r in reqs if r["status"] == 404),
        "bytes_served=%d" % sum(r["bytes"] for r in ok),
        "manifest_requests=%d" % sum(1 for r in reqs if r["path"].split("?")[0] == "/" + MANIFEST_NAME),
        "packages_served=%d" % len([n for n in names(ok) if n != MANIFEST_NAME]),
    ]
    if reqs:
        out.append("first_request=%s" % reqs[0]["ts"])
        out.append("last_request=%s" % reqs[-1]["ts"])
    out += ["not_found_path=%s" % p for p in names([r for r in reqs if r["status"] == 404])]
    return out


def cmd_stats(a):
    print("\n".join(log_stats(load_log(a.log))))
    return 0


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = p.add_subparsers(dest="cmd", required=True)
    for name in ("verify", "serve"):
        s = sub.add_parser(name)
        s.add_argument("--dir", required=True)
        s.add_argument("--expect-version", required=True)
        s.add_argument("--expect-sha256", required=True)
        if name == "serve":
            s.add_argument("--port", type=int, default=0)
            s.add_argument("--port-file")
            s.add_argument("--log")
            s.add_argument("--deadline", type=float, required=True)
    s = sub.add_parser("stats")
    s.add_argument("--log", required=True)
    a = p.parse_args(argv)
    return {"verify": cmd_verify, "serve": cmd_serve, "stats": cmd_stats}[a.cmd](a)


if __name__ == "__main__":
    sys.exit(main())
