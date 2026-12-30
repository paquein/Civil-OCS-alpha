"""Smoke test for #712 (the RD_ALIGNTABLE dialog), over OCS --serve.

Usage: python -I smoke_aligntable.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_ALIGNTABLE with no
alignments says so; with one it waits on its dialog. The lines the dialog
dispatches: Draw asks for the corner pick, and the corner's line (as the
pick dispatches it) draws a real table, kept in tables/<alignment>.json;
List, Delete one type and Delete all work; a bad type is refused and
nothing changes. (The dialog's own submit and its refusals aren't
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


root = os.path.join(S, "projects", "SmokeTab")
tables = os.path.join(root, "tables", "Main St.json")
def text(r):
    return json.dumps(r)
def kinds():
    return sorted(t["kind"] for t in json.load(open(tables))) if os.path.isfile(tables) else []

run("RD_PROJECT SmokeTab")
r = run("RD_ALIGNTABLE")
check("error" in r and "no alignments" in text(r), "bare, no alignments: says so")
check(r.get("status") != "waiting_input", "bare, no alignments: no dialog")

r = run("RD_ALIGNLAYOUT NAME=Main_St R=100 AT=0,0;200,0;300,150")
check("error" not in r and os.path.isfile(os.path.join(root, "align", "Main St.json")), "alignment 'Main St' made")

r = run("RD_ALIGNTABLE")
check("error" not in r and r.get("status") == "waiting_input", "bare with an alignment: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

# Draw: the dialog's line, then the corner pick's line.
r = run("RD_ALIGNTABLE TYPE=CURVE Main St")
# --serve reports a point pick as completed; the pick draws nothing yet.
check("error" not in r and r.get("added") == 0 and kinds() == [], "Draw curve: accepted, asks for the corner, nothing drawn yet")
run("RD_HELLO")
r = run("RD_ALIGNTABLE AT=400,0 TYPE=CURVE Main St")
check("error" not in r and kinds() == ["Curve"], f"corner given: curve table drawn and kept ({kinds()})")
r = run("RD_ALIGNTABLE AT=400,-100 TYPE=SEGMENT Main St")
check("error" not in r and kinds() == ["Curve", "Segment"], f"segment table too ({kinds()})")
r = run("RD_ALIGNTABLE Main St LIST")
# (--serve doesn't return command output; LIST's text is unit-level.)
check("error" not in r and r.get("added") == 0 and kinds() == ["Curve", "Segment"], "List runs, changes nothing")

# Refused: a type it doesn't have, a bad type.
r = run("RD_ALIGNTABLE DEL=LINE Main St")
check("error" in r and "no line table" in text(r) and kinds() == ["Curve", "Segment"], "Delete line it doesn't have: refused, unchanged")
r = run("RD_ALIGNTABLE TYPE=ARC Main St")
check("error" in r and "LINE, CURVE, SPIRAL or SEGMENT" in text(r) and kinds() == ["Curve", "Segment"], "TYPE=ARC refused, unchanged")

r = run("RD_ALIGNTABLE DEL=CURVE Main St")
check("error" not in r and kinds() == ["Segment"], f"Delete curve ({kinds()})")
r = run("RD_ALIGNTABLE DEL=* Main St")
check("error" not in r and not os.path.isfile(tables), "Delete all: tables file gone")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
