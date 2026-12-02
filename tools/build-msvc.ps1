# Builds the workspace with the MSVC toolchain on the development machine,
# where the Rust toolchain and the crates were placed by hand because
# programs started from the assistant session have no internet access.
#
#   powershell -ExecutionPolicy Bypass -File tools\build-msvc.ps1            # debug build
#   powershell -ExecutionPolicy Bypass -File tools\build-msvc.ps1 test       # unit tests
#   powershell -ExecutionPolicy Bypass -File tools\build-msvc.ps1 build -Release
#
# A release build needs the database key in the environment first:
#   $env:SPARTA_DB_KEY = "<key of the client>"
#
# Layout expected under $RustRoot (default D:\rust-msvc):
#   toolchain\   rustc, cargo and rust-std for x86_64-pc-windows-msvc
#   vendor\      crates from `cargo vendor` (refresh it after changing Cargo.lock)
#   cargo-home\  config.toml that points cargo at vendor\
# On a machine with normal internet access none of this is needed:
# install Rust with rustup and run `cargo build`.
param(
    [string]$Command = "build",
    [switch]$Release,
    [string]$RustRoot = "D:\rust-msvc",
    [string]$PerlBin = "C:\Strawberry\perl\bin"
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot

foreach ($needed in @("$RustRoot\toolchain\bin\cargo.exe", "$RustRoot\vendor", "$RustRoot\cargo-home\config.toml", "$PerlBin\perl.exe")) {
    if (-not (Test-Path $needed)) { throw "Missing: $needed" }
}
if ($Release -and -not $env:SPARTA_DB_KEY) {
    throw "Set SPARTA_DB_KEY before a release build."
}

$env:CARGO_HOME = "$RustRoot\cargo-home"
# Strawberry Perl must come before any MSYS perl: OpenSSL is built from source.
$env:PATH = "$RustRoot\toolchain\bin;$PerlBin;" + $env:PATH

Set-Location $repo
$arguments = @($Command, "--locked")
if ($Release) { $arguments += "--release" }
& cargo @arguments
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# A release exe must not contain the key in readable form.
if ($Release -and $Command -eq "build") {
    & powershell -NoProfile -ExecutionPolicy Bypass -File "$PSScriptRoot\check-key.ps1" `
        "$repo\target\release\sparta.exe" "$repo\target\release\sparta-activate.exe"
    exit $LASTEXITCODE
}
exit 0
