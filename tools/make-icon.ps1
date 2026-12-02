# Regenerates crates\sparta\assets\sparta.ico (16/32/48/256 px, PNG-compressed
# entries) from the logo crates\sparta\ui\logo.svg, so the icon of the exe is
# the same helmet as the logo of the interface.
#
#   powershell -ExecutionPolicy Bypass -File tools\make-icon.ps1
#
# The SVG is drawn once at 512 px by headless Edge (or Chrome), without a
# window, and scaled down for each size. The tab icon of the interface is
# not a file: the page uses the logo itself (/logo).
param(
    [string]$Browser = ""
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

$repo = Split-Path -Parent $PSScriptRoot
$svg = Join-Path $repo "crates\sparta\ui\logo.svg"
$out = Join-Path $repo "crates\sparta\assets\sparta.ico"
$sizes = 16, 32, 48, 256

if (-not $Browser) {
    $Browser = @(
        "C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        "C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        "C:\Program Files\Google\Chrome\Application\chrome.exe"
    ) | Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $Browser) { throw "Edge or Chrome not found; pass -Browser <path>." }

# Draw the SVG on a transparent page. A throwaway profile keeps the user's
# own browser profile untouched.
$work = Join-Path ([System.IO.Path]::GetTempPath()) ("sparta-icon-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force $work | Out-Null
$master = Join-Path $work "logo-512.png"
$page = Join-Path $work "logo.html"
$markup = Get-Content $svg -Raw
Set-Content $page -Encoding utf8 -Value ("<!doctype html><html><body style='margin:0;background:transparent'>" +
    "<div style='width:512px;height:512px'>$markup</div></body></html>")
try {
    $process = Start-Process -FilePath $Browser -WindowStyle Hidden -PassThru -ArgumentList @(
        "--headless=new", "--disable-gpu", "--no-first-run", "--no-default-browser-check",
        "--hide-scrollbars", "--default-background-color=00000000",
        "--user-data-dir=`"$work\profile`"", "--window-size=512,512",
        "--screenshot=`"$master`"", ("`"file:///" + ($page -replace "\\", "/") + "`"")
    )
    if (-not $process.WaitForExit(120000)) {
        $process.Kill()
        throw "The browser did not finish in two minutes."
    }
    if (-not (Test-Path $master)) { throw "The logo was not rendered." }

    $source = [System.Drawing.Image]::FromFile($master)
    $pngs = @()
    foreach ($size in $sizes) {
        $bmp = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.Clear([System.Drawing.Color]::Transparent)
        $g.InterpolationMode = 'HighQualityBicubic'
        $g.PixelOffsetMode = 'HighQuality'
        $g.SmoothingMode = 'HighQuality'
        $g.CompositingQuality = 'HighQuality'
        # Draw from the top-left 512x512 of the capture, whatever its size.
        $destination = New-Object System.Drawing.Rectangle 0, 0, $size, $size
        $g.DrawImage($source, $destination, 0, 0, 512, 512, [System.Drawing.GraphicsUnit]::Pixel)
        $g.Dispose()
        $ms = New-Object System.IO.MemoryStream
        $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
        $pngs += , $ms.ToArray()
        $bmp.Dispose()
    }
    $source.Dispose()
} finally {
    Start-Sleep -Milliseconds 500
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}

# ICO container: header, directory entries, then the PNG payloads.
$fs = [System.IO.File]::Create($out)
$bw = New-Object System.IO.BinaryWriter $fs
$bw.Write([uint16]0); $bw.Write([uint16]1); $bw.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $dim = if ($sizes[$i] -ge 256) { 0 } else { $sizes[$i] }
    $bw.Write([byte]$dim); $bw.Write([byte]$dim)
    $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([uint16]1); $bw.Write([uint16]32)
    $bw.Write([uint32]$pngs[$i].Length); $bw.Write([uint32]$offset)
    $offset += $pngs[$i].Length
}
foreach ($png in $pngs) { $bw.Write($png) }
$bw.Close()
"written: $out"

# A copy of the 256 px image, to look at the result.
$preview = Join-Path $repo "crates\sparta\assets\sparta-256.png"
[System.IO.File]::WriteAllBytes($preview, $pngs[3])
"written: $preview"
