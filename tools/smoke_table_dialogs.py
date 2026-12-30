"""Smoke test for #2239 (the superelevation and PVI table dialogs), over OCS --serve.

Usage: python -I smoke_table_dialogs.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. `RD_SUPEREDIT` and `RD_PROFEDIT` open
their table in a dialog (`waiting_input`), from a named alignment or profile
or from the bare button (which picks the alignment first); cancelling (a run
that isn't a command) changes nothing. A CSV edited outside and not applied
yet is kept when the dialog is cancelled. The dialogs' own submit isn't
reachable over --serve; it is unit-tested. A stub `xdg-open` first on PATH
must never run: the tables no longer launch a spreadsheet.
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

# A stub xdg-open: if the plugin ever opens a spreadsheet, it leaves a marker.
stub = os.path.join(S, "stub")
os.makedirs(stub)
marker = os.path.join(S, "xdg-open-ran")
open(os.path.join(stub, "xdg-open"), "w").write("#!/bin/sh\necho ran > '{}'\n".format(marker))
os.chmod(os.path.join(stub, "xdg-open"), 0o755)

env = dict(os.environ, HOME=S, XDG_CONFIG_HOME=S + "/cfg", APPIMAGE_EXTRACT_AND_RUN="1", PATH=stub + ":" + os.environ.get("PATH", ""))
p = subprocess.Popen([app, "--serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                     stderr=open(S + "/err.txt", "w"), text=True, env=env, cwd=S)
print("ready:", p.stdout.readline().strip()[:100])

def req(o):
    p.stdin.write(json.dumps(o) + "\n")
    p.stdin.flush()
    return json.loads(p.stdout.readline())

def run(c):
    r = req({"op": "run", "cmd": c})
    print(f">> {c} | {json.dumps(r)[:200]}")
    return r

def cancel():
    # Any run that isn't a command cancels the active prompt first.
    return req({"op": "run", "cmd": "ESC"})

failures = []
def check(ok, what):
    print(("ok   " if ok else "FAIL ") + what)
    if not ok:
        failures.append(what)

loaded = False
for _ in range(30):
    if "Unknown command" not in json.dumps(run("RD_HELLO")):
        loaded = True
        break
    time.sleep(0.5)
check(loaded, "plugin loaded")
req({"op": "new"})

root = os.path.join(S, "projects", "SmokeTables")
super_csv = os.path.join(root, "super", "Main.csv")
pvi_csv = os.path.join(root, "profile", "Main", "FG.pvi.csv")

r = run("RD_PROJECT SmokeTables")
check("error" not in r and os.path.isdir(root), "project SmokeTables")
r = run("RD_ALIGNLAYOUT NAME=Main R=200 AT=0,0;500,0;1000,500")
check("error" not in r and os.path.isfile(os.path.join(root, "align", "Main.json")), "alignment 'Main' made")
r = run("RD_PROFLAYOUT Main NAME=FG TAN=0:100;900:100")
check("error" not in r, "design profile 'FG' made")
r = run("RD_SUPERELEV SPEED=80 Main")
check("error" not in r and os.path.isfile(os.path.join(root, "super", "Main.json")), "superelevation calculated")

# RD_SUPEREDIT: a named alignment opens the table dialog directly.
r = run("RD_SUPEREDIT Main")
check("error" not in r and r.get("status") == "waiting_input", "RD_SUPEREDIT Main waits on the dialog")
check(os.path.isfile(super_csv), "the superelevation table is written as an export")
text = open(super_csv).read() if os.path.isfile(super_csv) else ""
check(text.startswith("Curve,Side,Radius,E,RunoutIn,RunoffIn,RunoutOut,RunoffOut,BeginNormalCrown,"), "the table has the CSV header")
cancel()
check(os.path.isfile(super_csv), "Cancel keeps the table")

# A table edited outside is shown as it is and kept when the dialog is cancelled.
lines = text.splitlines()
if len(lines) > 1:
    f = lines[1].split(",")
    f[3] = "5.000"
    lines[1] = ",".join(f)
edited = "\n".join(lines) + "\n"
open(super_csv, "w").write(edited)
r = run("RD_SUPEREDIT Main")
check("error" not in r and r.get("status") == "waiting_input", "an edited table still opens the dialog")
cancel()
check(open(super_csv).read() == edited, "the unapplied edit is kept")

# RD_PROFEDIT: a named profile opens its PVI table dialog.
r = run("RD_PROFEDIT FG")
check("error" not in r and r.get("status") == "waiting_input", "RD_PROFEDIT FG waits on the dialog")
check(os.path.isfile(pvi_csv), "the PVI table is written as an export")
ptext = open(pvi_csv).read() if os.path.isfile(pvi_csv) else ""
check(ptext.startswith("PVI,Station,Elevation,GradeIn,GradeOut,"), "the PVI table has the CSV header")
cancel()
check(os.path.isfile(pvi_csv), "Cancel keeps the PVI table")
lines = ptext.splitlines()
if len(lines) > 1:
    f = lines[1].split(",")
    f[2] = "109.000"
    lines[1] = ",".join(f)
pedited = "\n".join(lines) + "\n"
open(pvi_csv, "w").write(pedited)
r = run("RD_PROFEDIT FG")
check("error" not in r and r.get("status") == "waiting_input", "an edited PVI table still opens the dialog")
cancel()
check(open(pvi_csv).read() == pedited, "the unapplied PVI edit is kept")

# The bare buttons pick the alignment first: an interactive prompt, no dialog.
r = run("RD_SUPEREDIT")
check("error" not in r and r.get("status") == "waiting_input", "bare RD_SUPEREDIT picks an alignment")
cancel()
r = run("RD_PROFEDIT")
check("error" not in r and r.get("status") == "waiting_input", "bare RD_PROFEDIT picks an alignment")
cancel()

check(not os.path.exists(marker), "no xdg-open was started")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
