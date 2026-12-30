"""Smoke test for #724 (the RD_STAKEOUT dialog), over OCS --serve.

Usage: python -I smoke_stakeout.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_STAKEOUT with no alignments
says so; with alignments it waits on its dialog. The lines the dialog
dispatches write the stakeout CSV for all points, a group, a range and with
a profile; refused values (unknown group, a profile on another alignment,
a range with no points) write none. (The dialog's own submit isn't
reachable over --serve; it is unit-tested.)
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


root = os.path.join(S, "projects", "SmokeStake")
csv = os.path.join(root, "reports", "Main St_Stakeout.csv")
def text(r):
    return json.dumps(r)
def rows():
    """(point numbers beside, point numbers off, header) of the CSV."""
    t = open(csv).read()
    main, _, off = t.partition("\nOff the alignment\n")
    lines = main.strip().splitlines()
    return ([int(l.split(",")[0]) for l in lines[1:]], [int(l.split(",")[0]) for l in off.strip().splitlines()[1:]], lines[0])
def clear():
    if os.path.exists(csv):
        os.remove(csv)

run("RD_PROJECT SmokeStake")
r = run("RD_STAKEOUT")
check("error" in r and "no alignments" in text(r) and "Draw by PIs" in text(r) and "From Objects" in text(r) and "RD_" not in text(r), "bare, no alignments: says so")
check(r.get("status") != "waiting_input", "bare, no alignments: no dialog")

r = run("RD_ALIGNLAYOUT NAME=Main_St AT=0,0;400,0")
check("error" not in r and os.path.isfile(os.path.join(root, "align", "Main St.json")), "alignment 'Main St' made")
r = run("RD_ALIGNLAYOUT NAME=Ramp AT=0,50;0,400")
check("error" not in r, "alignment 'Ramp' made")
pts = os.path.join(S, "pts.csv")
open(pts, "w").write("1,5,50,10,EP\n2,-5,100,11,EP\n3,3,150,12,CL\n4,0,200,13,CL\n9,1000,1000,14,TREE\n")
r = run(f"RD_POINTIMPORT {pts}")
check("error" not in r, "5 points imported")
r = run("RD_POINTGROUP Old Ground NUMBERS=1,2")
check("error" not in r, "group 'Old Ground' made")
# Profiles: one on Main St (with a space), one on Ramp.
for align, name, pvis in [("Main St", "Top Kerb", [(0, 20), (400, 24)]), ("Ramp", "EG", [(0, 5), (350, 6)])]:
    d = os.path.join(root, "profile", align)
    os.makedirs(d, exist_ok=True)
    prof = {"name": name, "alignment": align, "source": {"type": "Layout"}, "pvis": [{"station": s, "elevation": z} for s, z in pvis]}
    open(os.path.join(d, name + ".json"), "w").write(json.dumps(prof))

r = run("RD_STAKEOUT")
check("error" not in r and r.get("status") == "waiting_input", "bare with alignments: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

# The dialog's lines.
r = run("RD_STAKEOUT Main St")
on, off, head = rows()
check("error" not in r and on == [1, 2, 3, 4] and off == [9] and "Cut/Fill" not in head, f"all points: {on}, off {off}")
clear()
r = run("RD_STAKEOUT Main St GROUP=Old_Ground")
on, off, _ = rows()
check("error" not in r and (on, off) == ([1, 2], []), f"group Old Ground: {on}")
clear()
r = run("RD_STAKEOUT Main St POINTS=2-4,9")
on, off, _ = rows()
check("error" not in r and (on, off) == ([2, 3, 4], [9]), f"range 2-4,9: {on}, off {off}")
clear()
r = run("RD_STAKEOUT Main St POINTS=1-3 PROFILE=Top_Kerb")
on, _, head = rows()
first = open(csv).read().splitlines()[1].split(",")
# Point 1 at station 50: profile 20 + 50 * 0.01 = 20.5, point 10, so fill 10.5.
check("error" not in r and on == [1, 2, 3] and head.endswith("Profile Elevation,Cut/Fill (+ fill)") and first[-2:] == ["20.500", "10.500"],
      f"profile Top Kerb: cut/fill {first[-2:]}")
clear()

# Refused values write no CSV.
for line, want in [
    ("RD_STAKEOUT Main St GROUP=Nope", "No point group named 'Nope'"),
    ("RD_STAKEOUT Main St PROFILE=EG", "No profile named 'EG' on 'Main St'"),
    ("RD_STAKEOUT Main St POINTS=5-8", "No points to stake out"),
    ("RD_STAKEOUT Main St POINTS=abc", "not a point number"),
]:
    r = run(line)
    check("error" in r and want in text(r) and not os.path.exists(csv), f"refused, no CSV: {line}")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
