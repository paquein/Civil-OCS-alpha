"""Smoke test for WS13: RD_CORRIDORSURF's boundary codes and overhang
correction, over OCS --serve.

Usage: python -I smoke_corridorsurf_options.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve and builds two corridors:

- a normal two-sided road, whose top surface is then clipped with
  BOUNDARY=DATUM (the pavement edge) instead of the outermost shoulder links;
- a one-sided curb whose top link folds 0.2 m back over the gutter, with
  OVERHANG=TOP and OVERHANG=BOTTOM keeping the curb top and the gutter.

The surfaces are read back from the project's JSON: the definition keeps the
options, the TIN's elevation is sampled at hand-worked offsets, and the same
holds after RD_CORRIDOR rebuilds them. The test display is used, never the
user's screen.
"""
import json, math, os, re, shutil, subprocess, sys, time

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

loaded = False
for _ in range(30):
    r = run("RD_HELLO")
    if "Unknown command" not in json.dumps(r):
        loaded = True
        break
    time.sleep(0.5)
check(loaded, "plugin loaded")
print("new:", json.dumps(req({"op": "new"}))[:120])

root = os.path.join(S, "projects", "SmokeSurfOpts")
surface = lambda name: os.path.join(root, "surface", name + ".json")

def surface_json(name):
    return json.load(open(surface(name)))

def elev_at(tin, n, e):
    """The TIN's elevation at (north, east), or None outside it."""
    v, tris = tin["vertices"], tin["triangles"]
    for t in tris:
        (n0, e0, z0), (n1, e1, z1), (n2, e2, z2) = (v[i] for i in t)
        det = (n1 - n2) * (e0 - e2) + (e2 - e1) * (n0 - n2)
        if abs(det) < 1e-12:
            continue
        l0 = ((n1 - n2) * (e - e2) + (e2 - e1) * (n - n2)) / det
        l1 = ((n2 - n0) * (e - e2) + (e0 - e2) * (n - n2)) / det
        l2 = 1.0 - l0 - l1
        if min(l0, l1, l2) >= -1e-9:
            return l0 * z0 + l1 * z1 + l2 * z2
    return None

def sample(name, station, offset):
    """Elevation `offset` metres to the side of the alignment at `station`
    (the alignment runs north, so the station is the northing). Tries both
    sides and returns the first on-surface."""
    tin = surface_json(name)["tin"]
    for e in (offset, -offset):
        z = elev_at(tin, station, e)
        if z is not None:
            return z
    return None

def definition(name):
    return surface_json(name)["definition"]

run("RD_PROJECT SmokeSurfOpts")
run("RD_POINTADD AT=-50,0;100,0;-50,300;100,300 N=1 Z=100 D=CORNER")
run("RD_SURFCREATE EG")
run("RD_ALIGNLAYOUT NAME=Main_Road AT=0,0;0,300")
grade = os.path.join(S, "grade.csv")
open(grade, "w").write("Station,Elevation\n0,101\n300,101\n")
run(f"RD_PROFIMPORT {grade} NAME=FG")

# The two assemblies, as Save to project writes them.
composer = os.path.join(root, "composer")
os.makedirs(os.path.join(composer, "assemblies"), exist_ok=True)
os.makedirs(os.path.join(composer, "subassemblies"), exist_ok=True)
json.dump({
    "version": 2, "name": "Road Lane", "side": "Left",
    "points": [
        {"name": "E", "code": "ETW", "rule": {"type": "WidthSlope", "width": 3.5, "slope": -2.0}, "superelevation": True},
        {"name": "S", "code": "EPS", "from": "E", "rule": {"type": "WidthSlope", "width": 1.5, "slope": -4.0}, "shoulder": True},
        {"name": "EB", "code": "ETWB", "from": "E", "rule": {"type": "Depth", "depth": 0.3}},
        {"name": "PB", "code": "PB", "rule": {"type": "Depth", "depth": 0.3}},
    ],
    "links": [{"from": "Origin", "to": "E", "code": "Top"}, {"from": "E", "to": "S", "code": "Top"},
              {"from": "E", "to": "EB", "code": "Top"}, {"from": "EB", "to": "PB", "code": "DATUM"},
              {"from": "Origin", "to": "PB", "code": "Top"}],
}, open(os.path.join(composer, "subassemblies", "Road Lane.json"), "w"))
json.dump({"version": 1, "name": "Road", "pieces": [{"subassembly": "Road Lane", "mirror": True}]},
          open(os.path.join(composer, "assemblies", "Road.json"), "w"))
json.dump({
    "version": 2, "name": "Curb Lane", "side": "Right",
    "points": [
        {"name": "G", "code": "GUTTER", "rule": {"type": "WidthSlope", "width": 5.0, "slope": 0.0}},
        {"name": "CTF", "code": "CURB", "from": "G", "rule": {"type": "Depth", "depth": -0.15}},
        {"name": "CTB", "code": "CURB", "from": "CTF", "rule": {"type": "WidthSlope", "width": -0.2, "slope": 0.0}},
    ],
    "links": [{"from": "Origin", "to": "G", "code": "Top"}, {"from": "G", "to": "CTF", "code": "Top"},
              {"from": "CTF", "to": "CTB", "code": "Top"}],
}, open(os.path.join(composer, "subassemblies", "Curb Lane.json"), "w"))
json.dump({"version": 1, "name": "Curb", "pieces": [{"subassembly": "Curb Lane", "mirror": False}]},
          open(os.path.join(composer, "assemblies", "Curb.json"), "w"))

check(run("RD_CORRIDOR Main_Road PROFILE=FG ASSEMBLY=Road SURF=EG NAME=Road_Corr").get("ok") is True, "the road corridor builds")
check(run("RD_CORRIDOR Main_Road PROFILE=FG ASSEMBLY=Curb NAME=Curb_Rd").get("ok") is True, "the curb corridor builds")

# 1. Boundary codes: the top spans the shoulders (±5 m); BOUNDARY=DATUM keeps
# the pavement only (±3.5 m).
check(run("RD_CORRIDORSURF Road_Corr NAME=Road_Top").get("ok") is True, "the open top builds")
check(run("RD_CORRIDORSURF Road_Corr BOUNDARY=DATUM NAME=Road_Pave_Top").get("ok") is True, "the pavement-clipped top builds")
check(definition("Road Top") == {"type": "Corridor", "corridor": "Road Corr"}, f"no boundary: {definition('Road Top')}")
check(definition("Road Pave Top") == {"type": "Corridor", "corridor": "Road Corr",
                                      "boundary": {"left": "DATUM", "right": "DATUM"}},
      f"boundary kept: {definition('Road Pave Top')}")
for off, want in [(4.5, True), (3.0, True)]:
    check(sample("Road Top", 150, off) is not None, f"open top is on the surface at {off} m")
for off, want in [(4.5, False), (3.0, True)]:
    z = sample("Road Pave Top", 150, off)
    check((z is not None) == want, f"pavement top at {off} m: {'on' if want else 'off'} ({z})")

# 2. Overhang correction on the curb: over 4.8–5 m the top link hangs over
# the gutter. TOP keeps the curb top (0.15 m up); BOTTOM keeps the gutter.
check(run("RD_CORRIDORSURF Curb_Rd NAME=Curb_Uncorrected").get("ok") is True, "the uncorrected surface builds")
check(run("RD_CORRIDORSURF Curb_Rd OVERHANG=TOP NAME=Curb_Top").get("ok") is True, "the top-corrected surface builds")
check(run("RD_CORRIDORSURF Curb_Rd OVERHANG=BOTTOM NAME=Curb_Bottom").get("ok") is True, "the bottom-corrected surface builds")
check(definition("Curb Uncorrected") == {"type": "Corridor", "corridor": "Curb Rd"}, f"uncorrected: {definition('Curb Uncorrected')}")
check(definition("Curb Top").get("overhang") == "top", f"top kept: {definition('Curb Top')}")
check(definition("Curb Bottom").get("overhang") == "bottom", f"bottom kept: {definition('Curb Bottom')}")
for off, want in [(4.9, 101.15), (4.5, 101.0)]:
    z = sample("Curb Top", 150, off)
    check(z is not None and abs(z - want) < 1e-6, f"top sheet at {off} m: {want} ({z})")
for off in (4.5, 4.9):
    z = sample("Curb Bottom", 150, off)
    check(z is not None and abs(z - 101.0) < 1e-6, f"bottom sheet at {off} m: 101.0 ({z})")

# 3. Rebuilt: RD_CORRIDOR rebuilds every corridor surface with its options.
check(run("RD_CORRIDOR Main_Road PROFILE=FG ASSEMBLY=Road SURF=EG NAME=Road_Corr").get("ok") is True, "the road corridor builds")
check(run("RD_CORRIDOR Main_Road PROFILE=FG ASSEMBLY=Curb NAME=Curb_Rd").get("ok") is True, "the curb corridor builds")
check(definition("Road Pave Top").get("boundary", {}).get("left") == "DATUM", "the boundary survives a rebuild")
check(sample("Road Pave Top", 150, 4.5) is None, "and still clips the shoulder")
check(definition("Curb Top").get("overhang") == "top", "the top correction survives a rebuild")
check(definition("Curb Bottom").get("overhang") == "bottom", "the bottom correction survives a rebuild")
z = sample("Curb Top", 150, 4.9)
check(z is not None and abs(z - 101.15) < 1e-6, f"the rebuilt top sheet is the curb top ({z})")
z = sample("Curb Bottom", 150, 4.9)
check(z is not None and abs(z - 101.0) < 1e-6, f"the rebuilt bottom sheet is the gutter ({z})")

# 4. Bad values are refused, not saved.
before = sorted(os.listdir(os.path.join(root, "surface")))
for cmd, want in [("RD_CORRIDORSURF Curb_Rd OVERHANG=side", "use TOP"),
                  ("RD_CORRIDORSURF Curb_Rd BOUNDARY=EDGE", "no link code 'EDGE'"),
                  ("RD_CORRIDORSURF Curb_Rd BOUNDARY=", "needs a link code")]:
    r = run(cmd)
    out = json.dumps(r)
    check(want in out, f"refused: {cmd} ({out[:120]})")
check(sorted(os.listdir(os.path.join(root, "surface"))) == before, "a refused command saves no surface")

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
