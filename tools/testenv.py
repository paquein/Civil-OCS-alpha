"""The test display: no tools run ever uses the user's real screen.

Every script that opens Open CAD Studio or the alignment editor calls
:func:`use_test_display` before it builds the environment it launches with
(also reached by importing ``editor_e2e``, which calls it): ``WAYLAND_DISPLAY``
becomes ``wayland-test`` and ``DISPLAY`` is removed, so a window never shows
on the user's screen and never falls back to their X display.

Set ``CIVIL_TEST_DISPLAY`` to another Wayland display name to use that one,
or to an empty string to use the caller's display on purpose (the only way
to run on the real screen).
"""

import os

DEFAULT_DISPLAY = "wayland-test"


def use_test_display():
    """Point this process (and the children whose env it copies) at the
    test compositor."""
    display = os.environ.get("CIVIL_TEST_DISPLAY", DEFAULT_DISPLAY)
    if not display:
        return
    os.environ["WAYLAND_DISPLAY"] = display
    os.environ.pop("DISPLAY", None)


def approve_plugin(plugin_dir):
    """Record the first-load approval OCS v2026.49+ asks for (plugin.lock.json
    next to the package folder: the library's SHA-256), so a smoke's isolated
    config loads the plugin without the approval prompt a user would see."""
    import hashlib
    import json
    import os
    lib = "libcivil_plugin.so"
    with open(os.path.join(plugin_dir, lib), "rb") as f:
        digest = hashlib.sha256(f.read()).hexdigest()
    lock = os.path.join(os.path.dirname(plugin_dir), "plugin.lock.json")
    data = {"version": 1, "plugins": {}}
    if os.path.exists(lock):
        with open(lock) as f:
            data = json.load(f)
    data.setdefault("plugins", {})[os.path.basename(plugin_dir)] = {"sha256": digest, "library": lib}
    with open(lock, "w") as f:
        json.dump(data, f, indent=2)
