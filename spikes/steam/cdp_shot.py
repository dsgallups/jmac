"""Spike 03 Q1: list the Steam client's CEF pages and screenshot one, through the DevTools
endpoint that `steam.exe -cef-enable-debugging` opens on 127.0.0.1:8080. This needs no macOS
Screen Recording permission. Read-only: it only calls Page.captureScreenshot, never Input.*.

  python3 -I spikes/steam/cdp_shot.py list
  python3 -I spikes/steam/cdp_shot.py shot "<title substring>" out.png

Stdlib only (minimal RFC 6455 client). Query strings are stripped from printed URLs because
Steam puts the host name and session ids there."""
import base64, json, os, socket, struct, sys, urllib.parse, urllib.request

PORT = int(os.environ.get("CDP_PORT", "8080"))


def targets():
    with urllib.request.urlopen(f"http://127.0.0.1:{PORT}/json", timeout=5) as r:
        return json.load(r)


def ws_call(ws_url, method, params=None, timeout=20):
    u = urllib.parse.urlparse(ws_url)
    s = socket.create_connection((u.hostname, u.port), timeout=timeout)
    key = base64.b64encode(os.urandom(16)).decode()
    s.sendall((f"GET {u.path} HTTP/1.1\r\nHost: {u.hostname}:{u.port}\r\nUpgrade: websocket\r\n"
               f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
    hdr = b""
    while b"\r\n\r\n" not in hdr:
        hdr += s.recv(1)
    if b" 101 " not in hdr.split(b"\r\n")[0]:
        raise RuntimeError(hdr.split(b"\r\n")[0])
    payload = json.dumps({"id": 1, "method": method, "params": params or {}}).encode()
    mask = os.urandom(4)
    n = len(payload)
    head = bytes([0x81]) + (bytes([0x80 | n]) if n < 126 else bytes([0x80 | 126]) + struct.pack(">H", n))
    s.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))

    def recv_exact(k):
        buf = b""
        while len(buf) < k:
            chunk = s.recv(k - len(buf))
            if not chunk:
                raise EOFError
            buf += chunk
        return buf

    msg = b""
    while True:
        b0, b1 = recv_exact(2)
        ln = b1 & 0x7F
        if ln == 126:
            ln = struct.unpack(">H", recv_exact(2))[0]
        elif ln == 127:
            ln = struct.unpack(">Q", recv_exact(8))[0]
        data = recv_exact(ln)
        if (b0 & 0x0F) in (0x1, 0x0):
            msg += data
            if b0 & 0x80:
                obj = json.loads(msg)
                if obj.get("id") == 1:
                    s.close()
                    return obj
                msg = b""


def main():
    ts = targets()
    if sys.argv[1] == "list":
        for t in ts:
            u = urllib.parse.urlparse(t.get("url", ""))
            print(f"{t.get('type'):8} {t.get('title','')[:50]!r:52} {u.scheme}://{u.netloc}{u.path}")
        return
    want, out = sys.argv[2], sys.argv[3]
    t = next(t for t in ts if want.lower() in t.get("title", "").lower())
    r = ws_call(t["webSocketDebuggerUrl"], "Page.captureScreenshot", {"format": "png"})
    png = base64.b64decode(r["result"]["data"])
    open(out, "wb").write(png)
    w, h = struct.unpack(">II", png[16:24])
    print(f"saved {len(png)} bytes, {w}x{h}, from {t.get('title')!r}")


if __name__ == "__main__":
    main()
