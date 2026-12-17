# Builds installer\out\fanctl-<version>-setup.exe
#   powershell -ExecutionPolicy Bypass -File installer\build.ps1
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$root = Split-Path $here

$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe" }
& $cargo build --release --manifest-path "$root\Cargo.toml"
if ($LASTEXITCODE) { throw "cargo build failed" }

$version = (Select-String -Path "$root\Cargo.toml" -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value

New-Item -ItemType Directory -Force "$here\out", "$here\redist" | Out-Null
$pawnio = "$here\redist\PawnIO_setup.exe"
if (-not (Test-Path $pawnio)) {
    Invoke-WebRequest 'https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe' -OutFile $pawnio
}

# The app icon is rendered from assets\icon.svg by the fanctl-ui build script.
$ico = Get-ChildItem "$root\target\release\build" -Recurse -Filter fanctl.ico | Sort-Object LastWriteTime -Descending | Select-Object -First 1
Copy-Item $ico.FullName "$here\out\fanctl.ico" -Force

$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe") |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup 6 not found (winget install JRSoftware.InnoSetup)" }
& $iscc "/DAppVersion=$version" "$here\fanctl.iss"
if ($LASTEXITCODE) { throw "ISCC failed" }
Get-Item "$here\out\fanctl-$version-setup.exe"
