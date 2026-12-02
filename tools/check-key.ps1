# Fails when a readable fragment of the database key is found inside the
# given files. Run after every release build: an optimizing compiler may
# undo the masking of the key and store it as plain text.
#
#   $env:SPARTA_DB_KEY = "<key of the client>"
#   powershell -ExecutionPolicy Bypass -File tools\check-key.ps1 target\release\sparta.exe
#
# The key is read from the environment and is never printed.
[CmdletBinding(PositionalBinding = $false)]
param(
    [Parameter(Mandatory = $true, Position = 0, ValueFromRemainingArguments = $true)]
    [string[]]$Files,
    [int]$Window = 6
)

$ErrorActionPreference = "Stop"
$key = $env:SPARTA_DB_KEY
if (-not $key) { throw "Set SPARTA_DB_KEY first." }
if ($key.Length -lt $Window) { $Window = $key.Length }

$latin1 = [System.Text.Encoding]::GetEncoding(28591)
$failed = $false
foreach ($file in $Files) {
    $bytes = [System.IO.File]::ReadAllBytes((Resolve-Path $file))
    # A byte-for-char string makes plain substring search work on binary data.
    $haystack = $latin1.GetString($bytes)
    $hits = 0
    for ($start = 0; $start + $Window -le $key.Length; $start++) {
        $fragment = $key.Substring($start, $Window)
        $asUtf16 = $latin1.GetString([System.Text.Encoding]::Unicode.GetBytes($fragment))
        if ($haystack.IndexOf($fragment, [System.StringComparison]::Ordinal) -ge 0) { $hits++ }
        if ($haystack.IndexOf($asUtf16, [System.StringComparison]::Ordinal) -ge 0) { $hits++ }
    }
    if ($hits -gt 0) {
        Write-Output ("{0}: FAILED, {1} readable key fragment(s) of {2} characters" -f $file, $hits, $Window)
        $failed = $true
    } else {
        Write-Output ("{0}: ok, no readable key fragment" -f $file)
    }
}
if ($failed) { exit 2 }
exit 0
