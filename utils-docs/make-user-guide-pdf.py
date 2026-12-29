"""Write docs/user-guide.pdf from docs/06-user-guide.md, for the About page's User guide link.

Run after editing the user guide:

    python utils-docs/make-user-guide-pdf.py

Needs the Python "markdown" package (pip install markdown) and Microsoft Edge, which prints the
page to PDF. Links to the other docs point to them on GitHub, since the PDF travels alone.
"""

import os
import re
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "docs", "06-user-guide.md")
OUT = os.path.join(ROOT, "docs", "user-guide.pdf")
REPO = "https://github.com/VikingNation/modem-multiplexer-public/blob/main/"
EDGES = [
    r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
    r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
]

CSS = """
@page { size: Letter; margin: 18mm 16mm; }
body { font: 10.5pt/1.5 "Segoe UI", system-ui, sans-serif; color: #1d1d1b; }
h1 { font-size: 20pt; margin: 0 0 8pt; }
h2 { font-size: 14pt; margin: 18pt 0 6pt; border-bottom: 1px solid #ccc; padding-bottom: 3pt; break-after: avoid; }
h3 { font-size: 11.5pt; margin: 12pt 0 4pt; break-after: avoid; }
h4 { font-size: 10.5pt; margin: 10pt 0 3pt; break-after: avoid; }
a { color: #1f5fbf; text-decoration: none; }
code { font: 9pt Consolas, monospace; background: #f1f0ec; padding: 0 2pt; border-radius: 2pt; }
pre { font: 8.5pt/1.35 Consolas, monospace; background: #f1f0ec; padding: 7pt 9pt; border-radius: 4pt; white-space: pre-wrap; break-inside: avoid; }
pre code { background: none; padding: 0; }
table { border-collapse: collapse; margin: 6pt 0; width: 100%; break-inside: auto; }
th, td { border: 1px solid #ccc; padding: 3pt 6pt; text-align: left; vertical-align: top; font-size: 9.5pt; }
th { background: #f1f0ec; }
tr { break-inside: avoid; }
img { display: block; max-width: 100%; max-height: 150mm; margin: 8pt auto; border: 1px solid #ccc; border-radius: 4pt; break-inside: avoid; }
hr { border: 0; border-top: 1px solid #ccc; margin: 14pt 0; }
blockquote { margin: 6pt 0; padding: 2pt 10pt; border-left: 3px solid #b4410f; color: #444; }
.foot { margin-top: 24pt; font-size: 8.5pt; color: #777; }
"""


def fail(msg):
    sys.exit(f"make-user-guide-pdf: {msg}")


def slug(text, sep="-"):
    """GitHub's heading anchors, so the guide's contents links work in the PDF too."""
    text = re.sub(r"<[^>]+>", "", text).strip().lower()
    text = re.sub(r"[^\w\- ]", "", text)
    return text.replace(" ", "-")


def main():
    try:
        import markdown
    except ImportError:
        fail("the Python markdown package is missing: pip install markdown")
    edge = next((e for e in EDGES if os.path.exists(e)), None)
    if not edge:
        fail("Microsoft Edge was not found (it prints the PDF)")
    try:
        with open(SRC, encoding="utf-8") as fh:
            md = fh.read()
    except OSError as e:
        fail(f"can't read {SRC}: {e}")

    # Links to other docs: to GitHub. Anchors (#...) stay in the PDF.
    def relink(m):
        target = m.group(2)
        if re.match(r"^[a-z]+:|^#", target):
            return m.group(0)
        return f"[{m.group(1)}]({REPO}docs/{target})"

    # Pictures come from the docs folder.
    docs = "file:///" + os.path.dirname(SRC).replace("\\", "/").replace(" ", "%20") + "/"
    for name in re.findall(r"!\[[^\]]*\]\(([^)\s]+)\)", md):
        if not os.path.isfile(os.path.join(os.path.dirname(SRC), name)):
            fail(f"the guide's picture {name} is missing")
    md = re.sub(r"(!\[[^\]]*\]\()([^)\s]+)\)", lambda m: f"{m.group(1)}{docs}{m.group(2)})", md)
    md = re.sub(r"(?<!!)\[([^\]]+)\]\(([^)\s]+)\)", relink, md)
    body = markdown.markdown(
        md,
        extensions=["tables", "fenced_code", "toc", "sane_lists"],
        extension_configs={"toc": {"slugify": slug}},
    )
    html = f"""<!DOCTYPE html><html lang="en"><head><meta charset="utf-8">
<title>Modem Multiplexer: user guide</title><style>{CSS}</style></head><body>
{body}
<p class="foot">Made from docs/06-user-guide.md by utils-docs/make-user-guide-pdf.py.
The latest version is at {REPO}docs/06-user-guide.md</p>
</body></html>"""

    with tempfile.TemporaryDirectory() as tmp:
        page = os.path.join(tmp, "user-guide.html")
        with open(page, "w", encoding="utf-8") as fh:
            fh.write(html)
        part = OUT + ".part"
        cmd = [edge, "--headless=new", "--disable-gpu", "--no-pdf-header-footer",
               f"--user-data-dir={os.path.join(tmp, 'edge')}",
               f"--print-to-pdf={part}", "file:///" + page.replace("\\", "/")]
        r = subprocess.run(cmd, capture_output=True, timeout=120)
        if not os.path.exists(part) or os.path.getsize(part) < 1000:
            fail("Edge didn't write the PDF:\n" + r.stderr.decode("utf-8", "replace")[-2000:])
        with open(part, "rb") as fh:
            if fh.read(5) != b"%PDF-":
                os.remove(part)
                fail("Edge wrote something that isn't a PDF")
        os.replace(part, OUT)
    print(f"wrote {OUT}: {os.path.getsize(OUT) // 1024} KB")


if __name__ == "__main__":
    main()
