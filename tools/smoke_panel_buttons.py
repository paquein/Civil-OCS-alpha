"""Smoke test for the project panel's Delete and Rename buttons (item 25, #1497).

Usage: python -I smoke_panel_buttons.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml> [<Cad_Test source>]

Copies Cad_Test (read only: the user's project is never touched) into an
isolated projects root, starts OCS --serve against that copy, and runs each
button's action string exactly as the host does when the button is pressed
(``dispatch_command(action)``). Each button runs the kind's bare command, so
it must leave the command line waiting on its dialog (``waiting_input``,
``blocked_by: command``); a missing dialog would instead finish or fail.

A Cad_Test copy has no corridors, so one is added to the copy first, after
which every kind has something for its pick dialog to list.
"""
import json, os, re, select, shutil, subprocess, sys, time

app, S, so, toml = sys.argv[1:5]

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from testenv import use_test_display
use_test_display()  # the test display, never the user's screen

source = sys.argv[5] if len(sys.argv) > 5 else os.path.expanduser("~/CivilProjects/Cad_Test")
plugin = os.path.join(S, "cfg/OpenCADStudio/plugins/io.github.paquein.civil")
projects = os.path.join(S, "projects")
shutil.rmtree(S, ignore_errors=True)
os.makedirs(plugin)
os.makedirs(projects)
# The source is only read; the copy is what the test drives.
shutil.copytree(source, os.path.join(projects, "Cad_Test"))

# As tools/install.sh renders plugin.toml.
rustc = subprocess.check_output(["rustc", "--version"], text=True).strip()
lock = open(os.path.join(os.path.dirname(__file__), "..", "Cargo.lock")).read()
source_match = re.search(r'^name = "acadrust"\nversion = "[^"]*"\nsource = "([^"]*)"', lock, re.M).group(1)
text = open(toml).read().replace("@RUSTC_VERSION@", rustc).replace("@ACADRUST_SOURCE@", source_match)
open(os.path.join(plugin, "plugin.toml"), "w").write(text)
shutil.copy(so, os.path.join(plugin, "libcivil_plugin.so"))
import testenv; testenv.approve_plugin(plugin)
settings = {"projects_root": projects, "current_project": None}
open(os.path.join(plugin, "settings.json"), "w").write(json.dumps(settings))

env = dict(os.environ, HOME=S, XDG_CONFIG_HOME=S + "/cfg", CIVIL_NO_OPEN="1", APPIMAGE_EXTRACT_AND_RUN="1")
p = subprocess.Popen([app, "--serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                     stderr=open(S + "/err.txt", "w"), text=True, env=env, cwd=S)
print("ready:", p.stdout.readline().strip()[:100])

class Timeout(Exception):
    pass

def req(o, timeout=30):
    p.stdin.write(json.dumps(o) + "\n")
    p.stdin.flush()
    ready, _, _ = select.select([p.stdout], [], [], timeout)
    if not ready:
        raise Timeout(json.dumps(o)[:120])
    line = p.stdout.readline()
    if not line:
        raise RuntimeError("server closed the connection")
    return json.loads(line)

def run(c, timeout=30):
    r = req({"op": "run", "cmd": c}, timeout)
    print(f">> {c} | {json.dumps(r)[:240]}")
    return r

failures = []
def check(ok, what):
    print(("ok   " if ok else "FAIL ") + what)
    if not ok:
        failures.append(what)

# A fresh document is needed: serve starts on the Start tab.
req({"op": "new"})

# Plugin commands register a few seconds after ready.
loaded = False
for _ in range(30):
    r = run("RD_HELLO")
    if "Unknown command" not in json.dumps(r):
        loaded = True
        break
    time.sleep(0.5)
check(loaded, "plugin loaded")

r = run("RD_PROJECT Cad_Test")
check("error" not in r, f"the Cad_Test copy is followed ({json.dumps(r)[:120]})")

# A Cad_Test copy has no corridor: add one so the corridor buttons have a
# row for their dialogs to list. The alignment has one design profile. The
# corridor's assembly is a composer copy, as Save to project writes it:
# 3.5 m lanes at -2 % and 1.5 m shoulders at -4 %, mirrored.
composer = os.path.join(projects, "Cad_Test", "composer")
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
r = run("RD_CORRIDOR PROFILE=Design_CL ASSEMBLY=Road SURF=EG1 NAME=Button_Check 11th Avenue")
check("error" not in r, f"corridor for the corridor buttons ({json.dumps(r)[:120]})")
check(os.path.isdir(os.path.join(projects, "Cad_Test", "corridor")), "the corridor is stored in the copy")

# Each panel button's action, in panel order, as the host dispatches it. The
# bare command must leave its dialog open: waiting_input with the command as
# the blocker. The host cancels a running command when the next starts, so
# they run in one session.
buttons = [
    ("alignment Delete", "RD_ALIGNDELETE"),
    ("alignment Rename", "RD_ALIGNRENAME"),
    ("profile Delete", "RD_PROFILEDELETE"),
    ("profile Rename", "RD_PROFRENAME"),
    ("surface Delete", "RD_SURFDELETE"),
    ("surface Rename", "RD_SURFRENAME"),
    ("corridor Delete", "RD_CORRDELETE"),
    ("corridor Rename", "RD_CORRIDORRENAME"),
]
for what, action in buttons:
    r = run(action)
    check(r.get("status") == "waiting_input" and r.get("blocked_by") == "command",
          f"{what} opens its dialog ({action})")

# The host log must show no failed panel/record requests.
p.stdin.close()
p.terminate()
try:
    p.wait(timeout=20)
except subprocess.TimeoutExpired:
    p.kill()
err = open(S + "/err.txt").read()
for bad in ("RegisterPanel request failed", "UpdatePanel request failed", "GetTabId failed", "ReadRecord request failed"):
    check(bad not in err, f"no host error: {bad}")
if failures:
    print("\nFAILED:", *failures, sep="\n  ")
    sys.exit(1)
print("\nall checks passed")
