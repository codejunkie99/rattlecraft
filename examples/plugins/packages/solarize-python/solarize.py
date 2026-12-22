"""A sample plug-in for RattleCraft: it inverts the channels that are above a limit."""
import json
import sys

source, target = sys.stdin.buffer, sys.stdout.buffer


def send(message, data=b""):
    target.write(json.dumps(message).encode() + b"\n" + data)
    target.flush()


hello = json.loads(source.readline())
if hello.get("api") != 1:
    send({"type": "error", "message": "This plug-in needs version 1 of the protocol."})
    sys.exit(1)
send({"type": "hello", "api": 1, "name": "Solarize"})

run = json.loads(source.readline())
pixels = source.read(run["bytes"])
limit = run["params"]["limit"]
send({"type": "progress", "value": 0.5})

result = bytearray(pixels.translate(bytes(255 - v if v > limit else v for v in range(256))))
# The alpha channel stays the same.
result[3::4] = pixels[3::4]
send({"type": "result", "width": run["width"], "height": run["height"], "bytes": len(result)}, bytes(result))
