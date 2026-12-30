"""Smoke test for #769 (the RD_PROFCHECK dialog), over OCS --serve.

Usage: python -I smoke_profcheck.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_PROFCHECK waits on its
dialog, with or without profiles, writing nothing. The lines the dialog
dispatches (a profile, ALIGN= when the name is on two alignments,
MAXGRADE= only when changed, MAXGRADE= alone) check and save as typed.
(The dialog's own submit isn't reachable over --serve; it is unit-tested.)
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


root = os.path.join(S, "projects", "SmokeCheck")
f = os.path.join(root, "criteria.json")
def saved():
    return json.load(open(f)) if os.path.isfile(f) else None
def text(r):
    return json.dumps(r)
def fg(align, name="FG"):
    d = os.path.join(root, "profile", align)
    os.makedirs(d, exist_ok=True)
    open(os.path.join(d, name + ".json"), "w").write(json.dumps({"name": name, "alignment": align, "source": {"type": "Layout"},
        "pvis": [{"station": 0, "elevation": 100}, {"station": 200, "elevation": 104, "curve": {"type": "ParaCurve", "length": 80}}, {"station": 400, "elevation": 101}]}))

run("RD_PROJECT SmokeCheck")
r = run("RD_PROFCHECK")
check("error" not in r and r.get("status") == "waiting_input" and saved() is None, "bare, no profiles: waits on the dialog, nothing written")
run("RD_HELLO")
run("RD_ALIGNLAYOUT NAME=Main AT=0,0;400,0")
fg("Main")
r = run("RD_PROFILEVIEW Main NAME=V_1 DATUM=90 AT=0:-300")
check("error" not in r, "profile view drawn")
r = run("RD_PROFCHECK")
check("error" not in r and r.get("status") == "waiting_input" and saved() is None, "bare with a profile: waits on the dialog, nothing written")
run("RD_HELLO")

# --serve returns no command-line text: failures show as markers on C-PROF-CHECK.
def markers():
    n, off = 0, 0
    while off is not None:
        q = req({"op": "query", "offset": off})
        n += sum(1 for e in q.get("entities", []) if e.get("layer") == "C-PROF-CHECK")
        off = q.get("next_offset")
    return n

check(markers() == 0, "no markers before a maximum grade")
r = run("RD_PROFCHECK MAXGRADE=1.5")
check("error" not in r and saved() == {"maxGrade": 1.5} and markers() > 0, f"MAXGRADE= alone saves and marks the 2% grade: {saved()} {markers()}")
m1 = markers()
r = run("RD_PROFCHECK FG")
check("error" not in r and saved() == {"maxGrade": 1.5} and markers() == m1, "profile only: checked, setting kept")
r = run("RD_PROFCHECK FG MAXGRADE=-")
check("error" not in r and saved() == {} and markers() == 0, f"profile + MAXGRADE=-: cleared, markers gone: {saved()}")

run("RD_ALIGNLAYOUT NAME=Side AT=0,50;400,50")
fg("Side")
run("RD_PROFILEVIEW Side NAME=V_2 DATUM=90 AT=0:-600")
r = run("RD_PROFCHECK FG")
check("error" in r and "Several alignments" in text(r), f"same name on two alignments: needs ALIGN=: {text(r)[:160]}")
r = run("RD_PROFCHECK FG ALIGN=Side MAXGRADE=1.5")
check("error" not in r and saved() == {"maxGrade": 1.5} and markers() > 0, f"ALIGN= + MAXGRADE= as the dialog sends: {text(r)[:160]}")
r = run("RD_PROFCHECK MAXGRADE=0")
check("error" in r and "above 0" in text(r) and saved() == {"maxGrade": 1.5}, "typed refusal unchanged, nothing written")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
