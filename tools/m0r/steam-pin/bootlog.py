"""WP-0R.4: read the Windows Steam client's own logs and print stable key=value evidence.

    /usr/bin/python3 -I bootlog.py summary STEAM_LOGS_DIR [--json]

STEAM_LOGS_DIR is `<prefix>/drive_c/Program Files (x86)/Steam/logs`. Reads `bootstrap_log.txt`
(required), `steamui_login.txt` and `webhelper.txt` (optional). The bootstrap log is split into
sessions at each `Startup - updater built …` line; a fresh `SteamSetup.exe /S` install shows the
2024 stage-1 updater, then the stage-2 updater, then the final client. For each session it
reports the updater build, the download host list with each host's `source`, the manifests it
downloaded (URL and version), where its package downloads went, failures, and its duration.

Keys (one per line; `session.N.*` repeats per session):
  sessions, session.N.{updater,start,end,secs,hosts,manifest_urls,manifest_versions,
  package_hosts,failures,update_complete,suppressed}, stage1.updater, stage1.hosts,
  stage1.manifest_url, stage1.manifest_host, stage1.used_override, override_sessions,
  override_manifest_fetches, cdn_win64_manifest_fetches, last_manifest_version,
  client_versions, login_window_at, bootstrap_start, secs_to_login_window.
Python 3.9 compatible, standard library only. Run with `python3 -I`.
"""

import argparse
import datetime
import json
import os
import re
import sys
import urllib.parse

TS = re.compile(r"^\[(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)\] (.*)$")
HOST = re.compile(r"^(\d+)\. (\S+), (\S+), Realm '([^']*)', weight was (\d+), source = '([^']*)'")
NEW_MANIFEST = re.compile(r"^Downloaded new manifest: (\S+) version (\d+), installed version (\d+)")
CDN_WIN64 = "client-update.steamstatic.com/steam_client_win64"
# "Failed to load cached hosts file" is routine on every start, so it is not a failure here.
FAILURE = re.compile(r"(?i)download (failed|skipped)|failed to download|http error|unable to download")


def parse_ts(s):
    return datetime.datetime.strptime(s, "%Y-%m-%d %H:%M:%S")


def read_text(path):
    # Steam writes these as UTF-8 (sometimes with stray bytes); never fail on decoding.
    with open(path, "rb") as f:
        return f.read().decode("utf-8", "replace")


def sessions(text):
    out = []
    cur = None
    for raw in text.splitlines():
        m = TS.match(raw.strip())
        if not m:
            continue
        ts, msg = m.group(1), m.group(2)
        if msg.startswith("Startup - updater built "):
            cur = {
                "updater": msg[len("Startup - updater built "):].strip(),
                "start": ts,
                "end": ts,
                "launched_with": None,
                "hosts": [],
                "manifest_urls": [],
                "manifest_versions": [],
                "package_hosts": {},
                "failures": [],
                "update_complete": None,
                "suppressed": False,
            }
            out.append(cur)
            continue
        if cur is None:
            continue
        cur["end"] = ts
        if msg.startswith("Startup - Steam Client launched with: "):
            cur["launched_with"] = msg.split(": ", 1)[1]
        elif HOST.match(msg):
            h = HOST.match(msg)
            cur["hosts"].append({"rank": int(h.group(1)), "host": h.group(2), "path": h.group(3),
                                 "weight": int(h.group(5)), "source": h.group(6)})
        elif msg.startswith("Downloading manifest: "):
            cur["manifest_urls"].append(msg.split(": ", 1)[1].strip())
        elif NEW_MANIFEST.match(msg):
            nm = NEW_MANIFEST.match(msg)
            cur["manifest_versions"].append(nm.group(2))
        elif msg.startswith("Add pending download: "):
            host = urllib.parse.urlsplit(msg.split(": ", 1)[1].strip()).netloc
            cur["package_hosts"][host] = cur["package_hosts"].get(host, 0) + 1
        elif FAILURE.search(msg):
            cur["failures"].append(msg)
        elif msg.startswith("Update complete"):
            cur["update_complete"] = ts
        elif msg.startswith("Suppressing Steam update"):
            cur["suppressed"] = True
    return out


def first_match(path, pattern):
    if not os.path.exists(path):
        return None
    for raw in read_text(path).splitlines():
        m = TS.match(raw.strip())
        if m and re.search(pattern, m.group(2)):
            return m.group(1)
    return None


def summarize(logs_dir):
    boot = read_text(os.path.join(logs_dir, "bootstrap_log.txt"))
    ss = sessions(boot)
    d = {"sessions": len(ss)}
    for i, s in enumerate(ss, 1):
        p = "session.%d." % i
        d[p + "updater"] = s["updater"]
        d[p + "start"] = s["start"]
        d[p + "end"] = s["end"]
        d[p + "secs"] = int((parse_ts(s["end"]) - parse_ts(s["start"])).total_seconds())
        d[p + "hosts"] = "; ".join("%s%s (%s)" % (h["host"], h["path"], h["source"]) for h in s["hosts"])
        d[p + "manifest_urls"] = " ".join(s["manifest_urls"])
        d[p + "manifest_versions"] = " ".join(s["manifest_versions"])
        d[p + "package_hosts"] = " ".join("%s:%d" % kv for kv in sorted(s["package_hosts"].items()))
        d[p + "failures"] = " | ".join(s["failures"])
        d[p + "update_complete"] = s["update_complete"] or ""
        d[p + "suppressed"] = "yes" if s["suppressed"] else "no"
    if ss:
        s1 = ss[0]
        url = s1["manifest_urls"][0] if s1["manifest_urls"] else ""
        d["stage1.updater"] = s1["updater"]
        d["stage1.hosts"] = d["session.1.hosts"]
        d["stage1.manifest_url"] = url
        d["stage1.manifest_host"] = urllib.parse.urlsplit(url).netloc if url else ""
        d["stage1.used_override"] = "yes" if url.startswith(("http://127.0.0.1", "http://localhost")) else "no"
        d["bootstrap_start"] = s1["start"]
    d["override_sessions"] = sum(1 for s in ss if any(h["source"] == "-overridepackageurl" for h in s["hosts"]))
    d["override_manifest_fetches"] = sum(
        1 for s in ss for u in s["manifest_urls"] if u.startswith(("http://127.0.0.1", "http://localhost")))
    d["cdn_win64_manifest_fetches"] = boot.count(CDN_WIN64)
    versions = [v for s in ss for v in s["manifest_versions"]]
    d["last_manifest_version"] = versions[-1] if versions else ""

    login = os.path.join(logs_dir, "steamui_login.txt")
    cv = []
    if os.path.exists(login):
        cv = re.findall(r"Client version: (\d+)", read_text(login))
    d["client_versions"] = " ".join(cv)
    lw = first_match(os.path.join(logs_dir, "webhelper.txt"), r"'Sign in to': WasHidden 0")
    d["login_window_at"] = lw or ""
    if lw and ss:
        d["secs_to_login_window"] = int((parse_ts(lw) - parse_ts(ss[0]["start"])).total_seconds())
    else:
        d["secs_to_login_window"] = ""
    return d


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("summary")
    s.add_argument("logs_dir")
    s.add_argument("--json", action="store_true")
    a = p.parse_args(argv)
    d = summarize(a.logs_dir)
    if a.json:
        print(json.dumps(d, indent=2, sort_keys=False))
    else:
        for k, v in d.items():
            print("%s=%s" % (k, v))
    return 0


if __name__ == "__main__":
    sys.exit(main())
