#!/usr/bin/env python3
"""End-to-end automated verification for RattleCraft's stdio JSON-RPC 2.0 MCP server."""

import json
import os
import subprocess
import sys
import tempfile

CLI = "/home/antigravity/rattlecraft/rust-engine/target/release/rattlecraft-cli"


def main():
    with tempfile.TemporaryDirectory() as tmp:
        # 1. Verify mcp refuses to start without required roots
        bad = subprocess.run([CLI, "mcp", "--headless"], capture_output=True, text=True)
        assert bad.returncode != 0, "MCP must refuse to start without roots"
        print("PASS: mcp refuses startup without roots")

        # 2. Launch MCP server confined to tmp
        requests = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}},
            {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "get_document_info", "arguments": {}}},
            {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "list_commands", "arguments": {}}},
            {"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "paint_stroke", "arguments": {"x0": 20, "y0": 20, "x1": 120, "y1": 80, "radius": 8}}},
            {"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "dispatch_command", "arguments": {"id": "filter.blur.gaussianBlur", "params": {"radius": 2}}}},
            {"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "dispatch_command", "arguments": {"id": "file.export.exportAs", "params": {"path": "/etc/passwd"}}}},
            {"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {"name": "dispatch_command", "arguments": {"id": "file.export.exportAs", "params": {"path": os.path.join(tmp, "out.psd")}}}},
            {"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "dispatch_command", "arguments": {"id": "file.export.exportAs", "params": {"path": os.path.join(tmp, "out.png")}}}},
        ]
        inp = "\n".join(json.dumps(r) for r in requests) + "\n"
        proc = subprocess.run(
            [CLI, "mcp", "--headless", "--automation-read-root", tmp, "--automation-write-root", tmp],
            input=inp,
            capture_output=True,
            text=True,
            check=True,
        )
        resps = {json.loads(line)["id"]: json.loads(line) for line in proc.stdout.strip().splitlines()}
        assert len(resps) == 9, f"Expected 9 responses, got {len(resps)}"
        assert resps[1]["result"]["serverInfo"]["name"] == "rattlecraft"
        assert len(resps[2]["result"]["tools"]) == 4
        doc_info = json.loads(resps[3]["result"]["content"][0]["text"])
        assert doc_info["width"] == 960 and doc_info["height"] == 600
        cmds = json.loads(resps[4]["result"]["content"][0]["text"])
        assert len(cmds) >= 75, f"Expected >= 75 commands, got {len(cmds)}"
        assert resps[7]["result"].get("isError") is True, "Must block writes outside write root!"
        assert os.path.getsize(os.path.join(tmp, "out.psd")) > 1000
        assert os.path.getsize(os.path.join(tmp, "out.png")) > 1000
        print(f"PASS: MCP end-to-end verified ({len(cmds)} commands, root confinement active, PSD + PNG exported)")


if __name__ == "__main__":
    main()
