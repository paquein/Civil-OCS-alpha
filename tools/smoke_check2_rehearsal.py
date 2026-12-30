"""Check 2 rehearsal, OCS half (docs/check2-rehearsal.md), over OCS --serve.

Usage: python -I smoke_check2_rehearsal.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml> <composer folder>

<composer folder> is the `composer/` folder the composer's Save to project
wrote in a driven run (tools/drive/composer-check2-build.txt builds
"Rehearsal": a lane and a second lane out from its edge, each mirrored, and a
curb on the outer lane's edge, mirrored). It is copied into a new project with
a straight alignment and a flat grade, then RD_ASSEMBLYINSERT and RD_CORRIDOR
run on it, as the user will.
"""
import json, os, re, shutil, subprocess, sys, time

app, S, so, toml, composer = [os.path.abspath(a) for a in sys.argv[1:6]]

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from testenv import use_test_display
use_test_display()  # the test display, never the user's screen

plugin = os.path.join(S, "cfg/OpenCADStudio/plugins/io.github.paquein.civil")
shutil.rmtree(S, ignore_errors=True)
os.makedirs(plugin)

rustc = subprocess.check_output(["rustc", "--version"], text=True).strip()
lock = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "Cargo.lock")).read()
source = re.search(r'^name = "acadrust"\nversion = "[^"]*"\nsource = "([^"]*)"', lock, re.M).group(1)
text = open(toml).read().replace("@RUSTC_VERSION@", rustc).replace("@ACADRUST_SOURCE@", source)
open(os.path.join(plugin, "plugin.toml"), "w").write(text)
shutil.copy(so, os.path.join(plugin, "libcivil_plugin.so"))
import testenv; testenv.approve_plugin(plugin)
open(os.path.join(plugin, "settings.json"), "w").write(
    json.dumps({"projects_root": os.path.join(S, "projects"), "current_project": None}))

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
    print(f">> {c} | {json.dumps(r)[:300]}")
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

run("RD_PROJECT Check2")
root = os.path.join(S, "projects", "Check2")
shutil.copytree(composer, os.path.join(root, "composer"), dirs_exist_ok=True)
run("RD_ALIGNLAYOUT NAME=Main_Road AT=0,0;300,0")
grade = os.path.join(S, "grade.csv")
open(grade, "w").write("Station,Elevation\n0,101\n300,101\n")
run(f"RD_PROFIMPORT {grade} NAME=FG")


def reach(layer):
    """Lowest and highest northing/easting offset (y: the alignment runs along x)."""
    lo = hi = None
    n = 0
    for e in req({"op": "query", "layer": layer, "detail": "full", "limit": 5000}).get("entities", []):
        bb = e["bounds"]
        lo = bb["min"][1] if lo is None else min(lo, bb["min"][1])
        hi = bb["max"][1] if hi is None else max(hi, bb["max"][1])
        n += 1
    return lo, hi, n


# Insert Assembly at the origin: both halves, lane widths 3.5 + 3.5 and a curb.
r = run("RD_ASSEMBLYINSERT Rehearsal AT=0,0")
check("error" not in json.dumps(r).lower(), "RD_ASSEMBLYINSERT ran")
# The section's offset runs along easting (x), elevation along northing (y).
ents = req({"op": "query", "layer": "C-ASSEMBLY", "detail": "full", "limit": 5000}).get("entities", [])
xs = [v for e in ents for v in (e["bounds"]["min"][0], e["bounds"]["max"][0])]
print("section x range", min(xs) if xs else None, max(xs) if xs else None, len(ents), "entities")
check(len(ents) >= 6, f"the inserted section has its links ({len(ents)} entities)")
check(xs and abs(min(xs) + max(xs)) < 0.01, "the inserted section is symmetric about the origin")
check(xs and 7.0 <= max(xs) <= 7.4, f"half width is two lanes and a curb ({max(xs) if xs else None})")

# Corridor on the project copy.
r = run("RD_CORRIDOR Main Road PROFILE=FG ASSEMBLY=Rehearsal NAME=Corr")
check("error" not in json.dumps(r).lower(), "RD_CORRIDOR ran")
cor = os.path.join(root, "corridor", "Corr.json")
check(os.path.exists(cor) and json.load(open(cor)).get("assembly") == "Rehearsal", "the corridor stores the assembly")
lo, hi, n = reach("C-CORR-FEAT")
print("corridor reach", lo, hi, n)
check(n > 0, "feature lines are drawn")
check(lo is not None and abs(lo + hi) < 0.01, f"the corridor is symmetric ({lo}, {hi})")
check(hi is not None and 7.0 <= hi <= 7.4, f"corridor half width two lanes and a curb ({hi})")

p.stdin.close()
p.terminate()
try:
    p.wait(timeout=20)
except subprocess.TimeoutExpired:
    p.kill()
err = open(S + "/err.txt").read()
for bad in ("request failed", "panicked"):
    check(bad not in err, f"no host error: {bad}")
if failures:
    print("\nFAILED:", *failures, sep="\n  ")
    sys.exit(1)
print("\nall checks passed")
