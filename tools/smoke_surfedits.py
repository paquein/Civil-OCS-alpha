"""Smoke test for the RD_SURFEDITS dialog work (#754), over OCS --serve.

Usage: python -I smoke_surfedits.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks on a real project with a flat surface: a real
raise edit stored and applied to the TIN, the typed list changing nothing, a
DEL=99 refusal changing nothing, DEL=1 rebuilding without that edit, DEL=*
taking them all back, what a project with no surfaces says, and the bare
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
print("new:", json.dumps(req({"op": "new"}))[:120])

root = os.path.join(S, "projects", "SmokeEdits")
surface_path = os.path.join(root, "surface", "EG.json")

def surface():
    return json.load(open(surface_path))

def edits():
    return surface().get("edits", [])

def zs():
    return [v[2] for v in surface()["tin"]["vertices"]]

# A flat 100 x 100 m surface at z 100.
run("RD_PROJECT SmokeEdits")
run("RD_POINTADD AT=0,0;0,100;100,0;100,100;50,50 Z=100 D=SMOKE")
run("RD_SURFCREATE EG")

# A real edit: raise the surface 2 m; it is stored and applied to the TIN.
r = run("RD_SURFRAISE EG DZ=2")
check("error" not in r and [e["type"] for e in edits()] == ["Raise"], f"raise stored as an edit ({edits()})")
check(set(zs()) == {102.0}, f"raise applied to the TIN ({sorted(set(zs()))})")
run("RD_SURFRAISE EG DZ=-1")
check([e["type"] for e in edits()] == ["Raise", "Raise"] and set(zs()) == {101.0}, "second edit stored and applied")

# LIST only prints: the stored edits and the TIN stay as they are.
before = open(surface_path).read()
r = run("RD_SURFEDITS EG")
check("error" not in r and open(surface_path).read() == before, "typed list changes nothing")

# A refusal writes nothing: a number out of range.
r = run("RD_SURFEDITS EG DEL=99")
check("error" in r and "use 1 to 2 or *" in json.dumps(r), "DEL=99 refused")
check(open(surface_path).read() == before, "DEL refusal left the surface unchanged")

# DEL=1 drops the +2 raise; the rebuild replays the other edit only.
r = run("RD_SURFEDITS EG DEL=1")
check("error" not in r and len(edits()) == 1 and set(zs()) == {99.0}, f"DEL=1 rebuilt with one edit ({edits()}, z {sorted(set(zs()))})")

# DEL=* takes every edit back: the base surface at z 100 again.
r = run("RD_SURFEDITS EG DEL=*")
check("error" not in r and edits() == [] and set(zs()) == {100.0}, "DEL=* took them all back")

# A project with no surfaces: bare says so, with no dialog.
run("RD_PROJECT NoSurf")
r = run("RD_SURFEDITS")
check("error" in r and "has no surfaces" in json.dumps(r).lower(), "no-surface project says so")
check(r.get("status") != "waiting_input", "no-surface project does not open a dialog")

# Bare in a project with a surface: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokeEdits")
r = run("RD_SURFEDITS")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
