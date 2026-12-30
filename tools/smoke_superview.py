"""Smoke test for RD_SUPERVIEW (#2089), over OCS --serve.

Usage: python -I smoke_superview.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Builds an R 200 alignment, runs RD_SUPERELEV, then checks that RD_SUPERVIEW
draws the lane lines at the typed corner on the C-SUPER layers, that a rerun
for the same alignment replaces (not stacks) the drawing at its new corner,
that Undo takes the rerun back to the first drawing and the next Undo takes
that away, that an alignment with no superelevation is refused, and that bare
opens the dialog. Every run uses the test display, never the user's screen.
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


def on(layer):
    return req({"op": "query", "layer": layer, "detail": "full"}).get("entities", [])

def lane_x0(layer):
    """Smallest x among the vertices of the lane polyline on `layer`."""
    xs = []
    for e in on(layer):
        for v in e.get("vertices", []) or []:
            xs.append(v[0] if isinstance(v, (list, tuple)) else v.get("x"))
    return min(xs) if xs else None

def count_all():
    return sum(len(on(l)) for l in ("C-SUPER-GRID", "C-SUPER-TEXT", "C-SUPER-LEFT", "C-SUPER-RIGHT"))

def undo():
    req({"op": "query", "type": "Line", "limit": 1})
    u = req({"op": "undo"})
    if "Refresh state" in json.dumps(u):
        req({"op": "query", "type": "Line", "limit": 1})
        u = req({"op": "undo"})
    return u

run("RD_PROJECT SmokeSV")
run("RD_ALIGNLAYOUT NAME=Main_Road R=200 AT=0,0;500,0;1000,500")
run("RD_ALIGNLAYOUT NAME=Plain AT=0,100;300,100")
r = run("RD_SUPERVIEW AT=100:200 Plain")
check("no superelevation" in json.dumps(r), "an alignment with no superelevation is refused")
check(count_all() == 0, "a refusal draws nothing")
run("RD_SUPERELEV Main_Road")

r = run("RD_SUPERVIEW AT=100:200 Main_Road")
time.sleep(0.5)
check(r.get("ok") is True and not r.get("error"), "RD_SUPERVIEW AT=... runs")
for layer in ("C-SUPER-GRID", "C-SUPER-TEXT", "C-SUPER-LEFT", "C-SUPER-RIGHT"):
    check(len(on(layer)) > 0, f"{layer} has entities ({len(on(layer))})")
first = count_all()
print("first drawing:", first, "entities; lane x0 =", lane_x0("C-SUPER-RIGHT"))
check(lane_x0("C-SUPER-RIGHT") is not None and abs(lane_x0("C-SUPER-RIGHT") - 100.0) < 1e-6, "the right lane starts at the picked x")

run("RD_SUPERVIEW AT=5000:0 VGRID=2 Main_Road")
time.sleep(0.5)
second = count_all()
print("rerun:", second, "entities; lane x0 =", lane_x0("C-SUPER-RIGHT"))
check(lane_x0("C-SUPER-RIGHT") is not None and abs(lane_x0("C-SUPER-RIGHT") - 5000.0) < 1e-6, "the rerun is at the new corner and the old one is gone")
check(second <= first + 5, f"a rerun replaces instead of stacking ({second} vs {first})")

undo()
check(lane_x0("C-SUPER-RIGHT") is not None and abs(lane_x0("C-SUPER-RIGHT") - 100.0) < 1e-6 and count_all() == first, "one Undo brings the first drawing back")
undo()
check(count_all() == 0, f"the next Undo takes the drawing away ({count_all()} left)")

r = run("RD_SUPERVIEW")
check(r.get("status") == "waiting_input", "bare opens the dialog (waiting_input)")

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
