"""Smoke test for the RD_POINTINT dialog work (#714), over OCS --serve.

Usage: python -I smoke_pointint.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: typed refusals change nothing, real
intersections from the lines the dialog builds (DIRDIR, DISTDIST with PICK
Near, a coordinate base), what a project with no points says, and the bare
dialog opening (waiting_input).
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

root = os.path.join(S, "projects", "SmokePtInt")
def points():
    return {q["number"]: q for q in json.load(open(os.path.join(root, "points.json")))["points"]}

# Points 1=(N0,E0), 2=(N0,E10) (AT=x,y), 9=(N50,E50).
run("RD_PROJECT SmokePtInt")
run("RD_POINTADD AT=0,0;10,0 N=1 Z=100 D=A")
run("RD_POINTADD AT=50,50 N=9 Z=100 D=B")
check(sorted(points()) == [1, 2, 9], f"points start as 1, 2 and 9 ({sorted(points())})")

def snapshot():
    return {int(k): v for k, v in json.loads(json.dumps(points())).items()}

# Typed refusals: nothing changes.
before = snapshot()
for cmd, want in [
    ("RD_POINTINT DIRDIR=1:0,2:0", "parallel"),
    ("RD_POINTINT DIRDIR=1:x,2:90", "not a number"),
    ("RD_POINTINT DIRDIST=7:45,2:2", "no point 7"),
    ("RD_POINTINT DISTDIST=1:1,9:1", "don't meet"),
    ("RD_POINTINT DIRDIST=1:0,2:0", "more than 0"),
    ("RD_POINTINT DIRDIR=1:45,2:135 PICK=NEAR:x", "give near"),
    ("RD_POINTINT DIRDIR=1:45,2:135 N=0", "needs a point number"),
]:
    r = run(cmd)
    check("error" in r and want in json.dumps(r).lower(), f"refused: {cmd}")
check(snapshot() == before, "refusals left the points as they were")

# DIRDIR from point 1 at 45° and point 2 at 135° crosses at (N5, E5).
run("RD_POINTINT DIRDIR=1:45,2:135 Z=101 D=INT N=10")
q = points()
pt = q.get(10, {})
check(abs(pt.get("northing", 99) - 5) < 0.001 and abs(pt.get("easting", 99) - 5) < 0.001,
      f"point 10 at N 5, E 5 ({pt.get('northing')}, {pt.get('easting')})")
check(pt.get("elevation") == 101 and pt.get("desc") == "INT", f"point 10 z 101, D=INT ({pt.get('elevation')}, {pt.get('desc')})")

# The same crossing with coordinate bases x,y: (0,0) and (10,0).
run("RD_POINTINT DIRDIR=0,0:45,10,0:135 D=COORD N=11")
q = points()
pt = q.get(11, {})
check(abs(pt.get("northing", 99) - 5) < 0.001 and abs(pt.get("easting", 99) - 5) < 0.001,
      f"coordinate legs cross at N 5, E 5 ({pt.get('northing')}, {pt.get('easting')})")
check(pt.get("elevation") is None, "no Z: the new point has no elevation")

# DISTDIST: 6 m circles about points 1 and 2 meet at (N ±3.3166, E 5);
# PICK Near keeps the one nearer x 5, y -4 (read northing first it would
# keep the other).
run("RD_POINTINT DISTDIST=1:6,2:6 PICK=NEAR:5,-4 Z=100 D=NEAR N=20")
q = points()
pt = q.get(20, {})
check(abs(pt.get("northing", 99) + 3.3166) < 0.001 and abs(pt.get("easting", 99) - 5) < 0.001,
      f"point 20 at N -3.3166, E 5 ({pt.get('northing')}, {pt.get('easting')})")

# Without PICK both solutions are added.
run("RD_POINTINT DISTDIST=1:6,2:6 Z=100 D=BOTH N=30")
q = points()
check(sorted(q) == [1, 2, 9, 10, 11, 20, 30, 31], f"both solutions added ({sorted(q)})")
ns = sorted(round(q[n]["northing"], 4) for n in (30, 31))
check(abs(ns[0] + 3.3166) < 0.001 and abs(ns[1] - 3.3166) < 0.001, f"points 30-31 at N ±3.3166 ({ns})")

# No points: bare says so, with no dialog.
run("RD_PROJECT SmokePtIntEmpty")
r = run("RD_POINTINT")
check("error" in r and "has no points" in json.dumps(r).lower(), "no-point project says so")
check(r.get("status") != "waiting_input", "no-point project does not open a dialog")

# Bare in a project with points: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokePtInt")
r = run("RD_POINTINT")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
