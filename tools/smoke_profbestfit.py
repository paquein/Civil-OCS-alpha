"""Smoke test for RD_PROFBESTFIT (WP3 best-fit profile), over OCS --serve.

Usage: python -I smoke_profbestfit.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml> [<Cad_Test source>]

Copies Cad_Test (read only: the user's project is never touched) into an
isolated OCS config in the temp dir, starts OCS --serve on the test display
and fits profiles on the copy: a surface profile with the default TOL, a
second one with a curve length L chosen from the fitted PVIs so it fits, and
the refusals (a taken name, an unknown profile, an unknown alignment, a bad
TOL) changing nothing. The source profile must come out byte-identical.
"""
import json, os, re, shutil, subprocess, sys, time

app, S, so, toml = sys.argv[1:5]
source = sys.argv[5] if len(sys.argv) > 5 else os.path.expanduser("~/CivilProjects/Cad_Test")

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from testenv import use_test_display
use_test_display()  # the test display, never the user's screen

plugin = os.path.join(S, "cfg/OpenCADStudio/plugins/io.github.paquein.civil")
shutil.rmtree(S, ignore_errors=True)
os.makedirs(plugin)

# As tools/install.sh renders plugin.toml.
rustc = subprocess.check_output(["rustc", "--version"], text=True).strip()
lock = open(os.path.join(os.path.dirname(__file__), "..", "Cargo.lock")).read()
acadrust = re.search(r'^name = "acadrust"\nversion = "[^"]*"\nsource = "([^"]*)"', lock, re.M).group(1)
text = open(toml).read().replace("@RUSTC_VERSION@", rustc).replace("@ACADRUST_SOURCE@", acadrust)
open(os.path.join(plugin, "plugin.toml"), "w").write(text)
shutil.copy(so, os.path.join(plugin, "libcivil_plugin.so"))
import testenv; testenv.approve_plugin(plugin)
settings = {"projects_root": os.path.join(S, "projects"), "current_project": None}
open(os.path.join(plugin, "settings.json"), "w").write(json.dumps(settings))

# The copy the smoke works on; the source stays read only.
projects = os.path.join(S, "projects")
os.makedirs(projects)
shutil.copytree(source, os.path.join(projects, "Cad_Test"))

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
req({"op": "new"})
check("error" not in run("RD_PROJECT Cad_Test"), "the Cad_Test copy opens")

root = os.path.join(projects, "Cad_Test")
def profile_dir(align):
    return os.path.join(root, "profile", align)

def profile(align, name):
    path = os.path.join(profile_dir(align), name + ".json")
    return json.load(open(path)) if os.path.isfile(path) else None

# aqq's surface profile fg1 has 55 sampled points: plenty to fit.
src_path = os.path.join(profile_dir("aqq"), "fg1.json")
before = open(src_path, "rb").read()
src = json.loads(before)
check(len(src.get("pvis", [])) >= 2, f"the source profile has points ({len(src.get('pvis', []))})")

r = run("RD_PROFBESTFIT aqq FROM=fg1 NAME=Fit TOL=0.5")
check("error" not in r, "the fit ran")
fit = profile("aqq", "Fit")
check(fit is not None, "profile/aqq/Fit.json is written")
if fit:
    check(fit.get("name") == "Fit" and fit.get("alignment") == "aqq", "saved under its alignment")
    check((fit.get("source") or {}).get("type") == "Layout", f"it is a design profile ({fit.get('source')})")
    pvis = fit.get("pvis", [])
    check(len(pvis) >= 2, f"it has PVIs ({len(pvis)})")
    check(abs(pvis[0]["station"] - src["pvis"][0]["station"]) < 1e-6, "it starts at the source's first station")
    check(abs(pvis[-1]["station"] - src["pvis"][-1]["station"]) < 1e-6, "it ends at the source's last station")
    check(all(b["station"] > a["station"] for a, b in zip(pvis, pvis[1:])), "the PVI stations rise")
check(open(src_path, "rb").read() == before, "the source profile is unchanged")

# A second fit with a curve on the interior PVIs. L1000 - North's surface
# profile ghgh has a step that splits it into two runs at TOL=0.25; L is
# half the smallest gap between the fitted PVIs, so the curve has room.
step = profile("L1000 - North", "ghgh")
if step is None:
    print("skip: Cad_Test has no L1000 - North / ghgh profile to curve")
else:
    r = run("RD_PROFBESTFIT L1000_-_North FROM=ghgh NAME=FitStep TOL=0.25")
    check("error" not in r, "the stepped fit ran")
    fitted = profile("L1000 - North", "FitStep")
    check(fitted is not None and len(fitted.get("pvis", [])) >= 3, f"the stepped fit has a bend ({len((fitted or {}).get('pvis', []))} PVIs)")
    if fitted and len(fitted["pvis"]) >= 3:
        gaps = [b["station"] - a["station"] for a, b in zip(fitted["pvis"], fitted["pvis"][1:])]
        L = round(min(gaps) / 2.0, 2)
        r = run(f"RD_PROFBESTFIT L1000_-_North FROM=ghgh NAME=FitCurve TOL=0.25 L={L}")
        check("error" not in r, f"the fit with L={L} ran")
        curve = profile("L1000 - North", "FitCurve")
        check(curve is not None, "profile/L1000 - North/FitCurve.json is written")
        if curve:
            pv = curve["pvis"]
            check(pv[0].get("curve") is None and pv[-1].get("curve") is None, "the end PVIs have no curve")
            check(all(p.get("curve", {}).get("type") == "ParaCurve" and abs(p["curve"].get("length", 0) - L) < 1e-9 for p in pv[1:-1]),
                  f"every interior PVI has a {L} m curve")

# Refusals write nothing.
for cmd, want in [
    ("RD_PROFBESTFIT aqq FROM=fg1 NAME=FG12", "already has a profile"),
    ("RD_PROFBESTFIT aqq FROM=nope NAME=X", "No profile named"),
    ("RD_PROFBESTFIT nope FROM=fg1 NAME=X", "No alignment named"),
    ("RD_PROFBESTFIT aqq FROM=fg1 NAME=X TOL=0", "TOL=0"),
]:
    r = run(cmd)
    check("error" in r and want.lower() in json.dumps(r).lower(), f"refused: {cmd}")
check(profile("aqq", "X") is None, "a refusal wrote no profile")

print()
print("FAILURES:", failures if failures else "none")
sys.exit(1 if failures else 0)
