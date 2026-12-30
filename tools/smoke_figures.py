"""Smoke test for RD_FIGURES (WC10) over OCS --serve.

Usage: python -I smoke_figures.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks on a real project: EP BEG/EP/EP CLS makes one
closed 3D polyline, FL/FL END one open one, a single SS point is left out;
every figure carries a CIVIL FIG tag on C-SURV-FIG; one undo restores; an
unknown code and group are refused with what can be given; CODE= and a rerun
replace the figures drawn before; and with no points, bare says so while
with points it opens the dialog (waiting_input, kept last).
"""
import json, os, re, shutil, subprocess, sys, time

app, S, so, toml = sys.argv[1:5]

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from testenv import use_test_display
use_test_display()  # the test display, never the user's screen

plugin = os.path.join(S, "cfg/OpenCADStudio/plugins/io.github.paquein.civil")
shutil.rmtree(S, ignore_errors=True)
os.makedirs(plugin)
os.makedirs(os.path.join(S, "projects"))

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

def err(r):
    return json.dumps(r.get("error", ""))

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
run("RD_PROJECT SmokeFigures")

# EP BEG -> EP -> EP CLS, FL -> FL END, and one SS point on its own.
for a in ["AT=0,0 N=1 Z=100 D=EP_BEG", "AT=10,0 N=2 Z=101 D=EP", "AT=20,0 N=3 Z=102 D=EP_CLS",
          "AT=20,10 N=4 Z=100 D=FL", "AT=20,20 N=5 Z=99 D=FL_END", "AT=40,40 N=6 Z=100 D=SS"]:
    run("RD_POINTADD " + a)

def figs():
    return req({"op": "query", "layer": "C-SURV-FIG", "detail": "full"}).get("entities", [])

def entities():
    return req({"op": "query", "detail": "summary"}).get("entities", [])

def vertices(e):
    return [(v["position"]["x"], v["position"]["y"], v["position"]["z"]) for v in e["properties"]["vertices"]]

# 1. EP is one closed figure; FL one open; the lone SS point makes none.
r = run("RD_FIGURES GROUP=*")
check(r.get("ok") is True and not r.get("error"), "the typed command runs")
ents = figs()
check(len(ents) == 2, f"two figures drawn, the lone SS point left out ({len(ents)})")
closed = [e for e in ents if e["properties"]["flags"]["closed"]]
open_ = [e for e in ents if not e["properties"]["flags"]["closed"]]
check(len(closed) == 1 and len(open_) == 1, "EP is closed and FL is open")
if closed:
    check(vertices(closed[0]) == [(0.0, 0.0, 100.0), (10.0, 0.0, 101.0), (20.0, 0.0, 102.0)],
          f"EP's vertices in point-number order, z from the points: {vertices(closed[0])}")
if open_:
    check(vertices(open_[0]) == [(20.0, 10.0, 100.0), (20.0, 20.0, 99.0)],
          f"FL's vertices, END taken and not closed: {vertices(open_[0])}")
for e in ents:
    records = e["properties"]["common"]["extended_data"]["records"]
    check(any(r["application_name"] == "CIVIL" and [v.get("String") for v in r["values"]][:2] == ["FIG", "*"] for r in records),
          f"handle {e['handle']} carries the CIVIL FIG tag")

# 2. One undo takes the figures away and leaves everything else.
before = len(entities())
r = req({"op": "undo"})
print("undo:", json.dumps(r)[:160])
check(figs() == [], "one undo removed the figures")
check(len(entities()) == before - 2, f"the rest is unchanged ({before} -> {len(entities())})")

# 3. Refusals name what can be given and draw nothing.
r = run("RD_FIGURES CODE=NOPE")
check("No figure code 'NOPE'" in err(r) and "EP, FL, SS" in err(r), f"unknown code lists the codes: {err(r)[:160]}")
r = run("RD_FIGURES GROUP=Nope")
check("No point group named 'Nope'" in err(r), f"unknown group names it: {err(r)[:160]}")
check(figs() == [], "refusals drew nothing")

# 4. CODE= keeps one code; a rerun replaces rather than duplicates.
run("RD_FIGURES CODE=EP")
check(len(figs()) == 1 and figs()[0]["properties"]["flags"]["closed"], "CODE=EP draws only the closed EP figure")
run("RD_FIGURES CODE=EP")
check(len(figs()) == 1, "a rerun leaves no duplicates")
run("RD_FIGURES GROUP=*")
check(len(figs()) == 2, "GROUP=* replaces the one figure with both")

# 4b. Curves, rectangles and the project's code-set file.
run("RD_PROJECT SmokeFigCurve")
for a in ["AT=-10,0 N=1 Z=5 D=CB_BEG", "AT=10,0 N=2 Z=5 D=CB_BCV", "AT=7.0710678,7.0710678 N=3 Z=5 D=CB",
          "AT=0,10 N=4 Z=5 D=CB_ECV", "AT=0,20 N=5 Z=5 D=CB_END",
          "AT=0,100 N=11 Z=1 D=BLD_BEG", "AT=10,100 N=12 Z=1 D=BLD", "AT=6,104 N=13 Z=1 D=BLD_RECT"]:
    run("RD_POINTADD " + a)
r = run("RD_FIGURES GROUP=*")
check(r.get("ok") is True and not r.get("error"), "curve and rectangle figures run")
ents = figs()
kinds = sorted(e["type"] for e in ents)
check(kinds == ["Arc", "Polyline3D", "Polyline3D", "Polyline3D"], f"CB is polyline+arc+polyline and BLD one polyline: {kinds}")
arcs = [e for e in ents if e["type"] == "Arc"]
if arcs:
    pr = arcs[0]["properties"]
    check(abs(pr["radius"] - 10.0) < 1e-6 and abs(pr["center"]["x"]) < 1e-6 and abs(pr["center"]["y"]) < 1e-6,
          f"the arc is radius 10 about the origin: {pr.get('radius')} {pr.get('center')}")
rects = [e for e in ents if e["type"] == "Polyline3D" and e["properties"]["flags"]["closed"]]
check(len(rects) == 1 and len(rects[0]["properties"]["vertices"]) == 4, "BLD RECT is one closed 4-vertex polyline")
req({"op": "undo"})
# The figures drawn before in this drawing come back (a draw replaces them).
check(not any(e["type"] == "Arc" for e in figs()) and len(figs()) == 2, f"one undo removes the arcs and polylines together ({len(figs())} left)")

# A code-set file renames the words; a bad line is named, not fatal.
open(os.path.join(S, "projects", "SmokeFigCurve", "figure_codes.txt"), "w").write("RECT=BOX\nnonsense\n")
r = run("RD_FIGURES GROUP=*")
check(r.get("ok") is True, "runs with a code-set file with a bad line")
check(len([e for e in figs() if e["properties"].get("flags", {}).get("closed") is True]) == 0,
      "RECT is renamed, so BLD RECT is a plain note and BLD stays open")
os.remove(os.path.join(S, "projects", "SmokeFigCurve", "figure_codes.txt"))
run("RD_PROJECT SmokeFigures")

# 5. No points: bare says so and opens no dialog.
run("RD_PROJECT SmokeFiguresEmpty")
r = run("RD_FIGURES")
check("has no points" in err(r), f"no-point project says so: {err(r)[:120]}")
check(r.get("status") != "waiting_input", "no-point project opens no dialog")

# 6. With points, bare opens the dialog (serve can't answer it): keep it last.
run("RD_PROJECT SmokeFigures")
r = run("RD_FIGURES")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
