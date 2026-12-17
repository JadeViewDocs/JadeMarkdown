# Recompile only rust-skia's base binding TU, with the same Skia headers and no SK_SUPPORT_PDF.
param(
  [Parameter(Mandatory)][string]$SkiaHeaders,
  [Parameter(Mandatory)][string]$BindingCpp,
  [Parameter(Mandatory)][string]$VcVars64,
  [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference='Stop'
$headers=(Resolve-Path -LiteralPath $SkiaHeaders).Path
$cpp=(Resolve-Path -LiteralPath $BindingCpp).Path
$envScript=(Resolve-Path -LiteralPath $VcVars64).Path
$out=[IO.Path]::GetFullPath($Output)
foreach($path in @($headers,$cpp,$envScript,$out)) {
  if($path -match '[\r\n%!]') {throw 'Unsupported compiler path'}
}
if(!(Test-Path -LiteralPath (Join-Path $headers 'include/core/SkCanvas.h')) -or
   !(Test-Path -LiteralPath (Join-Path $headers 'modules/skcms/skcms.h'))){throw 'Missing pinned Skia headers'}
$bat=Join-Path ([IO.Path]::GetTempPath()) ('jade-skia-binding-'+[Guid]::NewGuid().ToString('N')+'.cmd')
@(
  ('@call "'+$envScript+'" >nul || exit /b 1'),
  ('@cl.exe /nologo /utf-8 /c /O2 /MD /EHsc /Gy /bigobj /std:c++20 /Zc:__cplusplus /DSK_CODEC_DECODES_JPEG /DSK_CODEC_ENCODES_JPEG /DSK_FONTMGR_DIRECTWRITE_AVAILABLE /DSK_FONTMGR_GDI_AVAILABLE /I"'+$headers+'" /Fo"'+$out+'" "'+$cpp+'"')
) | Set-Content -LiteralPath $bat -Encoding ascii
try {
  & cmd.exe /d /c $bat
  if($LASTEXITCODE){throw "MSVC binding compilation failed: $LASTEXITCODE"}
} finally {
  Remove-Item -LiteralPath $bat -ErrorAction SilentlyContinue
}
Get-Item -LiteralPath $out
