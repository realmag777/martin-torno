# Assembles the delivery folder out\SpartaGym and out\SpartaGym-<version>.zip
# from the release build. Run after `tools\build-msvc.ps1 build -Release`.
#
#   powershell -ExecutionPolicy Bypass -File tools\make-out.ps1
#
# The folder holds what goes to the client computer: the two exe files, a
# settings.json template, the logo file and a short installation note.
# No data, no key.
param(
    [string]$SevenZip = "C:\Program Files\7-Zip\7z.exe"
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
$release = Join-Path $repo "target\release"
$out = Join-Path $repo "out"
$folder = Join-Path $out "SpartaGym"

foreach ($exe in "sparta.exe", "sparta-activate.exe") {
    if (-not (Test-Path (Join-Path $release $exe))) { throw "Missing ${exe}: build the release first." }
}
$manifest = Get-Content (Join-Path $repo "Cargo.toml") -Raw
if ($manifest -notmatch '(?m)^version\s*=\s*"([^"]+)"') { throw "Version not found in Cargo.toml" }
$version = $Matches[1]

New-Item -ItemType Directory -Force $folder | Out-Null
Copy-Item (Join-Path $release "sparta.exe") $folder -Force
Copy-Item (Join-Path $release "sparta-activate.exe") $folder -Force
Copy-Item (Join-Path $repo "settings.example.json") (Join-Path $folder "settings.json") -Force
Copy-Item (Join-Path $repo "tools\INSTALL.txt") (Join-Path $folder "INSTALL.txt") -Force
# The logo is a plain file so that the gym can replace it.
New-Item -ItemType Directory -Force (Join-Path $folder "assets") | Out-Null
Copy-Item (Join-Path $repo "crates\sparta\ui\logo.svg") (Join-Path $folder "assets\logo.svg") -Force

$zip = Join-Path $out "SpartaGym-$version.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
if (Test-Path $SevenZip) {
    & $SevenZip a -tzip -bso0 -bsp0 $zip $folder | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "7-Zip failed with code $LASTEXITCODE" }
} else {
    Compress-Archive -Path $folder -DestinationPath $zip
}

Get-ChildItem $folder -File -Recurse | ForEach-Object {
    "{0,-22} {1,10:N0} bytes  sha256 {2}" -f $_.Name, $_.Length, (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower()
}
"{0,-22} {1,10:N0} bytes" -f (Split-Path $zip -Leaf), (Get-Item $zip).Length
