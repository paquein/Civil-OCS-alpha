"""Smoke test for the RD_SURFBOUNDARY dialog work (#760), over OCS --serve.

Usage: python -I smoke_surfboundary.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks on a real project with a flat surface: a real
closed polyline added as an outer boundary, the typed list changing nothing, a
DEL=9 refusal changing nothing, DEL=1 rebuilding without the boundary, what a
project with no surfaces says, and the bare dialog opening (waiting_input).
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
print("new:", json.dumps(req({"op": "new"}))[:120])

root = os.path.join(S, "projects", "SmokeBoundary")
surface_path = os.path.join(root, "surface", "EG.json")

def surface():
    return json.load(open(surface_path))

def boundaries():
    return surface().get("boundaries", [])

# A flat 100 x 100 m surface at z 100.
run("RD_PROJECT SmokeBoundary")
run("RD_POINTADD AT=0,0;0,100;100,0;100,100;50,50 Z=100 D=SMOKE")
run("RD_SURFCREATE EG")
triangles = len(surface()["tin"]["triangles"])

# A real closed polyline in the drawing, added as an outer boundary. An inset
# square keeps every triangle, so the TIN itself stays whole.
r = run("PLINE 1,1 1,99 99,99 99,1 C")
q = req({"op": "query", "detail": "full"})
# The surface draws its own border polyline on a C-* layer; ours is on 0.
polys = [e["handle"] for e in q.get("entities", []) if e.get("type") in ("Polyline", "LwPolyline") and e.get("layer") == "0"]
print("create:", json.dumps(q)[:240])
check(r.get("status") == "completed" and len(polys) == 1, f"closed polyline drawn ({polys})")
r = run(f"RD_SURFBOUNDARY EG #{polys[0]} TYPE=OUTER NONDESTRUCTIVE=NO")
b = boundaries()
check("error" not in r and len(b) == 1, f"boundary stored ({b})")
if b:
    check(b[0]["kind"] == "outer" and b[0]["name"] == "Outer 1", f"outer 'Outer 1' ({b[0]['kind']}, {b[0]['name']})")
    check(len(b[0]["points"]) == 4 and b[0]["nonDestructive"] is False, "4 vertices, destructive")
check(len(surface()["tin"]["triangles"]) == triangles, "outer boundary kept every triangle")

# LIST only prints: the stored boundaries and the TIN stay as they are.
before = open(surface_path).read()
r = run("RD_SURFBOUNDARY EG LIST")
check("error" not in r and open(surface_path).read() == before, "typed list changes nothing")

# A refusal writes nothing: a number out of range.
r = run("RD_SURFBOUNDARY EG DEL=9")
check("error" in r and "use 1 to 1 or *" in json.dumps(r), "DEL=9 refused")
check(open(surface_path).read() == before, "DEL refusal left the surface unchanged")

# DEL=1 drops the boundary and rebuilds the surface.
r = run("RD_SURFBOUNDARY EG DEL=1")
check("error" not in r and boundaries() == [], "DEL=1 removed the boundary")
check(len(surface()["tin"]["triangles"]) == triangles, "surface rebuilt whole again")

# A project with no surfaces. The bare line is what the ribbon button runs:
# it opens the two-button refusal (Create Surface... / Cancel), which serve
# can only cancel. A typed line is refused in words, naming that button.
run("RD_PROJECT NoSurf")
r = run("RD_SURFBOUNDARY")
check("error" not in r and r.get("status") == "waiting_input", f"no-surface project, bare: the refusal dialog ({r.get('status')})")
req({"op": "run", "cmd": "ESC"})  # any run that isn't a command cancels it
r = run("RD_SURFBOUNDARY LIST")
check("error" in r and "Create a surface first" in json.dumps(r) and "Create Surface" in json.dumps(r) and "RD_" not in json.dumps(r),
      f"no-surface project, typed: says so and names the button ({json.dumps(r)[:200]})")
check(r.get("status") != "waiting_input", "no-surface project, typed: no dialog")

# Bare in a project with a surface: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokeBoundary")
r = run("RD_SURFBOUNDARY")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
