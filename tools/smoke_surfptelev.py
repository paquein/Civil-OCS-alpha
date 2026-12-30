"""Smoke test for the RD_SURFPTELEV dialog work (#682), over OCS --serve.

Usage: python -I smoke_surfptelev.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: typed refusals, a real Z edit and a real DZ
edit (and their stored SetElev edits), taking them back, a point over 1 m
away refused, spaced and `_` surface names, what a project with no surfaces
says, and the bare dialog opening (waiting_input).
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

def set_elev_edits(s):
    return [e for e in s.get("edits", []) if e.get("type") == "SetElev"]

def points(root, name):
    return len(surface(root, name)["tin"]["vertices"])

def vertex_z(root, name, n, e):
    for v in surface(root, name)["tin"]["vertices"]:
        if abs(v[0] - n) < 1e-9 and abs(v[1] - e) < 1e-9:
            return v[2]
    return None

def close(a, b):
    return a is not None and abs(a - b) < 1e-9

# A project with three surfaces, each from five points (four corners and one
# interior point at Z 10).
root = os.path.join(S, "projects", "SmokePtElev")
run("RD_PROJECT SmokePtElev")
run("RD_POINTADD AT=0,0;0,100;100,0;100,100;40,60 Z=10 D=SMOKE")
for name in ["EG", "Finished Grade", "old_ground"]:
    run(f"RD_SURFCREATE {name}")
check(points(root, "EG") == 5, f"EG starts with 5 points ({points(root, 'EG')})")
check(close(vertex_z(root, "EG", 60, 40), 10), "the interior point starts at Z 10")

# Typed refusals: nothing is recorded and nothing changes.
for cmd, want in [
    ("RD_SURFPTELEV EG", "give the point"),
    ("RD_SURFPTELEV EG AT=40,60", "one of them"),
    ("RD_SURFPTELEV EG AT=40,60 Z=1 DZ=1", "one of them"),
    ("RD_SURFPTELEV EG AT=40,60 Z=abc", "needs a number"),
    ("RD_SURFPTELEV EG AT=40,60 DZ=", "needs a number"),
]:
    r = run(cmd)
    ok = "error" in r and want in json.dumps(r).lower()
    check(ok, f"refused: {cmd}")
check(set_elev_edits(surface(root, "EG")) == [] and close(vertex_z(root, "EG", 60, 40), 10), "refusals left EG unchanged")

# A real Z edit sets the nearest point's elevation and stores the edit.
# AT= is x,y (easting first): the point at N 60 E 40.
run("RD_SURFPTELEV EG AT=40,60 Z=25")
edits = set_elev_edits(surface(root, "EG"))
check(len(edits) == 1 and close(edits[0].get("z"), 25) and close(edits[0].get("n"), 60) and close(edits[0].get("e"), 40),
      f"stored as a SetElev edit with N/E/Z ({edits})")
check(close(vertex_z(root, "EG", 60, 40), 25), f"point set to Z 25 ({vertex_z(root, 'EG', 60, 40)})")

# A real DZ edit adds to the elevation the point has now.
run("RD_SURFPTELEV EG AT=40,60 DZ=2.5")
edits = set_elev_edits(surface(root, "EG"))
check(len(edits) == 2 and close(edits[1].get("z"), 27.5), f"stored as a second SetElev with Z 27.5 ({edits})")
check(close(vertex_z(root, "EG", 60, 40), 27.5), f"point now Z 27.5 ({vertex_z(root, 'EG', 60, 40)})")

# A point over 1 m away is refused: nothing is recorded and nothing changes.
r = run("RD_SURFPTELEV EG AT=40,62 Z=5")
check("error" in r and "within 1 m" in json.dumps(r).lower(), "a point over 1 m away is refused")
check(len(set_elev_edits(surface(root, "EG"))) == 2 and close(vertex_z(root, "EG", 60, 40), 27.5), "the refusal changed nothing")

# The stored edits take back (RD_SURFEDITS prints to the command line, which
# --serve doesn't return; the point shows it).
run("RD_SURFEDITS EG DEL=*")
check(points(root, "EG") == 5 and set_elev_edits(surface(root, "EG")) == [] and close(vertex_z(root, "EG", 60, 40), 10),
      "DEL=* restores EG")

# Spaced and literal-_ names: the typed line finds the surface it names.
run("RD_SURFPTELEV Finished Grade AT=40,60 Z=12")
check(close(vertex_z(root, "Finished Grade", 60, 40), 12) and set_elev_edits(surface(root, "Finished Grade")), "spaced name edited")
run("RD_SURFPTELEV old_ground AT=40,60 DZ=-2")
check(close(vertex_z(root, "old_ground", 60, 40), 8) and set_elev_edits(surface(root, "old_ground")), "literal-_ name edited")

# No surfaces: bare says so, with no dialog.
run("RD_PROJECT SmokePtElevEmpty")
run("RD_POINTADD AT=5,5 Z=1 D=SMOKE")
r = run("RD_SURFPTELEV")
check("error" in r and "has no surfaces" in json.dumps(r).lower(), "no-surface project says so")
check(r.get("status") != "waiting_input", "no-surface project does not open a dialog")

# Bare in a project with surfaces: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokePtElev")
r = run("RD_SURFPTELEV")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
