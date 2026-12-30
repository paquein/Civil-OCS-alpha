"""Smoke test for #688 (the RD_PROFSUPERIMPOSE dialog), over OCS --serve.

Usage: python -I smoke_profsuper.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Isolated OCS config in the temp dir. Bare RD_PROFSUPERIMPOSE with one
alignment, then with no profiles, says so; with profiles it waits on its
dialog instead of failing on a missing TO. The line the dialog dispatches
for the default NAME runs for real, and a NAME used by a profile that isn't
superimposed is refused with no file written. (The dialog's own submit
isn't reachable over --serve; it is unit-tested.)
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


root = os.path.join(S, "projects", "SmokeSup")
def files(align):
    d = os.path.join(root, "profile", align)
    return sorted(os.listdir(d)) if os.path.isdir(d) else []
def text(r):
    return json.dumps(r)

run("RD_PROJECT SmokeSup")
run("RD_ALIGNLAYOUT NAME=Main AT=0,0;200,0")
r = run("RD_PROFSUPERIMPOSE")
check("needs two alignments" in text(r), "bare, one alignment: says so")
run("RD_ALIGNLAYOUT NAME=Side AT=0,10;200,10")
r = run("RD_PROFSUPERIMPOSE")
check("no profiles to superimpose" in text(r), "bare, no profiles: says so")
f1 = os.path.join(S, "k1.csv")
open(f1, "w").write("0,100\n100,103\n200,101\n")
run(f"RD_PROFIMPORT {f1} NAME=Kerb ALIGN=Main")
run(f"RD_PROFIMPORT {f1} NAME=Other ALIGN=Side")
r = run("RD_PROFSUPERIMPOSE")
check("TO=" not in text(r) and "error" not in r, "bare with profiles: no missing-TO error")
check("waiting" in text(r).lower() or "input" in text(r).lower(), f"bare with profiles: waits on the dialog")
run("RD_HELLO")  # a new command ends the waiting dialog

# The line the dialog dispatches for Kerb onto Side, default NAME.
r = run("RD_PROFSUPERIMPOSE Kerb TO=Side ALIGN=Main")
check("error" not in r, "dialog line: no error")
stored = {json.load(open(os.path.join(root, "profile", "Side", f)))["name"]: f for f in files("Side")}
check(list(stored).count("Kerb (Main)") == 1, f"dialog line: Side has one 'Kerb (Main)' ({stored})")
if "Kerb (Main)" in stored:
    pr = json.load(open(os.path.join(root, "profile", "Side", stored["Kerb (Main)"])))
    z = [q["elevation"] if isinstance(q, dict) else q[1] for q in pr["pvis"]]
    check(abs(max(z) - 103.0) < 1e-3 and pr.get("superimposed_of"), f"dialog line: elevations carried, linked (max {max(z)}, {pr.get('superimposed_of')})")

# A NAME the dialog refuses: used on Side by a non-superimposed profile.
before = files("Side")
r = run("RD_PROFSUPERIMPOSE Kerb TO=Side NAME=other ALIGN=Main")
check("isn't superimposed" in text(r), "NAME used by a plain profile: refused")
check(files("Side") == before, f"refused: no file written ({files('Side')})")
other = json.load(open(os.path.join(root, "profile", "Side", "Other.json")))
check(not other.get("superimposed_of"), "refused: 'Other' untouched")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
