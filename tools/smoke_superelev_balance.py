"""Smoke test for RD_SUPERELEV BALANCE=on|off (#2068), over OCS --serve.

Usage: python -I smoke_superelev_balance.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Checked: the default leaves the file without a balance switch, BALANCE=on is
stored, a later run without it keeps it, bare opens the dialog (waiting_input),
BALANCE=off clears it, and a bad value is refused.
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

env = dict(os.environ, HOME=S, XDG_CONFIG_HOME=S + "/cfg",            APPIMAGE_EXTRACT_AND_RUN="1", TMPDIR=tmp)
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

run("RD_PROJECT SmokeBal")
r = run("RD_ALIGNLAYOUT NAME=Main_Road R=200 AT=0,0;500,0;1000,500")
sup = os.path.join(S, "projects", "SmokeBal", "super", "Main Road.json")
run("RD_SUPERELEV Main_Road")
check(os.path.isfile(sup) and "balance" not in open(sup).read(), "default: file has no balance switch")
r = run("RD_SUPERELEV BALANCE=maybe Main_Road")
check("use on or off" in text(r), f"bad value refused ({text(r)[:160]})")
run("RD_SUPERELEV BALANCE=on Main_Road")
check('"balance":true' in open(sup).read().replace(" ", ""), "BALANCE=on is stored")
run("RD_SUPERELEV EMAX=7 Main_Road")
check('"balance":true' in open(sup).read().replace(" ", ""), "a later run keeps it on")
r = run("RD_SUPERELEV")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({text(r)[:120]})")
run("RD_SUPERELEV BALANCE=off Main_Road")
check("balance" not in open(sup).read(), "BALANCE=off clears it")

p.stdin.close()
print("FAILED" if failures else "all ok")
