"""Smoke test for #716 (the RD_ALIGNREPORT dialog), over OCS --serve.

Usage: python -I smoke_alignreport.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_ALIGNREPORT with no
alignments says so; with alignments it waits on its dialog. The lines the
dialog dispatches write the four CSVs for one alignment and for all (*),
with STEP applied; a bad STEP is refused and writes no CSV. (The dialog's
own submit isn't reachable over --serve; it is unit-tested.)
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

loaded = False
for _ in range(30):
    if "Unknown command" not in json.dumps(run("RD_HELLO")):
        loaded = True
        break
    time.sleep(0.5)
check(loaded, "plugin loaded")
req({"op": "new"})


root = os.path.join(S, "projects", "SmokeRep")
reports = os.path.join(root, "reports")
def text(r):
    return json.dumps(r)
def files():
    return sorted(os.listdir(reports)) if os.path.isdir(reports) else []
def stations(name):
    rows = open(os.path.join(reports, name + "_Stations.csv")).read().strip().splitlines()
    return len(rows) - 1

run("RD_PROJECT SmokeRep")
r = run("RD_ALIGNREPORT")
check("error" in r and "no alignments" in text(r), "bare, no alignments: says so")
check(r.get("status") != "waiting_input", "bare, no alignments: no dialog")
# Refusals name ribbon buttons, never RD_ commands (batch 13).
check("Draw by PIs" in text(r) and "From Objects" in text(r) and "RD_" not in text(r), "bare, no alignments: names the two ribbon buttons")

r = run("RD_ALIGNLAYOUT NAME=Main_St R=100 AT=0,0;200,0;300,150")
check("error" not in r and os.path.isfile(os.path.join(root, "align", "Main St.json")), "alignment 'Main St' made")
r = run("RD_ALIGNLAYOUT NAME=Ramp AT=0,50;400,50")
check("error" not in r and os.path.isfile(os.path.join(root, "align", "Ramp.json")), "alignment 'Ramp' made")

r = run("RD_ALIGNREPORT")
check("error" not in r and r.get("status") == "waiting_input", "bare with alignments: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

# Refused STEP values, as the dialog's line carries them: nothing written.
for bad in ["STEP=", "STEP=abc", "STEP=0", "STEP=-5"]:
    r = run(f"RD_ALIGNREPORT Main St {bad}")
    check("error" in r and "needs a positive number" in text(r) and files() == [], f"{bad} refused, no CSV")

# One alignment: the dialog's line.
r = run("RD_ALIGNREPORT Main St STEP=20")
# Each report is written as a CSV and as an HTML page.
KINDS = ["Elements", "PI", "StationCurve", "Stations"]
want = sorted(f"Main St_{k}.{e}" for k in KINDS for e in ("csv", "html"))
check("error" not in r and files() == want, f"Main St: four reports, CSV and HTML ({files()})")
n20 = stations("Main St")
r = run("RD_ALIGNREPORT Main St STEP=5")
n5 = stations("Main St")
check("error" not in r and n5 > n20 > 0, f"STEP=5 gives more stations ({n5} > {n20})")

# All alignments.
r = run("RD_ALIGNREPORT * STEP=20")
check("error" not in r and all(f in files() for f in ["Ramp_Elements.csv", "Ramp_PI.csv", "Ramp_StationCurve.csv", "Ramp_Stations.csv"]) and len(files()) == 16,
      f"*: both alignments' reports ({files()})")
check(stations("Main St") == n20, "*: Main St back at STEP 20")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
