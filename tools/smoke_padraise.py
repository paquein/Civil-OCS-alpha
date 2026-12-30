"""Smoke test for #697 (the RD_PADRAISE dialog), over OCS --serve.

Usage: python -I smoke_padraise.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_PADRAISE with no gradings
says so; with gradings it waits on its dialog instead of failing on a
missing DZ. The lines the dialog dispatches raise and lower real pads
(offset stored, surface regraded); bad DZ is refused with the pad
unchanged. (The dialog's own submit, and its zero-DZ refusal, aren't
reachable over --serve; they are unit-tested.)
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


root = os.path.join(S, "projects", "SmokePad")
def text(r):
    return json.dumps(r)
def pad(name):
    return json.load(open(os.path.join(root, "grading", name + ".json")))

run("RD_PROJECT SmokePad")
r = run("RD_PADRAISE")
check("error" in r and "no gradings" in text(r), "bare, no pads: says so")
check(r.get("status") != "waiting_input", "bare, no pads: no dialog")

# Ground at 100 and a 20 m pad at 104 written as RD_PAD stores it (RD_PAD
# itself needs a picked polyline, which --serve can't give).
run("RD_POINTADD AT=-100,-100;-100,120;120,-100;120,120;10,10 Z=100 D=SMOKE")
run("RD_SURFCREATE EG")
os.makedirs(os.path.join(root, "grading"), exist_ok=True)
for name in ["Pad 1", "Lot_2"]:
    json.dump({"name": name, "footprint": [[0, 0, 104], [0, 20, 104], [20, 20, 104], [20, 0, 104]], "surface": "EG",
               "cut": 2.0, "fill": 2.0, "step": 5.0, "maxDist": 100.0}, open(os.path.join(root, "grading", name + ".json"), "w"))
run("RD_PAD Pad 1")
check(os.path.isfile(os.path.join(root, "surface", "Pad 1.json")), "Pad 1 graded (its surface saved)")

r = run("RD_PADRAISE")
check("Give the change" not in text(r) and "error" not in r, "bare with pads: no missing-DZ error")
check(r.get("status") == "waiting_input", "bare with pads: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

# Lines the dialog dispatches.
r = run("RD_PADRAISE Pad 1 DZ=2.5")
check("error" not in r and pad("Pad 1").get("raise") == 2.5, f"Pad 1 raised 2.5 ({pad('Pad 1').get('raise')})")
s = json.load(open(os.path.join(root, "surface", "Pad 1.json")))
zmax = max(v[2] for v in s["tin"]["vertices"])
check(abs(zmax - 106.5) < 1e-6, f"Pad 1 surface top at 106.5 ({zmax})")
r = run("RD_PADRAISE Lot_2 DZ=-1.5")
check("error" not in r and pad("Lot_2").get("raise") == -1.5, f"Lot_2 lowered 1.5 ({pad('Lot_2').get('raise')})")
r = run("RD_PADRAISE Pad 1 DZ=-0.5")
check("error" not in r and pad("Pad 1").get("raise") == 2.0, "offsets add up (2.5 - 0.5)")
before = pad("Pad 1")
for dz in ["abc", "", "inf"]:
    r = run(f"RD_PADRAISE Pad 1 DZ={dz}")
    check("error" in r and "needs a number" in text(r) and pad("Pad 1") == before, f"DZ={dz!r} refused, pad unchanged")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
