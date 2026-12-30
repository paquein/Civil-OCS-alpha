"""Smoke test for #746 (the RD_PROFILEPROJECT dialog), over OCS --serve.

Usage: python -I smoke_profproject.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_PROFILEPROJECT with no views
says so; with views it waits on its dialog. The lines the dialog dispatches
start the object pick, project points (range, group), clear them and mark a
crossing alignment with its profile; refused values write nothing. (The
dialog's own submit isn't reachable over --serve; it is unit-tested.)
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


root = os.path.join(S, "projects", "SmokeStake")

root = os.path.join(S, "projects", "SmokeProj")
views = os.path.join(root, "profileviews.json")
def text(r):
    return json.dumps(r)
def view(name="V 1"):
    return next(v for v in json.load(open(views)) if v["name"] == name)
def mtime():
    return os.path.getmtime(views)

run("RD_PROJECT SmokeProj")
r = run("RD_PROFILEPROJECT")
check("error" in r and "No profile views" in text(r) and r.get("status") != "waiting_input", "bare, no views: says so, no dialog")

run("RD_ALIGNLAYOUT NAME=Main AT=0,0;400,0")
run("RD_ALIGNLAYOUT NAME=Cross_A AT=150,-100;150,100")
pts = os.path.join(S, "pts.csv")
open(pts, "w").write("1,5,50,10,EP\n2,-5,100,11,EP\n3,3,150,12,CL\n4,0,200,13,CL\n9,1000,1000,14,TREE\n")
check("error" not in run(f"RD_POINTIMPORT {pts}"), "points imported")
check("error" not in run("RD_POINTGROUP Kerb Line NUMBERS=1,2"), "group 'Kerb Line' made")
for align, name, pvis in [("Main", "FG", [(0, 9), (400, 15)]), ("Cross A", "Top Kerb", [(0, 20), (200, 24)])]:
    d = os.path.join(root, "profile", align)
    os.makedirs(d, exist_ok=True)
    prof = {"name": name, "alignment": align, "source": {"type": "Layout"}, "pvis": [{"station": s, "elevation": z} for s, z in pvis]}
    open(os.path.join(d, name + ".json"), "w").write(json.dumps(prof))
r = run("RD_PROFILEVIEW Main NAME=V_1 DATUM=0 AT=0:-300")
check("error" not in r and os.path.isfile(views) and view()["alignment"] == "Main", "view 'V 1' of Main made")

r = run("RD_PROFILEPROJECT")
check("error" not in r and r.get("status") == "waiting_input", "bare with views: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

# The dialog's lines.
before = open(views).read()
r = run("RD_PROFILEPROJECT VIEW=V_1")
# --serve can't answer an object pick (it isn't reported as waiting); the
# pick itself is unit-tested. The line runs and writes nothing.
check("error" not in r and open(views).read() == before, "Pick objects: line runs, nothing written before the pick")
run("RD_HELLO")
r = run("RD_PROFILEPROJECT VIEW=V_1 POINTS=1-3,9")
check("error" not in r and view()["points"] == [1, 2, 3], f"POINTS=1-3,9 projected: {view()['points']}")
r = run("RD_PROFILEPROJECT VIEW=V_1 CLEAR")
check("error" not in r and not view().get("points"), "CLEAR removes them")
r = run("RD_PROFILEPROJECT VIEW=V_1 GROUP=Kerb_Line")
check("error" not in r and view()["points"] == [1, 2], f"GROUP=Kerb_Line projected: {view()['points']}")
r = run("RD_PROFILEPROJECT VIEW=V_1 ALIGN=Cross_A PROFILE=Top_Kerb")
cr = view().get("crossings", [])
check("error" not in r and [c["alignment"] for c in cr] == ["Cross A"] and cr[0].get("profile") == "Top Kerb",
      f"ALIGN=Cross_A PROFILE=Top_Kerb: {cr}")

# Refused values write nothing.
for line, want in [
    ("RD_PROFILEPROJECT VIEW=V_1 GROUP=Nope", "No point group named 'Nope'"),
    ("RD_PROFILEPROJECT VIEW=V_1 POINTS=50-60", "No such points"),
    ("RD_PROFILEPROJECT VIEW=V_1 ALIGN=Main", "the view's own alignment"),
    ("RD_PROFILEPROJECT VIEW=V_1 ALIGN=Cross_A PROFILE=Nope", "has no profile 'Nope'"),
    ("RD_PROFILEPROJECT VIEW=V_1 ALIGN=Nope", "No alignment named 'Nope'"),
]:
    before = (mtime(), open(views).read())
    r = run(line)
    check("error" in r and want in text(r) and (mtime(), open(views).read()) == before, f"refused, nothing written: {line}")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
