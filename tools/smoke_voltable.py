"""Smoke test for #775 (the RD_VOLUMETABLE dialog), over OCS --serve.

Usage: python -I smoke_voltable.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_VOLUMETABLE with nothing to
tabulate says so; with a corridor, sample lines and a surface it waits on
its dialog, drawing nothing. The line the dialog dispatches after the
corner click (GROUP=, CORRIDOR=, SURF= with _ for spaces, AT=) draws the
table as typed. (The dialog's submit and click aren't reachable over
--serve; they are unit-tested.)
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



root = os.path.join(S, "projects", "SmokeVolTable")
def text(r):
    return json.dumps(r)
def table():
    n, off = 0, 0
    while off is not None:
        q = req({"op": "query", "offset": off})
        n += sum(1 for e in q.get("entities", []) if e.get("layer") == "C-ANNO-TABL")
        off = q.get("next_offset")
    return n

run("RD_PROJECT SmokeVolTable")
# Bare with nothing to tabulate is now the two-button refusal of a missing
# prerequisite (workflow pass batch 4): a dialog, which --serve cannot
# answer. It is tested in commands/needs_hunt.rs, not here.
run("RD_POINTADD AT=-50,-50;-50,50;150,-50;150,50 Z=100 D=SMOKE")
run("RD_SURFCREATE Old Ground")
run("RD_ALIGNLAYOUT NAME=Main_Road AT=0,0;100,0")
d = os.path.join(root, "profile", "Main Road")
os.makedirs(d, exist_ok=True)
json.dump({"name": "FG", "alignment": "Main Road", "source": {"type": "Layout"}, "pvis": [{"station": 0, "elevation": 101}, {"station": 100, "elevation": 99}]},
          open(os.path.join(d, "FG.json"), "w"))
# The corridor's assembly is a composer copy, as Save to project writes it:
# 3.5 m lanes at -2 % and 1.5 m shoulders at -4 %, mirrored.
composer = os.path.join(root, "composer")
os.makedirs(os.path.join(composer, "assemblies"), exist_ok=True)
os.makedirs(os.path.join(composer, "subassemblies"), exist_ok=True)
json.dump({
    "version": 2, "name": "Road Lane", "side": "Left",
    "points": [
        {"name": "E", "code": "ETW", "rule": {"type": "WidthSlope", "width": 3.5, "slope": -2.0}, "superelevation": True},
        {"name": "S", "code": "EPS", "from": "E", "rule": {"type": "WidthSlope", "width": 1.5, "slope": -4.0}, "shoulder": True},
    ],
    "links": [{"from": "Origin", "to": "E", "code": "Top"}, {"from": "E", "to": "S", "code": "Top"}],
}, open(os.path.join(composer, "subassemblies", "Road Lane.json"), "w"))
json.dump({"version": 1, "name": "Road", "pieces": [{"subassembly": "Road Lane", "mirror": True}]},
          open(os.path.join(composer, "assemblies", "Road.json"), "w"))
r = run("RD_CORRIDOR Main Road PROFILE=FG ASSEMBLY=Road SURF=Old_Ground NAME=Road_1")
check("error" not in r, f"corridor built: {text(r)[:140]}")
r = run("RD_SAMPLELINES Main Road NAME=Every_10")
check("error" not in r, f"sample lines: {text(r)[:140]}")
r = run("RD_VOLUMETABLE")
check("error" not in r and r.get("status") == "waiting_input" and table() == 0, "bare, ready: waits on the dialog, nothing drawn")
run("RD_HELLO")

# What the dialog dispatches after OK and the corner click.
r = run("RD_VOLUMETABLE GROUP=Every_10 CORRIDOR=Road_1 SURF=Old_Ground Main Road AT=200:-100")
n = table()
check("error" not in r and n > 0, f"dialog line draws the table: {n} entities on C-ANNO-TABL")
r = run("RD_VOLUMETABLE GROUP=Every_10 CORRIDOR=Road_1 SURF=Old_Ground Main Road AT=200:-100")
check("error" not in r and table() == n, "same line again replaces the table")
r = run("RD_VOLUMETABLE Main Road STEP=2")
check("error" in r and "Unknown option 'STEP'" in text(r) and table() == n, f"typed refusal, nothing drawn: {text(r)[:140]}")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
