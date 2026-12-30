"""Smoke test for #704 (the RD_PADVOLUME dialog), over OCS --serve.

Usage: python -I smoke_padvolume.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_PADVOLUME with no gradings
says so; with gradings it waits on its dialog. The lines the dialog
dispatches report real volumes for one pad and for all (*), writing the
CSVs, with CUT/FILL factors applied; a bad factor is refused and no CSV
written. (The dialog's own submit isn't reachable over --serve; it is
unit-tested.)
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


root = os.path.join(S, "projects", "SmokeVol")
reports = os.path.join(root, "reports")
def text(r):
    return json.dumps(r)
def csv(name):
    return [l.split(",") for l in open(os.path.join(reports, name)).read().strip().splitlines()]

run("RD_PROJECT SmokeVol")
r = run("RD_PADVOLUME")
check("error" in r and "no gradings" in text(r), "bare, no pads: says so")
check(r.get("status") != "waiting_input", "bare, no pads: no dialog")

# Ground sloping 5 % in x, two 20 m pads at 104 written as RD_PAD stores
# them (RD_PAD itself needs a picked polyline), then graded by RD_PAD.
run("RD_POINTADD AT=-100,-100;-100,120 Z=95 D=SMOKE")
run("RD_POINTADD AT=120,-100;120,120 Z=106 D=SMOKE")
run("RD_SURFCREATE EG")
os.makedirs(os.path.join(root, "grading"), exist_ok=True)
for name in ["Pad 1", "Lot_2"]:
    json.dump({"name": name, "footprint": [[0, 0, 104], [0, 20, 104], [20, 20, 104], [20, 0, 104]], "surface": "EG",
               "cut": 2.0, "fill": 2.0, "step": 5.0, "maxDist": 100.0}, open(os.path.join(root, "grading", name + ".json"), "w"))
    run(f"RD_PAD {name}")

r = run("RD_PADVOLUME")
check("error" not in r and r.get("status") == "waiting_input", "bare with pads: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

# Lines the dialog dispatches.
r = run("RD_PADVOLUME Pad 1 CUT=1 FILL=1")
rows = csv("Pad 1_Volume.csv") if os.path.isfile(os.path.join(reports, "Pad 1_Volume.csv")) else []
check("error" not in r and len(rows) == 2 and rows[1][0] == "Pad 1", f"one pad: Pad 1_Volume.csv written ({rows[1:] })")
cut, fill = (float(rows[1][6]), float(rows[1][7])) if len(rows) == 2 else (0, 0)
check(fill > 0, f"Pad 1 has real fill ({cut} cut, {fill} fill)")
r = run("RD_PADVOLUME Lot_2 CUT=1.1 FILL=0.9")
rows = csv("Lot_2_Volume.csv") if os.path.isfile(os.path.join(reports, "Lot_2_Volume.csv")) else []
ok = len(rows) == 2 and abs(float(rows[1][10]) - float(rows[1][6]) * 1.1) < 0.01 and abs(float(rows[1][11]) - float(rows[1][7]) * 0.9) < 0.01
check("error" not in r and ok, f"Lot_2 with CUT=1.1 FILL=0.9: adjusted volumes ({rows[1:]})")
r = run("RD_PADVOLUME * CUT=1 FILL=1")
rows = csv("Gradings_Volume.csv") if os.path.isfile(os.path.join(reports, "Gradings_Volume.csv")) else []
names = sorted(x[0] for x in rows[1:-1])
check("error" not in r and names == ["Lot_2", "Pad 1"] and rows[-1][0] == "Total", f"*: Gradings_Volume.csv with both pads and a total ({names})")
if len(rows) == 4:
    check(abs(float(rows[-1][7]) - float(rows[1][7]) - float(rows[2][7])) < 0.01, "*: total fill is the sum")

for k, v in [("CUT", "abc"), ("FILL", ""), ("FILL", "inf"), ("CUT", "-1")]:
    shutil.rmtree(reports, ignore_errors=True)
    other = "FILL" if k == "CUT" else "CUT"
    r = run(f"RD_PADVOLUME * {k}={v} {other}=1")
    check("error" in r and "0 or more" in text(r) and not os.path.exists(reports), f"{k}={v!r} refused, no CSV")
p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
