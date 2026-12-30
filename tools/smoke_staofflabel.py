"""Smoke test for #722 (the RD_STAOFFLABEL dialog), over OCS --serve.

Usage: python -I smoke_staofflabel.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_STAOFFLABEL with no
alignments says so; with one it waits on its dialog. The lines the dialog
dispatches: Add asks for the points, and the picks' line (as the pick
dispatches it) adds real labels, kept in labels/<alignment>.staoff.json;
List, Delete one and Delete all work; a label number it doesn't have, a
bad number and an off-alignment point are refused and nothing changes.
(The dialog's own submit and its refusals aren't reachable over --serve;
they are unit-tested.)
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


root = os.path.join(S, "projects", "SmokeSto")
labels = os.path.join(root, "labels", "Main St.staoff.json")
def text(r):
    return json.dumps(r)
def count():
    return len(json.load(open(labels))) if os.path.isfile(labels) else 0

run("RD_PROJECT SmokeSto")
r = run("RD_STAOFFLABEL")
check("error" in r and "no alignments" in text(r) and "Draw by PIs" in text(r) and "From Objects" in text(r) and "RD_" not in text(r), "bare, no alignments: says so")
check(r.get("status") != "waiting_input", "bare, no alignments: no dialog")

r = run("RD_ALIGNLAYOUT NAME=Main_St R=100 AT=0,0;200,0;300,150")
check("error" not in r and os.path.isfile(os.path.join(root, "align", "Main St.json")), "alignment 'Main St' made")

r = run("RD_STAOFFLABEL")
check("error" not in r and r.get("status") == "waiting_input", "bare with an alignment: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

# Add: the dialog's line asks for the points; then the picks' line.
r = run("RD_STAOFFLABEL Main St")
check("error" not in r and count() == 0, "Add: accepted, asks for the points, nothing added yet")
run("RD_HELLO")
r = run("RD_STAOFFLABEL AT=50,5;120,-8;80,3 Main St")
check("error" not in r and count() == 3 and r.get("added", 0) > 0, f"points given: 3 real labels kept and drawn ({count()}, added {r.get('added')})")
r = run("RD_STAOFFLABEL Main St LIST")
check("error" not in r and count() == 3, "List runs, changes nothing")

# Refused: a number it doesn't have, a bad number, a point off the alignment.
r = run("RD_STAOFFLABEL DEL=9 Main St")
check("error" in r and "use 1 to 3" in text(r) and count() == 3, "DEL=9 refused, unchanged")
r = run("RD_STAOFFLABEL DEL=x Main St")
check("error" in r and count() == 3, "DEL=x refused, unchanged")
r = run("RD_STAOFFLABEL AT=-5000,9000 Main St")
check("error" in r and "not beside" in text(r) and count() == 3, "point off the alignment refused, unchanged")

r = run("RD_STAOFFLABEL DEL=2 Main St")
pts = json.load(open(labels))
check("error" not in r and count() == 2 and [round(q[1]) for q in pts] == [50, 80], f"Delete one: label 2 gone ({pts})")
r = run("RD_STAOFFLABEL DEL=* Main St")
check("error" not in r and count() == 0, "Delete all: none left")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
