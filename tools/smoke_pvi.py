"""Smoke test for #772/#778 (the RD_PVI dialog), over OCS --serve.

Usage: python -I smoke_pvi.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_PVI with no profile view
refuses as typed; with one it waits on its dialog, writing nothing. The lines the dialog dispatches (NAME= with _ for
spaces, L= or K=) go on to the view pick and clicks, and once the clicks
come back as PTS= they save as typed; a name in use (other case) is
replaced, as the dialog says. (The dialog's own submit and the clicks
aren't reachable over --serve; the dialog is unit-tested.)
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



root = os.path.join(S, "projects", "SmokePvi")
def prof(name, align="Main"):
    f = os.path.join(root, "profile", align, name + ".json")
    return json.load(open(f)) if os.path.isfile(f) else None
def files():
    d = os.path.join(root, "profile", "Main")
    return sorted(os.listdir(d)) if os.path.isdir(d) else []
def text(r):
    return json.dumps(r)

run("RD_PROJECT SmokePvi")
r = run("RD_PVI")
check("error" in r and "No profile views" in text(r) and files() == [], f"bare, no views: refused as typed, nothing written: {text(r)[:120]}")
run("RD_ALIGNLAYOUT NAME=Main AT=0,0;400,0")
r = run("RD_PROFILEVIEW Main NAME=V1 DATUM=90 HEIGHT=30 AT=0:-300")
check("error" not in r, "profile view drawn")
r = run("RD_PVI")
check("error" not in r and r.get("status") == "waiting_input" and files() == [], "bare with a view: waits on the dialog, nothing written")
run("RD_HELLO")

# The clicks after OK run in the dialog; what they dispatch at Enter.
r = run("RD_PVI PTS=0:100/200:104/400:101 NAME=Top_Of_Curb L=60 V1")
t = prof("Top Of Curb")
check("error" not in r and t is not None and t["pvis"][1].get("curve") == {"type": "ParaCurve", "length": 60.0} and "curve" not in t["pvis"][0],
      f"L=60 saved on the middle PVI: {t and t['pvis']}")
r = run("RD_PVI PTS=0:100/200:105/400:101 NAME=top_of_curb K=12.5 V1")
t = prof("Top Of Curb")
check("error" not in r and files() == ["Top Of Curb.json"] and t["pvis"][1].get("curve") == {"type": "ParaCurve", "k": 12.5} and t["pvis"][1]["elevation"] == 105,
      f"name in use (other case): replaced, stored spelling kept: {files()}")
r = run("RD_PVI PTS=0:100/200:103/400:101 NAME=FG V1")
g = prof("FG")
check("error" not in r and g is not None and all("curve" not in q for q in g["pvis"]), "None: NAME=FG, no curves")
# L=0 means "no curve there" now; a negative length is still refused.
r = run("RD_PVI NAME=FG L=-5")
check("error" in r and files() == ["FG.json", "Top Of Curb.json"], "typed refusal unchanged, nothing written")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
