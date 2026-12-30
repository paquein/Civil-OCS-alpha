"""Smoke test for W20 (RD_RAILCANT), over OCS --serve.

Usage: python -I smoke_railcant.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_RAILCANT with no alignments
says so; with one it waits on its dialog. The typed form stores the settings
in rail/<alignment>.json, writes reports/<alignment>_Cant.csv with the hand
figures (G 1500 mm, 120 km/h, R 1000 m: E 169.95 mm, cant 69.95 mm), refuses
bad options, keeps the project defaults on DEFAULTS=on, and `<alignment> -`
removes it. (The dialog's own submit isn't reachable over --serve; it is
unit-tested.)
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



root = os.path.join(S, "projects", "SmokeRail")
def text(r):
    return json.dumps(r)
csv = os.path.join(root, "reports", "Rail_Cant.csv")
rail = os.path.join(root, "rail", "Rail.json")

run("RD_PROJECT SmokeRail")
r = run("RD_RAILCANT")
check("error" in r and "no alignments" in text(r).lower(), "bare, no alignments: says so")
check(r.get("status") != "waiting_input", "bare, no alignments: no dialog")

r = run("RD_ALIGNLAYOUT NAME=Rail R=1000 AT=0,0;500,0;1000,300")
check("error" not in r and os.path.isfile(os.path.join(root, "align", "Rail.json")), "alignment 'Rail' made")

r = run("RD_RAILCANT")
check("error" not in r and r.get("status") == "waiting_input", "bare with an alignment: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

for bad, why in [("SPEED=0", "design speed"), ("GAUGE=-3", "gauge"), ("STEP=0", "spacing"), ("COLOR=red", "Unknown option"), ("DEFAULTS=maybe", "on or off")]:
    r = run(f"RD_RAILCANT Rail {bad}")
    check("error" in r and why in text(r) and not os.path.exists(csv), f"{bad} refused, nothing written")

r = run("RD_RAILCANT Rail SPEED=120 GAUGE=1500 MAXCANT=160 STEP=50")
check("error" not in r and os.path.isfile(csv) and os.path.isfile(rail), "typed form: report and settings written")
body = open(csv).read()
check(",Left,1000.000,169.95,69.95,100.00," in body, "report: curve 1, left, R 1000, E 169.95")
check(",69.95,100.00," in body, "report: cant 69.95 mm, deficiency 100.00 mm")
check("Station,Cant,Deficiency,Curve" in body, "report: has the per-station table")
saved = json.load(open(rail))
check(saved.get("designSpeedKmh") == 120 and saved.get("gaugeMm") == 1500, f"settings stored ({saved})")

# A second run starts from the stored settings.
run("RD_RAILCANT Rail STEP=100")
check(json.load(open(rail)).get("designSpeedKmh") == 120, "stored settings are the base of the next run")

# DEFAULTS=on keeps the project defaults.
run("RD_RAILCANT Rail GAUGE=1600 DEFAULTS=on")
crit = json.load(open(os.path.join(root, "criteria.json")))
check(crit.get("rail", {}).get("gaugeMm") == 1600, f"criteria.json holds the defaults ({crit})")

# Remove.
r = run("RD_RAILCANT Rail -")
check("error" not in r and not os.path.exists(rail) and not os.path.exists(csv), "removed: settings and report gone")
r = run("RD_RAILCANT Rail -")
check("error" in r and "no rail cant" in text(r), "removing again says there is none")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
