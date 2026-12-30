"""Smoke test for #1819: Undo after a command that edits nothing.

Usage: python -I smoke_undo_after_noedit.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Over OCS --serve (v2026.44) on a drawing with a real edit (RD_POINTADD), runs
two commands that edit nothing (RD_ALIGNLIST with no alignments, an unknown
command) and checks the drawing is untouched. RD_HELLO then draws one line; one
Undo removes exactly that line, and the next Undo removes the points, the last
real edit: no empty step in between. The host drops a step that changed nothing
(history.rs, finish_pending_history) and the plugin opens a step only where it
edits.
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

for _ in range(30):
    r = req({"op": "run", "cmd": "RD_HELLO"})
    if "Unknown command" not in json.dumps(r):
        break
    time.sleep(0.5)
req({"op": "new"})
time.sleep(1.5)

def total():
    return req({"op": "query", "detail": "summary"}).get("count")
def go(c):
    r = req({"op": "run", "cmd": c})
    print(">>", c, "|", json.dumps(r)[:160])
    return r

go("RD_PROJECT SmokeUndo")
go("RD_POINTADD AT=-50,0;100,0;-50,300;100,300 N=1 Z=100 D=CORNER")
points = total()
check(points > 0, f"the points are drawn ({points})")
time.sleep(1.0)
for c in ("RD_ALIGNLIST", "RD_NOSUCHCOMMAND"):
    go(c)
check(total() == points, "commands that edit nothing leave the drawing alone")
go("RD_HELLO")
check(total() == points + 1, "RD_HELLO draws one line")
r = req({"op": "undo"})
check(total() == points, "one Undo takes the RD_HELLO line away (not an empty step)")
r = req({"op": "undo"})
check(total() == 0, "the next Undo removes the points: the last real edit, no empty step between")
p.stdin.close()
p.terminate()
print("FAILED" if failures else "all ok")
sys.exit(1 if failures else 0)
