"""Smoke test for RD_PROFVIEWSTYLE (WP13 first slice), over OCS --serve.

Usage: python -I smoke_profviewstyle.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks on a real project: a drawn profile view takes
TITLE=, GRIDCOLOR= and TEXT= into profileviews.json and redraws with them
(the grid lines' colour, the title text, the text height), LIST and refusals
change nothing, `-` and BYLAYER restore the defaults, and one undo restores
the view as it was drawn before the style.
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
    if "Unknown command" not in json.dumps(run("RD_HELLO")):
        loaded = True
        break
    time.sleep(0.5)
check(loaded, "plugin loaded")
req({"op": "new"})

root = os.path.join(S, "projects", "SmokeViewStyle")
vf = os.path.join(root, "profileviews.json")
def saved():
    return json.load(open(vf)) if os.path.isfile(vf) else None
def query(layer):
    return req({"op": "query", "layer": layer, "detail": "full"}).get("entities", [])
def props(layer):
    return [e.get("properties") or {} for e in query(layer)]
def grid_colors():
    return [(e.get("common") or {}).get("color") for e in props("C-PROF-GRID")]
def titles():
    return [(e.get("value"), e.get("height")) for e in props("C-PROF-TEXT")]

run("RD_PROJECT SmokeViewStyle")
run("RD_ALIGNLAYOUT NAME=Main AT=0,0;400,0")
# A layout profile for the view to draw.
d = os.path.join(root, "profile", "Main")
os.makedirs(d, exist_ok=True)
open(os.path.join(d, "FG.json"), "w").write(json.dumps({"name": "FG", "alignment": "Main", "source": {"type": "Layout"},
    "pvis": [{"station": 0, "elevation": 100}, {"station": 400, "elevation": 101}]}))
r = run("RD_PROFILEVIEW Main NAME=V AT=0:-300")
check("error" not in r, "profile view drawn")
check(bool(grid_colors()), f"grid drawn on C-PROF-GRID ({len(grid_colors())} lines)")
check(all(c == "ByLayer" for c in grid_colors()), f"the grid starts by layer ({set(map(str, grid_colors()))})")
check(any("vertical scale" in (t or "") for t, _ in titles()), "the default title is drawn")

# The style: saved with the view and redrawn.
r = run("RD_PROFVIEWSTYLE Main VIEW=V TITLE=Route_Profile GRIDCOLOR=3 TEXT=2.5")
check("error" not in r, f"the style ran: {json.dumps(r)[:160]}")
v = (saved() or [None])[0] or {}
check((v.get("name"), v.get("title"), v.get("gridColor"), v.get("textHeight")) == ("V", "Route Profile", 3, 2.5),
      f"profileviews.json keeps the style ({v})")
check(all(c == {"Index": 3} for c in grid_colors()), f"every grid line takes GRIDCOLOR=3 ({set(map(str, grid_colors()))})")
check(("Route Profile", 3.75) in titles(), f"the title is TEXT= (1.5x): {titles()}")
check(all(abs(h - 2.5) < 1e-9 for s, h in titles() if s != "Route Profile"), f"the labels take TEXT=2.5: {titles()}")

# One undo restores the view as it was drawn before the style.
query("C-PROF-GRID")  # fresh state before editing
u = req({"op": "undo"})
if "Refresh state" in json.dumps(u):
    query("C-PROF-GRID")
    u = req({"op": "undo"})
print("undo:", json.dumps(u)[:160])
if "unknown" in json.dumps(u).lower():
    print("skip: this --serve has no undo op (the unit tests check the one undo group)")
else:
    check(u.get("ok", True) and "error" not in u, f"undo accepted ({json.dumps(u)[:100]})")
    check(all(c == "ByLayer" for c in grid_colors()), f"one undo took the styled redraw away ({set(map(str, grid_colors()))})")
    check(any("vertical scale" in (t or "") for t, _ in titles()), "the old title is back")

# `-` and BYLAYER restore the defaults; the saved file drops them.
r = run("RD_PROFVIEWSTYLE Main VIEW=V TITLE=- GRIDCOLOR=BYLAYER TEXT=-")
v = (saved() or [None])[0] or {}
check("error" not in r and not any(k in v for k in ("title", "gridColor", "textHeight")),
      f"the defaults are restored and left out of the file ({v})")
check(all(c == "ByLayer" for c in grid_colors()), "the grid is by layer again")

# STATICK=, ELEVTICK=, STAGGER=: label spacing and stacked rows.
n_all = len(query("C-PROF-TEXT"))
r = run("RD_PROFVIEWSTYLE Main VIEW=V STATICK=100 ELEVTICK=2")
v = (saved() or [None])[0] or {}
check("error" not in r and (v.get("staTick"), v.get("elevTick")) == (100, 2) and "stagger" not in v, f"spacing saved ({v})")
check(len(query("C-PROF-TEXT")) < n_all, f"fewer labels drawn ({len(query('C-PROF-TEXT'))} < {n_all})")
r = run("RD_PROFVIEWSTYLE Main VIEW=V STATICK=10 ELEVTICK=- TEXT=8 STAGGER=on")
v = (saved() or [None])[0] or {}
check("error" not in r and v.get("stagger") is True and (v.get("staTick"), "elevTick" in v) == (10, False), f"stagger saved, ELEVTICK default dropped ({v})")
ys = {round(e["insertion_point"]["y"], 3) for e in props("C-PROF-TEXT") if "+" in str(e.get("value", ""))}
print("station label rows:", ys)
check(len(ys) >= 2, f"overlapping station labels stack on rows ({ys})")
r = run("RD_PROFVIEWSTYLE Main VIEW=V TEXT=- STATICK=- STAGGER=off")
v = (saved() or [None])[0] or {}
check("error" not in r and "stagger" not in v, "defaults restored")
for cmd, want in [("RD_PROFVIEWSTYLE Main VIEW=V STATICK=0", "above 0"), ("RD_PROFVIEWSTYLE Main VIEW=V STAGGER=maybe", "on or off")]:
    r = run(cmd)
    check("error" in r and want in json.dumps(r).lower(), f"refused: {cmd}")

# LIST and refusals change nothing.
run("RD_PROFVIEWSTYLE Main VIEW=V GRIDCOLOR=5")
m = os.path.getmtime(vf)
time.sleep(0.05)
r = run("RD_PROFVIEWSTYLE Main LIST")
check("error" not in r and os.path.getmtime(vf) == m, "LIST writes nothing")
for cmd, want in [
    ("RD_PROFVIEWSTYLE Main VIEW=Nope GRIDCOLOR=3", "no profile view"),
    ("RD_PROFVIEWSTYLE Main VIEW=V GRIDCOLOR=300", "1-255"),
    ("RD_PROFVIEWSTYLE Main VIEW=V TEXT=0", "above 0"),
    ("RD_PROFVIEWSTYLE Main VIEW=V GRIDCOLOR=2 LIST", "LIST lists the views"),
    ("RD_PROFVIEWSTYLE Nowhere GRIDCOLOR=3", "Nowhere"),
]:
    r = run(cmd)
    check("error" in r and want.lower() in json.dumps(r).lower(), f"refused: {cmd}")
check((saved() or [{}])[0].get("gridColor") == 5, "a refusal changed nothing")

p.stdin.close()
p.terminate()
try:
    p.wait(timeout=20)
except subprocess.TimeoutExpired:
    p.kill()

if failures:
    print(f"\n{len(failures)} FAILED")
    sys.exit(1)
print("\nall ok")
