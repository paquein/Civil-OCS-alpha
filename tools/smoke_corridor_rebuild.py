"""Smoke test for item 7 (corridors rebuild after a save), over OCS --serve.

Usage: python -I smoke_corridor_rebuild.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve and builds a real project: an alignment, a design profile,
an assembly, a corridor and its corridor surface, all drawn. The editor's
Save is simulated the way it leaves the project folder (a corridor-state
mark and a finished history entry; the editor window is a separate program),
and the history watcher in the real host must then:

- rebuild a ticked, out-of-date corridor: its drawing and corridor surface
  change, the mark is cleared, one OCS Undo puts the drawing back;
- keep the old corridor and its mark when the rebuild fails (a To past the
  alignment), with "Rebuild failed" as the new reason;
- leave an unticked corridor marked, drawing untouched.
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


root = os.path.join(S, "projects", "SmokeCorr")
cor = os.path.join(root, "corridor", "Corr.json")
state_dir = os.path.join(root, "corridor-state")
state = os.path.join(state_dir, "Corr.json")
n_save = [0]

def corridor_entities():
    n = 0
    for layer in ("C-CORR-FEAT", "C-CORR-SECT"):
        r = req({"op": "query", "layer": layer, "detail": "full"})
        n += sum(1 for e in r.get("entities", []))
    return n

def surf_triangles():
    d = json.load(open(os.path.join(root, "surface", "Corr Top.json")))
    return len(d["tin"]["triangles"])

def set_corridor(**kw):
    d = json.load(open(cor))
    for k, v in kw.items():
        if v is None:
            d.pop(k, None)
        else:
            d[k] = v
    json.dump(d, open(cor, "w"))

def save_marks(tick=True, reason="Alignment 'Main Road' was saved"):
    """What the editor's Save leaves: the tick, the mark, a finished entry."""
    os.makedirs(state_dir, exist_ok=True)
    json.dump({"name": "Corr", "rebuildAfterSave": tick, "outOfDate": reason}, open(state, "w"))
    n_save[0] += 1
    sid = "save-%04d-smoke" % n_save[0]
    d = os.path.join(root, "history", sid)
    os.makedirs(d)
    json.dump({"id": sid, "time": "2026-11-03T12:00:00Z", "label": "Editor Save",
               "alignments": ["Main Road"], "files": [], "drawn": False}, open(os.path.join(d, "manifest.json"), "w"))
    open(os.path.join(d, "done"), "w").close()

def tick():
    """Serve the watcher's requests. Headless, the host answers a worker's
    requests while it serves a dispatch, so a cheap command is sent."""
    req({"op": "run", "cmd": "RD_HELLO"})

def wait_for(pred, secs=15):
    end = time.time() + secs
    while time.time() < end:
        if pred():
            return True
        time.sleep(0.3)
        tick()
    return False

def marked():
    try:
        return json.load(open(state)).get("outOfDate")
    except (OSError, ValueError):
        return None

run("RD_PROJECT SmokeCorr")
run("RD_POINTADD AT=-50,0;100,0;-50,300;100,300 N=1 Z=100 D=CORNER")
run("RD_SURFCREATE EG")
run("RD_ALIGNLAYOUT NAME=Main_Road AT=0,0;0,300")
grade = os.path.join(S, "grade.csv")
open(grade, "w").write("Station,Elevation\n0,101\n300,101\n")
run(f"RD_PROFIMPORT {grade} NAME=FG")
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
run("RD_CORRIDOR Main Road PROFILE=FG ASSEMBLY=Road SURF=EG NAME=Corr")
run("RD_CORRIDORSURF Corr NAME=Corr_Top")
check(os.path.isfile(cor), "the corridor is stored")
check(os.path.isfile(os.path.join(root, "surface", "Corr Top.json")), "the corridor surface is stored")
run("RD_SAMPLELINES Main_Road NAME=G")
run("RD_SECTIONVIEWS Main_Road GROUP=G AT=400:0")
time.sleep(1.5)  # the watcher binds after a command and takes its baseline
n0 = corridor_entities()
t0 = surf_triangles()
print("corridor entities:", n0, "surface triangles:", t0)
check(n0 > 0, "the corridor is drawn")

# Section views of the alignment are drawn too (#1808): a rebuild redraws them
# in the same undo group.
def section_handles():
    out = set()
    for layer in ("C-SECT-GRID", "C-SECT-TEXT", "C-SECT-EG", "C-SECT-FG", "C-SECT-SHAPE", "C-SECT-HATCH"):
        r = req({"op": "query", "layer": layer, "detail": "full"})
        out |= {json.dumps(e.get("handle")) for e in r.get("entities", [])}
    return out

v0 = section_handles()
check(len(v0) > 0, f"the section views are drawn ({len(v0)} entities)")

# 1. Ticked: a coarser corridor (frequency 10 -> 50), then the editor's Save.
set_corridor(frequency=50.0)
save_marks(True)
check(wait_for(lambda: marked() is None), "the mark is cleared by the rebuild")
n1 = corridor_entities()
check(0 < n1 < n0, f"the drawing was replaced by the coarser corridor ({n0} -> {n1})")
check(surf_triangles() < t0, f"the corridor surface followed ({t0} -> {surf_triangles()})")
# The mark clears per corridor; the views follow in the same group.
wait_for(lambda: section_handles() != v0)
v1 = section_handles()
check(len(v1) > 0 and v1 != v0 and len(v1 & v0) < len(v0) / 2, "the section views were redrawn by the rebuild (new entities)")
# The ticks (RD_HELLO) each draw a line on C-ALIGN, so the first Undo takes a
# tick line away (no corridor or section change); loop until one changes them.
# That Undo must put the corridor and the section views back together.
for steps in range(1, 4):
    r = req({"op": "undo"})
    print("undo:", json.dumps(r)[:200])
    if corridor_entities() != n1 or section_handles() != v1:
        break
check(corridor_entities() == n0, f"Undo puts the corridor drawing back ({corridor_entities()} vs {n0}, {steps} Undo)")
check(section_handles() == v0, "and in that same Undo the section views (same entities as before the rebuild)")

# 2. Failure: a To past the alignment keeps the old corridor and its mark.
n_before = corridor_entities()
set_corridor(frequency=10.0, end=9999.0)
save_marks(True)
check(wait_for(lambda: (marked() or "").startswith("Rebuild failed")), f"a failed rebuild stays marked ({marked()!r})")
check(corridor_entities() == n_before, "the old corridor stays drawn")
check(os.path.isfile(cor) and json.load(open(cor)).get("end") == 9999.0, "the corridor's own file is not changed")

# 3. Unticked: stays marked, drawing untouched.
set_corridor(end=None)
save_marks(False, "Profile 'FG' on 'Main Road' was saved")
for _ in range(8):
    time.sleep(0.5)
    tick()
check(marked() == "Profile 'FG' on 'Main Road' was saved", "an unticked corridor stays marked")
check(corridor_entities() == n_before, "and its drawing is untouched")

p.stdin.close()
p.terminate()
try:
    p.wait(timeout=20)
except subprocess.TimeoutExpired:
    p.kill()
err = open(S + "/err.txt").read()
for bad in ("request failed", "panicked"):
    check(bad not in err, f"no host error: {bad}")
if failures:
    print("\nFAILED:", *failures, sep="\n  ")
    sys.exit(1)
print("\nall checks passed")
