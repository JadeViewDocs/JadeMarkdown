# Optional Windows reader cache: remove the SVG writer, not image/font decoding.
param(
    [Parameter(Mandatory)][string]$Source,
    [Parameter(Mandatory)][string]$Output,
    [Parameter(Mandatory)][string]$LibExe,
    [Parameter(Mandatory)][string]$VcVars64,
    [Parameter(Mandatory)][string]$SkiaHeaders,
    [Parameter(Mandatory)][string]$BindingCpp
)
$ErrorActionPreference = 'Stop'
$src = (Resolve-Path -LiteralPath $Source).Path
$cpp0 = (Resolve-Path -LiteralPath $BindingCpp).Path
$stage = Join-Path ([IO.Path]::GetTempPath()) ('jade-svgnone-' + [Guid]::NewGuid().ToString('N'))
$bin = Join-Path $stage 'skia-binaries'
New-Item -ItemType Directory -Path $bin | Out-Null
Get-ChildItem -LiteralPath $src -File | Copy-Item -Destination $bin

# The base rust-skia object references the writer even when the reader never exports SVG.
# Recompile it without that one entry point; no drawing or decoding functions are stubbed.
$s = [IO.File]::ReadAllText($cpp0)
$wrapper = '(?ms)^extern "C" SkCanvas\* C_SkSVGCanvas_Make\([^\r\n]*\)\s*\{\s*return SkSVGCanvas::Make\([^\r\n]*\);\s*\}'
if ([regex]::Matches($s,$wrapper).Count -ne 1) { throw 'Unexpected pinned SVG binding' }
$cpp = Join-Path $stage 'bindings.cpp'
$obj = Join-Path $stage 'bindings-pdf-svg-free.obj'
Get-ChildItem -LiteralPath (Split-Path -Parent $cpp0) -Filter '*.h' | Copy-Item -Destination $stage
[IO.File]::WriteAllText($cpp, [regex]::Replace($s,$wrapper,''))
$argsForCompiler = @{ SkiaHeaders=$SkiaHeaders; BindingCpp=$cpp; VcVars64=$VcVars64; Output=$obj }
& (Join-Path $PSScriptRoot 'build-pdf-free-binding.ps1') @argsForCompiler | Out-Null

$native = Join-Path $bin 'skia.lib'
$writers = @(& $LibExe /NOLOGO /LIST $native | Where-Object { $_ -cmatch '[./\\]SkSVG(Canvas|Device)\.(obj|o)$' })
if ($LASTEXITCODE -or $writers.Count -ne 2) { throw 'Unexpected pinned SVG writer archive' }
$trimmed = Join-Path $stage 'no-svg.lib'
& $LibExe /NOLOGO "/OUT:$trimmed" "/REMOVE:$($writers[0])" "/REMOVE:$($writers[1])" $native
if ($LASTEXITCODE) { throw 'Could not remove the SVG writers' }
Copy-Item -LiteralPath $trimmed -Destination $native -Force

$glue = Join-Path $bin 'skia-bindings.lib'
$old = @(& $LibExe /NOLOGO /LIST $glue | Where-Object { $_ -match 'pdf.free|bindings.*no.pdf' })
if ($LASTEXITCODE -or $old.Count -ne 1) { throw 'Expected a cache with the PDF-free C++ glue' }
$rest = Join-Path $stage 'bindings-rest.lib'
& $LibExe /NOLOGO "/OUT:$rest" "/REMOVE:$($old[0])" $glue
if ($LASTEXITCODE) { throw 'Could not remove the previous binding TU' }
& $LibExe /NOLOGO "/OUT:$glue" $rest $obj
if ($LASTEXITCODE) { throw 'Could not add the lean binding TU' }
& tar.exe -czf $Output -C $stage skia-binaries
if ($LASTEXITCODE) { throw 'Could not pack the native archive' }
