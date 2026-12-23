#!/usr/bin/env python3
"""A `rex` that is the real one except for one broken method schema (gate G11).

    REX_SHIM_REAL=/path/to/rex  REX_SHIM_BREAK=session.set_block_label  shim_rex.py api describe ...

`rex api describe <method> --json` for the method named in REX_SHIM_BREAK answers with its
`label` property removed from the input schema, as if a Rex update had dropped the field. Every
other call (and every other method) goes to the real rex unchanged, so the adapter's smoke test
sees a server whose API differs in exactly one place.
"""
import json
import os
import subprocess
import sys

real = os.environ["REX_SHIM_REAL"]
broken = os.environ.get("REX_SHIM_BREAK", "")
args = sys.argv[1:]
if not ("api" in args and "describe" in args):
    # everything but a schema read (streaming `rex do`, `server run`) is the real rex, untouched
    os.execv(real, [real, *args])
r = subprocess.run([real, *args], capture_output=True, text=True)
out = r.stdout
if broken and "api" in args and "describe" in args and broken in args:
    try:
        doc = json.loads(out)
        props = doc.get("input_schema", {}).get("properties", {})
        props.pop("label", None)
        out = json.dumps(doc)
    except ValueError:
        pass
sys.stdout.write(out)
sys.stderr.write(r.stderr)
sys.exit(r.returncode)
