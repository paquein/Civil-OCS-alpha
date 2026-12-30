"""Smoke test for the RD_SURFLABEL dialog work (#749), over OCS --serve.

Usage: python -I smoke_surflabel.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks on a real project with a flat surface: real
spot, slope and two-point labels given with AT= (stored and drawn), LIST
changing nothing, DEL taking one label and redrawing, del and off-surface
refusals changing nothing, DEL=* removing them all, what a project with no
surfaces says, and the bare dialog opening (waiting_input).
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

root = os.path.join(S, "projects", "SmokeLabel")
labels_path = os.path.join(root, "surface", "labels", "EG.json")

def labels():
    if not os.path.exists(labels_path):
        return []
    return json.load(open(labels_path))

def spot_entities():
    return req({"op": "query", "layer": "C-TOPO-SPOT", "detail": "full"}).get("entities", [])

def label_texts():
    return [e for e in spot_entities() if e.get("display_type") == "Text"]

# A flat 100 x 100 m surface at z 100, so every label reads 100.00 / 0.00%.
run("RD_PROJECT SmokeLabel")
run("RD_POINTADD AT=0,0;0,100;100,0;100,100;50,50 Z=100 D=SMOKE")
run("RD_SURFCREATE EG")

# Real labels of all three kinds, given with AT= (x,y in drawing coords).
r = run("RD_SURFLABEL EG SPOT AT=10,20;30,40")
lab = labels()
check("error" not in r and [l["type"] for l in lab] == ["Spot", "Spot"], f"two spots stored ({[l['type'] for l in lab]})")
check([l["at"] for l in lab] == [[20.0, 10.0], [40.0, 30.0]], f"spots stored by northing,easting ({lab})")
texts = label_texts()
check(len(texts) == 2 and all(t.get("value") == "100.00" for t in texts), f"each spot drawn with its 100.00 text ({[t.get('value') for t in texts]})")

run("RD_SURFLABEL EG SLOPE AT=50,50")
run("RD_SURFLABEL EG SLOPE2 AT=10,10;90,90")
lab = labels()
check([l["type"] for l in lab] == ["Spot", "Spot", "Slope", "Slope2"], f"slope and two-point slope stored ({[l['type'] for l in lab]})")
texts = label_texts()
check(len(texts) == 4 and [t.get("value") for t in texts].count("0.00%") == 2, f"four labels drawn, two at 0.00% ({[t.get('value') for t in texts]})")

# LIST only prints: the stored labels and the drawing stay as they are.
before = labels()
r = run("RD_SURFLABEL EG LIST")
check("error" not in r and labels() == before and len(label_texts()) == 4, "LIST changes nothing")

# DEL=n takes that label and redraws without it.
r = run("RD_SURFLABEL EG DEL=2")
lab = labels()
check("error" not in r and [l["type"] for l in lab] == ["Spot", "Slope", "Slope2"], f"DEL=2 removed the second spot ({[l['type'] for l in lab]})")
check(len(label_texts()) == 3, "redrawn with three labels")

# Refusals write nothing: a number out of range, and a point off the surface.
before = open(labels_path).read()
r = run("RD_SURFLABEL EG DEL=99")
check("error" in r and "use 1 to 3 or *" in json.dumps(r), "DEL=99 refused")
check(open(labels_path).read() == before, "DEL refusal left the labels unchanged")
r = run("RD_SURFLABEL EG SPOT AT=500,500")
check("error" in r and "off surface" in json.dumps(r).lower(), "off-surface point refused")
check(open(labels_path).read() == before, "off-surface refusal left the labels unchanged")

# DEL=* removes them all; the drawn labels go too.
r = run("RD_SURFLABEL EG DEL=*")
check("error" not in r and not os.path.exists(labels_path), "DEL=* removed every label (file gone)")
check(len(label_texts()) == 0, "no C-TOPO-SPOT text left")

# A project with no surfaces: bare says so, with no dialog.
run("RD_PROJECT NoSurf")
r = run("RD_SURFLABEL")
check("error" in r and "has no surfaces" in json.dumps(r).lower(), "no-surface project says so")
check(r.get("status") != "waiting_input", "no-surface project does not open a dialog")

# Bare in a project with a surface: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokeLabel")
run("RD_SURFLABEL EG SPOT AT=10,10")
r = run("RD_SURFLABEL")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
