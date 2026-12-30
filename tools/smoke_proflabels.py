"""Smoke test for #766 (the RD_PROFLABELS dialog), over OCS --serve.

Usage: python -I smoke_proflabels.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_PROFLABELS waits on its
dialog; '*' still lists. The lines the dialog dispatches (only what
changed, or DEFAULT) save the set and redraw the views; a line that
changes nothing writes nothing. (The dialog's own submit isn't reachable
over --serve; it is unit-tested.)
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


root = os.path.join(S, "projects", "SmokeLabels")
f = os.path.join(root, "profilelabels.json")
def saved():
    return json.load(open(f)) if os.path.isfile(f) else None
def text(r):
    return json.dumps(r)

run("RD_PROJECT SmokeLabels")
run("RD_ALIGNLAYOUT NAME=Main AT=0,0;400,0")
d = os.path.join(root, "profile", "Main")
os.makedirs(d, exist_ok=True)
open(os.path.join(d, "FG.json"), "w").write(json.dumps({"name": "FG", "alignment": "Main", "source": {"type": "Layout"},
    "pvis": [{"station": 0, "elevation": 100}, {"station": 200, "elevation": 104, "curve": {"type": "ParaCurve", "length": 80}}, {"station": 400, "elevation": 101}]}))
r = run("RD_PROFILEVIEW Main NAME=V_1 DATUM=90 AT=0:-300")
check("error" not in r, f"profile view drawn: {text(r)[:120]}")

r = run("RD_PROFLABELS")
check("error" not in r and r.get("status") == "waiting_input" and saved() is None, "bare: waits on the dialog, nothing written")
r = run("RD_HELLO")  # a new command ends the waiting dialog (and adds an entity)
n0 = r["entities"]
r = run("RD_PROFLABELS *")
check("error" not in r and r.get("status") == "completed" and saved() is None and r["entities"] == n0, "'*' lists, nothing written or redrawn")

r = run("RD_PROFLABELS CURVES=OFF")
check("error" not in r and saved() == {"grades": True, "curves": False, "bvcEvc": True, "highLow": True} and r["entities"] < n0,
      f"CURVES=OFF saved, view redrawn: {saved()} {text(r)[:160]}")
r = run("RD_PROFLABELS GRADES=OFF BVCEVC=OFF HIGHLOW=OFF")
check("error" not in r and saved() == {"grades": False, "curves": False, "bvcEvc": False, "highLow": False}, f"three changes saved: {saved()}")
m = os.path.getmtime(f)
time.sleep(0.05)
n1 = r["entities"]
r = run("RD_PROFLABELS GRADES=OFF")
check("error" not in r and os.path.getmtime(f) == m and r["entities"] == n1, "no change: nothing written")
r = run("RD_PROFLABELS DEFAULT")
check("error" not in r and saved() == {"grades": True, "curves": True, "bvcEvc": True, "highLow": True} and r["entities"] == n0, f"DEFAULT restores: {saved()}")
r = run("RD_PROFLABELS GRADES=MAYBE")
check("error" in r and "use ON or OFF" in text(r), "typed refusal unchanged")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
