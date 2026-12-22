#!/usr/bin/env python3
"""Starts the web page of RattleCraft in Chrome or Chromium without a window, and checks that it draws its start page.

    python3 tools/check_web.py [folder of the page] [picture]

The folder is dist/web by default. The script installs nothing. It uses the browser of the variable CHROME, or the first
one that it finds. The picture stays only if you give its name.
"""

import functools
import http.server
import os
import pathlib
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import zlib

SIZE = (1440, 900)
BROWSERS = ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "chrome"]
# The longest time for the start of the program, in seconds.
LIMIT = 90

# Chrome makes the picture when a page has all its parts. This page shows RattleCraft and has a part that arrives only
# after the start: the text "Loading" is gone and two more seconds have passed.
FRAME = b"""<!doctype html>
<style>html, body, iframe { margin: 0; border: 0; width: 100%; height: 100%; display: block; overflow: hidden }</style>
<iframe src="/index.html"></iframe><img src="/check-wait" style="position: absolute; width: 0">
<script>
  const timer = setInterval(() => {
    const page = document.querySelector('iframe').contentDocument;
    if (page && page.querySelector('canvas') && !page.querySelector('#status')) {
      clearInterval(timer);
      setTimeout(() => fetch('/check-ready'), 2000);
    }
  }, 100);
</script>
"""


class Files(http.server.SimpleHTTPRequestHandler):
    """Sends the files of the page and the frame around it."""

    started = threading.Event()

    def do_GET(self):
        if self.path == "/check-ready":
            self.started.set()
        elif self.path == "/check-wait":
            self.started.wait(LIMIT)
        if self.path.startswith("/check-"):
            body = FRAME if self.path == "/check-frame" else b""
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        else:
            super().do_GET()

    def log_message(self, *_):
        pass


def pixels(png):
    """The rows of an 8-bit PNG file, and the number of bytes for each pixel."""
    assert png[:8] == b"\x89PNG\r\n\x1a\n", "the picture is not a PNG file"
    at, data, head = 8, b"", None
    while at < len(png):
        length, kind = struct.unpack(">I4s", png[at : at + 8])
        body = png[at + 8 : at + 8 + length]
        if kind == b"IHDR":
            head = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            data += body
        at += 12 + length
    width, height, depth, color, _, _, interlaced = head
    assert depth == 8 and color in (2, 6) and not interlaced, f"the picture has an unknown form: {head}"
    step = 3 if color == 2 else 4
    raw, line, rows, old = zlib.decompress(data), width * step, [], bytearray(width * step)
    for y in range(height):
        kind, row = raw[y * (line + 1)], bytearray(raw[y * (line + 1) + 1 : (y + 1) * (line + 1)])
        for x in range(line):
            a = row[x - step] if x >= step else 0
            b, c = old[x], old[x - step] if x >= step else 0
            if kind == 1:
                row[x] = (row[x] + a) & 255
            elif kind == 2:
                row[x] = (row[x] + b) & 255
            elif kind == 3:
                row[x] = (row[x] + (a + b) // 2) & 255
            elif kind == 4:
                p = a + b - c
                near = min((abs(p - a), 0, a), (abs(p - b), 1, b), (abs(p - c), 2, c))[2]
                row[x] = (row[x] + near) & 255
        rows.append(row)
        old = row
    return rows, step


def problem(png):
    """The reason why this picture is not the start page. None if it is correct."""
    rows, step = pixels(png)
    if (len(rows[0]) // step, len(rows)) != SIZE:
        return f"the picture has {len(rows[0]) // step} x {len(rows)} pixels"

    def bright(x0, y0, x1, y1):
        """The number of bright pixels in a rectangle."""
        return sum(min(rows[y][x * step : x * step + 3]) > 150 for y in range(y0, y1) for x in range(x0, x1))

    # The window is dark. The menu bar has bright letters, and the button "New document" is a bright area.
    if max(rows[700][20 * step : 20 * step + 3]) > 60:
        return "the window is not dark: the page shows no window, or it shows an error text"
    if bright(40, 8, 520, 32) < 300:
        return "the menu bar has no text"
    if bright(400, 228, 512, 256) < 1500:
        return "the button for a new document is missing"
    return None


def main():
    root = pathlib.Path(__file__).resolve().parent.parent
    page = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else root / "dist" / "web").resolve()
    if not (page / "index.html").is_file():
        sys.exit(f"{page} has no web page. Run tools/build-web.sh first.")
    browser = os.environ.get("CHROME") or next(filter(None, map(shutil.which, BROWSERS)), None)
    if not browser:
        sys.exit("No Chrome or Chromium is on this computer. The variable CHROME can name it.")
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Files, directory=str(page)))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as folder:
        shot = pathlib.Path(folder) / "page.png"
        command = [
            browser, "--headless=new", "--no-sandbox", "--hide-scrollbars", "--force-device-scale-factor=1",
            "--use-angle=swiftshader", "--enable-unsafe-swiftshader", f"--user-data-dir={folder}/profile",
            f"--window-size={SIZE[0]},{SIZE[1]}", f"--screenshot={shot}",
            f"http://127.0.0.1:{server.server_port}/check-frame",
        ]
        run = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=LIMIT + 60)
        if not shot.is_file():
            sys.exit(f"The browser made no picture.\n{run.stderr[-2000:]}")
        png = shot.read_bytes()
    if len(sys.argv) > 2:
        pathlib.Path(sys.argv[2]).write_bytes(png)
    reason = problem(png) if Files.started.is_set() else f"the program did not start in {LIMIT} seconds"
    if reason:
        sys.exit(f"FAIL: {reason}\n{run.stderr[-2000:]}")
    print("PASS: the web page starts and draws its window")


if __name__ == "__main__":
    main()
