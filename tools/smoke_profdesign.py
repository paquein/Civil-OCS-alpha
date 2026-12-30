"""Smoke test for #763 (the RD_PROFILEDESIGN dialog), over OCS --serve.

Usage: python -I smoke_profdesign.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_PROFILEDESIGN with no
alignments says so; with alignments it waits on its dialog. The lines the
dialog dispatches design real profiles (catch basins by number, by group
with a back of walk, rolled curb and walk width); refused values write
nothing. (The dialog's own submit isn't reachable over --serve; it is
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


root = os.path.join(S, "projects", "SmokeDesign")
def text(r):
    return json.dumps(r)
def prof(align, name):
    f = os.path.join(root, "profile", align, name + ".json")
    return json.load(open(f)) if os.path.isfile(f) else None
def state():
    out = []
    for d in ("profile", "reports"):
        for base, _, files in os.walk(os.path.join(root, d)):
            for f in sorted(files):
                path = os.path.join(base, f)
                out.append((path, os.path.getmtime(path), open(path).read()))
    return sorted(out)
def write_prof(align, name, source, pvis):
    d = os.path.join(root, "profile", align)
    os.makedirs(d, exist_ok=True)
    pr = {"name": name, "alignment": align, "source": source, "pvis": [{"station": s, "elevation": z} for s, z in pvis]}
    open(os.path.join(d, name + ".json"), "w").write(json.dumps(pr))

run("RD_PROJECT SmokeDesign")
r = run("RD_PROFILEDESIGN")
check("error" in r and "has no alignments" in text(r) and r.get("status") != "waiting_input", "bare, no alignments: says so, no dialog")

run("RD_ALIGNLAYOUT NAME=Main AT=0,0;400,0")
run("RD_ALIGNLAYOUT NAME=Cross_A AT=150,-100;150,100")
pts = os.path.join(S, "pts.csv")
open(pts, "w").write("1,4,120,100.20,CB\n2,4,300,100.60,CB\n3,4,200,,CB\n")
check("error" not in run(f"RD_POINTIMPORT {pts}"), "points imported")
check("error" not in run("RD_POINTGROUP Catch Basins NUMBERS=1,2"), "group 'Catch Basins' made")
surface = {"type": "Surface", "surface": "S", "offset": 0.0}
ground = [(s, 100.0 + 0.004 * s + 0.4 * ((s // 20) % 3 - 1) * 0.1) for s in range(0, 401, 20)]
write_prof("Main", "EG", surface, ground)
write_prof("Main", "Back Walk", {"type": "Layout"}, [(0, 101.5), (400, 103.5)])
write_prof("Cross A", "Cross EG", surface, [(0, 99.0), (200, 101.0)])

r = run("RD_PROFILEDESIGN")
check("error" not in r and r.get("status") == "waiting_input", "bare with alignments: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

r = run("RD_PROFILEDESIGN Main NAME=Design CB=1-2")
d = prof("Main", "Design")
check("error" not in r and d and d.get("desc", "").startswith("Profile Designer from EG") and len(d["pvis"]) >= 2,
      f"designed 'Design' from EG with CB=1-2: {d and len(d['pvis'])} PVIs")
check(os.path.isfile(os.path.join(root, "reports", "Main_Design_design.txt")), "review written")
r = run("RD_PROFILEDESIGN Main EG=EG NAME=Design_2 CBGROUP=Catch_Basins BOW=Back_Walk CURB=ROLLED WALK=2")
d = prof("Main", "Design 2")
check("error" not in r and d and d.get("desc", "").startswith("Profile Designer"), f"designed 'Design 2' with group, BOW, rolled, walk 2: {text(r)[:160]}")

for line, want in [
    ("RD_PROFILEDESIGN Main NAME=Design_3 CB=50-60", "No catch basin points"),
    ("RD_PROFILEDESIGN Main NAME=Design_3 CBGROUP=Nope", "Nope"),
    ("RD_PROFILEDESIGN Main EG=Cross_EG NAME=Design_3", "No profile named 'Cross_EG' on 'Main'"),
    ("RD_PROFILEDESIGN Main NAME=Design_3 WALK=2", "go with BOW="),
    ("RD_PROFILEDESIGN Main NAME=EG", "name of its own"),
    ("RD_PROFILEDESIGN Main NAME=Back_Walk", "didn't make"),
]:
    before = state()
    r = run(line)
    check("error" in r and want in text(r) and state() == before, f"refused, nothing written: {line}")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
