"""Smoke test for the RD_SURFBREAK dialog work (#767), over OCS --serve.

Usage: python -I smoke_surfbreak.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks on a real project with a flat surface: a real 3D
polyline added as a standard breakline and as a wall, the typed LIST changing
nothing, refusals (a wall without SIDE, a bad SIDE, MAXDIST=0) changing
nothing, what a project with no surfaces says, and the bare dialog opening
(waiting_input). --serve can't press the dialog's OK: the unit tests cover the
dialog's lines and refusals.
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
print("new:", json.dumps(req({"op": "new"}))[:120])

root = os.path.join(S, "projects", "SmokeBreak")
surface_path = os.path.join(root, "surface", "EG.json")

def surface():
    return json.load(open(surface_path))

def breaklines():
    return surface()["definition"].get("breaklines", [])

def triangles():
    return len(surface()["tin"]["triangles"])

# A flat 100 x 100 m surface at z 100.
run("RD_PROJECT SmokeBreak")
run("RD_POINTADD AT=0,0;0,100;100,0;100,100;50,50 Z=100 D=SMOKE")
run("RD_SURFCREATE EG")
triangles_before = triangles()

# A closed 3D polyline at the surface's elevation, in the drawing.
r = run("3DPOLY 10,10,100 90,10,100 50,90,100 C")
q = req({"op": "query", "detail": "full"})
# The surface draws its own border polyline on a C-* layer; filter by type and layer.
polys = [e["handle"] for e in q.get("entities", []) if e.get("type") == "Polyline3D" and e.get("layer") == "0"]
check(r.get("status") == "completed" and len(polys) == 1, f"closed 3D polyline drawn ({polys})")

# A standard breakline, as the dialog's default line adds it.
r = run(f"RD_SURFBREAK EG PL={polys[0]} TYPE=STANDARD")
b = breaklines()
check("error" not in r and len(b) == 1, f"standard breakline stored ({len(b)})")
if b:
    pts = b[0] if isinstance(b[0], list) else b[0].get("points", [])
    # Closed: the first vertex is repeated; all at the surface's elevation.
    check(len(pts) == 4 and all(abs(pt[2] - 100.0) < 1e-6 for pt in pts), f"4 vertices at z 100 ({len(pts)})")
check(triangles() >= triangles_before, f"surface rebuilt with the breakline ({triangles()} triangles)")

# DEL=1 takes it back, so the wall can use the same line without crossing it.
r = run("RD_SURFBREAK EG DEL=1")
check("error" not in r and breaklines() == [], "DEL=1 removed the breakline")

# A wall through the same line, with the options the dialog offers.
r = run(f"RD_SURFBREAK EG PL={polys[0]} TYPE=WALL MAXDIST=10 HEIGHT=5 SIDE=RIGHT")
b = breaklines()
check("error" not in r and len(b) == 1, f"wall breakline stored ({len(b)})")
if b:
    wall = b[0]
    check(isinstance(wall, dict) and wall.get("type") == "Wall", f"typed wall ({wall.get('type') if isinstance(wall, dict) else wall})")
    check(wall.get("height") == 5 and wall.get("side") == "right", f"height 5, ground right ({wall.get('height')}, {wall.get('side')})")
    check(len(wall.get("points", [])) > 4, f"MAXDIST densified it ({len(wall.get('points', []))} vertices)")

# Refusals write nothing.
before = open(surface_path).read()
r = run("RD_SURFBREAK EG TYPE=WALL HEIGHT=3")
check("error" in r and "SIDE=LEFT|RIGHT" in json.dumps(r), "wall without SIDE refused")
r = run("RD_SURFBREAK EG TYPE=WALL HEIGHT=3 SIDE=UP")
check("error" in r and "use LEFT or RIGHT" in json.dumps(r), "bad SIDE refused")
r = run("RD_SURFBREAK EG MAXDIST=0")
check("error" in r and "needs a positive number" in json.dumps(r), "MAXDIST=0 refused")
check(open(surface_path).read() == before, "refusals wrote nothing")

# LIST only prints.
r = run("RD_SURFBREAK EG LIST")
check("error" not in r and open(surface_path).read() == before, "typed list changes nothing")

# A project with no surfaces: bare says so, with no dialog.
run("RD_PROJECT NoSurf")
r = run("RD_SURFBREAK")
check("error" in r and "has no surfaces" in json.dumps(r).lower(), "no-surface project says so")
check(r.get("status") != "waiting_input", "no-surface project does not open a dialog")

# Bare in a project with surfaces: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokeBreak")
r = run("RD_SURFBREAK")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
