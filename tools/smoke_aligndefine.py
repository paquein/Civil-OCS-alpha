"""Smoke test for items 19/20 (RD_ALIGNDEFINE DEL= and REV=), over OCS --serve.

Usage: python -I smoke_aligndefine.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Two drawn lines are chained with DEL=on REV=on: the alignment runs against
the order picked, the source lines are erased, and one undo brings them
back. A line on a locked layer is kept. (The arrow and its click are
interactive: --serve cannot drive them; they are unit-tested.)
"""
import json, os, re, shutil, subprocess, sys, time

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
settings = {"projects_root": os.path.join(S, "projects"), "current_project": None}
open(os.path.join(plugin, "settings.json"), "w").write(json.dumps(settings))

env = dict(os.environ, HOME=S, XDG_CONFIG_HOME=S + "/cfg", CIVIL_NO_OPEN="1", APPIMAGE_EXTRACT_AND_RUN="1")
p = subprocess.Popen([app, "--serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                     stderr=open(S + "/err.txt", "w"), text=True, env=env, cwd=S)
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

root = os.path.join(S, "projects", "SmokeDefine")
def text(r):
    return json.dumps(r)
def align(name):
    path = os.path.join(root, "align", name + ".json")
    return json.load(open(path)) if os.path.isfile(path) else None
def lines():
    return [e["handle"] for e in req({"op": "query", "layer": "0", "type": "Line", "detail": "full"}).get("entities", []) if e.get("handle")]

run("RD_PROJECT SmokeDefine")
run("LINE 0,0 100,0 ")
run("LINE 100,0 100,80 ")
hs = lines()
print("lines:", hs)
check(len(hs) == 2, "two lines drawn")
if len(hs) == 2:
    pick = ",".join(h if isinstance(h, str) else format(h, "X") for h in hs)
    r = run(f"RD_ALIGNDEFINE #{pick}@1,0 Fwd")
    check("error" not in r, "forward define ran")
    r = run(f"RD_ALIGNDEFINE #{pick}@1,0 Back REV=on DEL=on")
    check("error" not in r, f"reversed define with DEL ran ({text(r)[:120]})")
    f, b = align("Fwd"), align("Back")
    check(f is not None and b is not None, "both alignments written")
    if f and b:
        s = lambda d: tuple(round(v, 3) for v in d["CoordGeom"][0]["Start"])
        e = lambda d: tuple(round(v, 3) for v in d["CoordGeom"][-1]["End"])
        check(s(f) == (0.0, 0.0) and e(f) == (80.0, 100.0), f"forward starts at the first end ({s(f)} -> {e(f)})")
        check(s(b) == (80.0, 100.0) and e(b) == (0.0, 0.0), f"REV=on starts at the far end ({s(b)} -> {e(b)})")
    check(lines() == [], "DEL=on erased the source lines")
    u = req({"op": "undo"})
    check(len(lines()) == 2, f"one undo brings the lines back ({len(lines())})")
    # A locked layer keeps its objects (needs the host's -LAYER command).
    r = run("-LAYER LOCK 0  ")
    if "error" in r:
        print("skip: this --serve cannot lock a layer")
    else:
        r = run(f"RD_ALIGNDEFINE #{pick}@1,0 Zed DEL=on")
        check("error" not in r and len(lines()) == 2, f"locked layer: alignment made, lines kept ({len(lines())})")
p.stdin.close()
print("FAILED" if failures else "all ok")
sys.exit(1 if failures else 0)
