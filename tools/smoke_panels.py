"""Smoke test for the API 14 dock panels (#873/#930), over OCS --serve.

Usage: python -I smoke_panels.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
creates a project with one drawn alignment, and checks: the plugin loads and
registers the panels; RD_PANELS shows them and reports the project; REFRESH
works; RD_PANELCIVIL and RD_PANELPROPS toggle their own panel (which panel
each flips is covered by the unit tests); selecting a drawn alignment does not
block the plugin (the selection
notification reads its CIVIL tag and updates the properties panel through the
request sender); clearing the selection also leaves the plugin responsive.
The panels themselves cannot be seen headless; this checks the plumbing.
"""
import json, os, re, select, shutil, subprocess, sys, time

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

class Timeout(Exception):
    pass

def req(o, timeout=20):
    p.stdin.write(json.dumps(o) + "\n")
    p.stdin.flush()
    ready, _, _ = select.select([p.stdout], [], [], timeout)
    if not ready:
        raise Timeout(json.dumps(o)[:120])
    line = p.stdout.readline()
    if not line:
        raise RuntimeError("server closed the connection")
    return json.loads(line)

def run(c, timeout=20):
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

# One project with one drawn alignment.
r = run("RD_PROJECT SmokePanels")
check("error" not in r, f"project created ({json.dumps(r)[:100]})")
r = run("RD_ALIGNLAYOUT NAME=Main AT=0,0;200,0")
check("error" not in r, f"alignment laid out ({json.dumps(r)[:100]})")

r = run("RD_PANELS")
check("error" not in r, "RD_PANELS shows and fills both panels")

r = run("RD_PANELS REFRESH")
check("error" not in r, "RD_PANELS REFRESH re-reads the project")

r = run("RD_PANELS BOGUS")
check("error" in r, "an unknown option is refused")

# Each ribbon panel button is dispatched and toggles without an error. The
# serve response carries no panel state or history, so that each one flips
# only its own panel is covered by the unit tests. Run each twice to leave
# both shown again for the selection checks below.
for cmd in ("RD_PANELCIVIL", "RD_PANELPROPS"):
    for _ in range(2):
        r = run(cmd)
        check(r.get("ok") is True, f"{cmd} toggles its panel")
r = run("RD_PANELCIVIL BOGUS")
check("error" in r, "RD_PANELCIVIL takes no options")
r = run("RD_PANELPROPS BOGUS")
check("error" in r, "RD_PANELPROPS takes no options")

# Select a drawn alignment part: the notification must not block the plugin.
ents = req({"op": "query", "layer": "C-ALIGN", "detail": "full"})
handles = [e.get("handle") for e in ents.get("entities", []) if e.get("handle")]
print("C-ALIGN handles:", handles[:3], f"({len(handles)})")
check(bool(handles), "a drawn alignment part is on C-ALIGN")
if handles:
    try:
        # Select every drawn part: RD_HELLO left an untagged C-ALIGN line, so
        # the plugin has to find the tagged alignment among them.
        r = req({"op": "select", "handles": handles}, timeout=10)
        check(r.get("ok", True), f"selection accepted ({json.dumps(r)[:100]})")
        time.sleep(1.0)  # let the notification and its panel update be served
        r = run("RD_HELLO", timeout=10)
        check("Unknown command" not in json.dumps(r), "plugin still answers after a selection")
        r = req({"op": "select", "clear": True}, timeout=10)
        check(r.get("ok", True), "selection cleared")
        time.sleep(1.0)
        r = run("RD_HELLO", timeout=10)
        check("Unknown command" not in json.dumps(r), "plugin still answers after clearing")
    except Timeout as e:
        check(False, f"plugin blocked on the selection notification: {e}")

# The host log must show no failed panel/record requests.
p.stdin.close()
p.terminate()
try:
    p.wait(timeout=20)
except subprocess.TimeoutExpired:
    p.kill()
err = open(S + "/err.txt").read()
for bad in ("RegisterPanel request failed", "UpdatePanel request failed", "GetTabId failed", "ReadRecord request failed"):
    check(bad not in err, f"no host error: {bad}")
if failures:
    print("\nFAILED:", *failures, sep="\n  ")
    sys.exit(1)
print("\nall checks passed")
