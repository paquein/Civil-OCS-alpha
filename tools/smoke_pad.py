"""Smoke test for #706 (the RD_PAD dialog), over OCS --serve.

Usage: python -I smoke_pad.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_PAD with no ground surface
says so; with one it waits on its dialog. The line the dialog dispatches
asks for the footprint pick, and a picked 3D polyline makes a real pad
with volumes; a refused value is refused before the pick, and the typed
LIST and DEL= still work. (The dialog's own submit isn't reachable over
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


root = os.path.join(S, "projects", "SmokePad")
def text(r):
    return json.dumps(r)

run("RD_PROJECT SmokePad")
r = run("RD_PAD")
check("error" in r and "no surface to grade to" in text(r), "bare, no ground: says so")
check(r.get("status") != "waiting_input", "bare, no ground: no dialog")

# Ground sloping 5 % in x.
run("RD_POINTADD AT=-100,-100;-100,120 Z=95 D=SMOKE")
run("RD_POINTADD AT=120,-100;120,120 Z=106 D=SMOKE")
run("RD_SURFCREATE EG")
r = run("RD_PAD")
check("error" not in r and r.get("status") == "waiting_input", "bare with a ground: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

def handles():
    out, off = set(), 0
    while off is not None:
        r = req({"op": "query", "offset": off})
        out |= {e["handle"] for e in r.get("entities", []) if e.get("type") == "Polyline3D"}
        off = r.get("next_offset")
    return out

# The footprint: a 20 m square at 104. --serve can't answer the pick, so
# the lines below are what the pick dispatches: the dialog's line plus
# #<handle> of the footprint.
before = handles()
run("3DPOLY 0,0,104 0,20,104 20,20,104 20,0,104 C")
new = handles() - before
check(len(new) == 1, f"footprint drawn ({new})")
hx = next(iter(new), "0")
dialog_line = "RD_PAD NAME=Pad_1 SURF=EG ELEV=104 CUT=2 FILL=1.5 STEP=5 MAXDIST=100"
r = run(dialog_line)
check("error" not in r, "dialog's line accepted (asks for the footprint)")
run("RD_HELLO")

# Refused values (the dialog refuses them before dispatch), nothing made.
g = os.path.join(root, "grading", "Pad 1.json")
for line, want in [(dialog_line.replace("CUT=2", "CUT=0"), "CUT=0: needs a number above 0"),
                   (dialog_line.replace("ELEV=104", "ELEV=x"), "ELEV=x: needs an elevation")]:
    r = run(f"{line} #{hx}")
    check("error" in r and want in text(r), f"refused: {want}")
check(not os.path.exists(g), "refused: no grading made")

r = run(f"{dialog_line} #{hx}")
check("error" not in r, "picked: pad made")
check(os.path.isfile(g), "picked: grading 'Pad 1' saved")
if os.path.isfile(g):
    d = json.load(open(g))
    print("   ", d)
    check((d["surface"], d.get("elev"), d["cut"], d["fill"]) == ("EG", 104.0, 2.0, 1.5), f"picked: values carried ({d['surface']}, {d.get('elev')}, {d['cut']}, {d['fill']})")
r = run(f"{dialog_line} #{hx}")
check("error" in r and "exists" in text(r), "same name again: refused")
r = run("RD_PAD LIST")
check("error" not in r, "LIST runs")
r = run("RD_PADVOLUME Pad 1 CUT=1 FILL=1")
check("error" not in r, "volumes report")
csvp = os.path.join(root, "reports", "Pad 1_Volume.csv")
if os.path.isfile(csvp):
    row = open(csvp).read().splitlines()[1].split(",")
    check(float(row[7]) > 0, f"real fill, pad above the ~100 m ground ({row[6]} cut, {row[7]} fill)")
r = run("RD_PAD")
check(r.get("status") == "waiting_input", "bare again: dialog (next name Pad 2)")
run("RD_HELLO")
r = run("RD_PAD DEL=Pad_1")
check("error" not in r and not os.path.isfile(g), "DEL= still deletes it")
p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
