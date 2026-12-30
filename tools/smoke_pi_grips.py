"""Smoke test for the in-drawing PI grips (W13 first slice), over OCS --serve.

Usage: python -I smoke_pi_grips.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml> [<Cad_Test source>]

Copies Cad_Test into an isolated OCS config in the temp dir, starts OCS
--serve on the test display, opens the copy and draws an alignment, whose
interior PIs the plugin declares as custom grips. The headless --serve
protocol has no grip read or drag operation (the GUI MCP automation's
grip_drag is the only way to drive one), so this checks the drawing path the
declarations ride on, the drawn C-ALIGN entities, and that --serve answers
"unknown op" for both a grip read and a grip drag. The grip behaviour itself
is unit-tested in crates/civil_plugin/src/commands/grip_pis.rs.
"""
import json, os, re, shutil, subprocess, sys, time

app, S, so, toml = sys.argv[1:5]
source = sys.argv[5] if len(sys.argv) > 5 else os.path.expanduser("~/CivilProjects/Cad_Test")

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from testenv import use_test_display
use_test_display()  # the test display, never the user's screen

plugin = os.path.join(S, "cfg/OpenCADStudio/plugins/io.github.paquein.civil")
shutil.rmtree(S, ignore_errors=True)
os.makedirs(plugin)

# As tools/install.sh renders plugin.toml.
rustc = subprocess.check_output(["rustc", "--version"], text=True).strip()
lock = open(os.path.join(os.path.dirname(__file__), "..", "Cargo.lock")).read()
acadrust = re.search(r'^name = "acadrust"\nversion = "[^"]*"\nsource = "([^"]*)"', lock, re.M).group(1)
text = open(toml).read().replace("@RUSTC_VERSION@", rustc).replace("@ACADRUST_SOURCE@", acadrust)
open(os.path.join(plugin, "plugin.toml"), "w").write(text)
shutil.copy(so, os.path.join(plugin, "libcivil_plugin.so"))
import testenv; testenv.approve_plugin(plugin)
settings = {"projects_root": os.path.join(S, "projects"), "current_project": None}
open(os.path.join(plugin, "settings.json"), "w").write(json.dumps(settings))

projects = os.path.join(S, "projects")
os.makedirs(projects)
shutil.copytree(source, os.path.join(projects, "Cad_Test"))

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
    r = run("RD_HELLO")
    if "Unknown command" not in json.dumps(r):
        loaded = True
        break
    time.sleep(0.5)
check(loaded, "plugin loaded")
req({"op": "new"})
check("error" not in run("RD_PROJECT Cad_Test"), "the Cad_Test copy opens")

# Drawing an alignment runs the plugin's grip declaration for it (the host
# accepts or refuses the batch inside the command); the entities it draws must
# land on C-ALIGN.
r = run("RD_ALIGNDRAW aqq")
check("error" not in r and r.get("added", 0) > 0, f"RD_ALIGNDRAW aqq drew its entities ({r.get('added')})")
q = req({"op": "query", "layer": "C-ALIGN", "detail": "summary"})
check(q.get("count", 0) > 0, f"the alignment is on C-ALIGN ({q.get('count')})")

# --serve cannot read or drag the plugin's grips: neither operation exists.
r = run("RD_ALIGNDRAW aqq")
check("error" not in r, "drawing again (which re-declares the grips) runs")
r = req({"op": "grips", "handle": 1})
check("error" in r and "unknown op" in json.dumps(r).lower(), f"no grip read over --serve ({json.dumps(r)[:120]})")
r = req({"op": "grip_drag", "plugin": "io.github.paquein.civil", "grip_id": 1, "point": [0.0, 0.0, 0.0]})
check("error" in r and "unknown op" in json.dumps(r).lower(), f"no grip drag over --serve ({json.dumps(r)[:120]})")

print()
print("FAILURES:", failures if failures else "none")
sys.exit(1 if failures else 0)
