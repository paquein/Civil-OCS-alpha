"""Smoke test for the RD_POINTEDIT dialog work (#694), over OCS --serve.

Usage: python -I smoke_pointedit.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: typed refusals change nothing, a real edit
(description, elevation shift, N/E on one point and Z=- clearing one), what a
project with no points says, and the bare dialog opening (waiting_input).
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
new = req({"op": "new"})
print("new:", json.dumps(new)[:120])

root = os.path.join(S, "projects", "SmokePtEdit")
def points():
    return {q["number"]: q for q in json.load(open(os.path.join(root, "points.json")))["points"]}

# A project with points 1-4 and 9.
run("RD_PROJECT SmokePtEdit")
run("RD_POINTADD AT=0,0;0,10;10,0;10,10 N=1 Z=100 D=A")
run("RD_POINTADD AT=50,50 N=9 Z=100 D=B")
q = points()
check(sorted(q) == [1, 2, 3, 4, 9] and all(q[n]["elevation"] == 100.0 for n in q), "points start as 1-4 and 9 at Z 100")

def snapshot():
    return json.loads(json.dumps(points()))

# Typed refusals: nothing changes.
before = snapshot()
for cmd, want in [
    ("RD_POINTEDIT 1-x D=A", "not a point number"),
    ("RD_POINTEDIT 0 D=A", "not a point number"),
    ("RD_POINTEDIT 77 D=A", "no points numbered 77"),
    ("RD_POINTEDIT 1-4 FOO=1", "unknown option"),
    ("RD_POINTEDIT #3", "give the point numbers"),
    ("RD_POINTEDIT 1-4", "nothing to change"),
    ("RD_POINTEDIT 1-4 N=5", "move one point"),
]:
    r = run(cmd)
    check("error" in r and want in json.dumps(r).lower(), f"refused: {cmd}")
check(snapshot() == before, "refusals left the points as they were")

# A real edit: the description of 1-4, and DZ on the same range.
run("RD_POINTEDIT 1-4 D=Main_St DZ=2.5")
q = points()
check(all(q[n].get("desc") == "Main St" and q[n]["elevation"] == 102.5 for n in [1, 2, 3, 4]),
      f"1-4 got the description and Z+2.5 ({[(q[n].get('desc'), q[n]['elevation']) for n in [1, 2, 3, 4]]})")
check(q[9].get("desc") == "B" and q[9]["elevation"] == 100.0, "9 untouched")

# N and E move one point; Z=- clears its elevation.
run("RD_POINTEDIT 9 N=10 E=-2.5")
q = points()
check((q[9]["northing"], q[9]["easting"]) == (10.0, -2.5), f"9 moved ({q[9]['northing']}, {q[9]['easting']})")
run("RD_POINTEDIT 9 Z=-")
check("elevation" not in points()[9], "Z=- cleared 9's elevation")

# No points: bare says so, with no dialog.
run("RD_PROJECT SmokePtEditEmpty")
r = run("RD_POINTEDIT")
check("error" in r and "has no points" in json.dumps(r).lower(), "no-point project says so")
check(r.get("status") != "waiting_input", "no-point project does not open a dialog")

# Bare in a project with points: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokePtEdit")
r = run("RD_POINTEDIT")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
