"""Smoke test for RD_DITCHMARKS (#2071), over OCS --serve.

Usage: python -I smoke_ditchmarks.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve and builds a real project: a north-running alignment at
grade 101 over a ground surface sloping 5 % down to the east through 101, so
the left side is in cut and the right in fill, with a road assembly whose
daylight finds the ground. Then:

- RD_DITCHMARKS Corr draws an X on C-DRAIN-DITCH at every corridor station,
  at -4.828 on the left (cut) and +4.828 on the right (fill): the offset of
  each mark, the side it is on and the ground there are checked;
- the marks go in one undo group: one Undo takes them all away;
- OFFSET=6 moves the marks to 6 m, and a rerun for the same corridor
  replaces the marks instead of stacking them.

Every run uses the test display, never the user's screen.
"""
import json, os, re, shutil, subprocess, sys, time

app, S, so, toml = sys.argv[1:5]

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from testenv import use_test_display
use_test_display()  # the test display, never the user's screen

OFFSET = 4.828
GRADE = 101.0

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
json.dump(settings, open(os.path.join(plugin, "settings.json"), "w"))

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

# The ground: z = 101 - 0.05 * easting, so it is above the road on the west
# (left, cut) and below it on the east (right, fill).
run("RD_PROJECT SmokeDitch")
run("RD_POINTADD AT=-50,-50,103.5;100,-50,96;-50,350,103.5;100,350,96 N=1 D=GRND")
run("RD_SURFCREATE EG")
run("RD_ALIGNLAYOUT NAME=Main_Road AT=0,0;0,300")
grade = os.path.join(S, "grade.csv")
open(grade, "w").write("Station,Elevation\n0,101\n300,101\n")
run(f"RD_PROFIMPORT {grade} NAME=FG")
# A composer copy with a daylight, as Save to project writes it: 3.5 m lanes
# at -2 %, 1.5 m shoulders at -4 % and a 50 % daylight, mirrored.
root = os.path.join(S, "projects", "SmokeDitch")
composer = os.path.join(root, "composer")
os.makedirs(os.path.join(composer, "assemblies"), exist_ok=True)
os.makedirs(os.path.join(composer, "subassemblies"), exist_ok=True)
json.dump({
    "version": 2, "name": "Road Lane", "side": "Left",
    "points": [
        {"name": "E", "code": "ETW", "rule": {"type": "WidthSlope", "width": 3.5, "slope": -2.0}, "superelevation": True},
        {"name": "S", "code": "EPS", "from": "E", "rule": {"type": "WidthSlope", "width": 1.5, "slope": -4.0}, "shoulder": True},
        {"name": "DL", "code": "DL", "from": "S", "rule": {"type": "SlopeToSurface", "cut": 50.0, "fill": 50.0}},
    ],
    "links": [{"from": "Origin", "to": "E", "code": "Top"}, {"from": "E", "to": "S", "code": "Top"},
              {"from": "S", "to": "DL", "code": "Top"}],
}, open(os.path.join(composer, "subassemblies", "Road Lane.json"), "w"))
json.dump({"version": 1, "name": "Road", "pieces": [{"subassembly": "Road Lane", "mirror": True}]},
          open(os.path.join(composer, "assemblies", "Road.json"), "w"))
run("RD_CORRIDOR Main Road PROFILE=FG ASSEMBLY=Road SURF=EG NAME=Corr")

def ditch_lines():
    r = req({"op": "query", "layer": "C-DRAIN-DITCH", "detail": "full"})
    return r.get("entities", [])

def ground_z(x):
    return GRADE - 0.05 * x

def mark_centres():
    out = []
    for e in ditch_lines():
        start, end = e.get("start"), e.get("end")
        if start is None or end is None:
            continue
        out.append(((start[0] + end[0]) / 2.0, (start[1] + end[1]) / 2.0, (start[2] + end[2]) / 2.0))
    return out

run("RD_DITCHMARKS Corr")
time.sleep(1.0)
lines = ditch_lines()
check(len(lines) == 2 * 31, f"31 stations in cut on the left: 31 marks, 2 lines each ({len(lines)} lines)")
centres = mark_centres()
check(len(centres) == len(lines), "every ditch entity is a line with a midpoint")
xs = sorted({round(c[0], 6) for c in centres})
check(xs == [-OFFSET], f"only the left (cut) side is marked, at -{OFFSET} m (x = {xs})")
check(all(abs(c[2]) < 1e-9 for c in centres), "the marks are plan entities at z 0")
check(all(-1e-9 <= c[1] <= 300.0 + 1e-9 for c in centres), "every mark is on an alignment station")
# The right side is in fill here (ground below the 101 m road), so it has no
# mark; the left side's ground is above the road, so every mark is on a cut.
check(all(ground_z(c[0]) > GRADE for c in centres), "every mark is on a cut side (ground above the road)")
check(ground_z(OFFSET) < GRADE, "the right side is in fill and unmarked")

# One undo group: one Undo takes every mark away.
n_before = len(ditch_lines())
req({"op": "query", "type": "Line", "limit": 1})  # fresh state
u = req({"op": "undo"})
if "Refresh state" in json.dumps(u):
    req({"op": "query", "type": "Line", "limit": 1})
    u = req({"op": "undo"})
print("undo:", json.dumps(u)[:160])
check(len(ditch_lines()) == 0, f"one Undo takes all {n_before} mark lines away ({len(ditch_lines())} left)")

# A second profile 1 m below grade puts both sides in cut; a second corridor
# on it shows both sides marked on their own.
lower = os.path.join(S, "grade2.csv")
open(lower, "w").write("Station,Elevation\n0,100\n300,100\n")
run(f"RD_PROFIMPORT {lower} NAME=FG2")
run("RD_CORRIDOR Main Road PROFILE=FG2 ASSEMBLY=Road SURF=EG NAME=Corr2")
run("RD_DITCHMARKS Corr2")
time.sleep(1.0)
lines = ditch_lines()
check(len(lines) == 2 * 62, f"31 stations in cut on both sides: 62 marks, 2 lines each ({len(lines)} lines)")
centres = mark_centres()
xs = sorted({round(c[0], 6) for c in centres})
check(xs == [-OFFSET, OFFSET], f"both sides are marked on their own at -+{OFFSET} (x = {xs})")
check(all(ground_z(c[0]) > 100.0 for c in centres), "every mark is on a cut side (both grounds above the 100 m road)")
# Each X is two lines, so two centres per mark.
left = sum(1 for c in centres if c[0] < 0) // 2
right = sum(1 for c in centres if c[0] > 0) // 2
check(left == right == 31, f"one mark per station per cut side ({left} left, {right} right)")

# OFFSET is a setting: clear these and draw at 6 m.
req({"op": "query", "type": "Line", "limit": 1})
u = req({"op": "undo"})
if "Refresh state" in json.dumps(u):
    req({"op": "query", "type": "Line", "limit": 1})
    u = req({"op": "undo"})
check(len(ditch_lines()) == 0, "one Undo clears the second corridor's marks")
run("RD_DITCHMARKS Corr2 OFFSET=6")
time.sleep(1.0)
xs6 = sorted({round(c[0], 6) for c in mark_centres()})
check(xs6 == [-6.0, 6.0], f"OFFSET=6 moves the marks to -+6 m (x = {xs6})")

# A rerun for the same corridor replaces its marks instead of stacking them,
# and changing OFFSET leaves no mark at the old distance.
n6 = len(ditch_lines())
run("RD_DITCHMARKS Corr2 OFFSET=6")
time.sleep(1.0)
check(len(ditch_lines()) == n6, f"a rerun replaces the marks instead of stacking them ({len(ditch_lines())} lines, was {n6})")
run("RD_DITCHMARKS Corr2")
time.sleep(1.0)
check(len(ditch_lines()) == n6, f"a rerun at the default OFFSET replaces too ({len(ditch_lines())} lines, was {n6})")
xs = sorted({round(c[0], 6) for c in mark_centres()})
check(xs == [-OFFSET, OFFSET], f"no mark is left at the old 6 m offset (x = {xs})")

p.stdin.close()
p.terminate()
try:
    p.wait(timeout=20)
except subprocess.TimeoutExpired:
    p.kill()
err = open(S + "/err.txt").read()
for bad in ("request failed", "panicked"):
    check(bad not in err, f"no host error: {bad}")
if failures:
    print("\nFAILED:", *failures, sep="\n  ")
    sys.exit(1)
print("\nall checks passed")
