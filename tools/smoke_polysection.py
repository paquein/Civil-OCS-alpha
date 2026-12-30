"""Smoke test for WS14 (RD_POLYSECTION), over OCS --serve.

Usage: python -I smoke_polysection.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. A drawn polyline is sectioned on a
flat surface, saved in the project, replaced by a rerun, and redrawn from
the project in a fresh drawing; a bare run waits on the dialog and a bad
surface is refused. (The dialog's submit and click aren't reachable over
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

root = os.path.join(S, "projects", "SmokePolySection")

def text(r):
    return json.dumps(r)

def entities(layer=None):
    out, off = [], 0
    while True:
        q = req({"op": "query", "offset": off, "detail": "full", **({"layer": layer} if layer else {})})
        ents = q.get("entities", [])
        out.extend(ents)
        off = q.get("next_offset")
        if off is None:
            return out

def on_layer(layer):
    return [e for e in entities() if e.get("layer") == layer]

def polyline_handles():
    return [e["handle"] for e in entities() if e.get("type") in ("Polyline", "LwPolyline")]

def stored():
    path = os.path.join(root, "polysections.json")
    return json.load(open(path)) if os.path.isfile(path) else None

run("RD_PROJECT SmokePolySection")
# A flat surface at 100 m over n -50..150, e -50..50.
run("RD_POINTADD AT=-50,-50;-50,50;150,-50;150,50 Z=100 D=SMOKE")
run("RD_SURFCREATE Old_Ground")

# A path north from (n 0, e 0) to (n 100, e 0), drawn as OCS's PLINE: x, y.
before = set(polyline_handles())
run("PLINE 0,0 0,100")
hs = [h for h in polyline_handles() if h not in before]
check(len(hs) == 1, f"one polyline drawn ({hs})")

if hs:
    h = hs[0]
    r = run(f"RD_POLYSECTION SURF=Old_Ground #{h}")
    check("error" not in r, f"section drawn: {text(r)[:160]}")
    check(len(on_layer("C-SECT-GRID")) > 0, "grid on C-SECT-GRID")
    check(len(on_layer("C-SECT-TEXT")) > 0, "labels on C-SECT-TEXT")
    eg = on_layer("C-SECT-EG")
    check(len(eg) == 1, f"one surface line on C-SECT-EG ({len(eg)})")
    saved = stored()
    check(saved is not None and len(saved) == 1 and saved[0]["surface"] == "Old_Ground" and saved[0]["handle"] == h.upper(),
          f"polysections.json holds the section: {saved}")

    before = len(entities())
    r = run(f"RD_POLYSECTION SURF=Old_Ground VEXAG=2 #{h}")
    saved = stored()
    check("error" not in r and saved and len(saved) == 1 and saved[0]["vexag"] == 2,
          f"a rerun replaces the section: {saved}")
    check(len(entities()) == before, "a rerun replaces its entities, not doubles them")

    # An unknown surface is refused (asked here, while the polyline's
    # handle is still in the drawing: the new drawing below reuses it).
    r = run(f"RD_POLYSECTION SURF=Nowhere #{h}")
    check("error" in r and "No surface named" in text(r) and len(entities()) == before,
          f"unknown surface refused: {text(r)[:140]}")

    # A fresh drawing, then REDRAW from the project alone.
    req({"op": "new"})
    r = run("RD_POLYSECTION REDRAW")
    check("error" not in r and len(on_layer("C-SECT-EG")) == 1,
          f"REDRAW draws the section in a new drawing: {text(r)[:160]}")

    # Refusals change nothing.
    n = len(entities())
    r = run("RD_POLYSECTION SURF=Old_Ground VEXAG=0")
    check("error" in r and "positive" in text(r), f"bad exaggeration refused: {text(r)[:140]}")
    check(len(entities()) == n, "refusals drew nothing")

    # One undo takes the drawn section away (REDRAW's group is the last one).
    check(len(on_layer("C-SECT-EG")) == 1, "one surface line before undo")
    u = req({"op": "undo"})
    print("undo:", json.dumps(u)[:160])
    if "unknown" in json.dumps(u).lower():
        print("skip: this --serve has no undo op (the unit tests check the one undo group)")
    else:
        check(len(on_layer("C-SECT-EG")) == 0, "one undo removes the drawn section")

    # Bare: the dialog, with nothing drawn.
    r = run("RD_POLYSECTION")
    check("error" not in r and r.get("status") == "waiting_input", "bare waits on the dialog")
    run("RD_HELLO")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
