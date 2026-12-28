# Draws the two diagrams of docs/HowTo-CreateTestBench.md with GIMP 3 in batch mode:
#
#   docs/testbench-audio.xcf / .png   the audio loopback through Voicemeeter
#   docs/testbench-ports.xcf / .png   VarAC, the multiplexer and the modems, with their ports
#
# Run it from the repository's folder (Git Bash; use your own GIMP folder):
#
#   "/c/Program Files/GIMP 3/bin/gimp-console-3.exe" -id --batch-interpreter python-fu-eval \
#       -b "exec(open('utils-docs/make-testbench-diagrams.py').read())" --quit
#
# IT OVERWRITES BOTH .xcf FILES. Once screenshots have been pasted into them, edit them in GIMP and
# don't run this again.
#
# Each VarAC and modem box is one layer, named "... (replace with screenshot)", exactly the size of
# the box. Port labels, Speaker Out / Mic In tags and arrows are on layers of their own above it.

import os
from gi.repository import Gimp, Gegl, Gio

OUT = os.path.join(os.getcwd(), "docs")

INK, GREY, LIGHT, WHITE = "#1b2733", "#5a6875", "#eef2f5", "#ffffff"
BLUE, BLUE_BG = "#1f5fa8", "#e4eefa"        # N0CALL
ORANGE, ORANGE_BG = "#b4500a", "#fcecdf"    # N1CALL
GREEN, GREEN_BG = "#1d7a4c", "#e0f3e8"      # KISS, and a bus button that is on
PURPLE, PURPLE_BG = "#5b3f9e", "#ece7f8"    # TNC control / data
SWAP = " (replace with screenshot)"


def colour(c):
    return Gegl.Color.new(c)


class Picture:
    def __init__(self, w, h):
        self.w, self.h = w, h
        self.img = Gimp.Image.new(w, h, Gimp.ImageBaseType.RGB)
        self.fonts = {
            False: Gimp.Font.get_by_name("Segoe UI Regular"),
            True: Gimp.Font.get_by_name("Segoe UI Bold"),
        }
        bg = self.layer("Background", 0, 0, w, h)
        self.rect(bg, 0, 0, w, h, WHITE)

    def layer(self, name, x, y, w, h):
        l = Gimp.Layer.new(self.img, name, w, h, Gimp.ImageType.RGBA_IMAGE, 100, Gimp.LayerMode.NORMAL)
        self.img.insert_layer(l, None, 0)
        l.set_offsets(x, y)
        l.fill(Gimp.FillType.TRANSPARENT)
        return l

    def _fill(self, l, c):
        Gimp.context_set_foreground(colour(c))
        l.edit_fill(Gimp.FillType.FOREGROUND)
        Gimp.Selection.none(self.img)

    def rect(self, l, x, y, w, h, c, r=0):
        if r:
            self.img.select_round_rectangle(Gimp.ChannelOps.REPLACE, x, y, w, h, r, r)
        else:
            self.img.select_rectangle(Gimp.ChannelOps.REPLACE, x, y, w, h)
        self._fill(l, c)

    def frame(self, l, x, y, w, h, line, fill, r=12, t=3):
        self.rect(l, x, y, w, h, line, r)
        self.rect(l, x + t, y + t, w - 2 * t, h - 2 * t, fill, max(r - t, 1))

    def text(self, s, x, y, size, c=INK, bold=False, align="c", into=None):
        """Text whose top is at y. align: c = centred on x, l = starts at x, r = ends at x."""
        t = Gimp.TextLayer.new(self.img, s, self.fonts[bold], size, Gimp.Unit.pixel())
        self.img.insert_layer(t, None, 0)
        t.set_color(colour(c))
        t.set_justification({"c": Gimp.TextJustification.CENTER, "l": Gimp.TextJustification.LEFT,
                             "r": Gimp.TextJustification.RIGHT}[align])
        w = t.get_width()
        t.set_offsets(int(x - {"c": w / 2, "l": 0, "r": w}[align]), int(y))
        t.set_name(s.replace("\n", " "))
        if into is not None:        # make it part of the layer just below
            name = into.get_name()
            m = self.img.merge_down(t, Gimp.MergeType.CLIP_TO_BOTTOM_LAYER)
            m.set_name(name)
            return m
        return t

    def box(self, name, x, y, w, h, line, fill, lines, r=12, t=3, merge=False):
        """A framed box on its own layer. lines: (text, y offset, size, colour, bold)."""
        l = self.layer(name, x, y, w, h)
        self.frame(l, x, y, w, h, line, fill, r, t)
        for s, dy, size, c, bold in lines:
            m = self.text(s, x + w / 2, y + dy, size, c, bold, into=l if merge else None)
            if merge:
                l = m
        return l

    def arrow(self, name, x1, y1, x2, y2, c, t=8, both=False, dashed=False, head=24):
        """A straight arrow, horizontal or vertical, whose tip is exactly at (x2, y2)."""
        pad = head
        l = self.layer(name, int(min(x1, x2) - pad), int(min(y1, y2) - pad),
                       int(abs(x2 - x1) + 2 * pad), int(abs(y2 - y1) + 2 * pad))
        horiz = y1 == y2
        a, b = (x1, x2) if horiz else (y1, y2)
        k = y1 if horiz else x1
        d = 1 if b > a else -1
        half = head * 0.62
        s, e = a + (d * (head - 2) if both else 0), b - d * (head - 2)
        lo, hi = min(s, e), max(s, e)
        pieces = [(lo, hi)]
        if dashed:
            pieces, n = [], 0           # dashes counted from the tail, so it never starts with a sliver
            while n < hi - lo:
                m = min(n + 12, hi - lo)
                pieces.append((s + n, s + m) if d > 0 else (s - m, s - n))
                n += 20
        for p, q in pieces:
            if horiz:
                self.rect(l, p, k - t / 2, q - p, t, c)
            else:
                self.rect(l, k - t / 2, p, t, q - p, c)

        def tip(at, d):
            pts = [(at, k), (at - d * head, k - half), (at - d * head, k + half)]
            if not horiz:
                pts = [(v, u) for u, v in pts]
            self.img.select_polygon(Gimp.ChannelOps.REPLACE, [float(v) for p in pts for v in p])
            self._fill(l, c)
        tip(b, d)
        if both:
            tip(a, -d)
        return l

    def save(self, base):
        self.img.set_selected_layers([self.img.get_layers()[0]])
        xcf = Gio.File.new_for_path(os.path.join(OUT, base + ".xcf"))
        Gimp.file_save(Gimp.RunMode.NONINTERACTIVE, self.img, xcf, None)
        flat = self.img.duplicate()
        flat.flatten()
        png = Gio.File.new_for_path(os.path.join(OUT, base + ".png"))
        Gimp.file_save(Gimp.RunMode.NONINTERACTIVE, flat, png, None)
        flat.delete()
        self.img.delete()


# ------------------------------------------------------------------ the audio loopback ---
def audio():
    p = Picture(1800, 1290)
    p.text("Audio loopback through Voicemeeter Banana", 900, 22, 46, INK, True)
    p.text("Each modem plays into a strip that goes only to the bus the other station listens on",
           900, 84, 28, GREY)

    # Voicemeeter's panel
    p.box("Voicemeeter panel", 640, 146, 520, 834, GREY, LIGHT, [("VOICEMEETER BANANA", 12, 28, INK, True)], 16)

    L1, MID, L2 = 206, 496, 716          # tops of the two lanes and the noise lane
    H = 244                              # height of a lane's boxes
    C1, C2 = L1 + H // 2, L2 + H // 2    # where the lanes' arrows run

    # The modems: one layer each, for a screenshot
    for call, x, c, bg in (("N0CALL", 30, BLUE, BLUE_BG), ("N1CALL", 1510, ORANGE, ORANGE_BG)):
        p.box("Modem " + call + SWAP, x, 146, 260, 834, c, bg,
              [(call, 372, 44, c, True), ("modem", 424, 32, c, False)], 16, 4, merge=True)

    def tag(name, x, y, c):
        p.box(name + " tag", x, y - 36, 220, 72, c, c, [(name, 15, 30, WHITE, True)], 10)
    tag("Speaker Out", 50, C1, BLUE)
    tag("Mic In", 50, C2, BLUE)
    tag("Mic In", 1530, C1, ORANGE)
    tag("Speaker Out", 1530, C2, ORANGE)

    def device(x, y, c, kind, name, l3, l4):
        p.box("Device " + name, x, y, 250, H, c, WHITE,
              [(kind, 14, 22, GREY, False), ("Voicemeeter\n" + name, 48, 33, c, True),
               (l3, 156, 22, GREY, False), (l4, 186, 22, INK, False)])
    device(346, L1, BLUE, "playback device", "In 2", "without the extension:", "Voicemeeter AUX Input")
    device(1204, L1, BLUE, "recording device", "Out B2", "without the extension:", "the same")
    device(1204, L2, ORANGE, "playback device", "In 1", "without the extension:", "Voicemeeter Input")
    device(346, L2, ORANGE, "recording device", "Out B1", "without the extension:", "the same")

    def buttons(x, y, on):
        for i, b in enumerate(("A1", "A2", "A3", "B1", "B2")):
            lit = b == on
            p.box("Button " + b + (" on" if lit else " off"), x + i * 43, y, 40, 38,
                  GREEN if lit else "#b4bec7", GREEN if lit else WHITE,
                  [(b, 3, 22, WHITE if lit else "#8a96a1", lit)], 6, 2)

    def strip(n, y, x, c, on, who, alt):
        p.box("Strip %d" % n, x, y, 240, H, c, WHITE,
              [("Strip %d" % n, 8, 32, c, True), (who, 48, 23, INK, False),
               ("Fader 0 dB", 80, 28, INK, True), (alt, 203, 22, GREY, False)])
        f = p.layer("Fader strip %d" % n, x + 20, y + 118, 200, 32)
        p.rect(f, x + 20, y + 131, 200, 6, "#b4bec7", 3)
        p.rect(f, x + 20 + 156, y + 120, 18, 28, c, 5)
        buttons(x + 14, y + 162, on)
    strip(2, L1, 660, BLUE, "B2", "N0CALL's signal", "or AUX, strip 5")
    strip(1, L2, 900, ORANGE, "B1", "N1CALL's signal", "or VAIO, strip 4")

    def bus(b, x, y, c, who):
        p.box("Bus " + b, x, y, 190, H, c, WHITE,
              [("Bus " + b, 26, 36, c, True), ("0 dB", 80, 30, INK, True),
               ("heard only\nby " + who, 140, 26, INK, False)])
    bus("B2", 950, L1, BLUE, "N1CALL")
    bus("B1", 660, L2, ORANGE, "N0CALL")

    # Noise, in the middle
    p.box("Noise generator", 346, MID, 250, 174, GREY, WHITE,
          [("Noise generator", 12, 28, INK, True), ("optional", 48, 24, GREY, False),
           ("-30 dBFS", 78, 28, INK, True), ("plays to In 3", 122, 24, INK, False)])
    p.box("Strip 3", 780, MID, 240, 174, GREY, WHITE,
          [("Strip 3: noise", 10, 29, INK, True), ("Fader 0 dB", 50, 26, INK, True),
           ("B1 and B2 off,", 92, 24, INK, False), ("on only for noise tests", 122, 21, INK, False)])

    p.text("A station must never\nhear itself: each strip\ngoes to one bus only", 1329, MID + 30, 25, INK, True)

    # Arrows, with the direction of the sound
    p.arrow("Arrow N0CALL Speaker Out to In 2", 270, C1, 344, C1, BLUE, 10, head=30)
    p.arrow("Arrow In 2 to strip 2", 597, C1, 658, C1, BLUE, 10, head=30)
    p.arrow("Arrow strip 2 to bus B2", 901, C1, 948, C1, BLUE, 10, head=30)
    p.arrow("Arrow bus B2 to Out B2", 1141, C1, 1202, C1, BLUE, 10, head=30)
    p.arrow("Arrow Out B2 to N1CALL Mic In", 1455, C1, 1528, C1, BLUE, 10, head=30)
    p.arrow("Arrow N1CALL Speaker Out to In 1", 1530, C2, 1456, C2, ORANGE, 10, head=30)
    p.arrow("Arrow In 1 to strip 1", 1203, C2, 1142, C2, ORANGE, 10, head=30)
    p.arrow("Arrow strip 1 to bus B1", 899, C2, 852, C2, ORANGE, 10, head=30)
    p.arrow("Arrow bus B1 to Out B1", 659, C2, 598, C2, ORANGE, 10, head=30)
    p.arrow("Arrow Out B1 to N0CALL Mic In", 345, C2, 272, C2, ORANGE, 10, head=30)
    p.arrow("Arrow noise to strip 3", 597, MID + 87, 778, MID + 87, GREY, 6, dashed=True)
    p.arrow("Arrow strip 3 to bus B2", 985, MID - 1, 985, L1 + H + 2, GREY, 6, dashed=True)
    p.arrow("Arrow strip 3 to bus B1", 815, MID + 175, 815, L2 - 2, GREY, 6, dashed=True)

    # Key and settings
    p.box("Settings", 30, 1010, 1740, 250, GREY, WHITE, [], 14, 2)
    y = 1026
    p.text("Mixer settings", 60, y, 30, INK, True, "l")
    for i, s in enumerate(("Strip and bus faders: 0 dB",
                           "Strips 1 and 2: one green B button each; A1, A2, A3 off",
                           "Strip 3: B1 and B2 off, except in a test with noise",
                           "Mute, Solo, EQ, compressor, gate: off")):
        p.text(s, 60, y + 46 + i * 42, 26, INK, False, "l")
    p.text("Key", 1000, y, 30, INK, True, "l")
    p.arrow("Key arrow N0CALL", 1000, y + 66, 1080, y + 66, BLUE, 10, head=30)
    p.text("N0CALL's sound, to N1CALL", 1100, y + 46, 26, INK, False, "l")
    p.arrow("Key arrow N1CALL", 1080, y + 108, 1000, y + 108, ORANGE, 10, head=30)
    p.text("N1CALL's sound, to N0CALL", 1100, y + 88, 26, INK, False, "l")
    p.arrow("Key arrow noise", 1000, y + 150, 1080, y + 150, GREY, 6, dashed=True)
    p.text("Noise, normally switched off", 1100, y + 130, 26, INK, False, "l")
    p.text("Extension = VB-Audio's licensed VAIO extension (section 2)", 1000, y + 172, 26, INK, False, "l")
    p.save("testbench-audio")


# ------------------------------------------------------------------ programs and ports ---
MODEMS = (  # name, (command, KISS) for N0CALL, the same for N1CALL
    ("VARA", (18300, 18100), (18400, 18101)),
    ("Data2G", (18500, 18102), (18600, 18103)),
    ("Mercury", (18700, 18104), (18800, 18105)),
    ("Aether", (19100, 18106), (19200, 18107)),
    ("ARDOP\n(Burst)", (18900, None), (19000, None)),
)


def ports():
    p = Picture(1800, 1330)
    p.text("VarAC, the Modem Multiplexer and the modems", 900, 22, 46, INK, True)
    p.text("All on one PC (127.0.0.1). The port numbers are the test bench's; yours may differ",
           900, 84, 28, GREY)

    MUX, ROW, BW = 510, 830, 164
    p.box("Modem Multiplexer", 30, MUX, 1740, 190, INK, LIGHT, [], 16, 4)
    p.text("MODEM MULTIPLEXER", 900, MUX + 82, 40, INK, True)
    p.text("status page: http://127.0.0.1:8088", 900, MUX + 134, 26, GREY)

    for s, (call, x0, c, bg, cmd, kiss, snd) in enumerate((
            ("N0CALL", 30, BLUE, BLUE_BG, 8300, 8100, "listens on Out B1, plays to In 2"),
            ("N1CALL", 906, ORANGE, ORANGE_BG, 8400, 8101, "listens on Out B2, plays to In 1"))):
        W = 864
        mid = x0 + W // 2
        # VarAC
        p.box("VarAC " + call + SWAP, mid - 270, 150, 540, 210, c, bg,
              [("VarAC", 50, 50, c, True), (call, 112, 38, c, False)], 16, 4, merge=True)
        xt, xk = mid - 130, mid + 170
        p.arrow("Link VarAC %s control and data" % call, xt, 362, xt, MUX - 2, PURPLE, 8, both=True)
        p.arrow("Link VarAC %s KISS" % call, xk, 362, xk, MUX - 2, GREEN, 8, both=True)
        p.text("Control %d\nData %d" % (cmd, cmd + 1), xt - 24, 396, 28, PURPLE, True, "r")
        p.text("KISS %d" % kiss, xk + 24, 414, 28, GREEN, True, "l")
        p.box("Station " + call, x0 + 20, MUX + 18, W - 40, 50, c, c,
              [("station " + call, 5, 28, WHITE, True)], 10)

        # The modems
        for i, m in enumerate(MODEMS):
            name, (mc, mk) = m[0], m[1 + s]
            flat = name.replace("\n", " ")
            x = x0 + i * (BW + 11)
            two = "\n" in name
            l = p.box("Modem %s %s%s" % (call, flat, SWAP), x, ROW + 150, BW, 150, c, bg,
                      [(name, 32 if two else 50, 32, c, True)], 12, 3, merge=True)
            p.box("TNC ports %s %s" % (call, flat), x, ROW, BW, 90, PURPLE, PURPLE_BG,
                  [("Control %d\nData %d" % (mc, mc + 1), 12, 23, PURPLE, True)], 8, 2)
            if mk:
                p.box("KISS port %s %s" % (call, flat), x, ROW + 96, BW, 48, GREEN, GREEN_BG,
                      [("KISS %d" % mk, 7, 23, GREEN, True)], 8, 2)
            else:
                p.box("No KISS port %s %s" % (call, flat), x, ROW + 96, BW, 48, "#b4bec7", WHITE,
                      [("no KISS port", 7, 23, GREY, False)], 8, 2)
            a = x + (46 if mk else BW // 2)
            p.arrow("Link %s %s control and data" % (call, flat), a, MUX + 192, a, ROW - 2, PURPLE, 7, both=True, head=22)
            if mk:
                # ends on the KISS label: it passes beside the TNC label
                p.arrow("Link %s %s KISS" % (call, flat), x + 118, MUX + 192, x + 118, ROW - 2, GREEN, 7, both=True, head=22)
        p.box("Other modems " + call, x0, ROW + 312, W, 52, GREY, WHITE,
              [("+ any other modem with VARA's TCP interface, on the next free ports", 9, 25, INK, False)], 10, 2)
        p.box("Sound " + call, x0, ROW + 374, W, 52, c, c,
              [("Sound, every %s modem: %s" % (call, snd), 8, 26, WHITE, True)], 10, 2)

    # Key
    y = 1288
    p.arrow("Key control and data", 60, y, 140, y, PURPLE, 8, both=True)
    p.text("TNC: control and data ports (data = control + 1)", 156, y - 18, 26, INK, False, "l")
    p.arrow("Key KISS", 800, y, 880, y, GREEN, 8, both=True)
    p.text("KISS port: broadcasts. ARDOP doesn't have one", 896, y - 18, 26, INK, False, "l")
    p.save("testbench-ports")


Gimp.context_push()
Gimp.context_set_antialias(True)
Gimp.context_set_feather(False)
audio()
ports()
Gimp.context_pop()
