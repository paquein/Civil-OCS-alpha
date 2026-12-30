"""Smoke test for the RD_POINTALIGN dialog work (#721), over OCS --serve.

Usage: python -I smoke_pointalign.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: typed refusals change nothing, real points
from GEOM/EVERY/AT with offsets, a surface and a profile elevation, what a
project with no alignments says, and the bare dialog opening (waiting_input).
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

root = os.path.join(S, "projects", "SmokePtAlign")
def points():
    return {q["number"]: q for q in json.load(open(os.path.join(root, "points.json")))["points"]}

# A 150 x 300 m surface at z 100 over N 0-300, E -50-100, an alignment
# north along E 0 from N 0 to N 300, and a surface profile FG on it.
run("RD_PROJECT SmokePtAlign")
run("RD_POINTADD AT=-50,0;100,0;-50,300;100,300 N=1 Z=100 D=CORNER")
run("RD_SURFCREATE EG")
run("RD_ALIGNLAYOUT NAME=Main_Road AT=0,0;0,300")
run("RD_PROFILESURF Main Road SURF=EG NAME=FG")
check(os.path.isdir(os.path.join(root, "align")), "the alignment is stored")
check(os.path.isdir(os.path.join(root, "surface")), "the surface is stored")
check(os.path.isdir(os.path.join(root, "profile")), "the profile is stored")

def snapshot():
    return {int(k): v for k, v in json.loads(json.dumps(points())).items()}

# Typed refusals: nothing changes.
before = snapshot()
for cmd, want in [
    ("RD_POINTALIGN Main Road EVERY=x", "needs a distance"),
    ("RD_POINTALIGN Main Road GEOM EVERY=100", "give one of"),
    ("RD_POINTALIGN Main Road GEOM SURF=EG PROFILE=FG", "not both"),
    ("RD_POINTALIGN Main Road EVERY=0", "positive distance"),
    ("RD_POINTALIGN Main Road AT=0+999", "not on"),
    ("RD_POINTALIGN Main Road GEOM SURF=Nope", "no surface named"),
    ("RD_POINTALIGN Main Road GEOM PROFILE=Nope", "has no profile"),
    ("RD_POINTALIGN Main Road GEOM N=0", "needs a point number"),
]:
    r = run(cmd)
    check("error" in r and want in json.dumps(r).lower(), f"refused: {cmd}")
check(snapshot() == before, "refusals left the points as they were")

# GEOM: the start and the end, no elevation (no SURF or PROFILE).
run("RD_POINTALIGN Main Road GEOM D=GEOM N=10")
q = points()
for n, want in [(10, (0, 0)), (11, (300, 0))]:
    pt = q.get(n, {})
    check(abs(pt.get("northing", 99) - want[0]) < 0.001 and abs(pt.get("easting", 99) - want[1]) < 0.001,
          f"point {n} at N {want[0]}, E {want[1]} ({pt.get('northing')}, {pt.get('easting')})")
check(q.get(10, {}).get("desc") == "GEOM" and q.get(10, {}).get("elevation") is None,
      "GEOM point has D=GEOM and no elevation")

# EVERY 100 m with offsets 5 and -5 and the surface: 8 points at z 100.
run("RD_POINTALIGN Main Road EVERY=100 OFFSET=5,-5 SURF=EG D=RIM N=20")
q = points()
made = [q[n] for n in range(20, 28) if n in q]
check(len(made) == 8, f"EVERY=100 with two offsets made 8 points ({sorted(n for n in q if 20 <= n < 28)})")
check(sorted(round(m["northing"], 3) for m in made) == [0, 0, 100, 100, 200, 200, 300, 300],
      f"stations 0, 100, 200 and 300 ({sorted(round(m['northing'], 3) for m in made)})")
check(sorted(round(m["easting"], 3) for m in made) == [-5, -5, -5, -5, 5, 5, 5, 5],
      f"offsets -5 and 5 ({sorted(round(m['easting'], 3) for m in made)})")
check(all(m.get("elevation") == 100 for m in made), "the surface's elevation 100 on every point")

# AT stations with the profile and an offset 3: N 50 and 150, E 3, z 100.
run("RD_POINTALIGN Main Road AT=0+050,0+150 PROFILE=FG OFFSET=3 D=PROF N=40")
q = points()
for n, want in [(40, (50, 3)), (41, (150, 3))]:
    pt = q.get(n, {})
    check(abs(pt.get("northing", 99) - want[0]) < 0.001 and abs(pt.get("easting", 99) - want[1]) < 0.001,
          f"point {n} at N {want[0]}, E {want[1]} ({pt.get('northing')}, {pt.get('easting')})")
    check(pt.get("elevation") == 100, f"point {n} takes the profile's elevation 100 ({pt.get('elevation')})")

# No alignments: bare says so, with no dialog.
run("RD_PROJECT SmokePtAlignEmpty")
r = run("RD_POINTALIGN")
check("error" in r and "has no alignments" in json.dumps(r).lower(), "no-alignment project says so")
check(r.get("status") != "waiting_input", "no-alignment project does not open a dialog")

# Bare in a project with alignments: the dialog opens (serve can't answer
# it, so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokePtAlign")
r = run("RD_POINTALIGN")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
