"""Smoke test for #693 (the RD_PVICURVE dialog), over OCS --serve.

Usage: python -I smoke_pvicurve.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_PVICURVE with no design
profile, then with one that has no PVI between its ends, says so; with one
that has, it waits on its dialog instead of failing on a missing name. The
lines the dialog dispatches set a real curve (length and through a point)
and clear one; an overlapping curve and a THRU point above a crest are
refused with the profile unchanged. (The dialog's own submit isn't
reachable over --serve; it is unit-tested.)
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

loaded = False
for _ in range(30):
    if "Unknown command" not in json.dumps(run("RD_HELLO")):
        loaded = True
        break
    time.sleep(0.5)
check(loaded, "plugin loaded")
req({"op": "new"})


root = os.path.join(S, "projects", "SmokeCurve")
def text(r):
    return json.dumps(r)
def kerb():
    return json.load(open(os.path.join(root, "profile", "Main", "Kerb.json")))
def curve(i):
    return kerb()["pvis"][i].get("curve")

run("RD_PROJECT SmokeCurve")
run("RD_ALIGNLAYOUT NAME=Main AT=0,0;200,0")
r = run("RD_PVICURVE")
check("no design profiles" in text(r), "bare, no profiles: says so")
f2 = os.path.join(S, "two.csv")
open(f2, "w").write("0,100\n200,101\n")
run(f"RD_PROFIMPORT {f2} NAME=Two ALIGN=Main")
r = run("RD_PVICURVE")
check("between its ends" in text(r), "bare, no interior PVI: says so")
f4 = os.path.join(S, "kerb.csv")
open(f4, "w").write("0,100\n60,106\n120,100\n200,104\n")
run(f"RD_PROFIMPORT {f4} NAME=Kerb ALIGN=Main")
r = run("RD_PVICURVE")
check("Name the profile" not in text(r) and "error" not in r, "bare with a profile: no missing-name error")
check("waiting" in text(r).lower() or "input" in text(r).lower(), "bare with a profile: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

# Lines the dialog dispatches.
r = run("RD_PVICURVE Kerb ALIGN=Main STA=60.0000 L=40")
check("error" not in r and curve(1) == {"type": "ParaCurve", "length": 40.0}, f"L=40 set ({curve(1)})")
r = run("RD_PVICURVE Kerb ALIGN=Main STA=120.0000 THRU=120:101 TYPE=CIRCULAR")
c = curve(2) or {}
check("error" not in r and c.get("type") == "CircCurve" and abs(c.get("length", 0) - 160.0 / 3.0) < 1e-6, f"THRU circular set, L 53.333 (grades -10%, +5%) ({c})")
before = kerb()
r = run("RD_PVICURVE Kerb ALIGN=Main STA=120.0000 L=100")
check("overlaps" in text(r), "overlap: refused")
check(kerb() == before, "overlap: profile unchanged")
r = run("RD_PVICURVE Kerb ALIGN=Main STA=60.0000 THRU=60:107 TYPE=PARABOLA")
check("above the tangents of this crest" in text(r), "THRU above crest: refused")
check(kerb() == before, "THRU refused: profile unchanged")
r = run("RD_PVICURVE Kerb ALIGN=Main STA=60.0000 -")
check("error" not in r and curve(1) is None, "clear: curve removed")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
