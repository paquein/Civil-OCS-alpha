"""Smoke test for the Project Browser's drawn check lists and Apply (2026-11-26, check lists 2026-11-29).

Usage: python -I smoke_drawn_dropdowns.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml> [<Cad_Test source>]

Copies Cad_Test (read only: the user's project is never touched) into an
isolated projects root, starts OCS --serve against that copy, draws every
alignment, then presses the Alignments check list as the host does: a tick
box, Tick All and Untick All are action-less buttons (``panel_action``
``click``, the plugin's click event), Apply runs ``RD_PANELS DRAWN
alignments`` (``panel_button``). Entities on C-ALIGN* are counted after each
step.
"""
import json, os, re, select, shutil, subprocess, sys, time

app, S, so, toml = sys.argv[1:5]

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from testenv import use_test_display
use_test_display()  # the test display, never the user's screen

source = sys.argv[5] if len(sys.argv) > 5 else os.path.expanduser("~/CivilProjects/Cad_Test")
plugin = os.path.join(S, "cfg/OpenCADStudio/plugins/io.github.paquein.civil")
projects = os.path.join(S, "projects")
shutil.rmtree(S, ignore_errors=True)
os.makedirs(plugin)
os.makedirs(projects)
# The source is only read; the copy is what the test drives.
shutil.copytree(source, os.path.join(projects, "Cad_Test"))

# As tools/install.sh renders plugin.toml.
rustc = subprocess.check_output(["rustc", "--version"], text=True).strip()
lock = open(os.path.join(os.path.dirname(__file__), "..", "Cargo.lock")).read()
source_match = re.search(r'^name = "acadrust"\nversion = "[^"]*"\nsource = "([^"]*)"', lock, re.M).group(1)
text = open(toml).read().replace("@RUSTC_VERSION@", rustc).replace("@ACADRUST_SOURCE@", source_match)
open(os.path.join(plugin, "plugin.toml"), "w").write(text)
shutil.copy(so, os.path.join(plugin, "libcivil_plugin.so"))
import testenv; testenv.approve_plugin(plugin)
settings = {"projects_root": projects, "current_project": None}
open(os.path.join(plugin, "settings.json"), "w").write(json.dumps(settings))

env = dict(os.environ, HOME=S, XDG_CONFIG_HOME=S + "/cfg", CIVIL_NO_OPEN="1", APPIMAGE_EXTRACT_AND_RUN="1")
p = subprocess.Popen([app, "--serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                     stderr=open(S + "/err.txt", "w"), text=True, env=env, cwd=S)
print("ready:", p.stdout.readline().strip()[:100])

class Timeout(Exception):
    pass

def req(o, timeout=30):
    p.stdin.write(json.dumps(o) + "\n")
    p.stdin.flush()
    ready, _, _ = select.select([p.stdout], [], [], timeout)
    if not ready:
        raise Timeout(json.dumps(o)[:120])
    line = p.stdout.readline()
    if not line:
        raise RuntimeError("server closed the connection")
    return json.loads(line)

def run(c, timeout=30):
    r = req({"op": "run", "cmd": c}, timeout)
    print(f">> {c} | {json.dumps(r)[:240]}")
    return r

failures = []
def check(ok, what):
    print(("ok   " if ok else "FAIL ") + what)
    if not ok:
        failures.append(what)

# A fresh document is needed: serve starts on the Start tab.
req({"op": "new"})

# Plugin commands register a few seconds after ready.
loaded = False
for _ in range(30):
    r = run("RD_HELLO")
    if "Unknown command" not in json.dumps(r):
        loaded = True
        break
    time.sleep(0.5)
check(loaded, "plugin loaded")

r = run("RD_PROJECT Cad_Test")
check("error" not in r, f"the Cad_Test copy is followed ({json.dumps(r)[:120]})")


import collections
def drawn_alignments():
    """Alignment names drawn, from the CIVIL tags on C-ALIGN (xdata text)."""
    r = req({"op": "query", "layer": "C-ALIGN*", "detail": "geometry", "limit": 10000})
    names = collections.Counter()
    for e in r.get("entities", []):
        s = json.dumps(e)
        m = re.search(r'ALIGN[^"]{0,4}"?[,:]\s*"([^"]+)"', s)
        names[m.group(1) if m else "?"] += 1
    return r.get("entities", [])

N = [0]
def env(o):
    """A protocol-1 request (the panel ops exist only there)."""
    N[0] += 1
    st = req({"protocol": 1, "op": "state"})
    return req(dict(o, protocol=1, request_id=f"dd-{N[0]}", document_id=st["document_id"]))

def act(control, value):
    r = env({"op": "panel_action", "panel_id": PANEL, "control_id": control, "action": "change", "value": value})
    print(f">> change {control} {value} | {json.dumps(r)[:200]}")
    return r

PANEL = "civil_project"
st = req({"protocol": 1, "op": "state"})
ids = [pp["id"] for pp in st.get("state", st).get("plugin_panels", [])]
print("panels:", ids)
PANEL = "civil_project" if "civil_project" in ids else PANEL

base = len(drawn_alignments())  # anything on C-ALIGN before (none expected)
print("on C-ALIGN before drawing:", base, [e.get("type") for e in drawn_alignments()][:5])
run("RD_ALIGNDRAW *")
before = len(drawn_alignments())
check(before > 0, f"alignments drawn ({before} entities)")
run("RD_PANELS REFRESH")

def click(control):
    """A press on an action-less button: the plugin's click event."""
    r = env({"op": "panel_action", "panel_id": PANEL, "control_id": control, "action": "click"})
    print(f">> click {control} | {json.dumps(r)[:200]}")
    time.sleep(0.5)  # the plugin answers the press with a panel update
    return r

def apply():
    r = env({"op": "panel_button", "panel_id": PANEL, "control_id": "alignments_apply_drawn"})
    print(">> Apply |", json.dumps(r)[:300])
    time.sleep(1)
    return r

# Apply with nothing ticked changes nothing.
apply()
check(len(drawn_alignments()) == before, "Apply with no tick changes nothing")
# Untick row 0 (its ticked face is the button shown), Apply.
r = click("alignments_on0")
check(r.get("ok", True) is not False, "the tick box takes a press")
check(len(drawn_alignments()) == before, "a tick alone changes nothing in the drawing")
apply()
after = len(drawn_alignments())
check(0 < after < before, f"Apply removed the unticked alignment ({before} -> {after} entities)")
# Untick and tick back: nothing waits, Apply changes nothing.
click("alignments_on1")
click("alignments_off1")
apply()
check(len(drawn_alignments()) == after, "a box pressed back is no change")
# A tick survives another command's refresh.
click("alignments_off0")
run("RD_PANELS REFRESH")
apply()
check(len(drawn_alignments()) >= before, f"a tick waits through a refresh, then Apply draws it ({len(drawn_alignments())})")
# Untick All.
click("alignments_tick_none")
apply()
left = drawn_alignments()
print("left by layer:", collections.Counter(e.get("layer") for e in left).most_common(8))
check(len(left) == base, f"Untick All + Apply removed every alignment ({len(left)} left, {base} before drawing)")
# Tick All.
click("alignments_tick_all")
apply()
check(len(drawn_alignments()) >= before, f"Tick All + Apply drew them again ({len(drawn_alignments())})")
# Ticks do not follow the user into another drawing tab: untick all, apply,
# tick row 0 (waiting), open a second drawing on the same project, Apply there.
click("alignments_tick_none")
apply()
click("alignments_off0")
req({"op": "new"})
run("RD_PROJECT Cad_Test")
run("RD_PANELS DRAWN alignments")
time.sleep(1)
check(len(drawn_alignments()) == 0, f"a tick made in one drawing is not applied in another ({len(drawn_alignments())} entities on C-ALIGN there)")
p.stdin.close()
p.terminate()
try:
    p.wait(timeout=20)
except subprocess.TimeoutExpired:
    p.kill()
err = open(S + "/err.txt").read()
for bad in ("RegisterPanel request failed", "UpdatePanel request failed", "PanelSnapshot", "panicked"):
    check(bad not in err, f"no host error: {bad}")
if failures:
    print("\nFAILED:", *failures, sep="\n  ")
    sys.exit(1)
print("\nall checks passed")
