"""Smoke test for RD_DRAINAGE (#2338), over OCS --serve.

Usage: python -I smoke_drainage.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

CIVIL_NO_OPEN is not set, but HOME is a temp dir with no civil-editor in the
install folder, so the command reaches its launch step and refuses with "is
missing": no window can open, on any screen. (--serve does not return a
command's printed lines, which is why CIVIL_NO_OPEN would show nothing.)
Checked: a typed name, bare with one alignment, an unknown name, bare with
two alignments (a dialog, not a window), and with none. The window itself is
checked with --drive (tools/check_drainage_window.py).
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

env = dict(os.environ, HOME=S, XDG_CONFIG_HOME=S + "/cfg", APPIMAGE_EXTRACT_AND_RUN="1", TMPDIR=tmp)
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

def text(r):
    return json.dumps(r)

run("RD_PROJECT SmokeDrainage")
r = run("RD_DRAINAGE")
check("error" in r and "Create an alignment first" in text(r) and "Draw by PIs" in text(r) and "RD_" not in text(r),
      f"bare with no alignment says so, naming the ribbon button ({text(r)[:160]})")
run("LINE 0,0 100,0 ")
run("LINE 100,0 100,80 ")
hs = [e["handle"] for e in req({"op": "query", "layer": "0", "type": "Line", "detail": "full"}).get("entities", []) if e.get("handle")]
pick = ",".join(h if isinstance(h, str) else format(h, "X") for h in hs)
run(f"RD_ALIGNDEFINE #{pick}@1,0 Fwd")
r = run("RD_DRAINAGE Fwd")
check("civil-editor" in text(r) and "is missing" in text(r), f"typed name reaches the launch step ({text(r)[:200]})")
r = run("RD_DRAINAGE")
check("is missing" in text(r), f"bare with one alignment reaches the launch step at once ({text(r)[:120]})")
r = run("RD_DRAINAGE Nope")
check("Nope" in text(r) and "is missing" not in text(r), f"an unknown name is refused ({text(r)[:160]})")
run(f"RD_ALIGNDEFINE #{pick}@1,0 Back REV=on")
r = run("RD_DRAINAGE")
check(r.get("status") == "waiting_input" and "is missing" not in text(r),
      f"bare with two alignments waits on the picker ({text(r)[:160]})")

p.stdin.close()
print("FAILED" if failures else "all ok")
sys.exit(1 if failures else 0)
