"""Smoke test for the composer's "Import from drawing" hand-off (Item 30),
over OCS --serve.

Usage: python -I smoke_composerimport.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

A request file is written as the composer would (this script's pid is the
"composer"). RD_COMPOSERPLINES then writes the reply file and opens no
window (no temp lines file). A request from a dead pid is ignored, so the
command writes its temp --lines file as before. The composer side is covered
by unit tests; --serve cannot open windows.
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

# A 10 m by 5 m open polyline.
run("PLINE 0,0 10,0 10,5")
hs = polylines()
check(len(hs) == 1, f"one polyline drawn ({hs})")
imp = os.path.join(S, "cfg/OpenCADStudio/civil-import")
os.makedirs(imp, exist_ok=True)

def write_request(pid, token):
    json.dump({"pid": pid, "token": token, "piece": "Smoke", "started": int(time.time() * 1e9)},
              open(os.path.join(imp, f"request-{pid}.json"), "w"))

if hs:
    # A live request: the lines go to its reply file and no window opens.
    write_request(os.getpid(), "smoke-live")
    before = set(os.listdir(tmp))
    r = run(f"RD_COMPOSERPLINES #{hs[0]}@5,5")
    check("error" not in r, f"import ran ({json.dumps(r)[:120]})")
    reply = os.path.join(imp, "reply-smoke-live.json")
    check(os.path.exists(reply), "the reply file was written")
    if os.path.exists(reply):
        pts = [[round(n, 6), round(e, 6)] for n, e in json.load(open(reply))["lines"][0]["points"]]
        check(pts == [[-5, -5], [-5, 5], [0, 5]], f"the reply holds the lines moved to the base point: {pts}")
    check(newest_lines_file(before) is None, "no temp lines file: no new composer")
    os.remove(os.path.join(imp, f"request-{os.getpid()}.json"))

    # A request whose process is gone is stale: ignored, and deleted.
    write_request(4194000, "smoke-stale")
    before = set(os.listdir(tmp))
    r = run(f"RD_COMPOSERPLINES #{hs[0]}@0,0")
    check(newest_lines_file(before) is not None, "a stale request opens a new composer (temp file written)")
    check(not os.path.exists(os.path.join(imp, "reply-smoke-stale.json")), "no reply for a stale request")
    check(not os.path.exists(os.path.join(imp, "request-4194000.json")), "the stale request was deleted")

p.stdin.close()
print("FAILED" if failures else "all ok")
sys.exit(1 if failures else 0)
