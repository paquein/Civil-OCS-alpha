"""Smoke test for RD_ASSEMBLYINSERT (Item 35), over OCS --serve.

Usage: python -I smoke_assemblyinsert.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config with the plugin, starts OCS --serve on the
test display and writes a project holding one composer copy (the starter
lane as a one-piece assembly "SmokeLane"). The real host must then:

- draw the copy's section as one line on C-ASSEMBLY at AT=20,10 (x,y), the
  section's origin at N 10 E 20 and P1 3.5 m right and 2% down;
- replace it when the same name runs again at AT=0,0 (still one line), and
  put the first back with one Undo (one group per run);
- refuse a project with no copies, naming RD_COMPOSER;
- pass --project to RD_COMPOSER: a stub editor in the plugin folder records
  the arguments it was started with.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import time

app, S, so, toml = sys.argv[1:5]

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from testenv import use_test_display

use_test_display()  # the test display, never the user's screen

plugin = os.path.join(S, "cfg/OpenCADStudio/plugins/io.github.paquein.civil")
shutil.rmtree(S, ignore_errors=True)
os.makedirs(plugin)

# As tools/install.sh renders plugin.toml.
rustc = subprocess.check_output(["rustc", "--version"], text=True).strip()
lock = open(os.path.join(os.path.dirname(__file__), "..", "Cargo.lock")).read()
source = re.search(r'^name = "acadrust"\nversion = "[^"]*"\nsource = "([^"]*)"', lock, re.M).group(1)
text = open(toml).read().replace("@RUSTC_VERSION@", rustc).replace("@ACADRUST_SOURCE@", source)
open(os.path.join(plugin, "plugin.toml"), "w").write(text)
shutil.copy(so, os.path.join(plugin, "libcivil_plugin.so"))
import testenv; testenv.approve_plugin(plugin)

# RD_COMPOSER must pass --project. The editor it starts would open a window,
# so a stub stands in for it and records its arguments. CIVIL_NO_OPEN stays
# unset for that: with it set, the plugin prints the command instead.
stub = os.path.join(plugin, "civil-editor")
open(stub, "w").write('#!/bin/sh\nprintf "%s\\n" "$@" > "$HOME/composer-args.txt"\n')
os.chmod(stub, 0o755)

settings = {"projects_root": os.path.join(S, "projects"), "current_project": None}
open(os.path.join(plugin, "settings.json"), "w").write(json.dumps(settings))

env = dict(os.environ, HOME=S, XDG_CONFIG_HOME=S + "/cfg", APPIMAGE_EXTRACT_AND_RUN="1")
p = subprocess.Popen(
    [app, "--serve"],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    stderr=open(S + "/err.txt", "w"),
    text=True,
    env=env,
    cwd=S,
)
print("ready:", p.stdout.readline().strip()[:100])


def req(o):
    p.stdin.write(json.dumps(o) + "\n")
    p.stdin.flush()
    return json.loads(p.stdout.readline())


def run(c):
    r = req({"op": "run", "cmd": c})
    print(f">> {c} | {json.dumps(r)[:240]}")
    return r


failures = []


def check(ok, what):
    print(("ok   " if ok else "FAIL ") + what)
    if not ok:
        failures.append(what)


# Plugin commands register a few seconds after ready.
loaded = False
for _ in range(30):
    r = run("RD_HELLO")
    if "Unknown command" not in json.dumps(r):
        loaded = True
        break
    time.sleep(0.5)
check(loaded, "plugin loaded")
req({"op": "new"})

run("RD_PROJECT SmokeInsert")
root = os.path.join(S, "projects", "SmokeInsert")

# What the composer's Save to project writes: the assembly copy and the
# subassembly it uses.
lane = {
    "version": 2,
    "name": "Lane",
    "side": "Right",
    "parameters": [{"name": "Width", "value": 3.5}],
    "geometry": [{"type": "Polyline", "vertices": [[0.0, 0.0], [3.5, -0.07]]}],
    "points": [{"name": "P1", "code": "EOP", "rule": {"type": "WidthSlope", "width": "Width", "slope": -2.0}}],
    "links": [{"from": "Origin", "to": "P1", "code": "TOP"}],
}
assembly = {"version": 1, "name": "SmokeLane", "pieces": [{"subassembly": "Lane"}]}
composer = os.path.join(root, "composer")
os.makedirs(os.path.join(composer, "assemblies"), exist_ok=True)
os.makedirs(os.path.join(composer, "subassemblies"), exist_ok=True)
json.dump(lane, open(os.path.join(composer, "subassemblies", "Lane.json"), "w"))
json.dump(assembly, open(os.path.join(composer, "assemblies", "SmokeLane.json"), "w"))


def lines():
    q = req({"op": "query", "layer": "C-ASSEMBLY", "detail": "full"})
    return [
        tuple(round(v, 3) for v in e["start"]) + tuple(round(v, 3) for v in e["end"])
        for e in q.get("entities", [])
        if e.get("type") == "Line"
    ]


first = (20.0, 10.0, 0.0, 23.5, 9.93, 0.0)
r = run("RD_ASSEMBLYINSERT SmokeLane AT=20,10")
check("error" not in r, f"the insert ran ({json.dumps(r)[:120]})")
check(lines() == [first], f"one line on C-ASSEMBLY, the section at N 10 E 20: {lines()}")

r = run("RD_ASSEMBLYINSERT SmokeLane AT=0,0")
check("error" not in r, f"the rerun ran ({json.dumps(r)[:120]})")
check(lines() == [(0.0, 0.0, 0.0, 3.5, -0.07, 0.0)], f"the rerun replaced it, one line at the origin: {lines()}")

req({"op": "undo"})
check(lines() == [first], f"one undo put the first insert back: {lines()}")
req({"op": "undo"})
check(lines() == [], f"a second undo took the insert away: {lines()}")

# A project with no copies is refused, naming the composer's ribbon button.
run("RD_PROJECT SmokeEmpty")
r = run("RD_ASSEMBLYINSERT Sample AT=0,0")
msg = json.dumps(r)
check("error" in r, f"no copies is refused ({msg[:160]})")
check("no assembly copies" in msg and "Assembly Composer" in msg and "RD_" not in msg,
      f"the refusal says why and names the Assembly Composer button ({msg[:260]})")

# RD_COMPOSER passes --project: the stub editor records its arguments.
run("RD_PROJECT SmokeInsert")
args_file = os.path.join(S, "composer-args.txt")
if os.path.exists(args_file):
    os.remove(args_file)
run("RD_COMPOSER")
args = []
for _ in range(40):
    if os.path.exists(args_file):
        args = open(args_file).read().split()
        break
    time.sleep(0.25)
check(
    args[:1] == ["--composer"] and "--project" in args and os.path.join(root) in args,
    f"RD_COMPOSER passed --project {root}: {args}",
)

p.stdin.close()
print("FAILED" if failures else "all ok")
sys.exit(1 if failures else 0)
