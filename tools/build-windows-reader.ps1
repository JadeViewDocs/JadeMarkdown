# Windows x64 CPU reader: geometric shadows are opt-in.
# Run in an x64 Visual Studio Developer PowerShell.
[CmdletBinding()]
param(
    [string]$BaseCache,
    [string]$SkiaSource,
    [switch]$EnableShadows
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (!$BaseCache) { $BaseCache = Join-Path $root 'target/skia/windows-x64/base.tar.gz' }
if (!(Test-Path -LiteralPath $BaseCache -PathType Leaf)) {
    throw 'Missing Windows release cache. Run tools/prepare-windows-skia.ps1 first.'
}
$cache = (Resolve-Path -LiteralPath $BaseCache).Path

function New-ShadowFreeCache([string]$Archive, [string]$Source) {
    if (!$Source) { throw 'Pass -SkiaSource with the pinned Skia source checkout.' }
    if ($env:VSCMD_ARG_TGT_ARCH -ne 'x64') { throw 'Use an x64 VS Developer PowerShell.' }
    $sourceRoot = (Resolve-Path -LiteralPath $Source).Path
    $body = [IO.File]::ReadAllText((Join-Path $sourceRoot 'src/utils/SkShadowUtils.cpp'))
    # Keep the virtual CPU draw entry point for ABI compatibility; leave other canvas ops alone.
    $signature = 'void SkDevice::drawShadow(SkCanvas* canvas, const SkPath& path, const SkDrawShadowRec& rec)'
    $draw = '(?ms)^' + [regex]::Escape($signature) + ' \{.*?^\}\r?\s*\z'
    if ([regex]::Matches($body, $draw).Count -ne 1) { throw 'Unexpected Skia shadow source layout.' }

    $stage = Join-Path ([IO.Path]::GetTempPath()) ('jade-shadow-off-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $stage | Out-Null
    & tar.exe -xzf $Archive -C $stage
    if ($LASTEXITCODE) { throw 'Could not extract Skia cache.' }

    $cpp = Join-Path $stage 'SkShadowUtils.cpp'
    $obj = Join-Path $stage 'SkShadowUtils-disabled.obj'
    $patched = [regex]::Replace($body, $draw, 'void SkDevice::drawShadow(SkCanvas*, const SkPath&, const SkDrawShadowRec&) {}' + [Environment]::NewLine)
    [IO.File]::WriteAllText($cpp, $patched)
    & cl.exe /nologo /c /O2 /Gy /Gw /MD /std:c++20 /DNDEBUG /DSK_BUILD_FOR_WIN "/I$sourceRoot" "/Fo$obj" $cpp | Out-Host
    if ($LASTEXITCODE) { throw 'Could not compile the shadow-free entry point.' }

    $native = Join-Path $stage 'skia-binaries/skia.lib'
    $member = @(& lib.exe /NOLOGO /LIST $native | Where-Object { $_ -cmatch '\.SkShadowUtils\.obj$' })
    if ($LASTEXITCODE -or $member.Count -ne 1) { throw 'Expected an unmodified SkShadowUtils object in the base cache.' }
    $trimmed = Join-Path $stage 'skia.lib'
    & lib.exe /NOLOGO "/OUT:$trimmed" "/REMOVE:$($member[0])" $native $obj | Out-Host
    if ($LASTEXITCODE) { throw 'Could not replace the Skia shadow object.' }
    Copy-Item -LiteralPath $trimmed -Destination $native -Force
    $output = Join-Path $stage 'skia-no-shadows.tar.gz'
    & tar.exe -czf $output -C $stage skia-binaries
    if ($LASTEXITCODE) { throw 'Could not pack the shadow-free Skia cache.' }
    return $output
}

if (!$EnableShadows) { $cache = New-ShadowFreeCache $cache $SkiaSource }
$mode = if ($EnableShadows) { 'on' } else { 'off' }
$target = Join-Path $root "target/windows-reader-shadow-$mode"
$settings = @{
    SKIA_BINARIES_URL = 'file://' + $cache
    CARGO_TARGET_DIR = $target
    CARGO_PROFILE_RELEASE_OPT_LEVEL = 'z'
    CARGO_PROFILE_RELEASE_LTO = 'fat'
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '1'
    CARGO_PROFILE_RELEASE_PANIC = 'abort'
    CARGO_PROFILE_RELEASE_STRIP = 'symbols'
}
$old = @{}
Push-Location $root
try {
    foreach ($name in $settings.Keys) {
        $old[$name] = [Environment]::GetEnvironmentVariable($name)
        [Environment]::SetEnvironmentVariable($name, $settings[$name])
    }
    Write-Host "Skia geometric shadows: $mode (Windows x64)"
    Write-Host "Skia cache: $cache"
    & cargo build --release --locked --target x86_64-pc-windows-msvc --no-default-features --example reader
    if ($LASTEXITCODE) { throw 'Could not build JadeMarkdown reader example.' }
    Get-Item -LiteralPath (Join-Path $target 'x86_64-pc-windows-msvc/release/examples/reader.exe')
} finally {
    Pop-Location
    foreach ($name in $old.Keys) { [Environment]::SetEnvironmentVariable($name, $old[$name]) }
}
