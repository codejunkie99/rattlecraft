#!/usr/bin/env python3
"""Check the MCP server of the command-line program from a different language.

The script needs only the standard library and no network. The variable RATTLECRAFT_CLI
selects the program. Without it, the script uses the release build, then the debug build.
"""

import base64
import json
import os
import struct
import subprocess
import sys
import tempfile
import zlib

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
SUFFIX = ".exe" if os.name == "nt" else ""


def find_program():
    if "RATTLECRAFT_CLI" in os.environ:
        return os.path.abspath(os.environ["RATTLECRAFT_CLI"])
    for profile in ("release", "debug"):
        path = os.path.join(ROOT, "rust-engine", "target", profile, "rattlecraft-cli" + SUFFIX)
        if os.path.isfile(path):
            return path
    sys.exit("error: build rust-engine first, or set RATTLECRAFT_CLI")


def png_size(data):
    """Check the structure of a PNG file and return its width and height."""
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG file"
    at, size, packed = 8, None, b""
    while at < len(data):
        length, kind = struct.unpack(">I4s", data[at:at + 8])
        body = data[at + 8:at + 8 + length]
        crc = struct.unpack(">I", data[at + 8 + length:at + 12 + length])[0]
        assert crc == zlib.crc32(kind + body), f"wrong checksum in {kind}"
        if kind == b"IHDR":
            size = struct.unpack(">II", body[:8])
        if kind == b"IDAT":
            packed += body
        at += 12 + length
    assert zlib.decompress(packed), "no pixels"
    return size


def request(number, method, **params):
    return {"jsonrpc": "2.0", "id": number, "method": method, "params": params}


def call(number, tool, **arguments):
    return request(number, "tools/call", name=tool, arguments=arguments)


def command(number, name, **params):
    return call(number, "dispatch_command", id=name, params=params)


def main():
    cli = find_program()
    with tempfile.TemporaryDirectory() as tmp:
        tmp = os.path.realpath(tmp)
        root, outside = os.path.join(tmp, "root"), os.path.join(tmp, "outside.png")
        os.mkdir(root)

        bad = subprocess.run([cli, "mcp", "--headless"], capture_output=True, text=True, check=False)
        assert bad.returncode != 0 and "read-root" in bad.stderr, bad
        print("PASS: the server does not start without roots")

        psd, png = os.path.join(root, "out.psd"), os.path.join(root, "out.png")
        messages = [
            request(1, "initialize"),
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            request(2, "tools/list"),
            call(3, "get_document_info"),
            call(4, "list_commands"),
            # The first document has an adjustment layer as its active layer. A stroke needs a layer with pixels.
            call(5, "select_layer", name="Twilight Sky"),
            call(6, "paint_stroke", x0=20, y0=20, x1=120, y1=80, radius=8),
            command(7, "filter.blur.gaussianBlur", radius=2),
            command(8, "file.export.exportAs", path=outside),
            command(9, "file.export.exportAs", path=psd),
            command(10, "file.export.exportAs", path=png),
            call(11, "get_preview", maxSize=200),
            request(12, "resources/list"),
            request(13, "no/method"),
        ]
        done = subprocess.run(
            [cli, "mcp", "--headless", "--automation-read-root", root, "--automation-write-root", root],
            input="".join(json.dumps(m) + "\n" for m in messages),
            capture_output=True, text=True, encoding="utf-8", timeout=300, check=True,
        )
        answers = [json.loads(line) for line in done.stdout.splitlines()]
        wanted = [m["id"] for m in messages if "id" in m]
        assert sorted(a["id"] for a in answers) == wanted, "one answer for each request"
        answers = {a["id"]: a.get("result", a.get("error")) for a in answers}
        assert answers[1]["serverInfo"]["name"] == "rattlecraft"
        assert answers[1]["protocolVersion"] == "2024-11-05"

        tools = {t["name"]: t["inputSchema"] for t in answers[2]["tools"]}
        assert {"get_document_info", "list_commands", "paint_stroke", "dispatch_command"} <= set(tools)
        assert all(schema["type"] == "object" for schema in tools.values())
        info = json.loads(answers[3]["content"][0]["text"])
        assert (info["width"], info["height"]) == (960, 600)
        commands = json.loads(answers[4]["content"][0]["text"])
        assert len(commands) >= 240, len(commands)
        for n in (5, 6, 7, 9, 10, 11):
            assert not answers[n].get("isError"), answers[n]
        assert json.loads(answers[7]["content"][0]["text"])["changedPixels"] > 0
        assert answers[8]["isError"] is True and not os.path.exists(outside)
        with open(psd, "rb") as f:
            signature, version, _, channels, height, width = struct.unpack(">4sH6sHII", f.read(22))
        assert (signature, version, height, width) == (b"8BPS", 1, 600, 960) and channels >= 3
        with open(png, "rb") as f:
            assert png_size(f.read()) == (960, 600)
        picture = next(c for c in answers[11]["content"] if c["type"] == "image")
        assert png_size(base64.b64decode(picture["data"], validate=True)) == (200, 125)
        assert len(answers[12]["resources"]) >= 5
        assert answers[13]["code"] == -32601
        assert sorted(os.listdir(tmp)) == ["root"]
        assert sorted(os.listdir(root)) == ["out.png", "out.psd"]
        print(f"PASS: {len(tools)} tools and {len(commands)} commands, files only in the write root")


if __name__ == "__main__":
    main()
