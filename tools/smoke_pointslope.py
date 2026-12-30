"""Smoke test for the RD_POINTSLOPE dialog work (#710), over OCS --serve.

Usage: python -I smoke_pointslope.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: typed refusals change nothing, real slopes from
TO coordinates and DIR, what a project with no points says, and the bare dialog
opening (waiting_input).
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

root = os.path.join(S, "projects", "SmokePtSlope")
def points():
    return {q["number"]: q for q in json.load(open(os.path.join(root, "points.json")))["points"]}

# Points 1=(N0,E0), 2=(N0,E10) (AT=x,y), 9=(N50,E50); 3 has no elevation.
run("RD_PROJECT SmokePtSlope")
run("RD_POINTADD AT=0,0;10,0 N=1 Z=100 D=A")
run("RD_POINTADD AT=20,20 N=3 D=NOZ")
run("RD_POINTADD AT=50,50 N=9 Z=100 D=B")
q = points()
check(sorted(q) == [1, 2, 3, 9], "points start as 1, 2, 3 and 9")
check(q[3].get("elevation") is None, "point 3 has no elevation")

def snapshot():
    # A copy with the number keys still ints (a JSON round trip would make
    # them strings).
    return {int(k): v for k, v in json.loads(json.dumps(points())).items()}

# Typed refusals: nothing changes.
before = snapshot()
for cmd, want in [
    ("RD_POINTSLOPE 1-x TO=0,10 SLOPE=2", "not a point number"),
    ("RD_POINTSLOPE 77 TO=0,10 SLOPE=2", "no point 77"),
    ("RD_POINTSLOPE 1 SLOPE=2", "give to= or dir="),
    ("RD_POINTSLOPE 1 DIR=90 SLOPE=2", "dir= needs dist="),
    ("RD_POINTSLOPE 1 TO=0,10 SLOPE=x", "give a grade"),
    ("RD_POINTSLOPE 3 TO=0,10 SLOPE=2", "has no elevation"),
    ("RD_POINTSLOPE 1 TO=0,0 SLOPE=2", "no direction"),
    ("RD_POINTSLOPE 1 TO=0,10 SLOPE=2 N=0", "needs a point number"),
]:
    r = run(cmd)
    check("error" in r and want in json.dumps(r).lower(), f"refused: {cmd}")
check(snapshot() == before, "refusals left the points as they were")

# TO coordinates are x,y: (10,0) is 10 m east of point 1, so TO gives the
# distance and a 10% slope rises 1 m.
run("RD_POINTSLOPE 1 TO=10,0 SLOPE=10 D=SLP N=10")
q = points()
pt = q.get(10, {})
check(abs(pt.get("northing", 99) - 0) < 0.001 and abs(pt.get("easting", 99) - 10) < 0.001,
      f"point 10 at N 0, E 10 ({pt.get('northing')}, {pt.get('easting')})")
check(pt.get("elevation") == 101 and pt.get("desc") == "SLP", f"point 10 z 101, D=SLP ({pt.get('elevation')}, {pt.get('desc')})")

# DIR 90 is east; EVERY=5 puts points at 5 and 10 m, 2% down.
run("RD_POINTSLOPE 1 DIR=90 DIST=10 EVERY=5 SLOPE=-2 N=20")
q = points()
check(sorted(q) == [1, 2, 3, 9, 10, 20, 21], f"points now 1-3, 9, 10, 20-21 ({sorted(q)})")
for n, e, z in [(20, 5, 99.9), (21, 10, 99.8)]:
    pt = q[n]
    ok = abs(pt["northing"]) < 0.001 and abs(pt["easting"] - e) < 0.001 and abs(pt["elevation"] - z) < 0.001
    check(ok, f"point {n} at N 0, E {e}, z {z} ({pt['northing']}, {pt['easting']}, {pt['elevation']})")

# No points: bare says so, with no dialog.
run("RD_PROJECT SmokePtSlopeEmpty")
r = run("RD_POINTSLOPE")
check("error" in r and "has no points" in json.dumps(r).lower(), "no-point project says so")
check(r.get("status") != "waiting_input", "no-point project does not open a dialog")

# Bare in a project with points: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokePtSlope")
r = run("RD_POINTSLOPE")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
