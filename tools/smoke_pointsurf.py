"""Smoke test for the RD_POINTSURF dialog work (#728), over OCS --serve.

Usage: python -I smoke_pointsurf.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: typed refusals change nothing, real GRID
points with the surface's elevation, what a project with no surfaces says,
that EVERY= alone goes to the polyline pick without writing anything when
that pick is abandoned (--serve cannot answer an entity pick), and the bare
dialog opening (waiting_input).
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

root = os.path.join(S, "projects", "SmokePtSurf")
def points():
    return {q["number"]: q for q in json.load(open(os.path.join(root, "points.json")))["points"]}

# A 300 x 150 m surface at z 100 over N 0-300, E -50-100, from four points.
run("RD_PROJECT SmokePtSurf")
run("RD_POINTADD AT=-50,0;100,0;-50,300;100,300 N=1 Z=100 D=CORNER")
run("RD_SURFCREATE EG")
check(os.path.isdir(os.path.join(root, "surface")), "the surface is stored")

def snapshot():
    return {int(k): v for k, v in json.loads(json.dumps(points())).items()}

# Typed refusals: nothing changes.
before = snapshot()
for cmd, want in [
    ("RD_POINTSURF EG GRID=0", "more than 0"),
    ("RD_POINTSURF EG GRID=x", "needs a number"),
    ("RD_POINTSURF EG GRID=100,200,300", "give <dx>"),
    ("RD_POINTSURF EG BOUND=1A", "go with grid"),
    ("RD_POINTSURF EG GRID=100 EVERY=5", "goes with poly"),
    ("RD_POINTSURF EG POLY=1A EVERY=0", "distance more than 0"),
    ("RD_POINTSURF EG GRID=100 N=0", "needs a point number"),
    ("RD_POINTSURF Nope GRID=100", "no surface named"),
]:
    r = run(cmd)
    check("error" in r and want in json.dumps(r).lower(), f"refused: {cmd}")
check(snapshot() == before, "refusals left the points as they were")

# GRID 50 x 100: N 0, 100, 200, 300 and E -50, 0, 50, 100, all at z 100.
run("RD_POINTSURF EG GRID=50,100 D=GRID N=10")
q = points()
made = [q[n] for n in range(10, 26) if n in q]
check(len(made) == 16, f"GRID=50,100 made 16 points ({sorted(n for n in q if 10 <= n < 26)})")
check(sorted(round(m["northing"], 3) for m in made) == sorted([n for n in (0, 100, 200, 300) for _ in range(4)]),
      f"northings 0, 100, 200, 300 ({sorted(round(m['northing'], 3) for m in made)})")
check(sorted(round(m["easting"], 3) for m in made) == sorted([e for e in (-50, 0, 50, 100) for _ in range(4)]),
      f"eastings -50, 0, 50, 100 ({sorted(round(m['easting'], 3) for m in made)})")
check(all(abs(m.get("elevation", 0) - 100) < 1e-6 for m in made), "the surface's elevation 100 on every point")
check(all(m.get("desc") == "GRID" for m in made), "every point has D=GRID")

# No surfaces: bare says so, with no dialog.
run("RD_PROJECT SmokePtSurfEmpty")
run("RD_POINTADD AT=5,5 Z=1 D=SMOKE")
r = run("RD_POINTSURF")
check("error" in r and "has no surfaces" in json.dumps(r).lower(), "no-surface project says so")
check(r.get("status") != "waiting_input", "no-surface project does not open a dialog")

# Back in the project: EVERY= alone has no polyline, so the command goes to
# its pick. --serve cannot answer an entity pick (it ends the command with no
# handle), which is the cancelled pick: it must write nothing.
run("RD_PROJECT SmokePtSurf")
before = snapshot()
r = run("RD_POINTSURF EG EVERY=10 D=EVERY N=50")
check(r.get("ok") is True and r.get("added") == 0, f"EVERY alone wrote no entities ({r.get('added')})")
check(snapshot() == before, "the abandoned (cancelled) pick wrote no points")

# Bare in a project with surfaces: the dialog opens (serve can't answer
# it, so this leaves the session waiting; keep it last).
r = run("RD_POINTSURF")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
