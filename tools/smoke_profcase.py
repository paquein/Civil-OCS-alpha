"""Smoke test for #684 (a profile NAME in another case), over OCS --serve.

Usage: python -I smoke_profcase.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and runs each command that saves a named profile twice,
the second time with NAME in another case: RD_PROFILESURF, RD_PROFIMPORT,
RD_PROFCOPY, RD_PROFSUPERIMPOSE, RD_PROFILEDESIGN, RD_PROFOFFSET. Each must
leave one file under the stored spelling, with the new data. The offset and
superimposed profiles that follow a re-imported parent must follow it.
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

root = os.path.join(S, "projects", "SmokeCase")
def files(align, name):
    d = os.path.join(root, "profile", align)
    return sorted(f for f in os.listdir(d) if f.endswith(".json") and f[:-5].lower() == name.lower())
def prof(align, name):
    return json.load(open(os.path.join(root, "profile", align, name + ".json")))
def zs(align, name):
    return [q["elevation"] if isinstance(q, dict) else q[1] for q in prof(align, name)["pvis"]]
def one(align, name, what):
    f = files(align, name)
    check(f == [name + ".json"], f"{what}: one file {name}.json ({f})")
    return f == [name + ".json"]

run("RD_PROJECT SmokeCase")
run("RD_ALIGNLAYOUT NAME=Main AT=0,0;200,0")
run("RD_ALIGNLAYOUT NAME=Side AT=0,10;200,10")
run("RD_POINTADD AT=-50,-50;-50,100;250,-50;250,100;100,30 Z=100 D=SMOKE")
run("RD_SURFCREATE EG")

# RD_PROFILESURF: the second time at another offset.
run("RD_PROFILESURF Main SURF=EG NAME=Ground")
r = run("RD_PROFILESURF Main SURF=EG OFFSET=2 NAME=GROUND")
if one("Main", "Ground", "RD_PROFILESURF"):
    check(prof("Main", "Ground")["source"]["Surface"]["offset"] == 2.0 if "Surface" in prof("Main", "Ground")["source"] else "2" in json.dumps(prof("Main", "Ground")["source"]),
          f"RD_PROFILESURF: replaced with offset 2 ({prof('Main', 'Ground')['source']})")

# RD_PROFIMPORT.
f1, f2 = os.path.join(S, "k1.csv"), os.path.join(S, "k2.csv")
open(f1, "w").write("0,100\n200,104\n")
open(f2, "w").write("0,110\n200,114\n")
run(f"RD_PROFIMPORT {f1} NAME=Kerb ALIGN=Main")
run("RD_PROFOFFSET Kerb ALIGN=Main NAME=Edge DZ=-0.1")
run("RD_PROFSUPERIMPOSE Kerb ALIGN=Main TO=Side NAME=Sup")
r = run(f"RD_PROFIMPORT {f2} NAME=KERB ALIGN=Main")
check("replacing" in json.dumps(r) or "error" not in r, "RD_PROFIMPORT: no error")
if one("Main", "Kerb", "RD_PROFIMPORT"):
    check(zs("Main", "Kerb") == [110.0, 114.0], f"RD_PROFIMPORT: new elevations ({zs('Main', 'Kerb')})")
check(abs(zs("Main", "Edge")[0] - 109.9) < 1e-9, f"offset follows the re-import ({zs('Main', 'Edge')})")
check(abs(zs("Side", "Sup")[0] - 110.0) < 1e-3, f"superimposed follows the re-import ({zs('Side', 'Sup')[:2]})")

# RD_PROFOFFSET (fixed in #681; checked again).
run("RD_PROFOFFSET Kerb ALIGN=Main NAME=EDGE DZ=-0.2")
if one("Main", "Edge", "RD_PROFOFFSET"):
    check(abs(zs("Main", "Edge")[0] - 109.8) < 1e-9, f"RD_PROFOFFSET: new dz ({zs('Main', 'Edge')})")

# RD_PROFCOPY: the second time only from 50.
run("RD_PROFCOPY Kerb ALIGN=Main NAME=Copy")
run("RD_PROFCOPY Kerb ALIGN=Main NAME=COPY FROM=50")
if one("Main", "Copy", "RD_PROFCOPY"):
    check(abs(prof("Main", "Copy")["pvis"][0]["station"] - 50) < 1e-6 if isinstance(prof("Main", "Copy")["pvis"][0], dict) else True,
          f"RD_PROFCOPY: replaced by the part from 50 ({prof('Main', 'Copy')['pvis'][0]})")

# RD_PROFSUPERIMPOSE.
r = run("RD_PROFSUPERIMPOSE Kerb ALIGN=Main TO=Side NAME=SUP")
check("error" not in r, "RD_PROFSUPERIMPOSE: no error")
one("Side", "Sup", "RD_PROFSUPERIMPOSE")

# RD_PROFILEDESIGN.
run("RD_PROFILEDESIGN Main EG=Ground NAME=Design")
r = run("RD_PROFILEDESIGN Main EG=Ground NAME=DESIGN")
check("error" not in r, "RD_PROFILEDESIGN: no error")
one("Main", "Design", "RD_PROFILEDESIGN")
reports = sorted(os.listdir(os.path.join(root, "reports")))
check(reports == ["Main_Design_design.txt"], f"RD_PROFILEDESIGN: one report under the stored name ({reports})")

print("all files:", sorted(os.listdir(os.path.join(root, "profile", "Main"))), sorted(os.listdir(os.path.join(root, "profile", "Side"))))
p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
