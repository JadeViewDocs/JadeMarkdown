# Rebuild the pinned HarfBuzz object for size without disabling shaping features.
# Run in an x64 VS Developer PowerShell. -Source is the unpacked system-ICU Skia cache.
param(
    [Parameter(Mandatory)][string]$Source,
    [Parameter(Mandatory)][string]$HarfBuzz,
    [Parameter(Mandatory)][string]$SkiaConfig,
    [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = 'Stop'
$src = (Resolve-Path -LiteralPath $Source).Path
$hb = Join-Path (Resolve-Path -LiteralPath $HarfBuzz).Path 'src/harfbuzz.cc'
$config = (Resolve-Path -LiteralPath $SkiaConfig).Path
$stage = Join-Path ([IO.Path]::GetTempPath()) ('jade-harfbuzz-size-' + [Guid]::NewGuid().ToString('N'))
$bin = Join-Path $stage 'skia-binaries'
New-Item -ItemType Directory -Path $bin | Out-Null
Get-ChildItem -LiteralPath $src -File | Copy-Item -Destination $bin
Copy-Item -LiteralPath $config -Destination (Join-Path $stage 'config-override.h')

# Use the same feature defines as pinned Skia. The difference is size-oriented code generation.
$obj = Join-Path $stage 'harfbuzz-size.obj'
& cl.exe /nologo /c /O1 /Gy /Gw /MD /bigobj /utf-8 /std:c++17 /DNDEBUG /DHAVE_OT /DHAVE_CONFIG_OVERRIDE_H /DHB_NO_FALLBACK_SHAPE /DHB_NO_WIN1256 /DHB_NO_VISIBILITY "/I$stage" "/Fo$obj" $hb
if ($LASTEXITCODE) { throw 'HarfBuzz compilation failed' }

# HarfBuzz lives in the shaper archive. Keep the Skia adapters (including SkShaper_harfbuzz)
# and remove only the pinned upstream HarfBuzz objects.
$target = Join-Path $bin 'skshaper.lib'
$adapter = Join-Path $stage 'skshaper-adapter.lib'
$members = @(& lib.exe /NOLOGO /LIST $target | Where-Object { $_ -cmatch '[\\/]harfbuzz\.hb-|[\\/]harfbuzz\.VARC' })
if ($LASTEXITCODE -or $members.Count -lt 40) { throw 'Unexpected HarfBuzz archive' }
$rsp = Join-Path $stage 'harfbuzz.rsp'
@('/NOLOGO',('/OUT:"'+$adapter+'"'),('"'+$target+'"')) +
    @($members | ForEach-Object { '/REMOVE:"'+$_+'"' }) |
    Set-Content -LiteralPath $rsp -Encoding ascii
& lib.exe "@$rsp"
if ($LASTEXITCODE) { throw 'Could not isolate the Skia adapters' }
& lib.exe /NOLOGO "/OUT:$target" $adapter $obj
if ($LASTEXITCODE) { throw 'Could not link the rebuilt HarfBuzz archive' }
& tar.exe -czf $Output -C $stage skia-binaries
if ($LASTEXITCODE) { throw 'Could not pack the Skia archive' }
