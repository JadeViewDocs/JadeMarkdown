# Prepare the pinned Windows x64 release cache. Run in x64 VS Developer PowerShell.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$UpstreamSkia,
    [Parameter(Mandatory)][string]$SkiaSource,
    [Parameter(Mandatory)][string]$HarfBuzzSource,
    [Parameter(Mandatory)][string]$BindingCpp,
    [switch]$KeepSvg,
    [string]$SkiaHarfBuzzConfig
)

$ErrorActionPreference = 'Stop'
if ($env:VSCMD_ARG_TGT_ARCH -ne 'x64') { throw 'Use an x64 VS Developer PowerShell.' }
$root = Split-Path -Parent $PSScriptRoot
$skia = (Resolve-Path -LiteralPath $SkiaSource).Path
$hb = (Resolve-Path -LiteralPath $HarfBuzzSource).Path
$upstream = (Resolve-Path -LiteralPath $UpstreamSkia).Path
$binding = (Resolve-Path -LiteralPath $BindingCpp).Path
$config = if ($SkiaHarfBuzzConfig) {
    (Resolve-Path -LiteralPath $SkiaHarfBuzzConfig).Path
} else {
    Join-Path $skia 'third_party/harfbuzz/config-override.h'
}
$vcvars = Join-Path $env:VCINSTALLDIR 'Auxiliary/Build/vcvars64.bat'
$sdkLib = Join-Path $env:WindowsSdkDir ('Lib/' + $env:WindowsSDKVersion.TrimEnd('\', '/') + '/um/x64/icu.lib')
$lib = (Get-Command lib.exe).Source
foreach ($file in @($config, $vcvars, $sdkLib, (Join-Path $upstream 'skia.lib'))) {
    if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing required file: $file" }
}

$outDir = Join-Path $root 'target/skia/windows-x64'
New-Item -ItemType Directory -Path $outDir -Force | Out-Null
$work = Join-Path $outDir ('prepare-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null

function Expand-Stage([string]$Archive) {
    $dir = Join-Path $work ([IO.Path]::GetFileNameWithoutExtension($Archive))
    New-Item -ItemType Directory -Path $dir | Out-Null
    & tar.exe -xf $Archive -C $dir | Out-Host
    if ($LASTEXITCODE) { throw "Could not extract $Archive" }
    return (Join-Path $dir 'skia-binaries')
}

# Keep platform substitutions and optional features as separate cache stages.
$glue = Join-Path $work 'bindings-no-pdf.obj'
$pdfFree = Join-Path $work 'pdf-free.tar.gz'
$systemIcu = Join-Path $work 'system-icu.tar.gz'
$compactHb = Join-Path $work 'compact-harfbuzz.tar.gz'
& (Join-Path $PSScriptRoot 'build-pdf-free-binding.ps1') -SkiaHeaders $skia -BindingCpp $binding -VcVars64 $vcvars -Output $glue
& (Join-Path $PSScriptRoot 'trim-skia.ps1') -Source $upstream -Output $pdfFree -LibExe $lib -BindingObject $glue
& (Join-Path $PSScriptRoot 'build-windows-system-icu.ps1') -Source (Expand-Stage $pdfFree) -Output $systemIcu -LibExe $lib -IcuImportLib $sdkLib
& (Join-Path $PSScriptRoot 'build-size-optimized-harfbuzz.ps1') -Source (Expand-Stage $systemIcu) -HarfBuzz $hb -SkiaConfig $config -Output $compactHb

if ($KeepSvg) {
    $ready = Join-Path $outDir 'base-svg.tar.gz'
    Copy-Item -LiteralPath $compactHb -Destination $ready -Force
} else {
    $ready = Join-Path $outDir 'base.tar.gz'
    $withoutSvg = Join-Path $work 'no-svg.tar.gz'
    & (Join-Path $PSScriptRoot 'trim-svg-export.ps1') -Source (Expand-Stage $compactHb) -Output $withoutSvg -LibExe $lib -VcVars64 $vcvars -SkiaHeaders $skia -BindingCpp $binding
    Copy-Item -LiteralPath $withoutSvg -Destination $ready -Force
}
# Remove only this successful invocation's intermediate files.
$resolvedRoot = (Resolve-Path -LiteralPath $outDir).Path.TrimEnd('') + ''
$resolvedWork = (Resolve-Path -LiteralPath $work).Path
if (!$resolvedWork.StartsWith($resolvedRoot, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Refusing to clean an unexpected staging directory.'
}
Remove-Item -LiteralPath $resolvedWork -Recurse -Force
Get-Item -LiteralPath $ready
