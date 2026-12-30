"""Smoke test for the RD_SURFCONTOUR dialog work (#773), over OCS --serve.

Usage: python -I smoke_surfcontour.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks on a real project with a flat surface: a level
3D polyline added as a contour with the dialog's default weed/supplement
values, then with both off; typed LIST changing nothing; refusals (a bad
WEED, a bad SUPPLEMENT, an unknown option) changing nothing; what a project
with no surfaces says; and the bare dialog opening (waiting_input). --serve
can't press the dialog's OK: the unit tests cover the dialog's lines and
refusals.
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

root = os.path.join(S, "projects", "SmokeContour")
surface_path = os.path.join(root, "surface", "EG.json")

def surface():
    return json.load(open(surface_path))

def contours():
    return surface()["definition"].get("contours", [])

def triangles():
    return len(surface()["tin"]["triangles"])

# A flat 100 x 100 m surface at z 100.
run("RD_PROJECT SmokeContour")
run("RD_POINTADD AT=0,0;0,100;100,0;100,100;50,50 Z=100 D=SMOKE")
run("RD_SURFCREATE EG")
triangles_before = triangles()

# A level closed 3D polyline at z 90, a contour in the drawing.
r = run("3DPOLY 10,10,90 90,10,90 50,90,90 C")
q = req({"op": "query", "detail": "full"})
# The surface draws its own border polyline on a C-* layer; filter by type and layer.
polys = [e["handle"] for e in q.get("entities", []) if e.get("type") == "Polyline3D" and e.get("layer") == "0"]
check(r.get("status") == "completed" and len(polys) == 1, f"level 3D polyline drawn ({polys})")

# As the dialog's default line adds it: weeding 15:4 and supplementing 100:1.
r = run(f"RD_SURFCONTOUR EG #{polys[0]} WEED=15:4 SUPPLEMENT=100:1")
c = contours()
check("error" not in r and len(c) == 1, f"contour stored with the dialog's defaults ({len(c)})")
if c:
    check(c[0].get("weed") == [15, 4], f"weed 15:4 stored ({c[0].get('weed')})")
    check(c[0].get("supplement") == [100, 1], f"supplement 100:1 stored ({c[0].get('supplement')})")
    check(len(c[0].get("points", [])) >= 3 and all(abs(pt[2] - 90.0) < 1e-6 for pt in c[0]["points"]), f"points at z 90 ({len(c[0].get('points', []))})")
check(triangles() >= triangles_before, f"surface rebuilt with the contour ({triangles()} triangles)")

# DEL=1 takes it back.
r = run("RD_SURFCONTOUR EG DEL=1")
check("error" not in r and contours() == [], "DEL=1 removed the contour")

# Both options off, as the dialog's NO writes them.
r = run(f"RD_SURFCONTOUR EG #{polys[0]} WEED=NO SUPPLEMENT=NO")
c = contours()
check("error" not in r and len(c) == 1, f"contour stored with both options off ({len(c)})")
if c:
    check("weed" not in c[0] and "supplement" not in c[0], f"no weed or supplement ({c[0].get('weed')}, {c[0].get('supplement')})")

# Refusals write nothing.
before = open(surface_path).read()
r = run(f"RD_SURFCONTOUR EG #{polys[0]} WEED=0:4")
check("error" in r and "write <distance>:<angle>, or NO" in json.dumps(r), "WEED=0:4 refused")
r = run(f"RD_SURFCONTOUR EG #{polys[0]} SUPPLEMENT=abc")
check("error" in r and "write <distance>:<mid-ordinate>, or NO" in json.dumps(r), "bad SUPPLEMENT refused")
r = run(f"RD_SURFCONTOUR EG #{polys[0]} TYPE=WALL")
check("error" in r and "Unknown option 'TYPE'" in json.dumps(r), "unknown option refused")
check(open(surface_path).read() == before, "refusals wrote nothing")

# LIST only prints.
r = run("RD_SURFCONTOUR EG LIST")
check("error" not in r and open(surface_path).read() == before, "typed list changes nothing")

# A project with no surfaces: bare says so, with no dialog.
run("RD_PROJECT NoSurf")
r = run("RD_SURFCONTOUR")
check("error" in r and "has no surfaces" in json.dumps(r).lower(), "no-surface project says so")
check(r.get("status") != "waiting_input", "no-surface project does not open a dialog")

# Bare in a project with surfaces: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokeContour")
r = run("RD_SURFCONTOUR")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
