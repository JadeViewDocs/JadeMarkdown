# Build a Windows x64 cache whose ICU calls go to the Windows SDK's icu.dll.
# Start with the PDF-free, pinned rust-skia 0.159.0 archive. This is optional:
# the normal Cargo build and non-Windows hosts keep their existing ICU setup.
param(
  [Parameter(Mandatory)][string]$Source,
  [Parameter(Mandatory)][string]$Output,
  [Parameter(Mandatory)][string]$LibExe,
  [Parameter(Mandatory)][string]$IcuImportLib
)
$ErrorActionPreference = 'Stop'

function Invoke-Native([string]$Exe, [string[]]$ArgsList) {
  & $Exe @ArgsList
  if ($LASTEXITCODE) { throw "$Exe exited with $LASTEXITCODE" }
}

$toolPath = Split-Path -Parent (Resolve-Path -LiteralPath $LibExe).Path
$sourcePath = (Resolve-Path -LiteralPath $Source).Path
$icuImport = (Resolve-Path -LiteralPath $IcuImportLib).Path
$icuArchive = Join-Path $sourcePath 'skunicode_icu.lib'
$stage = Join-Path ([IO.Path]::GetTempPath()) ('jade-system-icu-' + [Guid]::NewGuid().ToString('N'))
$bin = Join-Path $stage 'skia-binaries'
New-Item -ItemType Directory $bin | Out-Null
Get-ChildItem -LiteralPath $sourcePath -File | Copy-Item -Destination $bin

# Keep only Skia's Unicode adapters, not the static ICU implementation or data loader.
$members = @(Invoke-Native $LibExe @('/NOLOGO','/LIST',$icuArchive) |
  Where-Object { $_ -match '^obj/third_party/' })
if ($members.Count -ne 447) { throw 'Unexpected pinned Skia ICU archive' }
$rsp = Join-Path $stage 'trim.rsp'
$adapter = Join-Path $stage 'adapter.lib'
@('/NOLOGO',('/OUT:"'+$adapter+'"'),('"'+$icuArchive+'"')) +
  @($members | ForEach-Object { '/REMOVE:"'+$_+'"' }) |
  Set-Content -LiteralPath $rsp -Encoding ascii
Invoke-Native $LibExe @("@$rsp")

# The pinned adapters refer to C symbols with an ICU 78 suffix. The Windows
# import library exposes the stable API without suffixes. Tail calls preserve
# the x64 argument registers and stack, avoiding duplicate function signatures.
$symbols = @(Invoke-Native (Join-Path $toolPath 'dumpbin.exe') @('/symbols',$adapter) |
  ForEach-Object { if ($_ -match 'UNDEF.*External\s+\|\s+([A-Za-z]\w*)_78\s*$') { $Matches[1] } } |
  Sort-Object -Unique)
if ($symbols.Count -ne 32) { throw 'Unexpected pinned Skia ICU API surface' }
$asm = Join-Path $stage 'aliases.asm'
$obj = Join-Path $stage 'aliases.obj'
$lines = @('.code')
foreach ($name in $symbols) {
  $alias = $name + '_78'
  $lines += @(('EXTERN ' + $name + ':PROC'), "$alias PROC", "  jmp $name", "$alias ENDP")
}
[IO.File]::WriteAllLines($asm, $lines + 'END')
Invoke-Native (Join-Path $toolPath 'ml64.exe') @('/nologo','/c',"/Fo$obj",$asm)

# Keep the two existing entry points but never replace the operating system's
# preloaded Unicode data. One marker byte is enough for rust-skia include_bytes!.
$stub = Join-Path $stage 'icu_stub.cpp'
$stubObj = Join-Path $stage 'icu_stub.obj'
@('bool SkLoadICU() { return true; }',
  'extern "C" void C_SetICU(const void*) {}') | Set-Content -LiteralPath $stub -Encoding ascii
Invoke-Native (Join-Path $toolPath 'cl.exe') @('/nologo','/c','/O2','/Gy',"/Fo$stubObj",$stub)
Invoke-Native $LibExe @('/NOLOGO',('/OUT:'+(Join-Path $bin 'skunicode_icu.lib')),$adapter,$icuImport,$obj,$stubObj)
[IO.File]::WriteAllBytes((Join-Path $bin 'icudtl.dat'),[byte[]]@(0))
Invoke-Native 'tar.exe' @('-czf',$Output,'-C',$stage,'skia-binaries')
