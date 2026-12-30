"""Smoke test for RD_LAYOUTALIGN (W5 part 5), over OCS --serve, on a copy of Cad_Test.

Usage: python -I smoke_layoutalign.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Two drawn lines (the second drawn against the chain's direction) are joined
with a free curve (turn left out) and then with a spiral-curve-spiral; a best-fit
line pair and the refusals are checked too. Each command is one undo step,
a refused one saves nothing, and the alignment is still in the project after
the project is opened again. Works on a copy of ~/CivilProjects/Cad_Test, never
the original. (The pick loop is interactive: --serve cannot drive it; it is
unit-tested.)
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
req({"op": "new"})


SRC = os.path.expanduser("~/CivilProjects/Cad_Test")
root = os.path.join(S, "projects", "Cad_Test")
shutil.copytree(SRC, root)
def text(r):
    return json.dumps(r)
def align(name):
    path = os.path.join(root, "align", name + ".json")
    return json.load(open(path)) if os.path.isfile(path) else None
def lines():
    return [e["handle"] for e in req({"op": "query", "layer": "0", "type": "Line", "detail": "full"}).get("entities", []) if e.get("handle")]
def hx(h):
    return h if isinstance(h, str) else format(h, "X")
def kinds(d):
    return [e["Type"] for e in d["CoordGeom"]]

run("RD_PROJECT Cad_Test")
X, Y = 500000.0, 4000000.0
run(f"LINE {X},{Y} {X+150},{Y} ")
run(f"LINE {X+150},{Y+200} {X+150},{Y} ")  # drawn against the chain
hs = [hx(h) for h in lines()]
check(len(hs) == 2, f"two lines drawn ({hs})")
if len(hs) == 2:
    a, b = hs
    r = run(f"RD_LAYOUTALIGN NAME=LayCurve #{a} JOIN=CURVE:50 #{b}")
    check("error" not in r, f"free curve ran ({text(r)[:160]})")
    d = align("LayCurve")
    check(d is not None and kinds(d) == ["Line", "Curve", "Line"], f"line, curve, line saved ({kinds(d) if d else None})")
    r = run(f"RD_LAYOUTALIGN NAME=LayCurve #{a} JOIN=CURVE:50 #{b}")
    check("already an alignment" in text(r), "an existing name is refused")
    r = run(f"RD_LAYOUTALIGN NAME=LayScs #{a} JOIN=SCS:60:30:30 #{b}")
    d = align("LayScs")
    check(d is not None and len(d["CoordGeom"]) == 5, f"spiral-curve-spiral saved ({kinds(d) if d else None})")
    r = run(f"RD_LAYOUTALIGN NAME=LayBig #{a} JOIN=CURVE:9000:CCW #{b}")
    check(align("LayBig") is None, "a curve that doesn't fit saves nothing")
    r = run(f"RD_LAYOUTALIGN NAME=LayFit FITLINE={X},{Y}/{X+50},{Y+0.01}/{X+100},{Y} JOIN=CURVE:30 FITLINE={X+100},{Y}/{X+100.01},{Y+50}/{X+100},{Y+100}/{X+100},{Y+150}")
    d = align("LayFit")
    check(d is not None and kinds(d) == ["Line", "Curve", "Line"], f"best-fit lines with a curve saved ({kinds(d) if d else None})")
    before = r.get("entities")
    req({"op": "undo"})
    after = run("RD_HELLO").get("entities")
    check(before is not None and after is not None and after < before, f"one undo takes the drawn alignment away ({before} -> {after})")

r = run("RD_LAYOUTALIGN")
check("error" not in r, f"bare RD_LAYOUTALIGN opens its dialog, no error ({text(r)[:120]})")

# ASKJOINS (what the bare dialog dispatches after its picks): the host
# opens ONE joins dialog and waits (blocked_by=command), nothing is saved.
# The host cancels a running command when the next starts.
run("RD_HELLO")  # cancels the bare dialog still open above
if len(hs) == 2:
    r = run(f"RD_LAYOUTALIGN ASKJOINS NAME=LayAsk STA=0 JOIN=CURVE:50 #{a} #{b}")
    check("error" not in r and r.get("status") == "waiting_input" and r.get("blocked_by") == "command",
          f"ASKJOINS opens the joins dialog and waits ({text(r)[:160]})")
    check(align("LayAsk") is None, "nothing is saved before the dialog is answered")
    run("RD_HELLO")  # cancels the open dialog
    r = run(f"RD_LAYOUTALIGN ASKJOINS NAME=LayAsk #{a} #{a}")
    check(align("LayAsk") is None, "cancelling the dialog saved nothing")

# The project opened again still holds them.
run("RD_PROJECT Cad_Test")
check(all(align(n) is not None for n in ("LayCurve", "LayScs", "LayFit")), "the new alignments are still in the project")
r = run("RD_LAYOUTALIGN NAME=LayCurve #80 #81")
check("already an alignment" in text(r), "the reopened project still has the name")
p.stdin.close()
print("FAILED" if failures else "all ok")
sys.exit(1 if failures else 0)
