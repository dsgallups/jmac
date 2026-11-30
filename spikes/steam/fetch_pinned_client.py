"""Spike 03 Q1: stage a pinned Windows Steam client build for `steam.exe -overridepackageurl`.

  python3 -I spikes/steam/fetch_pinned_client.py <steam_client_win64 manifest> <outdir>

Reads the client manifest (text VDF, e.g. a SteamTracking revision), downloads every package
from Valve's CDN (https://client-update.steamstatic.com/<file>), preferring the `zipvz` variant,
verifies sha2/sha2vz, and writes <outdir>/steam_client_win64 plus the packages. Only Valve's own
CDN is contacted. Prints one line per package and a summary."""
import hashlib, os, re, sys, urllib.request

CDN = "https://client-update.steamstatic.com/"


def entries(text):
    # flat scan: every block that has "file" and "sha2" (nested blocks such as steam_win64_steamrow too)
    for m in re.finditer(r'"([A-Za-z0-9_]+)"\s*\{([^{}]*)\}', text):
        kv = dict(re.findall(r'"([A-Za-z0-9_]+)"\s+"([^"]*)"', m.group(2)))
        if "file" in kv and "sha2" in kv:
            yield m.group(1), kv


def fetch(name, sha, out):
    path = os.path.join(out, name)
    if os.path.exists(path) and hashlib.sha256(open(path, "rb").read()).hexdigest() == sha:
        return "cached", os.path.getsize(path)
    h = hashlib.sha256()
    with urllib.request.urlopen(CDN + name, timeout=60) as r, open(path + ".part", "wb") as f:
        while True:
            b = r.read(1 << 20)
            if not b:
                break
            h.update(b)
            f.write(b)
    if h.hexdigest() != sha:
        os.remove(path + ".part")
        raise SystemExit(f"sha256 mismatch for {name}")
    os.replace(path + ".part", path)
    return "ok", os.path.getsize(path)


def main():
    manifest, out = sys.argv[1], sys.argv[2]
    os.makedirs(out, exist_ok=True)
    text = open(manifest, encoding="utf-8").read()
    version = re.search(r'"version"\s+"(\d+)"', text).group(1)
    total = 0
    n = 0
    for key, kv in entries(text):
        if "zipvz" in kv and "sha2vz" in kv:
            name, sha = kv["zipvz"], kv["sha2vz"]
        else:
            name, sha = kv["file"], kv["sha2"]
        st, size = fetch(name, sha, out)
        total += size
        n += 1
        print(f"{st:6} {size:>11} {key}")
    with open(os.path.join(out, "steam_client_win64"), "w", encoding="utf-8", newline="") as f:
        f.write(text)
    print(f"version {version}: {n} packages, {total} bytes, all sha256-verified")


if __name__ == "__main__":
    main()
