"""Smoke test for the RD_POINTCORRIDOR dialog work (#737), over OCS --serve.

Usage: python -I smoke_pointcorridor.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks on a real project with a real corridor (a flat
surface, an alignment, a design profile, an assembly and a corridor): refused
values write no points, the corridor's ETW_R and ETW_L points at their
elevations, codes in any case, FROM/TO, a corridor whose name has a real
`_`, what a project with no corridors says, and the bare dialog opening
(waiting_input).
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

# Plugin commands register a few seconds after ready.
loaded = False
for _ in range(30):
    r = run("RD_HELLO")
    if "Unknown command" not in json.dumps(r):
        loaded = True
        break
    time.sleep(0.5)
check(loaded, "plugin loaded")
new = req({"op": "new"})
print("new:", json.dumps(new)[:120])

root = os.path.join(S, "projects", "SmokePtCorr")
def points():
    return {q["number"]: q for q in json.load(open(os.path.join(root, "points.json")))["points"]}

def snapshot():
    return json.loads(json.dumps(points()))

# A 300 x 150 m surface at z 100, an alignment north along E 0 from N 0 to
# N 300, a design profile 1 m above it, an assembly and a corridor on them.
run("RD_PROJECT SmokePtCorr")
run("RD_POINTADD AT=-50,0;100,0;-50,300;100,300 N=1 Z=100 D=CORNER")
run("RD_SURFCREATE EG")
run("RD_ALIGNLAYOUT NAME=Main_Road AT=0,0;0,300")
grade = os.path.join(S, "grade.csv")
open(grade, "w").write("Station,Elevation\n0,101\n300,101\n")
run(f"RD_PROFIMPORT {grade} NAME=FG")
# The corridor's assembly is a composer copy, as Save to project writes it:
# 3.5 m lanes at -2 % and 1.5 m shoulders at -4 %, mirrored.
composer = os.path.join(root, "composer")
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
run("RD_CORRIDOR Main Road PROFILE=FG ASSEMBLY=Road SURF=EG NAME=Corr")
check(os.path.isfile(os.path.join(root, "corridor", "Corr.json")), "the corridor is stored")

# Refused values write no points.
before = snapshot()
for cmd, want in [
    ("RD_POINTCORRIDOR Corr CODES=NOPE", "no code nope"),
    ("RD_POINTCORRIDOR Nope", "no corridor 'nope'"),
    ("RD_POINTCORRIDOR Corr FROM=200 TO=100", "is past"),
    ("RD_POINTCORRIDOR Corr N=0", "needs a point number"),
]:
    r = run(cmd)
    check("error" in r and want in json.dumps(r).lower(), f"refused: {cmd}")
check(snapshot() == before, "refusals wrote no points")

# ETW_R: every 10 m from 0 to 300, 3.5 m right (east), 2% below the 101 m
# grade at the crown.
r = run("RD_POINTCORRIDOR Corr CODES=ETW_R D=EDGE N=100")
check(r.get("ok") is True, "the ETW_R points ran")
q = points()
made = [q[n] for n in range(100, 131) if n in q]
check(len(made) == 31, f"CODES=ETW_R made 31 points ({sorted(n for n in q if 100 <= n < 131)})")
check(all(m.get("desc") == "EDGE" for m in made), "every point has D=EDGE")
check(sorted(round(m["northing"], 3) for m in made) == [float(n) for n in range(0, 301, 10)],
      f"northings every 10 m from 0 to 300 ({sorted(round(m['northing'], 3) for m in made)[:5]}...)")
check(all(abs(m["easting"] - 3.5) < 1e-6 for m in made), f"eastings 3.5 ({sorted(set(round(m['easting'], 3) for m in made))})")
check(all(abs(m["elevation"] - 100.93) < 1e-6 for m in made), f"elevations 100.93 ({sorted(set(round(m['elevation'], 3) for m in made))})")

# Codes match in any case; with no D= the description is the code.
r = run("RD_POINTCORRIDOR Corr CODES=etw_r N=200")
q = points()
made = [q[n] for n in range(200, 231) if n in q]
check(len(made) == 31 and all(m.get("desc") == "ETW_R" for m in made), f"CODES=etw_r took ETW_R, desc ETW_R ({len(made)})")

# ETW_L within FROM 0+100 and TO 0+200: 11 sections, 3.5 m left (west).
r = run("RD_POINTCORRIDOR Corr CODES=ETW_L FROM=0+100 TO=0+200 N=300")
q = points()
made = [q[n] for n in range(300, 312) if n in q]
check(len(made) == 11, f"FROM/TO made 11 points ({len(made)})")
check(sorted(round(m["northing"], 3) for m in made) == [float(n) for n in range(100, 201, 10)],
      f"only stations 100 to 200 ({sorted(round(m['northing'], 3) for m in made)})")
check(all(abs(m["easting"] + 3.5) < 1e-6 for m in made), f"ETW_L is 3.5 m west ({sorted(set(round(m['easting'], 3) for m in made))})")

# A corridor with a real '_' in its name: RD_ALIGNRENAME keeps the `_` as
# typed, RD_CORRIDOR with no NAME keeps the alignment's name as it is, and
# RD_POINTCORRIDOR finds it by that exact name rather than only trying `_`
# as a space.
run("RD_ALIGNRENAME Main Road = Main_Road")
r = run("RD_CORRIDOR Main_Road PROFILE=FG ASSEMBLY=Road SURF=EG")
check(os.path.isfile(os.path.join(root, "corridor", "Main_Road.json")), f"the '_' corridor is stored ({json.dumps(r)[:120]})")
r = run("RD_POINTCORRIDOR Main_Road CODES=ETW_R N=400")
q = points()
made = [q[n] for n in range(400, 431) if n in q]
check(len(made) == 31, f"RD_POINTCORRIDOR Main_Road made 31 points ({len(made)})")
check(all(abs(m["easting"] - 3.5) < 1e-6 for m in made), f"the '_' corridor's points are 3.5 m right ({sorted(set(round(m['easting'], 3) for m in made))})")

# No corridors: bare says so, with no dialog.
run("RD_PROJECT SmokePtCorrEmpty")
run("RD_POINTADD AT=5,5 Z=1 D=SMOKE")
r = run("RD_POINTCORRIDOR")
check("error" in r and "has no corridors" in json.dumps(r).lower(), "no-corridor project says so")
check(r.get("status") != "waiting_input", "no-corridor project does not open a dialog")

# Bare in a project with a corridor: the dialog opens (serve can't answer
# it, so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokePtCorr")
r = run("RD_POINTCORRIDOR")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
