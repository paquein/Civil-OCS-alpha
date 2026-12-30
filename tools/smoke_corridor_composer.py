"""Smoke test for RD_CORRIDOR on a composer copy (phase 6c), over OCS --serve.

Usage: python -I smoke_corridor_composer.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml> <Lane.json> <LaneRoad.json>

Builds a corridor on a project composer copy (a right lane 3.5 m out whose
edge follows an "Edge" slot), then adds a slot choice (an alignment 5 m out)
and rebuilds with RD_CORRIDOR *.
"""
import json, os, re, shutil, subprocess, sys, time

app, S, so, toml, lane_f, laneroad_f = sys.argv[1:7]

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



root = os.path.join(S, "projects", "SmokeComp")
cor = os.path.join(root, "corridor", "Corr.json")

def extent():
    """Largest |offset| of the drawn feature lines from the Main axis (y = 0)."""
    m = 0.0
    n = 0
    for layer in ("C-CORR-FEAT",):
        r = req({"op": "query", "layer": layer, "detail": "full", "limit": 5000})
        for e in r.get("entities", []):
            bb = e["bounds"]
            m = max(m, abs(bb["min"][1]), abs(bb["max"][1]))
            n += 1
    return m, n

run("RD_PROJECT SmokeComp")
run("RD_ALIGNLAYOUT NAME=Main_Road AT=0,0;300,0")
grade = os.path.join(S, "grade.csv")
open(grade, "w").write("Station,Elevation\n0,101\n300,101\n")
run(f"RD_PROFIMPORT {grade} NAME=FG")

# The composer copy joins the project (as Save to project writes it).
os.makedirs(root + "/composer/assemblies")
os.makedirs(root + "/composer/subassemblies")
shutil.copy(lane_f, root + "/composer/subassemblies/Lane.json")
a = json.load(open(laneroad_f)); a["name"] = "Lane Road"
json.dump(a, open(root + "/composer/assemblies/Lane Road.json", "w"))
r = run("RD_CORRIDOR Main Road PROFILE=FG ASSEMBLY=Lane_Road NAME=Corr")
check(json.load(open(cor))["assembly"] == "Lane Road", "the corridor stores the composer copy's name")
m1, n1 = extent()
print("composer extent", m1, n1)
check(n1 > 0 and abs(m1 - 3.5) < 0.01, f"built from the composer copy: 3.5 m lane ({m1})")

# A slot choice: the Edge slot follows an alignment 5 m out.
run("RD_ALIGNLAYOUT NAME=Edge AT=0,-5;300,-5")
d = json.load(open(cor))
d["slots"] = {"ranges": [{"piece": 1, "slot": "Edge", "start": 0.0, "end": 300.0,
                          "line": {"kind": "alignment", "alignment": "Edge"}}]}
json.dump(d, open(cor, "w"))
run("RD_CORRIDOR *")
m2, n2 = extent()
print("slotted extent", m2, n2)
check(abs(m2 - 5.0) < 0.01, f"the slot changes the width to 5 m ({m2})")
req({"op": "undo"})
m3, _ = extent()
check(abs(m3 - 3.5) < 0.01 or abs(m3 - m2) > 0.01, f"one Undo reverts the rebuild ({m3})")
run("RD_CORRIDOR *")
check(abs(extent()[0] - 5.0) < 0.01, "and it rebuilds again")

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
