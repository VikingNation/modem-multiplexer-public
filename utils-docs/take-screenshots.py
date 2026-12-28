"""Take the user guide's pictures (docs/images/) from the real program, in the companion app.

    python utils-docs/take-screenshots.py --app dist\\modem-mux-0.1.0-beta4

--app is an unpacked release: modem-mux.exe, mux-companion.exe and the launchers. The script
starts Start-Mux-GUI.bat with an empty profile folder, goes through the setup wizard, then shows
the pages with stand-ins for VarAC, the modems (VARA, Mercury, Data2G, ARDOP, Aether) and FLRIG. No real
modem or radio is used, and nothing of this PC is shown: the stand-ins' folders are shown as
C:\\VARA and the like, and network addresses are replaced.

Needs Windows, port 8088 free, the companion app closed, and the Python packages websockets and
Pillow. A window opens for about a minute: leave it alone. Look at the pictures before committing.
"""

import argparse
import base64
import ctypes
import io
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from ctypes import wintypes

from PIL import Image
from websockets.sync.client import connect

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "docs", "images")
DEBUG_PORT, RIG_PORT = 9444, 12355
# The QR code in the picture: "http://192.168.1.50:8088/pair#EXAMP2E4", an example that opens
# nothing. Made by the mux's own qr_svg; one number for each of its 29 rows, bit 0 on the left.
QR = "1fcb867f 1044cc41 1744555d 1757bb5d 174a415d 1044c541 1fd5557f 48500 7df9c7d 114fb392 183f34a 969a00e 6ba52f8 15499fb0 4659edc 8a4d79e 43298ed 176df1b5 654e751 970a31d 1df35e5d 1f1f9f00 75d8c7f 1911c141 7f29f5d 18b1cf5d b5fa15d 9b43a41 606cd7f"
CALL, OTHER = "N0CALL", "N2CALL"


# ---- Stand-ins ---------------------------------------------------------------------------
class Modem:
    """Listens on a modem's command, data and KISS ports and speaks as much of VARA's interface
    as the pages need."""

    def __init__(self, version, cmd, kiss):
        self.version, self.cmd_line = version, None
        for port, talk in ((cmd, self.command), (cmd + 1, self.swallow), (kiss, self.swallow)):
            if not port:  # ARDOP has no KISS port
                continue
            door = socket.create_server(("127.0.0.1", port))
            threading.Thread(target=self.serve, args=(door, talk), daemon=True).start()

    def serve(self, door, talk):
        while True:
            s, _ = door.accept()
            threading.Thread(target=talk, args=(s,), daemon=True).start()

    def swallow(self, s):
        try:
            while s.recv(4096):
                pass
        except OSError:
            pass

    def command(self, s):
        self.cmd_line = s
        got = b""
        try:
            while more := s.recv(4096):
                got += more
                *lines, got = got.split(b"\r")
                for line in lines:
                    self.answer(line.decode("ascii", "replace").strip())
        except OSError:
            pass

    def say(self, *lines):
        self.cmd_line.sendall("".join(f"{x}\r" for x in lines).encode())

    def answer(self, line):
        # Mercury answers MODE with its broadcast mode.
        self.say({"VERSION": self.version, "MODE": "MODE 12 MFSK500"}.get(line, "OK"))


class Varac:
    """Connects to the mux as VarAC does."""

    def __init__(self):
        self.cmd = socket.create_connection(("127.0.0.1", 8300))
        self.data = socket.create_connection(("127.0.0.1", 8301))
        self.kiss = socket.create_connection(("127.0.0.1", 8100))
        for s in (self.cmd, self.data, self.kiss):
            threading.Thread(target=self.read, args=(s,), daemon=True).start()
        for line in ("VERSION", f"MYCALL {CALL}", "BW2300", "CHAT ON", "LISTEN ON"):
            self.say(line)

    def read(self, s):
        try:
            while s.recv(4096):
                pass
        except OSError:
            pass

    def say(self, line):
        self.cmd.sendall(f"{line}\r".encode())
        time.sleep(0.15)


def flrig():
    """FLRIG's XML-RPC answers for frequency and mode."""
    door = socket.create_server(("127.0.0.1", RIG_PORT))

    def talk(s):
        got = b""
        try:
            while more := s.recv(4096):
                got += more
                while b"</methodCall>" in got:
                    call, _, got = got.partition(b"</methodCall>")
                    method = re.search(rb"<methodName>(.*?)</methodName>", call).group(1).decode()
                    value = {"rig.get_vfo": "14115400", "rig.get_mode": "USB"}.get(method, "")
                    body = ("<?xml version=\"1.0\"?><methodResponse><params><param><value>"
                            f"{value}</value></param></params></methodResponse>").encode()
                    s.sendall(b"HTTP/1.1 200 OK\r\nServer: FLRIG\r\nContent-Type: text/xml\r\n"
                              + f"Content-length: {len(body)}\r\n\r\n".encode() + body)
        except OSError:
            pass

    def serve():
        while True:
            s, _ = door.accept()
            threading.Thread(target=talk, args=(s,), daemon=True).start()

    threading.Thread(target=serve, daemon=True).start()


# ---- The window ----------------------------------------------------------------------------
class Page:
    """The companion app's page, over its engine's debugging port."""

    def __init__(self):
        url = None
        for _ in range(100):
            try:
                with urllib.request.urlopen(f"http://127.0.0.1:{DEBUG_PORT}/json", timeout=2) as r:
                    tabs = json.load(r)
                url = next((t["webSocketDebuggerUrl"] for t in tabs if t["type"] == "page" and ":8088" in t["url"]), None)
            except OSError:
                pass
            if url:
                break
            time.sleep(0.4)
        if not url:
            sys.exit("the companion app didn't open the multiplexer's page")
        self.ws, self.n = connect(url, max_size=None), 0
        self.call("Page.enable")

    def call(self, method, **params):
        self.n += 1
        self.ws.send(json.dumps({"id": self.n, "method": method, "params": params}))
        while True:
            m = json.loads(self.ws.recv(timeout=20))
            if m.get("id") == self.n:
                return m.get("result", {})

    def js(self, code):
        r = self.call("Runtime.evaluate", expression=code, awaitPromise=True, returnByValue=True)
        if "exceptionDetails" in r:
            raise RuntimeError(f"{code[:80]}: {r['exceptionDetails'].get('exception', {}).get('description')}")
        return r["result"].get("value")

    def go(self, path):
        self.call("Page.navigate", url=f"http://127.0.0.1:8088{path}")
        time.sleep(1.8)

    def until(self, code, secs=15):
        for _ in range(int(secs / 0.3)):
            try:
                if self.js(code):
                    return
            except RuntimeError:
                pass
            time.sleep(0.3)
        raise RuntimeError(f"never true: {code}")

    def shot(self, name, first=None, last=None, width=960, pad=12):
        """The page from the element `first` to `last` (CSS selectors); all of it without them."""
        self.call("Emulation.setDeviceMetricsOverride", width=width, height=1400, deviceScaleFactor=1.6, mobile=False)
        time.sleep(0.4)
        # The bar at the bottom would lie across the picture.
        self.js("document.querySelector('.bottom')?.style.setProperty('display','none')")
        self.js(HIDE)
        box = self.js(f"""(() => {{
          const a = document.querySelector({json.dumps(first or 'body')}).getBoundingClientRect();
          const b = document.querySelector({json.dumps(last or first or 'body')}).getBoundingClientRect();
          return {{ x: Math.min(a.left, b.left) + scrollX, y: a.top + scrollY, r: Math.max(a.right, b.right) + scrollX, b: b.bottom + scrollY }};
        }})()""")
        x, y = max(0, box["x"] - pad), max(0, box["y"] - pad)
        clip = {"x": x, "y": y, "width": min(width, box["r"] + pad) - x, "height": box["b"] + pad - y, "scale": 1}
        r = self.call("Page.captureScreenshot", captureBeyondViewport=True, clip=clip)
        save(Image.open(io.BytesIO(base64.b64decode(r["data"]))), name)
        self.call("Emulation.clearDeviceMetricsOverride")


def save(im, name):
    os.makedirs(OUT, exist_ok=True)
    path = os.path.join(OUT, name + ".png")
    im.convert("RGB").quantize(256, dither=Image.Dither.NONE).save(path, optimize=True)
    print(f"{name}.png {im.width} x {im.height}, {os.path.getsize(path) // 1024} KB")


def window_shot(name, title="Modem Multiplexer"):
    """The app's whole window, with its title and menu, and nothing else of the screen."""
    u, g = ctypes.windll.user32, ctypes.windll.gdi32
    u.SetProcessDPIAware()
    for f, a in ((u.GetWindowDC, [wintypes.HWND]), (u.PrintWindow, [wintypes.HWND, wintypes.HDC, wintypes.UINT]),
                 (u.ReleaseDC, [wintypes.HWND, wintypes.HDC]), (g.CreateCompatibleDC, [wintypes.HDC]),
                 (g.CreateCompatibleBitmap, [wintypes.HDC, ctypes.c_int, ctypes.c_int]),
                 (g.SelectObject, [wintypes.HDC, wintypes.HGDIOBJ]), (g.DeleteObject, [wintypes.HGDIOBJ]), (g.DeleteDC, [wintypes.HDC]),
                 (g.GetDIBits, [wintypes.HDC, wintypes.HBITMAP, wintypes.UINT, wintypes.UINT, ctypes.c_void_p, ctypes.c_void_p, wintypes.UINT])):
        f.argtypes = a
    for f in (u.GetWindowDC, u.FindWindowW, g.CreateCompatibleDC, g.CreateCompatibleBitmap, g.SelectObject):
        f.restype = ctypes.c_void_p
    hwnd = u.FindWindowW(None, title)
    if not hwnd:
        raise RuntimeError("the companion app's window was not found")
    r, seen = wintypes.RECT(), wintypes.RECT()
    u.GetWindowRect(wintypes.HWND(hwnd), ctypes.byref(r))
    # What is seen of it: Windows 11 adds an invisible border.
    ctypes.windll.dwmapi.DwmGetWindowAttribute(wintypes.HWND(hwnd), 9, ctypes.byref(seen), ctypes.sizeof(seen))
    w, h = r.right - r.left, r.bottom - r.top
    dc = u.GetWindowDC(hwnd)
    mem, bmp = g.CreateCompatibleDC(dc), g.CreateCompatibleBitmap(dc, w, h)
    g.SelectObject(mem, bmp)
    u.PrintWindow(hwnd, mem, 2)  # PW_RENDERFULLCONTENT
    head = (ctypes.c_int32 * 10)(40, w, -h, 1 | 32 << 16, 0, 0, 0, 0, 0, 0)
    buf = ctypes.create_string_buffer(w * h * 4)
    g.GetDIBits(mem, bmp, 0, h, buf, head, 0)
    g.DeleteObject(bmp), g.DeleteDC(mem), u.ReleaseDC(hwnd, dc)
    im = Image.frombuffer("RGB", (w, h), buf, "raw", "BGRX", 0, 1)
    save(im.crop((seen.left - r.left, seen.top - r.top, seen.right - r.left, seen.bottom - r.top)), name)


# ---- What the pictures may show ------------------------------------------------------------
HIDE = ""


def hide_script(demo):
    """Shows the stand-ins' folders as usual ones, and made-up addresses, now and after each change."""
    names = [(rf"{demo}\roaming", r"C:\Users\you\AppData\Roaming"), (rf"{demo}\local", r"C:\Users\you\AppData\Local"),
             (rf"{demo}\app", r"C:\modem-mux"), (rf"{demo}\c", "C:")]
    return """(() => {
      if (window.hideNow) return hideNow();
      const names = %s;
      const fix = (t) => {
        for (const [a, b] of names) t = t.replaceAll(a, b);
        return t.replace(/\\b(192\\.168|10\\.\\d+|172\\.(1[6-9]|2\\d|3[01]))\\.\\d+\\.\\d+/g, "192.168.1.50")
          .replace(/\\b100\\.(6[4-9]|[7-9]\\d|1[01]\\d|12[0-7])\\.\\d+\\.\\d+/g, "100.100.10.20").replace(/[\\w-]+\\.[\\w-]+\\.ts\\.net/g, "shack-pc.example.ts.net");
      };
      window.hideNow = () => {
        const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
        while (w.nextNode()) { const n = w.currentNode, t = fix(n.data); if (!n.parentElement.closest("script") && t !== n.data) n.data = t; }
        for (const e of document.querySelectorAll("input[type=text], input:not([type])")) {
          for (const k of ["value", "placeholder"]) { const t = fix(e[k]); if (t !== e[k]) e[k] = t; }
        }
      };
      hideNow();
      new MutationObserver(hideNow).observe(document.body, { subtree: true, childList: true, characterData: true });
    })()""" % json.dumps(names)


def write(path, text=""):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as fh:
        fh.write(text)


def main():
    global HIDE
    a = argparse.ArgumentParser()
    a.add_argument("--app", required=True)
    a.add_argument("--companion", help="another mux-companion.exe")
    a = a.parse_args()
    with socket.socket() as s:
        if s.connect_ex(("127.0.0.1", 8088)) == 0:
            sys.exit("something answers on port 8088: shut the multiplexer down first")

    demo = tempfile.mkdtemp(prefix="mux-shots-")
    demo = os.path.realpath(demo)
    app = os.path.join(demo, "app")
    shutil.copytree(a.app, app)
    if a.companion:
        shutil.copy(a.companion, os.path.join(app, "mux-companion.exe"))
    programs = {
        "vara": (r"c\VARA\VARA.exe", "VERSION VARA HF v4.9.3"),
        "mercury": (r"c\Program Files\MercuryHF\mercury-ui.exe", "VERSION VARA version 4.9.0 registered"),
        "data2g": (r"c\Program Files\Data2G\data2g-gui.exe", "VERSION Data2G 1.0.0-beta1"),
        "ardop": (r"c\ARDOP\ARDOP_Win.exe", "VERSION ARDOP_WIN_1.9.5.621"),
        "cat:aether": (r"local\Aether\aether-hf.exe", "VERSION Aether HF 0.3.0-beta.28"),
    }
    for exe, _ in programs.values():
        write(os.path.join(demo, exe))
    write(rf"{demo}\c\VARA\VARA.ini", "[Setup]\nTCP Command Port=8300\nKISS Port=8100\n")
    write(rf"{demo}\c\Program Files\MercuryHF\mercury.ini", "[main]\nui_port = 10000\narq_tcp_base_port = 8300\nbroadcast_tcp_port = 8100\n")
    write(rf"{demo}\c\ARDOP\ARDOP_Win TNC.ini", "[ARDOP_Win TNC]\nTCPIP Port=8515\nCallsign=N0CALL\n")
    write(rf"{demo}\local\Data2G\data2g.conf", "[General]\ncommand_port=8300\nkiss_port=8100\nmycall=NOCALL\n")
    write(rf"{demo}\roaming\aether-hf\station.toml", 'callsign = "NOCALL"\n\n[radio]\nair = "hf"\n\n[host]\nenabled = true\nbind = "127.0.0.1:8300"\n\n[kiss]\nenabled = true\nbind = "127.0.0.1:8100"\n')
    HIDE = hide_script(demo)

    env = dict(os.environ, APPDATA=rf"{demo}\roaming", LOCALAPPDATA=rf"{demo}\local", MUX_UPDATE_URL="http://127.0.0.1:9/version.asc",
               WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f"--remote-debugging-port={DEBUG_PORT}")
    log = open(os.path.join(demo, "console.txt"), "wb")
    run = subprocess.Popen(["cmd.exe", "/c", os.path.join(app, "Start-Mux-GUI.bat")], env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
    try:
        take(Page(), demo, programs)
    finally:
        # Only the two programs started here.
        subprocess.run(["powershell", "-NoProfile", "-Command",
                        f"Get-Process modem-mux,mux-companion -EA SilentlyContinue | ? {{ $_.Path -like '{app}\\*' }} | Stop-Process"])
        run.wait(10)
        log.close()
    print(f"working folder, no longer needed: {demo}")


def take(p, demo, programs):
    # The wizard.
    p.until("info.config")
    p.js(f'$("call").value="{CALL}"; $("call").dispatchEvent(new Event("input")); $("file").value=info.config')
    p.shot("wizard-1-callsign", "#steps", "#step1")
    p.js('$("next1").click()')
    p.js('state.file = info.config')  # the field now holds the name as shown
    p.until('MODEMS.some((m) => m.key === "cat:aether") && !/Looking/.test($("found-hint").textContent)', 30)
    for key, (exe, _) in programs.items():
        path = json.dumps(os.path.join(demo, exe))
        kind = json.dumps(key)
        p.js(f"""found = found.filter((f) => f.path.startsWith({json.dumps(demo)}));
          state.use[{kind}] = true; state.program[{kind}] = {path};
          found.push({{ path: {path}, type: {kind}.startsWith("cat:") ? "generic-vara" : {kind}, catalog_id: {kind}.startsWith("cat:") ? {kind}.slice(4) : null }})""")
    p.js('state.band["cat:aether"] = "hf"; $("found-hint").textContent = ""; renderPicks()')
    p.shot("wizard-2-modems", "#steps", "#step2")
    p.js('$("next2").click()')
    p.until('!$("step3").hidden')
    p.shot("wizard-3-check", "#steps", "#step3")
    p.js('$("apply").click()')
    p.until('!$("step4").hidden')
    p.shot("wizard-4-done", "#steps", "#step4")

    # The radio.
    toml = rf"{demo}\roaming\modem-mux\mux.toml"
    with open(toml, encoding="utf-8", newline="") as fh:
        text = fh.read()
    text += f'\r\n  [station.rig]\r\n  type = "flrig"\r\n  port = {RIG_PORT}\r\n'
    with open(toml, "w", encoding="utf-8", newline="") as fh:
        fh.write(text)
    flrig()
    ports = re.findall(r'cmd_port = (\d+)\s+(?:kiss_port = (\d+)\s+)?program', text)
    modems = [Modem(v, int(c), int(k or 0)) for (_, v), (c, k) in zip(programs.values(), ports, strict=True)]
    p.js('$("restart").click()')
    p.until('location.pathname === "/" && snapshot?.instances?.[0]?.modems.every((m) => m.connected)', 40)
    varac = Varac()
    p.until('snapshot.instances[0].connections.kiss && snapshot.instances[0].rig?.ok')
    vara = modems[0]
    vara.say("BUSY ON")
    time.sleep(1)
    vara.say("BUSY OFF")
    varac.say(f"CONNECT {CALL} {OTHER}")
    vara.say("PTT ON")
    time.sleep(1.5)
    vara.say("PTT OFF", f"CONNECTED {CALL} {OTHER} 2300", "SN 14.2", "BITRATE (9) 3950 bps RX")
    varac.data.sendall(b"Good afternoon from the Modem Multiplexer. " * 20)
    time.sleep(0.5)
    vara.say("BUFFER 860", "PTT ON", "BITRATE (9) 3950 bps TX")
    time.sleep(2)
    vara.say("BUFFER 512", "SN 14.2")
    time.sleep(1.5)
    p.js(HIDE)
    time.sleep(1.2)
    window_shot("gui-window")
    p.shot("status", "header", ".card")
    p.js('openDetails.add("N0CALL"); renderCards()')
    p.shot("status-details", ".card details", ".card details")
    p.shot("status-events", "section.log", "section.log")
    # As a paired phone shows it.
    p.call("Emulation.setDeviceMetricsOverride", width=390, height=1200, deviceScaleFactor=2, mobile=False)
    p.js('openDetails.clear(); local = false; phone = "My phone"; showWho(); renderCards(); document.querySelector(".bottom").style.display="none"; document.documentElement.style.overflow="hidden"')
    end = p.js('document.querySelector(".tx-hint").getBoundingClientRect().bottom + scrollY')
    r = p.call("Page.captureScreenshot", clip={"x": 0, "y": 0, "width": 390, "height": end + 14, "scale": 1})
    save(Image.open(io.BytesIO(base64.b64decode(r["data"]))), "status-phone")
    p.call("Emulation.clearDeviceMetricsOverride")

    p.go("/about")
    p.shot("about", "header", "main section")
    p.go("/modems")
    p.shot("modems", "header", "main section")
    p.go("/phones")
    # Not a real code: making one would open the pages to this PC's network.
    path = "".join(f"M{x + 4},{y + 4}h1v1h-1z" for y, row in enumerate(QR.split()) for x in range(29) if int(row, 16) >> x & 1)
    svg = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 37 37" shape-rendering="crispEdges"><path fill="#fff" d="M0,0h37v37h-37z"/><path fill="#000" d="{path}"/></svg>'
    p.js("""{ const real = window.fetch, made = %s; window.fetch = async (u, o) => {
      if (u === "/api/phones/code") return new Response(JSON.stringify(made));
      if (u !== "/api/phones") return real(u, o);
      const j = await (await real(u, o)).json();
      return new Response(JSON.stringify({ ...j, code: { state: "active" }, reach: { problem: null, addresses: [{ url: "http://192.168.1.50:8088/", kind: "private" }] } }));
    }; }""" % json.dumps({"code": "EXAMP2E4", "page": "http://192.168.1.50:8088/pair", "svg": svg, "seconds": 300}))
    p.js('load().then(() => $("add").click())')
    p.until('!$("showing").hidden')
    p.shot("phones", "header", "main section")
    p.js('until = 0')
    p.go("/config")
    p.until("stations.length")
    p.shot("config-dashboard", "header", "#verans")
    p.js("document.querySelectorAll('#stations details').forEach((d) => { d.open = false; })")
    p.js("document.querySelectorAll('#stations input').forEach((e) => { if (e.value === '%d') e.value = '12345'; })" % RIG_PORT)  # FLRIG's usual port
    p.shot("config-callsign", "#stations > section", "#stations [data-m='0']")
    vara.say("PTT OFF", "DISCONNECTED")


if __name__ == "__main__":
    main()
