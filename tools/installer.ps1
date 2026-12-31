# Builds this version's ZIP for RustyFiles' add-on store (docs/rondell-light.md), into target\installer:
#   rondell-light-<version>-x64.zip   rondell-light.exe, and Microsoft's C++ runtime DLLs for the built-in models
#   notes.md                          the release's text: its part of CHANGELOG.md, and the ZIP's SHA-256
#
#   powershell -ExecutionPolicy Bypass -File tools/installer.ps1
#
# It needs what a build needs. Nothing is signed.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = Split-Path -Parent $PSScriptRoot

function Fail($text) { Write-Output "INSTALLER FAILED $text"; exit 1 }

Push-Location $root
try {
    $meta = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
    if (-not $meta) { Fail 'cargo metadata (Cargo.lock needs the new version too: cargo check)' }
    $version = $meta.packages[0].version
    $target = $meta.target_directory

    $part = [regex]::Match([IO.File]::ReadAllText("$root\CHANGELOG.md"), "(?ms)^## $([regex]::Escape($version)) \([^\r\n]*\)\r?\n(.*?)(?=^## |\z)")
    if (-not $part.Success) { Fail "CHANGELOG.md has no part for $version" }

    # The exe names its source files (a panic's place): without the folders of the PC that builds it
    # The C++ runtime is linked in: the ZIP has no installer that could fetch it, and the exe loads its DLLs from System32 only
    $env:CARGO_ENCODED_RUSTFLAGS = ("--remap-path-prefix=$env:USERPROFILE=~", "--remap-path-prefix=$root=.", '-Ctarget-feature=+crt-static') -join [char]31
    cargo build --release --locked
    if ($LASTEXITCODE) { Fail 'cargo build' }
    $exe = Join-Path $target 'release\rondell.exe'

    $latin = [Text.Encoding]::GetEncoding(28591)
    $built = $latin.GetString([IO.File]::ReadAllBytes($exe))
    if ($built.Contains('VCRUNTIME140')) { Fail 'the exe needs the C++ runtime DLLs: it was not linked in' }

    $pack = Join-Path $target 'installer-pack'
    $out = Join-Path $target 'installer'
    foreach ($dir in $pack, $out) {
        if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
        New-Item -ItemType Directory $dir | Out-Null
    }
    $light = Join-Path $pack 'rondell-light.exe'
    Copy-Item $exe $light
    # RustyFiles' store wants <id>.exe at the ZIP's top level. The DLLs beside it are for the built-in models' llama-server
    # (src/core/builtin/server.rs clean_env), from Visual Studio's redistributable files
    $vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -all -products * -find 'VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT\vcruntime140.dll'
    $crt = $vs | Sort-Object { (Get-Item $_).VersionInfo.FileVersionRaw } | Select-Object -Last 1
    if (-not $crt) { Fail "Visual Studio's C++ redistributable files weren't found" }
    $dlls = 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll' | ForEach-Object { Join-Path (Split-Path $crt) $_ }
    $zip = Join-Path $out "rondell-light-$version-x64.zip"
    Compress-Archive -LiteralPath (@($light) + $dlls) -DestinationPath $zip -CompressionLevel Optimal

    $sum = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
    $notes = @"
$($part.Groups[1].Value.Trim())

You get it from RustyFiles: **Settings > Add-ons > Add-on store**. The ``.zip`` below is what the store downloads.

SHA-256 of ``rondell-light-$version-x64.zip``: ``$sum``
"@
    [IO.File]::WriteAllText("$out\notes.md", $notes.Replace("`r`n", "`n") + "`n")
    Write-Output "INSTALLER OK $version"
    Write-Output "$zip ($((Get-Item $zip).Length) bytes, SHA-256 $sum)"
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $null
    Pop-Location
}
