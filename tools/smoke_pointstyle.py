"""Smoke test for the point label size work (#898), over OCS --serve.

Usage: python -I smoke_pointstyle.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: points without a style label at the new
default (0.5 m); RD_POINTSTYLE LABELSIZE changes the text height without
moving the marker, SIZE changes the marker without changing the text
height; a style file saved without label_size loads at the default; a bad
label size is refused and changes nothing; and the bare dialog opens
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

root = os.path.join(S, "projects", "SmokePtStyle")
points_path = os.path.join(root, "points.json")
def stored():
    return json.load(open(points_path))
def style():
    return stored()["groups"][0]["style"]

def entities(layer):
    return req({"op": "query", "layer": layer, "detail": "full"}).get("entities", [])
def texts():
    # (value, height) of the label rows.
    return [(e.get("value"), e.get("height")) for e in entities("C-POINTS-LBL") if e.get("display_type") == "Text"]
def markers():
    # The X's two strokes, as rounded endpoints.
    def r(pt):
        return tuple(round(v, 6) for v in pt[:2])
    return [tuple(sorted([r(e["start"]), r(e["end"])])) for e in entities("C-POINTS") if e.get("display_type") == "Line"]

run("RD_PROJECT SmokePtStyle")
run("RD_POINTADD AT=0,0;0,10;10,0 N=1 Z=100 D=CL")

# Unstyled points label at the new default, not at the alignment text height.
t = texts()
check(len(t) == 9 and all(h == 0.5 for _, h in t), f"unstyled labels are 0.5 m high ({sorted(set(h for _, h in t))})")

# Style the group: marker 2, label 1, number only.
run("RD_POINTGROUP ALLPTS ALL")
run("RD_POINTSTYLE ALLPTS MARKER=X SIZE=2 LABELSIZE=1 LABELS=num DRAW=on")
t, m = texts(), markers()
check(len(t) == 3 and all(h == 1.0 for _, h in t), f"LABELSIZE=1 sets the label height ({sorted(set(h for _, h in t))})")
check(len(m) == 6, f"three X markers drawn ({len(m)} strokes)")
before_marker, before_text = m, t

# A smaller label leaves the marker alone.
r = run("RD_POINTSTYLE ALLPTS LABELSIZE=0.5")
t, m = texts(), markers()
check("error" not in r and len(t) == 3 and all(h == 0.5 for _, h in t), f"LABELSIZE=0.5 shrinks the labels ({sorted(set(h for _, h in t))})")
check(m == before_marker, "LABELSIZE left the markers where they were")
check(t != before_text, "the label height changed")

# A bigger marker leaves the label height alone.
r = run("RD_POINTSTYLE ALLPTS SIZE=4")
t, m = texts(), markers()
check("error" not in r and all(h == 0.5 for _, h in t), "SIZE left the label height at 0.5")
check(m != before_marker and len(m) == 6, "SIZE changed the markers")
span = max(max(abs(a[0] - b[0]), abs(a[1] - b[1])) for a, b in m)
check(span == 4.0, f"the markers are now 4 m across ({span})")
check(style().get("label_size") == 0.5 and style().get("size") == 4.0, f"both sizes stored ({style()})")

# A style file saved before label_size existed loads at the default.
s = stored()
del s["groups"][0]["style"]["label_size"]
open(points_path, "w").write(json.dumps(s))
r = run("RD_POINTDRAW")
t, m = texts(), markers()
check("error" not in r and len(t) == 3 and all(h == 0.5 for _, h in t), f"an old style loads at the 0.5 m default ({sorted(set(h for _, h in t))})")
span = max(max(abs(a[0] - b[0]), abs(a[1] - b[1])) for a, b in m)
check(len(m) == 6 and span == 4.0, f"the old style's marker size 4 is kept ({span})")

# A bad label size is refused and changes nothing.
before = open(points_path).read()
r = run("RD_POINTSTYLE ALLPTS LABELSIZE=0")
check("error" in r and "LABELSIZE=0: a size above 0" in json.dumps(r), "LABELSIZE=0 refused")
r = run("RD_POINTSTYLE ALLPTS LABELSIZE=x")
check("error" in r and "LABELSIZE=x: a size above 0" in json.dumps(r), "LABELSIZE=x refused")
check(open(points_path).read() == before, "refusals wrote nothing")

# LABELSIZE=- goes back to the default, and the file no longer carries one.
run("RD_POINTSTYLE ALLPTS LABELSIZE=-")
check("label_size" not in style(), f"LABELSIZE=- clears the stored size ({style()})")
t = texts()
check(len(t) == 3 and all(h == 0.5 for _, h in t), "the default is used after LABELSIZE=-")

# The bare command opens the dialog (serve can't answer it; keep it last).
r = run("RD_POINTSTYLE")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
