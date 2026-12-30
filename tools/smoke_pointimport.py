"""Smoke test for the point import dialog work (#914/#919), over OCS --serve.

Usage: python -I smoke_pointimport.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks the typed lines the dialog dispatches:
LAYER draws the points there; GROUP joins (or makes) a group; SURFACE makes a
surface from this import's points (a group named for the surface when no
GROUP is given) and rebuilds it, adding the group to an existing points
surface and keeping what it had (a surface of another kind is refused);
two formats (PNEZD and NEZ) parse. The bare command opens the two-step
dialog (serve can't answer it; keep it last).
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

root = os.path.join(S, "projects", "SmokeImport")
points_path = os.path.join(root, "points.json")
def stored():
    return json.load(open(points_path))
def group(name):
    return next((g for g in stored()["groups"] if g["name"] == name), None)
def surface(name):
    return json.load(open(os.path.join(root, "surface", name + ".json")))
def entities(layer):
    return req({"op": "query", "layer": layer, "detail": "full"}).get("entities", [])

def csv(name, lines):
    path = os.path.join(S, name)
    open(path, "w").write("\n".join(lines) + "\n")
    return path

run("RD_PROJECT SmokeImport")
main_csv = csv("main.csv", [
    "Point,Northing,Easting,Elevation,Description",
    "1,5000,2000,101.25,EP",
    "2,5010,2005,101.75,EP",
    "3,5005,2010,102.00,CL",
    "4,4990,2000,101.00,CL",
])
r = run(f"RD_POINTIMPORT FORMAT=PNEZD LAYER=C-IMPORT GROUP=Survey SURFACE=EG {main_csv}")
check("error" not in r, "typed import with LAYER, GROUP and SURFACE runs")

pts = stored()["points"]
check(len(pts) == 4, f"four points imported ({len(pts)})")
check(all(p.get("layer") == "C-IMPORT" for p in pts), f"every point has the chosen layer ({[p.get('layer') for p in pts]})")
g = group("Survey")
check(g is not None and g["points"] == [1, 2, 3, 4], f"points joined the new group Survey ({g and g['points']})")
check(group("All Points") is not None, "the built-in All Points group is there")

s = surface("EG")
check(s["definition"]["type"] == "Points" and s["definition"]["groups"] == ["Survey"],
      f"EG is built from the Survey group ({s['definition']})")
check(len(s["tin"]["vertices"]) == 4, f"EG has the four imported points ({len(s['tin']['vertices'])})")

markers = [e for e in entities("C-IMPORT") if e.get("display_type") in ("Line", "Circle")]
labels = [e for e in entities("C-IMPORT") if e.get("display_type") == "Text"]
check(len(markers) > 0 and len(labels) > 0, f"points draw on the chosen layer ({len(markers)} markers, {len(labels)} labels)")
check(not any(e.get("display_type") in ("Line", "Circle", "Text") for e in entities("C-POINTS")),
      "no point markers are left on C-POINTS")

# SURFACE alone: no GROUP, so the points join a group named for the
# surface, spaces typed as `_`; NEZ has no point number or description.
second_csv = csv("second.csv", ["5000,2000,110.0", "5010,2005,110.5", "5005,2010,111.0"])
r = run(f"RD_POINTIMPORT FORMAT=NEZ SURFACE=New_Ground {second_csv}")
check("error" not in r, "SURFACE without GROUP runs")
g = group("New Ground")
check(g is not None and g["points"] == [5, 6, 7], f"the surface's group holds exactly the new points ({g and g['points']})")
s = surface("New Ground")
check(s["definition"]["groups"] == ["New Ground"] and len(s["tin"]["vertices"]) == 3,
      f"New Ground is built from its own group ({s['definition']})")
pts = stored()["points"]
check([p["elevation"] for p in pts if p["number"] in (5, 6, 7)] == [110.0, 110.5, 111.0], "NEZ reads z from the third column")

# An existing group and surface: the points join Survey and EG is rebuilt
# from all five of its points, keeping the same definition. Point 7 is
# taken, so this one gets the next free number.
third_csv = csv("third.csv", ["7,5020,2010,102.5,EP"])
r = run(f"RD_POINTIMPORT FORMAT=PNEZD GROUP=Survey SURFACE=EG {third_csv}")
check("error" not in r, "import into the existing group and surface runs")
check(group("Survey")["points"] == [1, 2, 3, 4, 8], f"the existing group keeps its points and gains the renumbered one ({group('Survey')['points']})")
s = surface("EG")
check(len(s["tin"]["vertices"]) == 5 and s["definition"]["groups"] == ["Survey"],
      f"EG was rebuilt from the five Survey points ({len(s['tin']['vertices'])})")

# Importing into EG from another group adds that group and keeps the one
# already there (it used to replace the whole definition).
fourth_csv = csv("fourth.csv", ["8,5030,2015,103.0,EP"])
r = run(f"RD_POINTIMPORT FORMAT=PNEZD GROUP=Extra SURFACE=EG {fourth_csv}")
check("error" not in r, "import into a surface from another group runs")
check(group("Extra")["points"] == [9], f"the new group holds the renumbered point ({group('Extra')['points']})")
s = surface("EG")
check(s["definition"]["groups"] == ["Survey", "Extra"],
      f"EG kept Survey and gained Extra ({s['definition']['groups']})")
check(len(s["tin"]["vertices"]) == 6, f"EG holds both groups' points ({len(s['tin']['vertices'])})")

# A surface not built from points is refused; the points are still imported.
tin_path = os.path.join(root, "surface", "Tin.json")
open(tin_path, "w").write(json.dumps({"name": "Tin", "definition": {"type": "Tin"},
                                      "tin": {"vertices": [], "triangles": []}}))
before = open(tin_path).read()
fifth_csv = csv("fifth.csv", ["9,5040,2020,104.0,EP"])
r = run(f"RD_POINTIMPORT FORMAT=PNEZD GROUP=Extra SURFACE=Tin {fifth_csv}")
check("error" in r and "only a points surface" in json.dumps(r), "a non-points surface is refused")
check(open(tin_path).read() == before, "the refused surface import left Tin.json alone")
check(len(stored()["points"]) == 10, "the points were imported anyway")

# A bad format is refused before anything is read or added.
before = open(points_path).read()
r = run(f"RD_POINTIMPORT FORMAT=PZD {main_csv}")
check("error" in r and "needs N and E" in json.dumps(r), "a bad FORMAT is refused")
check(open(points_path).read() == before, "the refused import wrote nothing")

# The bare command opens the two-step dialog (serve can't answer it; keep
# it last).
r = run("RD_POINTIMPORT")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
