"""Spike 03 Q5 helper: write steamapps/appmanifest_<appid>.acf for a DepotDownloader install so the
Windows Steam client in the prefix can adopt it (to be verified in the supervised login session).

  python3 -I spikes/steam/write_acf.py --appid 356670 --name "..." --installdir "..." --buildid N \
      --manifests <dir with manifest_<depot>_<manifest>.txt from a -manifest-only pass> \
      [--depot-config <installdir>/.DepotDownloader/depot.config] [--owner <steamid64>] \
      --out <prefix>/drive_c/Program Files (x86)/Steam/steamapps

Key set mirrors the appmanifest files of a real client (docs/spikes/03-steam.md, Q4). If
--depot-config is given, every depot must be recorded there with the same manifest id (that is,
DepotDownloader finished it); otherwise the script refuses to write a "fully installed" acf."""
import argparse, glob, os, re, sys, time, zlib


def read_depot_config(path):
    """DepotDownloader's depot.config: raw-deflate protobuf, field 1 = map<uint32 depot, uint64 manifest>."""
    data = zlib.decompress(open(path, "rb").read(), -15)

    def varint(b, i):
        v = s = 0
        while True:
            c = b[i]; i += 1
            v |= (c & 0x7F) << s; s += 7
            if not c & 0x80:
                return v, i

    out, i = {}, 0
    while i < len(data):
        tag, i = varint(data, i)
        ln, i = varint(data, i)
        entry, i = data[i:i + ln], i + ln
        j, k, v = 0, None, None
        while j < len(entry):
            t, j = varint(entry, j)
            val, j = varint(entry, j)
            if t >> 3 == 1: k = val
            elif t >> 3 == 2: v = val
        if tag >> 3 == 1 and k is not None:
            out[k] = v
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--appid", required=True, type=int)
    ap.add_argument("--name", required=True)
    ap.add_argument("--installdir", required=True)
    ap.add_argument("--buildid", required=True, type=int)
    ap.add_argument("--manifests", required=True)
    ap.add_argument("--depot-config")
    ap.add_argument("--owner", default="0")
    ap.add_argument("--language", default="english")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()

    depots = {}
    for p in glob.glob(os.path.join(a.manifests, "manifest_*_*.txt")):
        depot, manifest = map(int, re.match(r"manifest_(\d+)_(\d+)\.txt$", os.path.basename(p)).groups())
        size = int(re.search(r"Total bytes on disk\s*:\s*(\d+)", open(p).read()).group(1))
        depots[depot] = (manifest, size)
    if not depots:
        sys.exit("no manifest_<depot>_<manifest>.txt files found")
    if a.depot_config:
        done = read_depot_config(a.depot_config)
        bad = {d: m for d, (m, _) in depots.items() if done.get(d) != m}
        if bad:
            sys.exit(f"depots not completed by DepotDownloader: {sorted(bad)}")

    q = lambda s: '"' + str(s).replace("\\", "\\\\").replace('"', '\\"') + '"'
    total = sum(s for _, s in depots.values())
    lines = ['"AppState"', "{"]
    for k, v in [("appid", a.appid), ("universe", 1), ("name", a.name), ("StateFlags", 4),
                 ("installdir", a.installdir), ("lastupdated", int(time.time())), ("LastPlayed", 0),
                 ("SizeOnDisk", total), ("StagingSize", 0), ("buildid", a.buildid), ("LastOwner", a.owner),
                 ("DownloadType", 1), ("UpdateResult", 0), ("BytesToDownload", 0), ("BytesDownloaded", 0),
                 ("BytesToStage", 0), ("BytesStaged", 0), ("TargetBuildID", 0), ("AutoUpdateBehavior", 0),
                 ("AllowOtherDownloadsWhileRunning", 0), ("ScheduledAutoUpdate", 0)]:
        lines.append(f"\t{q(k)}\t\t{q(v)}")
    lines += ['\t"InstalledDepots"', "\t{"]
    for d in sorted(depots):
        m, s = depots[d]
        lines += [f"\t\t{q(d)}", "\t\t{", f'\t\t\t"manifest"\t\t{q(m)}', f'\t\t\t"size"\t\t{q(s)}', "\t\t}"]
    lines += ["\t}", '\t"UserConfig"', "\t{", f'\t\t"language"\t\t{q(a.language)}', "\t}",
              '\t"MountedConfig"', "\t{", f'\t\t"language"\t\t{q(a.language)}', "\t}", "}"]
    os.makedirs(a.out, exist_ok=True)
    path = os.path.join(a.out, f"appmanifest_{a.appid}.acf")
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    print(f"wrote {path}: {len(depots)} depots, {total} bytes")


if __name__ == "__main__":
    main()
