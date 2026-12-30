# Build Civil-OCS and install it into Open CAD Studio's plugin folder (Windows).
# Close Open CAD Studio first: Windows locks a loaded .dll, so it cannot be
# replaced while OCS runs. Start OCS again afterwards to load the new build.
#
#   powershell -ExecutionPolicy Bypass -File tools\install.ps1
#
# rust-toolchain.toml pins the compiler OCS was built with; rustup installs it
# on the first build. The plugin refuses to load under any other version.
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
$id = 'io.github.paquein.civil'
$configBase = if ($env:XDG_CONFIG_HOME) { $env:XDG_CONFIG_HOME } else { $env:APPDATA }
$dest = Join-Path $configBase "OpenCADStudio\plugins\$id"

if (Get-Process -Name 'OpenCADStudio*' -ErrorAction SilentlyContinue) {
    Write-Error 'Open CAD Studio is running. Close it, then run this script again.'
}

Set-Location $repo
cargo build --release --locked -p civil_plugin -p civil_editor -p civil_tab_design -p civil_tab_analyze -p civil_tab_output
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

$rustcVersion = (rustc --version).Trim()
$lock = Get-Content (Join-Path $repo 'Cargo.lock')
$acadrustSource = $null
for ($i = 0; $i -lt $lock.Count; $i++) {
    if ($lock[$i] -eq 'name = "acadrust"') {
        for ($j = $i + 1; $j -lt [Math]::Min($i + 4, $lock.Count); $j++) {
            if ($lock[$j] -match '^source = "(.*)"$') { $acadrustSource = $Matches[1]; break }
        }
        break
    }
}
if (-not $acadrustSource) { throw 'acadrust source not found in Cargo.lock' }

New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item -Force (Join-Path $repo 'target\release\civil_plugin.dll') (Join-Path $dest 'civil_plugin.dll')
Copy-Item -Force (Join-Path $repo 'target\release\civil-editor.exe') (Join-Path $dest 'civil-editor.exe')
$toml = Get-Content -Raw (Join-Path $repo 'crates\civil_plugin\plugin.toml')
$toml = $toml.Replace('@RUSTC_VERSION@', $rustcVersion).Replace('@ACADRUST_SOURCE@', $acadrustSource)
[System.IO.File]::WriteAllText((Join-Path $dest 'plugin.toml'), $toml, (New-Object System.Text.UTF8Encoding $false))

# The Design, Analyze and Output ribbon tabs: one small plugin each.
foreach ($tab in 'design', 'analyze', 'output') {
    $tdest = Join-Path $configBase "OpenCADStudio\plugins\$id.$tab"
    New-Item -ItemType Directory -Force -Path $tdest | Out-Null
    Copy-Item -Force (Join-Path $repo "target\release\civil_tab_$tab.dll") (Join-Path $tdest "civil_tab_$tab.dll")
    $ttoml = Get-Content -Raw (Join-Path $repo "crates\civil_tab_$tab\plugin.toml")
    $ttoml = $ttoml.Replace('@RUSTC_VERSION@', $rustcVersion).Replace('@ACADRUST_SOURCE@', $acadrustSource)
    [System.IO.File]::WriteAllText((Join-Path $tdest 'plugin.toml'), $ttoml, (New-Object System.Text.UTF8Encoding $false))
}

Write-Host "Installed to $dest"
Write-Host "  rustc:    $rustcVersion"
Write-Host "  acadrust: $acadrustSource"
Write-Host 'Start Open CAD Studio to load it.'
