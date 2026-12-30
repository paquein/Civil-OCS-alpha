"""Smoke test for the RD_POINTDEL dialog work (#690), over OCS --serve.

Usage: python -I smoke_pointdel.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: typed refusals change nothing, a real delete
(the numbers stored in points.json and the points kept in deleted.json),
deleting the last point on a LAYER= layer erases its drawing, what a project
with no points says, and the bare dialog opening (waiting_input).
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

def numbers(root):
    return [q["number"] for q in json.load(open(os.path.join(root, "points.json")))["points"]]

def layer_entities(layer):
    return req({"op": "query", "layer": layer, "detail": "full"}).get("entities", [])

# Deleting the last point on its LAYER= layer erases its drawing too (the
# layer it was drawn on is no longer in the store); layer names ignore
# case. A project with one imported point on `c-points`.
run("RD_PROJECT SmokePtDelLayer")
layer_csv = os.path.join(S, "layer.csv")
open(layer_csv, "w").write("1,0,0,100,A\n")
run(f"RD_POINTIMPORT FORMAT=PNEZD LAYER=c-points {layer_csv}")
check(len(layer_entities("c-points")) + len(layer_entities("C-POINTS")) > 0,
      "the imported point is drawn on its layer")
run("RD_POINTDEL 1")
check(not layer_entities("c-points") and not layer_entities("C-POINTS"),
      "deleting it erases the drawing on that layer")

# A project with points 1-4 and 9.
root = os.path.join(S, "projects", "SmokePtDel")
run("RD_PROJECT SmokePtDel")
run("RD_POINTADD AT=0,0;0,10;10,0;10,10 N=1 Z=100 D=A")
run("RD_POINTADD AT=50,50 N=9 Z=100 D=B")
check(numbers(root) == [1, 2, 3, 4, 9], f"points start as 1-4 and 9 ({numbers(root)})")

# Typed refusals: nothing changes.
for cmd, want in [
    ("RD_POINTDEL 1-x", "not a point number"),
    ("RD_POINTDEL 0", "not a point number"),
    ("RD_POINTDEL 77", "no points numbered 77"),
    ("RD_POINTDEL 1-4 FOO=1", "unknown option"),
    ("RD_POINTDEL #3", "give the point numbers"),
]:
    r = run(cmd)
    ok = "error" in r and want in json.dumps(r).lower()
    check(ok, f"refused: {cmd}")
check(numbers(root) == [1, 2, 3, 4, 9], f"refusals left the points as they were ({numbers(root)})")
check(not os.path.exists(os.path.join(root, "points", "deleted.json")), "a refusal wrote no deleted.json")

# A real delete: 1-4 go and are kept in points/deleted.json.
run("RD_POINTDEL 1-4")
check(numbers(root) == [9], f"1-4 deleted, 9 left ({numbers(root)})")
gone = [q["number"] for q in json.load(open(os.path.join(root, "points", "deleted.json")))]
check(gone == [1, 2, 3, 4], f"deleted.json holds 1-4 ({gone})")

# No points: bare says so, with no dialog.
run("RD_PROJECT SmokePtDelEmpty")
r = run("RD_POINTDEL")
check("error" in r and "has no points" in json.dumps(r).lower(), "no-point project says so")
check(r.get("status") != "waiting_input", "no-point project does not open a dialog")

# Bare in a project with points: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokePtDel")
r = run("RD_POINTDEL")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
