# Build the optional Windows x64 D3D12 Reader with the two pinned native optimizations.
# No downloads, Skia full build or modification of the upstream cache/source.
param(
  [Parameter(Mandatory)][string]$UpstreamSkia,
  [Parameter(Mandatory)][string]$SkiaSource,
  [Parameter(Mandatory)][string]$D3D12MemoryAllocatorHeader
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$native = (Resolve-Path -LiteralPath $UpstreamSkia).Path
$source = (Resolve-Path -LiteralPath $SkiaSource).Path
$header = (Resolve-Path -LiteralPath $D3D12MemoryAllocatorHeader).Path
$library = Join-Path $native 'skia.lib'
$key = (Get-Content -Raw -LiteralPath (Join-Path $native 'key.txt')).Trim()
$cl = (Get-Command cl.exe -ErrorAction Stop).Source
$lib = (Get-Command lib.exe -ErrorAction Stop).Source
function Run-Native([string]$Tool, [string[]]$ToolArgs) {
  & $Tool @ToolArgs
  if ($LASTEXITCODE) { throw "$Tool exited with $LASTEXITCODE" }
}
function Expect-Hash([string]$File, [string]$Expected) {
  if ((Get-FileHash -LiteralPath $File).Hash -ne $Expected) { throw "Unexpected pinned file: $File" }
}
if ($key -ne '3efd44b091e3bab76a56-x86_64-pc-windows-msvc-d3d-ganesh-jpegd-jpege-pdf-textlayout') {
  throw 'Use the official 0.159.0 Windows x64 D3D12/Paragraph/PDF binary cache'
}
Expect-Hash $library '8137A810FDDDEBE8FD3F0110595FDC656ABCC8F4B3330F718584B98C109C5A30'
Expect-Hash $header '2B9EDEF9D86C14C54225744F9BA729EA5E8DAB361B046D671498F667118D7216'
$commit = (Run-Native 'git.exe' @('-C',$source,'rev-parse','HEAD')).Trim()
if ($commit -ne 'be6e1e7c0e0aa59be3cc8fd280ea479ce2c3f000') { throw 'Use pinned Skia tag m159.1' }
Run-Native 'git.exe' @('-C',$source,'diff','--quiet','HEAD','--','include','src','modules')

$target = Join-Path $repo 'target\reader-d3d12-dxbc'
$work = Join-Path $target 'native-cache'
$bin = Join-Path $work 'skia-binaries'
New-Item -ItemType Directory -Path $bin -Force | Out-Null
$src = Join-Path $source 'src\gpu\ganesh\d3d\GrD3DAMDMemoryAllocator.cpp'
$old = '    allocatorDesc.pDevice = device;'
$cpp = Get-Content -Raw -Encoding utf8 -LiteralPath $src
if (([regex]::Matches($cpp,[regex]::Escape($old))).Count -ne 1) { throw 'Unexpected allocator source' }
$patch = Join-Path $work 'GrD3DAMDMemoryAllocator.cpp'
$allocator = Join-Path $work 'jade_d3d_allocator16.obj'
$nativeFlags = @('/nologo','/std:c++20','/O2','/EHsc','/MD','/DNOMINMAX',
  '/DWIN32_LEAN_AND_MEAN','/Zc:__cplusplus','/DSK_BUILD_FOR_WIN','/DSK_DISABLE_TRACING',
  '/DSK_GANESH','/DSK_DIRECT3D','/DSK_ENABLE_SKSL',"/I$source")
function Replace-Exact([string]$FileText, [string]$Before, [string]$After) {
  if (([regex]::Matches($FileText,[regex]::Escape($Before))).Count -ne 1) {
    throw "Unexpected pinned source near $Before"
  }
  $FileText.Replace($Before,$After)
}
$utf8 = [Text.UTF8Encoding]::new($false)
$old = '    allocatorDesc.pDevice = device;'
$cpp = Get-Content -Raw -Encoding utf8 -LiteralPath $src
[IO.File]::WriteAllText($patch,(Replace-Exact $cpp $old ($old+[char]10+'    allocatorDesc.PreferredBlockSize = 16ull * 1024 * 1024;')),$utf8)
$includes = Split-Path -Parent $header
Run-Native $cl ($nativeFlags + @('/c','/DNDEBUG',"/I$includes","/Fo$allocator",$patch))

$shaderSrc = Join-Path $source 'src\gpu\ganesh\d3d\GrD3DPipelineStateBuilder.cpp'
$shaderPatch = Join-Path $work 'GrD3DPipelineStateBuilder.cpp'
$shaderObj = Join-Path $work 'jade_d3d_dxbc.obj'
$cacheDir = Join-Path $PSScriptRoot 'skia'
$cpp = (Get-Content -Raw -Encoding utf8 -LiteralPath $shaderSrc).Replace("`r`n","`n")
$old = 'using namespace skia_private;'
$cpp = Replace-Exact $cpp $old ('#include "JadeD3DDxbcCache.h"'+"`n`n"+$old)
$old = '    compileFlags |= D3DCOMPILE_PACK_MATRIX_ROW_MAJOR;'
$lookup = ('',
            '    // The dedicated Reader GPU worker releases this in-memory bytecode when it exits.',
            '    static thread_local jade_skia::DxbcCache bytecode;',
            '    if (auto cached = bytecode.find(hlsl, kind, compileFlags)) {',
            '        return cached;',
            '    }') -join "`n"
$cpp = Replace-Exact $cpp $old ($old+"`n"+$lookup)
$boundary = "`n    return shader;`n}`n`nbool GrD3DPipelineStateBuilder::loadHLSLFromCache"
$store = ('',
           '    if (SUCCEEDED(hr) && shader) {',
           '        bytecode.store(hlsl, kind, compileFlags, shader);',
           '    }') -join "`n"
$cpp = Replace-Exact $cpp $boundary ($store+$boundary)
[IO.File]::WriteAllText($shaderPatch,$cpp,$utf8)
Run-Native $cl ($nativeFlags + @('/c','/DNDEBUG',"/I$cacheDir","/Fo$shaderObj",$shaderPatch))

$testSrc = Join-Path $cacheDir 'dxbc-cache-test.cpp'
$testApp = Join-Path $work 'dxbc-cache-test.exe'
$testObj = Join-Path $work 'dxbc-cache-test.obj'
Run-Native $cl ($nativeFlags + @("/Fo$testObj","/Fe$testApp",$testSrc,'d3dcompiler.lib'))
Run-Native $testApp @()

$members = @(Run-Native $lib @('/NOLOGO','/LIST',$library) |
  Where-Object { $_ -match '^obj/src/gpu/ganesh/d3d/gpu\.(GrD3DAMDMemoryAllocator|GrD3DPipelineStateBuilder)\.obj$' })
if ($members.Count -ne 2) { throw 'Cannot identify the pinned D3D12 archive members' }
$rest = Join-Path $work 'skia-original-rest.lib'
$removals = @($members | ForEach-Object { "/REMOVE:$_" })
Run-Native $lib (@('/NOLOGO',"/OUT:$rest") + $removals + $library)
Run-Native $lib @('/NOLOGO',("/OUT:"+(Join-Path $bin 'skia.lib')),$rest,$allocator,$shaderObj)
Get-ChildItem -LiteralPath $native -File | Where-Object Name -ne 'skia.lib' | Copy-Item -Destination $bin
$archive = Join-Path $work 'd3d12-skia-tuned.tar.gz'
Run-Native 'tar.exe' @('-czf',$archive,'-C',$work,'skia-binaries')
$prior = $env:SKIA_BINARIES_URL
Push-Location -LiteralPath $repo
try {
  $env:SKIA_BINARIES_URL = 'file://' + $archive.Replace('\','/')
  Run-Native 'cargo.exe' @('build','--release','--locked','--target','x86_64-pc-windows-msvc',
    '--features','reader-d3d12','--example','reader','--target-dir',$target)
} finally {
  $env:SKIA_BINARIES_URL = $prior
  Pop-Location
}
(Get-Item -LiteralPath (Join-Path $target 'x86_64-pc-windows-msvc\release\examples\reader.exe')).FullName
