"""Smoke test for the RD_SURFRAISE dialog work (#660), over OCS --serve.

Usage: python -I smoke_surfraise.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks: the typed raise/lower, its stored edit and
taking it back, spaced and `_` surface names, bad DZ refusals, the bare
dialog opening (waiting_input) and, in an empty project, saying so.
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

def z_range(root, name):
    path = os.path.join(root, "surface", name + ".json")
    s = json.load(open(path))
    zs = [v[2] for v in s["tin"]["vertices"]]
    return min(zs), max(zs), s

root = os.path.join(S, "projects", "SmokeRaise")
def close(a, b):
    return abs(a - b) < 1e-9

# A project, five points at Z=10, and a surface from them.
run("RD_PROJECT SmokeRaise")
run("RD_POINTADD AT=0,0;0,100;100,0;100,100;40,60 Z=10 D=SMOKE")
r = run("RD_SURFCREATE EG")
check(os.path.isfile(os.path.join(root, "surface", "EG.json")), "EG surface created")
lo, hi, _ = z_range(root, "EG")
check(close(lo, 10.0) and close(hi, 10.0), f"EG is flat at 10 ({lo:.3}..{hi:.3})")

# Typed raise and lower.
run("RD_SURFRAISE EG DZ=5")
lo, hi, s = z_range(root, "EG")
check(close(lo, 15.0) and close(hi, 15.0), f"raise +5 -> 15 ({lo:.3}..{hi:.3})")
check(any("Raise" in json.dumps(e) and close(e.get("dz", 0), 5.0) for e in s.get("edits", [])), "raise stored as an edit")
run("RD_SURFRAISE EG DZ=-2")
lo, hi, s = z_range(root, "EG")
check(close(lo, 13.0) and close(hi, 13.0), f"lower -2 -> 13 ({lo:.3}..{hi:.3})")
raise_edits = [e.get("dz") for e in s.get("edits", []) if e.get("type") == "Raise"]
check(raise_edits == [5.0, -2.0], f"both raises stored as edits ({raise_edits})")

# Bad DZ refusals, before anything changes.
for dz, want in [("0", "number other than 0"), ("abc", "number other than 0"), ("", "number other than 0")]:
    r = run(f"RD_SURFRAISE EG DZ={dz}")
    check(want in json.dumps(r).lower() and close(z_range(root, "EG")[0], 13.0), f"DZ={dz!r} refused, nothing changed")
    check("error" in r, f"DZ={dz!r} comes back as an error")
# Too many words: DZ is one token, so this names no surface.
r = run("RD_SURFRAISE EG DZ=1 2")
check("error" in r, "DZ with two numbers refused")

# Names with spaces and with a literal _.
run("RD_SURFCREATE Finished Grade")
check(os.path.isfile(os.path.join(root, "surface", "Finished Grade.json")), "spaced name created")
run("RD_SURFRAISE Finished Grade DZ=1.5")
lo, hi, _ = z_range(root, "Finished Grade")
check(close(lo, 11.5) and close(hi, 11.5), f"raise of 'Finished Grade' ({lo:.3}..{hi:.3})")
run("RD_SURFCREATE old_ground")
run("RD_SURFRAISE old_ground DZ=-1")
lo, hi, _ = z_range(root, "old_ground")
check(close(lo, 9.0) and close(hi, 9.0), f"lower of 'old_ground' ({lo:.3}..{hi:.3})")

# The stored edits take back (RD_SURFEDITS prints to the command line,
# which --serve doesn't return; the elevations show it).
run("RD_SURFEDITS EG DEL=*")
lo, hi, _ = z_range(root, "EG")
check(close(lo, 10.0) and close(hi, 10.0), f"DEL=* rebuilds at 10 ({lo:.3}..{hi:.3})")

# A project with no surfaces: bare says so, with no dialog.
run("RD_PROJECT EmptyRaise")
r = run("RD_SURFRAISE")
msg = json.dumps(r).lower()
check("error" in r and "no surfaces" in msg, "empty project says so")
check(r.get("status") != "waiting_input", "empty project does not open a dialog")

# Bare in a project with surfaces: the dialog opens (serve can't answer it,
# so this leaves the session waiting; keep it last).
run("RD_PROJECT SmokeRaise")
r = run("RD_SURFRAISE")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
