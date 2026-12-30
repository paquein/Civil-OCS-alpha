"""Smoke test for the RD_PROFREPORT dialog work (#727), over OCS --serve.

Usage: python -I smoke_profreport.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks on a real project: refused values write none of
the three CSVs, the default report (STEP 20, cut/fill against the alignment's
surface profile), STEP= and EG= (cut/fill against the named profile), what a
project with no profiles says, and the bare dialog opening (waiting_input).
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

root = os.path.join(S, "projects", "SmokeProfReport")
reports = os.path.join(root, "reports")
# The alignment is named "Main Road" (NAME= reads _ as a space); file_stem
# keeps the space.
def report(kind):
    return os.path.join(reports, f"Main Road_FG_{kind}.csv")

def rows(kind):
    """The CSV rows (the design checks after the PVI table have one field)."""
    text = open(report(kind)).read()
    lines = text.splitlines()
    return lines[0].split(","), [q for q in (l.split(",") for l in lines[1:]) if len(q) >= 5]

# A 300 x 150 m surface at z 100, an alignment north along E 0 from N 0 to
# N 300 with its surface profile EG, and a design profile FG over it.
run("RD_PROJECT SmokeProfReport")
run("RD_POINTADD AT=-50,0;100,0;-50,300;100,300 N=1 Z=100 D=CORNER")
run("RD_SURFCREATE EG")
run("RD_ALIGNLAYOUT NAME=Main_Road AT=0,0;0,300")
run("RD_PROFILESURF Main Road SURF=EG NAME=EG")
# 3% up to station 100, then -2% to 200 (a crest, L 80), then 1% to 300 (a
# sag, L 60): the Stations rows on the tangents are exact.
design = os.path.join(S, "design.csv")
open(design, "w").write("Station,Elevation,Curve length\n0,100\n100,103,80\n200,101,60\n300,102\n")
run(f"RD_PROFIMPORT {design} NAME=FG")
# A second profile on the alignment, 2 m above FG: EG= can name it.
run("RD_PROFOFFSET FG NAME=Raised DZ=2")
check(os.path.isdir(os.path.join(root, "profile")), "the profiles are stored")

# Refused values write no report file at all.
for cmd, want in [
    ("RD_PROFREPORT Nope", "no profile named 'nope'"),
    ("RD_PROFREPORT FG STEP=0", "step= must be above 0"),
    ("RD_PROFREPORT FG STEP=x", "step=x: needs a number"),
    ("RD_PROFREPORT FG K=1", "unknown option 'k'"),
    ("RD_PROFREPORT FG EG=Nope", "has no profile 'nope' for eg="),
]:
    r = run(cmd)
    check("error" in r and want in json.dumps(r).lower(), f"refused: {cmd}")
check(not os.path.isdir(reports) or not os.listdir(reports), f"refusals wrote no report files ({sorted(os.listdir(reports)) if os.path.isdir(reports) else []})")

# Default report: all three CSVs, STEP 20, cut/fill against the alignment's
# first surface profile (EG).
r = run("RD_PROFREPORT FG")
check(r.get("ok") is True, "the default report ran")
header, rs = rows("Stations")
check(header == ["Station", "Point", "Elevation", "Grade%", "EG Elevation", "Cut/Fill (+ fill)"], f"Stations header ({header})")
by_sta = {q[0]: q for q in rs}
step20 = [f"0+{m:03}.000" for m in range(0, 301, 20)]
check(all(s in by_sta for s in step20), f"Stations has every 20 m ({[s for s in step20 if s not in by_sta]})")
check("0+010.000" not in by_sta, "STEP 20 wrote no 0+010 row")
q = by_sta.get("0+020.000", ["", "", "", "", "", ""])
check(q[2:] == ["100.600", "3.000", "100.000", "0.600"], f"station 0+020 FG 100.600, EG 100.000, fill 0.600 ({q[2:]})")
q = by_sta.get("0+000.000", ["", "", "", "", "", ""])
check(q[2:] == ["100.000", "3.000", "100.000", "0.000"], f"station 0+000 FG 100.000, EG 100.000, cut/fill 0.000 ({q[2:]})")
header, rs = rows("PVI")
check(header[0] == "PVI" and header[1] == "Station", f"PVI header ({header[:2]})")
check(any(q[1] == "0+100.000" and q[2:9] == ["103.000", "3.000", "-2.000", "Parabola", "80.000", "16.000", "0+060.000"] for q in rs),
      f"PVI 2 with grades 3% and -2%, an 80 m curve, K 16, BVC 0+060 ({[q for q in rs if q[1] == '0+100.000']})")
check("Design checks" in open(report("PVI")).read(), "PVI ends with the design checks")
header, rs = rows("VerticalCurves")
check([q[3] for q in rs] == ["Crest", "Sag"], f"VerticalCurves has the crest and the sag ({[q[3] for q in rs]})")
check([q[8] for q in rs] == ["80.000", "60.000"], f"their lengths are 80 and 60 ({[q[8] for q in rs]})")

# STEP=10: rows every 10 m, still against EG.
r = run("RD_PROFREPORT FG STEP=10")
check(r.get("ok") is True, "the STEP=10 report ran")
header, rs = rows("Stations")
by_sta = {q[0]: q for q in rs}
step10 = [f"0+{m:03}.000" for m in range(0, 301, 10)]
check(all(s in by_sta for s in step10), f"STEP=10 has every 10 m ({[s for s in step10 if s not in by_sta]})")
q = by_sta.get("0+010.000", ["", "", "", "", "", ""])
check(q[2:] == ["100.300", "3.000", "100.000", "0.300"], f"station 0+010 FG 100.300, fill 0.300 ({q[2:]})")

# EG= names another profile: the cut/fill is against that one (Raised = FG+2).
r = run("RD_PROFREPORT FG STEP=20 EG=Raised")
check(r.get("ok") is True, "the EG=Raised report ran")
header, rs = rows("Stations")
q = {q[0]: q for q in rs}.get("0+020.000", ["", "", "", "", "", ""])
check(q[2:] == ["100.600", "3.000", "102.600", "-2.000"], f"against Raised: EG 102.600, cut -2.000 ({q[2:]})")

# No profiles: bare says so, with no dialog.
run("RD_PROJECT SmokeProfEmpty")
run("RD_POINTADD AT=5,5 Z=1 D=SMOKE")
r = run("RD_PROFREPORT")
check("error" in r and "has no profiles" in json.dumps(r).lower(), "no-profile project says so")
check(r.get("status") != "waiting_input", "no-profile project does not open a dialog")

# Bare in a project with profiles: the dialog opens (serve can't answer
# it, so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokeProfReport")
r = run("RD_PROFREPORT")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
