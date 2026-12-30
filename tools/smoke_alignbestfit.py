"""Smoke test for RD_ALIGNBESTFIT (W9 first slice), over OCS --serve.

Usage: python -I smoke_alignbestfit.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks on a real project: a point group of six points
(two straight runs meeting at a right angle) fits two lines and saves the
alignment, the drawn alignment lands on C-ALIGN, an existing name and bad
options are refused, and (when the serve build has an undo op) one undo takes
the drawn alignment away. A second project then checks ARC= (line, curve, line; one undo; refusals save nothing).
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

root = os.path.join(S, "projects", "SmokeBestFit")
def align(name):
    path = os.path.join(root, "align", name + ".json")
    return json.load(open(path)) if os.path.isfile(path) else None

def align_entities():
    return [e for e in req({"op": "query", "layer": "C-ALIGN", "detail": "full"}).get("entities", []) if e.get("handle")]

run("RD_PROJECT SmokeBestFit")
# Two straight runs meeting at a right angle: (N 0..20, E 0) then (N 20, E 0..30).
run("RD_POINTADD AT=0,0;0,10;0,20;10,20;20,20;30,20 N=1 Z=100 D=TP")

r = run("RD_ALIGNBESTFIT NAME=Fit GROUP=All_Points")
check("error" not in r, "the fit ran")
data = align("Fit")
check(data is not None, "align/Fit.json is written")
if data:
    geom = data.get("CoordGeom") or []
    check(len(geom) == 2 and all(g.get("Type") == "Line" for g in geom), f"two straight lines ({[g.get('Type') for g in geom]})")
    if len(geom) == 2:
        def ends(g):
            return (tuple(round(v, 6) for v in g["Start"]), tuple(round(v, 6) for v in g["End"]))
        check(ends(geom[0]) == ((0.0, 0.0), (20.0, 0.0)), f"line 1 runs north from the first point ({ends(geom[0])})")
        check(ends(geom[1]) == ((20.0, 0.0), (20.0, 30.0)), f"line 2 meets it at the PI and ends at the last point ({ends(geom[1])})")
    check(data.get("staStart") == 0.0, f"starts at station 0 ({data.get('staStart')})")
check(bool(align_entities()), "the alignment is drawn on C-ALIGN")

# Refusals change nothing.
for cmd, want in [
    ("RD_ALIGNBESTFIT NAME=Fit GROUP=All_Points", "already an alignment"),
    ("RD_ALIGNBESTFIT NAME=Other GROUP=All_Points TOL=0", "TOL=0"),
    ("RD_ALIGNBESTFIT NAME=Other GROUP=Nowhere", "no point group"),
    ("RD_ALIGNBESTFIT NAME=Other", "Give GROUP"),
]:
    r = run(cmd)
    check("error" in r and want.lower() in json.dumps(r).lower(), f"refused: {cmd}")
check(align("Other") is None, "a refusal wrote no alignment")

# One undo takes the drawn alignment away, when --serve has an undo op.
before = len(align_entities())
u = req({"op": "undo"})
print("undo:", json.dumps(u)[:160])
if "unknown" in json.dumps(u).lower():
    print("skip: this --serve has no undo op (the unit tests check the one undo group)")
else:
    check(u.get("ok", True) and "error" not in u, f"undo accepted ({json.dumps(u)[:100]})")
    after = len(align_entities())
    check(after < before, f"one undo took the drawn alignment away ({before} -> {after})")

# ARC=: a line, a fitted arc and a line (quarter circle R=10, centre (10,10)); ARC= counts positions in the group, so a fresh project
# keeps them points 3-7 (1-2 and 8-9 are the lines).
root = os.path.join(S, "projects", "SmokeBestFitArc")
run("RD_PROJECT SmokeBestFitArc")
run("RD_POINTADD AT=100,0;100,5;100,10;100.761,13.827;102.929,17.071;106.173,19.239;110,20;120,20;130,20 N=1 Z=100 D=TP")
n_before = len(align_entities())
r = run("RD_ALIGNBESTFIT NAME=Curve ARC=3-7 GROUP=All_Points")
check("error" not in r, "the ARC= fit ran")
data = align("Curve")
check(data is not None, "align/Curve.json is written")
if data:
    types = [g.get("Type") for g in data.get("CoordGeom") or []]
    check(types.count("Curve") == 1, f"one curve in the ARC= alignment ({types})")
check(len(align_entities()) > n_before, "the ARC= alignment is drawn")
u = req({"op": "undo"})
if "unknown" not in json.dumps(u).lower():
    check(len(align_entities()) == n_before, "one undo takes the ARC= alignment away")
r = run("RD_ALIGNBESTFIT NAME=Bad ARC=3-4 GROUP=All_Points")
check("error" in r and align("Bad") is None, "ARC= with too few points is refused and saves nothing")
r = run("RD_ALIGNBESTFIT NAME=Bad2 ARC=3-7 R=50 GROUP=All_Points")
check("error" in r and align("Bad2") is None, "ARC= with R= is refused and saves nothing")

p.stdin.close()
p.terminate()
try:
    p.wait(timeout=20)
except subprocess.TimeoutExpired:
    p.kill()

if failures:
    print(f"\n{len(failures)} FAILED")
    sys.exit(1)
print("\nall ok")
