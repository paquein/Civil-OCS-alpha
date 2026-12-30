"""Smoke test for the RD_POINTRENUMBER dialog work (#686), over OCS --serve.

Usage: python -I smoke_pointrenumber.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: typed refusals, a real renumber (and the
numbers stored in points.json), a refused collision and a refused number
below 1, what a project with no points says, and the bare dialog opening
(waiting_input).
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

# A project with points 1-4 and 9.
root = os.path.join(S, "projects", "SmokePtRenumber")
run("RD_PROJECT SmokePtRenumber")
run("RD_POINTADD AT=0,0;0,10;10,0;10,10 N=1 Z=100 D=A")
run("RD_POINTADD AT=50,50 N=9 Z=100 D=B")
check(numbers(root) == [1, 2, 3, 4, 9], f"points start as 1-4 and 9 ({numbers(root)})")

# Typed refusals: nothing changes.
for cmd, want in [
    ("RD_POINTRENUMBER 1-4", "give add"),
    ("RD_POINTRENUMBER 1-4 ADD=0", "whole number other than 0"),
    ("RD_POINTRENUMBER 1-4 ADD=x", "whole number other than 0"),
    ("RD_POINTRENUMBER 1-4 ADD=2 FOO=1", "unknown option"),
    ("RD_POINTRENUMBER 77 ADD=1", "no points numbered 77"),
    ("RD_POINTRENUMBER 7 ADD=1", "no points numbered 7"),
]:
    r = run(cmd)
    ok = "error" in r and want in json.dumps(r).lower()
    check(ok, f"refused: {cmd}")
check(numbers(root) == [1, 2, 3, 4, 9], f"refusals left the points as they were ({numbers(root)})")

# A real renumber.
run("RD_POINTRENUMBER 1-4 ADD=10")
check(numbers(root) == [9, 11, 12, 13, 14], f"1-4 renumbered to 11-14 ({numbers(root)})")

# A collision with a point outside the range, and a number below 1, are
# refused: nothing changes.
r = run("RD_POINTRENUMBER 11-14 ADD=-2")
check("error" in r and "already used by other points" in json.dumps(r).lower(), "a collision is refused")
r = run("RD_POINTRENUMBER 9 ADD=-9")
check("error" in r and "not a valid point number" in json.dumps(r).lower(), "a number below 1 is refused")
check(numbers(root) == [9, 11, 12, 13, 14], f"refusals changed nothing ({numbers(root)})")

# No points: bare says so, with no dialog.
run("RD_PROJECT SmokePtRenumberEmpty")
r = run("RD_POINTRENUMBER")
check("error" in r and "has no points" in json.dumps(r).lower(), "no-point project says so")
check(r.get("status") != "waiting_input", "no-point project does not open a dialog")

# Bare in a project with points: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokePtRenumber")
r = run("RD_POINTRENUMBER")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
