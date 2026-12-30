"""Smoke test for RD_ALIGNLABELS' per-alignment label sets (W24) over OCS --serve.

Usage: python -I smoke_alignlabels.py <AppImage> <temp dir> <libcivil_plugin.so> <plugin.toml>

Sets up an isolated OCS config in the temp dir (plugin copy + settings.json),
starts OCS --serve, and checks on a real project with two alignments: both
draw with the project's labels at first, ALIGN=Main MAJOR=50 gives only Main
a 50 m major spacing (saved in labels/Main.labels.json, Side untouched), the
redraw restores with one undo, LIST changes nothing, DEFAULT removes Main's
own set, a minor spacing that doesn't fit Main's own major spacing is refused
and writes nothing, an unknown alignment is refused, and the bare dialog
opens (waiting_input, kept last).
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

def err(r):
    return json.dumps(r.get("error", ""))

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
print("new:", json.dumps(req({"op": "new"}))[:120])

root = os.path.join(S, "projects", "SmokeLabels")
main_set = os.path.join(root, "labels", "Main.labels.json")
side_set = os.path.join(root, "labels", "Side.labels.json")

def own_set(path):
    if not os.path.exists(path):
        return None
    return json.load(open(path))

def texts():
    """Station and other label texts on C-ALIGN-LBL, with the alignment tag."""
    ents = req({"op": "query", "layer": "C-ALIGN-LBL", "detail": "full"}).get("entities", [])
    out = []
    for e in ents:
        if e.get("display_type") != "Text":
            continue
        records = e["properties"]["common"]["extended_data"]["records"]
        tag = [v.get("String") for r in records if r["application_name"] == "CIVIL" for v in r["values"]]
        if len(tag) >= 2 and tag[0] == "ALIGN":
            out.append((tag[1], e.get("value")))
    return out

def labels_of(name):
    return [v for n, v in texts() if n.lower() == name.lower()]

run("RD_PROJECT SmokeLabels")
# Two 200 m tangents, 50 m apart; each command draws its alignment.
r = run("RD_ALIGNLAYOUT NAME=Main AT=0,0;200,0 S=0")
check(r.get("ok") is True and not r.get("error"), "Main laid out")
r = run("RD_ALIGNLAYOUT NAME=Side AT=0,50;200,50 S=0")
check(r.get("ok") is True and not r.get("error"), "Side laid out")

# 1. An old project (no per-alignment file): both use the project set.
check(own_set(main_set) is None and own_set(side_set) is None, "no alignment has a label set of its own yet")
main, side = labels_of("Main"), labels_of("Side")
check("0+100" in main and "0+100" in side, f"both alignments labelled at the 100 m major station ({main} / {side})")
check("0+050" not in main and "0+050" not in side, "neither has a 50 m label yet")

# 2. ALIGN=Main changes only Main's set, and only Main is redrawn.
r = run("RD_ALIGNLABELS ALIGN=Main MAJOR=50")
check(r.get("ok") is True and not r.get("error"), "ALIGN=Main MAJOR=50 runs")
main, side = labels_of("Main"), labels_of("Side")
check("0+050" in main and "0+100" in main, f"Main now labels every 50 m ({main})")
check("0+050" not in side and "0+100" in side, "Side still follows the project set, with no 50 m labels")
saved = own_set(main_set) or {}
check(saved.get("majorStation") == 50.0, f"Main's own set saved ({saved})")
check(own_set(side_set) is None, "Side still has no file: it follows the project set")

# 3. LIST changes nothing, in the file or the drawing.
before = (labels_of("Main"), labels_of("Side"), open(main_set).read())
r = run("RD_ALIGNLABELS ALIGN=Main LIST")
check(r.get("ok") is True and not r.get("error"), "ALIGN=Main LIST runs")
check((labels_of("Main"), labels_of("Side"), open(main_set).read()) == before, "LIST changed nothing")

# 4. One undo puts Main's drawing back; the project file stays (undo is the drawing).
r = req({"op": "undo"})
print("undo:", json.dumps(r)[:160])
main = labels_of("Main")
check("0+050" not in main and "0+100" in main, f"one undo restored Main's project labels ({main})")
check(own_set(main_set) is not None, "the saved per-alignment set is not in the drawing's undo")

# 5. DEFAULT removes Main's own set; it follows the project set again.
r = run("RD_ALIGNLABELS ALIGN=Main DEFAULT")
check(r.get("ok") is True and not r.get("error"), "ALIGN=Main DEFAULT runs")
check(own_set(main_set) is None, "Main's own set file is removed")
check("0+050" not in labels_of("Main") and "0+050" not in labels_of("Side"), "Main draws like Side again")

# 6. A minor spacing that doesn't fit the alignment's own major spacing is
#    refused and writes nothing.
run("RD_ALIGNLABELS ALIGN=Main MAJOR=50")
before = open(main_set).read()
r = run("RD_ALIGNLABELS ALIGN=Main MINOR=30")
check("must be a multiple" in err(r), f"MINOR=30 under Main's MAJOR=50 is refused: {err(r)[:160]}")
check(open(main_set).read() == before, "the refusal wrote nothing")

# 7. An unknown alignment is refused.
r = run("RD_ALIGNLABELS ALIGN=Nope LIST")
check("Nope" in err(r), f"an unknown alignment is named: {err(r)[:160]}")

# 8. Alignment styles: Side's tangent in red with arrows; Main (follows the
#    project) keeps its by-layer plan and gets none.
def plan_of(name):
    ents = req({"op": "query", "layer": "C-ALIGN", "detail": "full"}).get("entities", [])
    return [e for e in ents if name.lower() in json.dumps(e["properties"]["common"]["extended_data"]).lower()]

def arrows_of(name):
    ents = req({"op": "query", "layer": "C-ALIGN-LBL", "detail": "full"}).get("entities", [])
    return [e for e in ents if e.get("display_type") != "Text" and e.get("display_type") != "Line" and name.lower() in json.dumps(e["properties"]["common"]["extended_data"]).lower()]

run("RD_ALIGNLABELS ALIGN=Main DEFAULT")
r = run("RD_ALIGNLABELS ALIGN=Side LINECOLOR=1 ARROWS=on")
check(r.get("ok") is True and not r.get("error"), "ALIGN=Side LINECOLOR=1 ARROWS=on runs")
side_plan = plan_of("Side")
print("Side plan:", json.dumps(side_plan)[:400])
check(len(side_plan) == 1 and '"Index": 1' in json.dumps(side_plan[0]["properties"]["common"].get("color", "")), f"Side's tangent is colour 1 ({json.dumps(side_plan)[:200]})")
check(len(arrows_of("Side")) == 2, f"Side has an arrow per 100 m of its 200 m ({len(arrows_of('Side'))})")
check(len(arrows_of("Main")) == 0, "Main has no arrows")
r = run("RD_ALIGNLABELS ALIGN=Side LINECOLOR=300")
check("colour" in err(r).lower(), f"colour 300 is refused: {err(r)[:160]}")
r = run("RD_ALIGNLABELS ALIGN=Side DEFAULT")
check(len(arrows_of("Side")) == 0, "DEFAULT removes Side's arrows")

# 9. With a project open, bare opens the dialog (serve can't answer it): last.
r = run("RD_ALIGNLABELS")
check(r.get("status") == "waiting_input", f"bare opens the dialog ({r.get('status')})")

p.stdin.close()
p.terminate()
print("\nFAILURES:", len(failures))
for f in failures:
    print("  -", f)
sys.exit(1 if failures else 0)
