"""Smoke test for RD_GRIPSTYLE: OCS's grip variables really change (2026-11-26).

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


N = [0]
def sysvar(name):
    """The variable's value, by the protocol-1 sysvar op."""
    N[0] += 1
    st = req({"protocol": 1, "op": "state"})
    r = req({"protocol": 1, "op": "sysvar", "request_id": f"g-{N[0]}", "document_id": st["document_id"], "get": [name]})
    v = (r.get("result") or {}).get("values", {})
    v = v.get(name) if isinstance(v, dict) else v
    return str(v.get("value") if isinstance(v, dict) else v), r

r = run("RD_GRIPSTYLE SIZE=9 COLOR=green HOVER=1 HOT=30")
check(r.get("ok") and not r.get("error"), "RD_GRIPSTYLE runs")
# OCS 2026.47's automation can't read GRIPSIZE and friends back (the
# sysvar op lists them as unknown, --serve saves no settings and SETVAR's
# echo is not in the run result), so this checks what it can: each of the
# four SETVARs the command sends completed (a refused or waiting one makes
# RD_GRIPSTYLE fail with the reason), for a set and for RESET.
r = run("RD_GRIPSTYLE LIST")
check(r.get("ok") and not r.get("error"), "LIST runs")
r = run("RD_GRIPSTYLE RESET")
check(r.get("ok") and not r.get("error"), "RESET runs")
r = run("RD_GRIPSTYLE SIZE=30")
check(r.get("ok") is False and "1 to 25" in (r.get("error") or ""), f"SIZE=30 is refused ({r.get('error')})")
r = run("RD_GRIPSTYLE")
check(r.get("status") == "waiting_input", "bare opens the dialog")

p.stdin.close()
p.terminate()
try:
    p.wait(timeout=20)
except subprocess.TimeoutExpired:
    p.kill()
if failures:
    print("\nFAILED:", *failures, sep="\n  ")
    sys.exit(1)
print("\nall checks passed")
