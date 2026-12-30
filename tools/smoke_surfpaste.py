"""Smoke test for the RD_SURFPASTE dialog work (#664), over OCS --serve.

Usage: python -I smoke_surfpaste.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: a real typed paste and its stored edit, taking
it back, spaced and `_` surface names, self-paste / loop / missing-surface
refusals, what a project with fewer than two surfaces says, and the bare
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

def z_range(root, name):
    path = os.path.join(root, "surface", name + ".json")
    s = json.load(open(path))
    zs = [v[2] for v in s["tin"]["vertices"]]
    return min(zs), max(zs), s

root = os.path.join(S, "projects", "SmokePaste")
def close(a, b):
    return abs(a - b) < 1e-9

def pastes(s):
    return [e.get("surface") for e in s.get("edits", []) if e.get("type") == "Paste"]

# A project with three surfaces at different elevations.
run("RD_PROJECT SmokePaste")
run("RD_POINTADD AT=0,0;0,100;100,0;100,100;40,60 Z=10 D=SMOKE")
run("RD_SURFCREATE EG")
run("RD_SURFCREATE Finished Grade")
run("RD_SURFRAISE Finished Grade DZ=10")
run("RD_SURFCREATE old_ground")
run("RD_SURFRAISE old_ground DZ=5")
check(close(z_range(root, "EG")[0], 10.0), "EG at 10")
check(close(z_range(root, "Finished Grade")[0], 20.0), "Finished Grade at 20")
check(close(z_range(root, "old_ground")[0], 15.0), "old_ground at 15")

# A real typed paste: the spaced FROM is given with _ for its space.
run("RD_SURFPASTE EG FROM=Finished_Grade")
lo, hi, s = z_range(root, "EG")
check(close(lo, 20.0) and close(hi, 20.0), f"paste EG <- Finished Grade -> 20 ({lo:.3}..{hi:.3})")
check(pastes(s) == ["Finished Grade"], f"paste stored as an edit ({pastes(s)})")

# The stored edit takes back (RD_SURFEDITS prints to the command line,
# which --serve doesn't return; the elevations show it).
run("RD_SURFEDITS EG DEL=*")
lo, hi, s = z_range(root, "EG")
check(close(lo, 10.0) and close(hi, 10.0) and pastes(s) == [], f"DEL=* restores EG to 10 ({lo:.3}..{hi:.3})")

# A spaced target and a literal-_ FROM.
run("RD_SURFPASTE Finished Grade FROM=old_ground")
lo, hi, s = z_range(root, "Finished Grade")
check(close(lo, 15.0) and close(hi, 15.0), f"paste Finished Grade <- old_ground -> 15 ({lo:.3}..{hi:.3})")
check(pastes(s) == ["old_ground"], f"literal-_ FROM stored ({pastes(s)})")

# Refusals before anything changes.
before = z_range(root, "old_ground")[2].get("edits")
r = run("RD_SURFPASTE old_ground FROM=Finished_Grade")
check("error" in r and "loop" in json.dumps(r).lower(), "loop refused")
check(z_range(root, "old_ground")[2].get("edits") == before, "loop left old_ground unchanged")
check(close(z_range(root, "old_ground")[0], 15.0), "old_ground still at 15")

r = run("RD_SURFPASTE EG FROM=EG")
check("error" in r and "itself" in json.dumps(r).lower(), "self-paste refused")
check(pastes(z_range(root, "EG")[2]) == [], "self-paste left EG unchanged")

r = run("RD_SURFPASTE EG")
check("error" in r and "name the surface" in json.dumps(r).lower(), "missing FROM refused")
r = run("RD_SURFPASTE EG FROM=Nope")
check("error" in r and "no surface named" in json.dumps(r).lower(), "unknown FROM refused")

# Fewer than two surfaces: bare says so, with no dialog.
run("RD_PROJECT OnePaste")
run("RD_POINTADD AT=0,0;0,100;100,0;100,100;40,60 Z=10 D=SMOKE")
run("RD_SURFCREATE Only")
r = run("RD_SURFPASTE")
check("error" in r and "needs two surfaces" in json.dumps(r).lower(), "one-surface project says so")
check(r.get("status") != "waiting_input", "one-surface project does not open a dialog")

# Bare in a project with two surfaces: the dialog opens (serve can't answer
# it, so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokePaste")
r = run("RD_SURFPASTE")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
