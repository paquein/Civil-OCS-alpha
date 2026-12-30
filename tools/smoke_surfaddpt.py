"""Smoke test for the RD_SURFADDPT dialog work (#676), over OCS --serve.

Usage: python -I smoke_surfaddpt.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: typed refusals, a real added point (AT=) and
its stored edit, taking it back, spaced and `_` surface names, what a project
with no surfaces says, and the bare dialog opening (waiting_input).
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

# Plugin commands register a few seconds after ready.
loaded = False
for _ in range(30):
    r = run("RD_HELLO")
    if "Unknown command" not in json.dumps(r):
        loaded = True
        break
    time.sleep(0.5)
check(loaded, "plugin loaded")
new = req({"op": "new"})
print("new:", json.dumps(new)[:120])

def surface(root, name):
    return json.load(open(os.path.join(root, "surface", name + ".json")))

def addpt_edits(s):
    return [e for e in s.get("edits", []) if e.get("type") == "AddPoint"]

def points(root, name):
    return len(surface(root, name)["tin"]["vertices"])

def close(a, b):
    return abs(a - b) < 1e-9

# A project with three surfaces, each from five points (four corners and one
# interior point).
root = os.path.join(S, "projects", "SmokeAddPt")
run("RD_PROJECT SmokeAddPt")
run("RD_POINTADD AT=0,0;0,100;100,0;100,100;40,60 Z=10 D=SMOKE")
for name in ["EG", "Finished Grade", "old_ground"]:
    run(f"RD_SURFCREATE {name}")
check(points(root, "EG") == 5, f"EG starts with 5 points ({points(root, 'EG')})")
check(points(root, "Finished Grade") == 5 and points(root, "old_ground") == 5, "the other two start with 5")

# Typed refusals: nothing is recorded and nothing changes.
for cmd, want in [
    ("RD_SURFADDPT EG", "elevation"),
    ("RD_SURFADDPT EG Z=abc", "needs a number"),
    ("RD_SURFADDPT EG AT=50:50", "elevation"),
]:
    r = run(cmd)
    ok = "error" in r and want in json.dumps(r).lower()
    check(ok, f"refused: {cmd}")
check(points(root, "EG") == 5 and addpt_edits(surface(root, "EG")) == [], "refusals left EG unchanged")

# A real add point at elevation 25: six points now, the edit stored.
run("RD_SURFADDPT EG AT=50:50 Z=25")
s = surface(root, "EG")
edits = addpt_edits(s)
check(points(root, "EG") == 6, f"add point went in ({points(root, 'EG')} points)")
check(len(edits) == 1 and close(edits[0].get("z"), 25) and close(edits[0].get("n"), 50) and close(edits[0].get("e"), 50),
      f"stored as an AddPoint edit with N/E/Z ({edits})")

# The stored edit takes back (RD_SURFEDITS prints to the command line, which
# --serve doesn't return; the points show it).
run("RD_SURFEDITS EG DEL=*")
check(points(root, "EG") == 5 and addpt_edits(surface(root, "EG")) == [], "DEL=* restores EG to 5 points")

# Spaced and literal-_ names: the typed line finds the surface it names.
run("RD_SURFADDPT Finished Grade AT=30:30 Z=12")
check(points(root, "Finished Grade") == 6 and addpt_edits(surface(root, "Finished Grade")), "spaced name added to")
run("RD_SURFADDPT old_ground AT=30:30 Z=12")
check(points(root, "old_ground") == 6 and addpt_edits(surface(root, "old_ground")), "literal-_ name added to")

# No surfaces: bare says so, with no dialog.
run("RD_PROJECT SmokeAddPtEmpty")
run("RD_POINTADD AT=5,5 Z=1 D=SMOKE")
r = run("RD_SURFADDPT")
check("error" in r and "has no surfaces" in json.dumps(r).lower(), "no-surface project says so")
check(r.get("status") != "waiting_input", "no-surface project does not open a dialog")

# Bare in a project with surfaces: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokeAddPt")
r = run("RD_SURFADDPT")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
