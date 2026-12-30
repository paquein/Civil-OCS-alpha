"""Smoke test for the RD_POINTINTERP dialog work (#703), over OCS --serve.

Usage: python -I smoke_pointinterp.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: typed refusals change nothing, a real
interpolation, what a project with no points says, and the bare dialog
opening (waiting_input).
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

root = os.path.join(S, "projects", "SmokePtInterp")
def points():
    return {q["number"]: q for q in json.load(open(os.path.join(root, "points.json")))["points"]}

# Points 1=(N0,E0), 2=(N10,E0), 3=(N0,E10), 4=(N10,E10), 9=(N50,E50).
run("RD_PROJECT SmokePtInterp")
run("RD_POINTADD AT=0,0;0,10;10,0;10,10 N=1 Z=100 D=A")
run("RD_POINTADD AT=50,50 N=9 Z=100 D=B")
q = points()
check(sorted(q) == [1, 2, 3, 4, 9], "points start as 1-4 and 9")

def snapshot():
    # A copy with the number keys still ints (a JSON round trip would make
    # them strings).
    return {int(k): v for k, v in json.loads(json.dumps(points())).items()}

# Typed refusals: nothing changes.
before = snapshot()
for cmd, want in [
    ("RD_POINTINTERP 1-x 2 COUNT=2", "not a point number"),
    ("RD_POINTINTERP 77 2 COUNT=2", "no point 77"),
    ("RD_POINTINTERP 1 2", "give count=<n> or every=<m>"),
    ("RD_POINTINTERP 1 2 COUNT=0", "needs a whole number more than 0"),
    ("RD_POINTINTERP 1 2 COUNT=2 EVERY=1", "not both"),
    ("RD_POINTINTERP 1 2 COUNT=2 OFFSET=x", "not an offset"),
    ("RD_POINTINTERP 1 1 COUNT=2", "same spot"),
    ("RD_POINTINTERP 1 2 COUNT=2 N=0", "needs a point number"),
]:
    r = run(cmd)
    check("error" in r and want in json.dumps(r).lower(), f"refused: {cmd}")
check(snapshot() == before, "refusals left the points as they were")

# A real interpolation: two points between 1 and 4, numbered from 10 and
# described, with z linear between theirs.
run("RD_POINTINTERP 1 4 COUNT=2 D=INTP N=10")
q = points()
check(sorted(q) == [1, 2, 3, 4, 9, 10, 11], f"points now 1-4, 9 and 10-11 ({sorted(q)})")
for n, at in [(10, 10 / 3), (11, 20 / 3)]:
    pt = q[n]
    ok = abs(pt["northing"] - at) < 0.001 and abs(pt["easting"] - at) < 0.001
    check(ok, f"point {n} at N {at:.3f}, E {at:.3f} ({pt['northing']}, {pt['easting']})")
    check(pt["elevation"] == 100 and pt["desc"] == "INTP", f"point {n} z 100, D=INTP")

# No points: bare says so, with no dialog.
run("RD_PROJECT SmokePtInterpEmpty")
r = run("RD_POINTINTERP")
check("error" in r and "has no points" in json.dumps(r).lower(), "no-point project says so")
check(r.get("status") != "waiting_input", "no-point project does not open a dialog")

# Bare in a project with points: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokePtInterp")
r = run("RD_POINTINTERP")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
