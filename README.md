# Civil-OCS

Civil and road design tools for [Open CAD Studio](https://github.com/HakanSeven12/OpenCADStudio), written in Rust: points, surfaces, alignments, profiles, corridors, sections, quantities and plan sheets, with the project kept in a folder (Land Desktop style).
It started as a port of Hakan Seven's FreeCAD [Road](https://github.com/HakanSeven12/Road) workbench; the alignment and profile geometry and the LandXML reader still come from Road.

**Status:** alpha, shared as-is. It works with Open CAD Studio **v2026.53 only**: later OCS versions will most likely refuse to load it. It isn't actively maintained, but issues and feedback are welcome. Open CAD Studio now has its own Civil tab; Civil-OCS is a different workflow (project folder, its own editor windows). See [docs/HELP.md](docs/HELP.md) for the commands.

## Using it
See [docs/HELP.md](docs/HELP.md) for every `RD_` command, its options, and a typical workflow.

## Credits and licenses
- The alignment and profile geometry and the LandXML reader are ported from Road © Hakan Seven, LGPL-2.1-or-later; those files say so in their headers.
- Civil-OCS: GPL-3.0.

## Install from a release (no Rust needed)

The full manual (PDF: install, a first road step by step, every command) is attached to each release.

Each release on the [Releases page](https://github.com/paquein/Civil-OCS-alpha/releases) has a ready-built zip for Linux and for Windows. It needs the Open CAD Studio version named in the release notes.

1. Close Open CAD Studio.
2. Download `civil-ocs-linux-x86_64.zip` or `civil-ocs-windows-x86_64.zip`.
3. Unzip it into Open CAD Studio's plugins folder, replacing any older copy:
   - Linux: `unzip -o civil-ocs-linux-x86_64.zip -d ~/.config/OpenCADStudio/plugins/`
   - Windows: unzip into `%APPDATA%\OpenCADStudio\plugins\`
4. Start Open CAD Studio and approve the plugin: type `PLUGINS` to open the Plugin Manager, press **Approve** beside Civil-OCS, then restart Open CAD Studio. The Civil-OCS ribbon tabs then appear. (Open CAD Studio v2026.49 and later ask for this the first time and again after each update.)

To update, do the same with the newer release's zip. On Linux, with the GitHub CLI:
`gh release download -R paquein/Civil-OCS-alpha --pattern '*linux*' --clobber -D /tmp/civil && unzip -o /tmp/civil/civil-ocs-linux-x86_64.zip -d ~/.config/OpenCADStudio/plugins/`
(`gh release download` with no tag takes the latest release; add the tag, e.g. `v0.1.0-alpha`, for a prerelease.)

## Build and install on Windows

1. Install [Rust](https://rustup.rs) (`rustup-init.exe`, default options; it also offers the Visual Studio C++ Build Tools, which are needed) and [Git](https://git-scm.com/download/win).
2. `git clone https://github.com/paquein/Civil-OCS-alpha.git`
3. Close Open CAD Studio, then in the `Civil-OCS` folder run:
   `powershell -ExecutionPolicy Bypass -File tools\install.ps1`
   The first build downloads the pinned Rust version and takes several minutes.
4. Start Open CAD Studio, approve the plugin in the Plugin Manager (`PLUGINS`) and restart it (needed again after each rebuild). The plugin is in `%APPDATA%\OpenCADStudio\plugins\io.github.paquein.civil\`.

To update later: `git pull`, close OCS, run the script again. The Open CAD Studio version must be the one this build targets (see `rust-toolchain.toml`); a different OCS build refuses the plugin.
