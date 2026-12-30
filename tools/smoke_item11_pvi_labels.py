"""Smoke test for item 11: boxed PVI labels over OCS --serve.

Usage: python -I smoke_item11_pvi_labels.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Runs an isolated OCS with the plugin built from this tree, draws a profile
view on a 4-PVI design profile and checks the labels on C-PROF-LBL: the
`PVI STA`/`PVI EL` stack is gone, each interior PVI has `STA:` (two decimals) and `Elev:`
(three) (plus K and LVC when it has a curve), each sits in a
4-vertex polyline box centred over its PVI four text heights up, a vertical
leader runs from the PVI to the box, and a redraw keeps the new style.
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

loaded = False
for _ in range(30):
    if "Unknown command" not in json.dumps(run("RD_HELLO")):
        loaded = True
        break
    time.sleep(0.5)
check(loaded, "plugin loaded")
req({"op": "new"})

root = os.path.join(S, "projects", "SmokePviLabels")
run("RD_PROJECT SmokePviLabels")
run("RD_ALIGNLAYOUT NAME=Main AT=0,0;400,0")
d = os.path.join(root, "profile", "Main")
os.makedirs(d, exist_ok=True)
open(os.path.join(d, "FG.json"), "w").write(json.dumps({"name": "FG", "alignment": "Main", "source": {"type": "Layout"},
    "pvis": [{"station": 0, "elevation": 100}, {"station": 150, "elevation": 103},
             {"station": 300, "elevation": 104, "curve": {"type": "ParaCurve", "length": 60}},
             {"station": 400, "elevation": 101}]}))
r = run("RD_PROFILEVIEW Main NAME=V_1 DATUM=90 AT=0:-300")
check("error" not in r, f"profile view drawn: {json.dumps(r)[:120]}")

def labels():
    return req({"op": "query", "layer": "C-PROF-LBL", "detail": "full"}).get("entities", [])

def check_labels(when):
    ents = labels()
    texts = [e for e in ents if e.get("type") == "Text"]
    values = [t.get("value") for t in texts]
    check("STA: 0+150.00" in values and "Elev: 103.000" in values,
          f"{when}: a plain PVI has STA to 2 decimals and Elev to 3 ({values})")
    check("STA: 0+300.00" in values and "Elev: 104.000" in values, f"{when}: the curved PVI has its STA and Elev")
    check(any(v and v.startswith("K ") for v in values) and "LVC 60.00" in values,
          f"{when}: the curved PVI keeps K and LVC ({values})")
    check(not any(v and (v.startswith("PVI STA") or v.startswith("PVI EL")) for v in values),
          f"{when}: the old PVI STA/EL stack is gone")
    boxes = [e for e in ents if e.get("type") == "Polyline" and len(e.get("vertices", [])) == 4]
    centres = sorted((min(v[0] for v in b["vertices"]) + max(v[0] for v in b["vertices"])) / 2 for b in boxes)
    check(len(boxes) == 2 and abs(centres[0] - 150.0) < 1e-6 and abs(centres[1] - 300.0) < 1e-6,
          f"{when}: two boxes, centred over the PVIs ({centres})")
    bottom = {round(c): min(v[1] for v in b["vertices"]) for c, b in zip(centres, boxes)}
    def at(value):
        return next((t["position"] for t in texts if t.get("value") == value), None)
    sta, elev = at("STA: 0+150.00"), at("Elev: 103.000")
    # The label text height follows the project's drawing scale (1 m at the
    # default 1:500 with 2 mm paper text), so read it from the drawn text.
    h = next((t.get("height") for t in texts if t.get("value") == "STA: 0+150.00"), None) or 0.0
    print(f"label text height: {h}")
    check(h > 0, f"{when}: the label text has a height ({h})")
    check(sta is not None and elev is not None and abs(sta[1] - elev[1]) < 1e-9 and abs((elev[0] - sta[0]) - 1.5 * h) < 1e-9,
          f"{when}: the two lines sit side by side 1.5 text heights apart ({sta}, {elev})")
    check(sta is not None and abs(sta[1] - (bottom[150] + 0.5 * h)) < 1e-9,
          f"{when}: the lines start inside the box's bottom edge ({sta}, box bottom {bottom.get(150)})")
    # The leader runs four text heights from the PVI to the near edge of its
    # box: the bottom of a box above the PVI, or the top of one put below it
    # (the curved PVI's box goes below, clear of the BVC/EVC/HIGH PT labels).
    top = {round(c): max(v[1] for v in b["vertices"]) for c, b in zip(centres, boxes)}
    def leader(x, y0):
        edge = bottom[round(x)] if bottom[round(x)] > y0 else top[round(x)]
        return abs(abs(edge - y0) - 4 * h) < 1e-6 and any(
            e.get("type") == "Line"
            and abs(e["start"][0] - x) < 1e-9 and abs(e["end"][0] - x) < 1e-9
            and {round(e["start"][1], 6), round(e["end"][1], 6)} == {round(y0, 6), round(edge, 6)}
            for e in ents)
    check(leader(150.0, -170.0) and leader(300.0, -160.0),
          f"{when}: a vertical leader, four text heights, from each PVI to its box")

check_labels("drawn")
r = run("RD_PROFILEDRAW Main")
check("error" not in r, f"redraw: {json.dumps(r)[:120]}")
check_labels("redrawn")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
