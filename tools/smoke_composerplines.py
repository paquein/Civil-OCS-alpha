"""Smoke test for RD_COMPOSERPLINES (#1578), over OCS --serve.

Usage: python -I smoke_composerplines.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

A drawn polyline is imported with CIVIL_NO_OPEN set: the command writes its
temp --lines file (checked here, moved to the picked base point) and would
start the composer. A second import with another base point moves the copy.
An alignment's own drawn line is tagged CIVIL and is refused. The composer
window itself is checked with --drive (tools/drive/composer-import-lines.txt);
--serve cannot open windows.
"""
import json, os, re, shutil, subprocess, sys, time

app, S, so, toml = sys.argv[1:5]

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from testenv import use_test_display
use_test_display()  # the test display, never the user's screen

plugin = os.path.join(S, "cfg/OpenCADStudio/plugins/io.github.paquein.civil")
shutil.rmtree(S, ignore_errors=True)
os.makedirs(plugin)
tmp = os.path.join(S, "tmp")
os.makedirs(tmp)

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

env = dict(os.environ, HOME=S, XDG_CONFIG_HOME=S + "/cfg", CIVIL_NO_OPEN="1",
           APPIMAGE_EXTRACT_AND_RUN="1", TMPDIR=tmp)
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

def polylines(layer="0"):
    q = req({"op": "query", "layer": layer, "detail": "full"})
    return [e["handle"] for e in q.get("entities", []) if e.get("type") in ("Polyline", "LwPolyline")]

def newest_lines_file(before):
    files = [os.path.join(tmp, f) for f in os.listdir(tmp) if f.startswith("civil-editor-lines-")]
    fresh = [f for f in files if os.path.basename(f) not in before]
    return max(fresh, key=os.path.getmtime) if fresh else None

def imported_points(f):
    return [[round(n, 6), round(e, 6)] for n, e in json.load(open(f))["lines"][0]["points"]]

# A 10 m by 5 m open polyline, imported with the base point at its corner.
run("PLINE 0,0 10,0 10,5")
hs = polylines()
check(len(hs) == 1, f"one polyline drawn ({hs})")
if hs:
    before = set(os.listdir(tmp))
    r = run(f"RD_COMPOSERPLINES #{hs[0]}@0,0")
    check("error" not in r, f"import ran ({json.dumps(r)[:120]})")
    f = newest_lines_file(before)
    check(f is not None, "the temp lines file was written")
    if f:
        pts = imported_points(f)
        check(pts == [[0, 0], [0, 10], [5, 10]], f"base 0,0 keeps the drawing points: {pts}")
    # The same object from (5, 5): the piece's origin is that point.
    before = set(os.listdir(tmp))
    r = run(f"RD_COMPOSERPLINES #{hs[0]}@5,5")
    f = newest_lines_file(before) if "error" not in r else None
    check(f is not None, "the second import wrote its own temp file")
    if f:
        pts = imported_points(f)
        check(pts == [[-5, -5], [-5, 5], [0, 5]], f"base 5,5 moves the origin there: {pts}")

    # An alignment's own drawn copy carries the CIVIL tag: refused.
    run("RD_PROJECT SmokePlines")
    r = run(f"RD_ALIGNDEFINE #{hs[0]}@0,0 Smoke")
    check("error" not in r, "the alignment was made for the tagged check")
    tagged = []
    for layer in ("C-ALIGN", "C-ALIGN-LBL"):
        tagged += [e["handle"] for e in req({"op": "query", "layer": layer, "detail": "full"}).get("entities", [])]
    check(len(tagged) > 0, f"the alignment is drawn and tagged ({len(tagged)} objects)")
    if tagged:
        before = set(os.listdir(tmp))
        r = run(f"RD_COMPOSERPLINES #{tagged[0]}@0,0")
        check("error" in r and "Civil-OCS's own drawing" in r.get("error", ""),
              f"a CIVIL-tagged object is refused ({json.dumps(r)[:140]})")
        check(newest_lines_file(before) is None, "no temp file is written for a refused pick")

# Bare starts the picker (an interactive, not a dialog). --serve cannot
# pick, so this is the last step and the session stays waiting.
r = run("RD_COMPOSERPLINES")
check(r.get("status") == "waiting_input" and r.get("blocked_by") == "command",
      f"bare RD_COMPOSERPLINES waits for picks ({json.dumps(r)[:140]})")

p.stdin.close()
print("FAILED" if failures else "all ok")
sys.exit(1 if failures else 0)
