"""Smoke test for #700 (the RD_PADBALANCE dialog), over OCS --serve.

Usage: python -I smoke_padbalance.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_PADBALANCE with no gradings
says so; with gradings it waits on its dialog. The lines the dialog
dispatches balance real pads on sloped ground (offset stored, surface
regraded, FACTOR moves the balance); bad or non-positive FACTOR is refused
with the pad unchanged. (The dialog's own submit isn't reachable over
--serve; it is unit-tested.)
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


root = os.path.join(S, "projects", "SmokeBal")
def text(r):
    return json.dumps(r)
def pad(name):
    return json.load(open(os.path.join(root, "grading", name + ".json")))

run("RD_PROJECT SmokeBal")
r = run("RD_PADBALANCE")
check("error" in r and "no gradings" in text(r), "bare, no pads: says so")
check(r.get("status") != "waiting_input", "bare, no pads: no dialog")

# Ground sloping 5 % in x (95 at x=-100, 106 at x=120), two 20 m pads at
# 104 written as RD_PAD stores them (RD_PAD itself needs a picked polyline).
run("RD_POINTADD AT=-100,-100;-100,120 Z=95 D=SMOKE")
run("RD_POINTADD AT=120,-100;120,120 Z=106 D=SMOKE")
run("RD_SURFCREATE EG")
os.makedirs(os.path.join(root, "grading"), exist_ok=True)
for name in ["Pad 1", "Lot_2"]:
    json.dump({"name": name, "footprint": [[0, 0, 104], [0, 20, 104], [20, 20, 104], [20, 0, 104]], "surface": "EG",
               "cut": 2.0, "fill": 2.0, "step": 5.0, "maxDist": 100.0}, open(os.path.join(root, "grading", name + ".json"), "w"))

r = run("RD_PADBALANCE")
check("error" not in r and r.get("status") == "waiting_input", "bare with pads: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog
# Typed FACTOR alone with two pads starts a pick (not answerable here):
# no pad is touched.
run("RD_PADBALANCE FACTOR=1")
run("RD_HELLO")
check(all("raise" not in pad(n) or pad(n)["raise"] == 0 for n in ["Pad 1", "Lot_2"]), "FACTOR alone, two pads: no pad moved")

# Lines the dialog dispatches.
r = run("RD_PADBALANCE Pad 1 FACTOR=1")
d1 = pad("Pad 1").get("raise")
check("error" not in r and d1 is not None and abs(d1 + 3.5) < 0.01, f"Pad 1 balanced: lowered to its mean ground 100.5 ({d1})")
check(os.path.isfile(os.path.join(root, "surface", "Pad 1.json")), "Pad 1 regraded (its surface saved)")
r = run("RD_PADBALANCE Lot_2 FACTOR=1.25")
d2 = pad("Lot_2").get("raise")
# Cut = fill × 1.25 needs more cut: the pad sits lower than at 1.
check("error" not in r and d2 is not None and d2 < d1, f"FACTOR 1.25 sits lower than 1 ({d2} < {d1})")
before = pad("Pad 1")
for f in ["abc", "", "inf", "0", "-1.2"]:
    r = run(f"RD_PADBALANCE Pad 1 FACTOR={f}")
    check("error" in r and "above 0" in text(r) and pad("Pad 1") == before, f"FACTOR={f!r} refused, pad unchanged")
p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
