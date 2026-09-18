"""Drives Chrome on a USB-connected Android phone from here, with no
dependencies beyond adb: the page's console, JavaScript evaluation, and
trusted touch input, over the DevTools protocol on a raw websocket.

Setup, once per connection (accept the USB-debugging prompt on the phone):

    adb forward tcp:9222 localabstract:chrome_devtools_remote
    adb reverse tcp:8765 tcp:8765       # phone's localhost:8765 -> ours
    adb shell am start -a android.intent.action.VIEW -d http://localhost:8765/ com.android.chrome

`localhost` is a secure context on the phone, so WebGPU works without a
tunnel. Then:

    python3 scripts/android_cdp.py console localhost:8765 [seconds]
    python3 scripts/android_cdp.py eval localhost:8765 'devicePixelRatio'
    python3 scripts/android_cdp.py tap localhost:8765 136 393
    python3 scripts/android_cdp.py drag localhost:8765 200 600 200 400

`tap` and `drag` dispatch trusted touch events, so they take the same path
a finger does — through the accessibility overlay, into winit. This is how
the overlay's offset bug was found: a synthetic pointer event's `offsetX`
on Android Chrome is the client position divided by the device pixel
ratio, which no desktop browser shows.
"""
import json, os, socket, struct, sys, base64, time

class Ws:
    def __init__(self, url):
        _, _, hostport, path = url.split('/', 3)
        host, port = hostport.split(':')
        self.s = socket.create_connection((host, int(port)))
        key = base64.b64encode(os.urandom(16)).decode()
        self.s.sendall((f"GET /{path} HTTP/1.1\r\nHost: {hostport}\r\nUpgrade: websocket\r\n"
                        f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
        buf = b""
        while b"\r\n\r\n" not in buf:
            buf += self.s.recv(4096)
        self.buf = buf.split(b"\r\n\r\n", 1)[1]
    def send(self, text):
        data = text.encode(); n = len(data)
        hdr = bytes([0x81])
        if n < 126: hdr += bytes([0x80 | n])
        elif n < 65536: hdr += bytes([0x80 | 126]) + struct.pack(">H", n)
        else: hdr += bytes([0x80 | 127]) + struct.pack(">Q", n)
        mask = os.urandom(4)
        self.s.sendall(hdr + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))
    def _need(self, n):
        while len(self.buf) < n:
            chunk = self.s.recv(65536)
            if not chunk: raise EOFError
            self.buf += chunk
    def recv(self):
        out = b""
        while True:
            self._need(2)
            b0, b1 = self.buf[0], self.buf[1]
            n = b1 & 0x7f; off = 2
            if n == 126: self._need(4); n = struct.unpack(">H", self.buf[2:4])[0]; off = 4
            elif n == 127: self._need(10); n = struct.unpack(">Q", self.buf[2:10])[0]; off = 10
            self._need(off + n)
            payload = self.buf[off:off+n]; self.buf = self.buf[off+n:]
            op = b0 & 0x0f
            if op == 8: raise EOFError
            if op == 9: continue
            out += payload
            if b0 & 0x80: return out.decode()

class Cdp:
    def __init__(self, ws_url):
        self.ws = Ws(ws_url); self.n = 0; self.events = []
    def call(self, method, **params):
        self.n += 1; mid = self.n
        self.ws.send(json.dumps({"id": mid, "method": method, "params": params}))
        while True:
            msg = json.loads(self.ws.recv())
            if msg.get("id") == mid: return msg.get("result", msg)
            self.events.append(msg)
    def pump(self, seconds):
        self.ws.s.settimeout(0.2); end = time.time() + seconds
        while time.time() < end:
            try: self.events.append(json.loads(self.ws.recv()))
            except socket.timeout: pass
        self.ws.s.settimeout(None)
    def drain(self):
        ev, self.events = self.events, []; return ev

def tab(url_substr):
    import urllib.request
    tabs = json.load(urllib.request.urlopen("http://localhost:9222/json"))
    for t in tabs:
        if url_substr in t["url"]: return t
    raise SystemExit(f"no tab matching {url_substr}: {[t['url'] for t in tabs]}")

def fmt(ev):
    m = ev.get("method"); p = ev.get("params", {})
    if m == "Runtime.consoleAPICalled":
        return f"console.{p['type']}: " + " ".join(str(a.get("value", a.get("description"))) for a in p["args"])
    if m == "Runtime.exceptionThrown":
        return "EXCEPTION: " + p["exceptionDetails"].get("text", "") + " " + str(p["exceptionDetails"].get("exception", {}).get("description", ""))[:400]
    if m == "Log.entryAdded":
        return f"log.{p['entry']['level']}: {p['entry']['text']}"
    return None


def main():
    import sys
    if len(sys.argv) < 3:
        raise SystemExit(__doc__)
    command, url = sys.argv[1], sys.argv[2]
    c = Cdp(tab(url)["webSocketDebuggerUrl"])
    c.call("Runtime.enable"); c.call("Log.enable")
    def js(expr):
        r = c.call("Runtime.evaluate", expression=expr, returnByValue=True)
        return r.get("result", {}).get("value", r)
    def report():
        for ev in c.drain():
            s = fmt(ev)
            if s: print(s[:600])
    if command == "console":
        c.pump(float(sys.argv[3]) if len(sys.argv) > 3 else 5); report()
    elif command == "eval":
        print(js(sys.argv[3]))
    elif command == "tap":
        x, y = float(sys.argv[3]), float(sys.argv[4])
        c.call("Input.dispatchTouchEvent", type="touchStart", touchPoints=[{"x": x, "y": y}]); c.pump(0.1)
        c.call("Input.dispatchTouchEvent", type="touchEnd", touchPoints=[]); c.pump(1.0); report()
    elif command == "drag":
        x0, y0, x1, y1 = (float(v) for v in sys.argv[3:7])
        c.call("Input.dispatchTouchEvent", type="touchStart", touchPoints=[{"x": x0, "y": y0}])
        for i in range(1, 11):
            c.call("Input.dispatchTouchEvent", type="touchMove",
                   touchPoints=[{"x": x0 + (x1 - x0) * i / 10, "y": y0 + (y1 - y0) * i / 10}]); c.pump(0.03)
        c.call("Input.dispatchTouchEvent", type="touchEnd", touchPoints=[]); c.pump(1.0); report()
    else:
        raise SystemExit(__doc__)

if __name__ == "__main__":
    main()
