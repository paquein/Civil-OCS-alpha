"""Smoke test for RD_PROFLAYOUT (WP3 typed profile layout), over OCS --serve.

Usage: python -I smoke_proflayout.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml> [<Cad_Test source>]

Copies Cad_Test (read only: the user's project is never touched) into an
isolated OCS config in the temp dir, starts OCS --serve on the test display
and lays out a profile on the aqq alignment with all three pieces: a fixed
tangent, a free curve by L, a second tangent and a floating curve by L. It
checks the saved profile file (PVIs, stations and curves), that bare
RD_PROFLAYOUT opens its dialog, and that refusals (name in use, unknown
alignment, parallel tangents naming the piece) write nothing.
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
def profile_path(align, name):
    return os.path.join(root, "profile", align, name + ".json")

# aqq runs from station 0 to about 51.3; the grade line starts at fg1's
# 576.546. The free curve L10 sits on the PVI at 20; the floating curve L8
# ends at 45, 0.0597 m below the second tangent's extension (e = -0.0597).
TAN1 = "0:576.546;20:576.600"
TAN2 = "20:576.600;51:576.798"
line = f"RD_PROFLAYOUT aqq NAME=PL TAN={TAN1} FREE=L10 TAN={TAN2} FLOAT=45:576.700,L8"
r = run(line)
check("error" not in r and r.get("status") != "waiting_input", "the typed layout ran without a dialog")
path = profile_path("aqq", "PL")
saved = json.load(open(path)) if os.path.isfile(path) else None
check(saved is not None, "profile/aqq/PL.json is written")
if saved:
    before = open(path, "rb").read()
    check(saved.get("name") == "PL" and saved.get("alignment") == "aqq", "saved under its alignment")
    check((saved.get("source") or {}).get("type") == "Layout", f"it is a design profile ({saved.get('source')})")
    pv = saved.get("pvis", [])
    check(len(pv) == 4, f"it has 4 PVIs ({len(pv)})")
    if len(pv) == 4:
        stations = [p["station"] for p in pv]
        check(all(b > a for a, b in zip(stations, stations[1:])), f"the PVI stations rise ({stations})")
        check(abs(stations[0]) < 1e-6 and abs(stations[1] - 20.0) < 1e-6, "the tangents meet at station 20")
        check(abs(stations[2] - 41.0) < 1e-6 and abs(stations[3] - 45.0) < 1e-6, f"the floating curve ends at 45 ({stations})")
        check(pv[0].get("curve") is None and pv[3].get("curve") is None, "the end PVIs have no curve")
        c1 = pv[1].get("curve") or {}
        c2 = pv[2].get("curve") or {}
        check(c1.get("type") == "ParaCurve" and abs((c1.get("length") or 0) - 10.0) < 1e-9, f"the free curve is L10 ({c1})")
        check(c2.get("type") == "ParaCurve" and abs((c2.get("length") or 0) - 8.0) < 1e-9, f"the floating curve is L8 ({c2})")
else:
    before = b""

# Bare, it opens its dialog. The automation cannot fill a plugin dialog's
# table, so the submit and its reopen are unit-tested; a new command ends
# the waiting dialog.
r = run("RD_PROFLAYOUT")
check("error" not in r and r.get("status") == "waiting_input", "bare with alignments: opens the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

# Refusals: a name in use, an unknown alignment, and parallel tangents (the
# engine names the piece). None writes a profile or changes PL.
check("error" in run(f"RD_PROFLAYOUT aqq NAME=PL TAN={TAN1} FREE=L10 TAN={TAN2}"), "a name in use is refused")
check("error" in run(f"RD_PROFLAYOUT nope NAME=X TAN={TAN1}"), "an unknown alignment is refused")
r = run("RD_PROFLAYOUT aqq NAME=Bad TAN=0:576.5;20:576.5 FREE=L10 TAN=20:576.6;51:576.6")
msg = json.dumps(r).lower()
check("error" in r and "piece 2 (free curve)" in msg and "parallel" in msg, "parallel tangents name the piece")
check(not os.path.isfile(profile_path("aqq", "X")), "the unknown-alignment refusal wrote nothing")
check(not os.path.isfile(profile_path("aqq", "Bad")), "the parallel-tangent refusal wrote nothing")
check(os.path.isfile(path) and open(path, "rb").read() == before, "the refusals left PL unchanged")

print()
print("FAILURES:", failures if failures else "none")
sys.exit(1 if failures else 0)
