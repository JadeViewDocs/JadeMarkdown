# Repack the pinned CPU/Paragraph Windows cache without its separate PDF object files.
# This is object-level trimming, not a custom GN source build.
param(
  [Parameter(Mandatory)][string]$Source,
  [Parameter(Mandatory)][string]$Output,
  [Parameter(Mandatory)][string]$LibExe,
  [Parameter(Mandatory)][string]$BindingObject
)
$ErrorActionPreference='Stop'
$sourcePath=(Resolve-Path -LiteralPath $Source).Path
if(!(Test-Path -LiteralPath (Join-Path $sourcePath 'skia.lib') -PathType Leaf)){throw 'Missing skia.lib'}
$stage=Join-Path ([IO.Path]::GetTempPath()) ('jade-skia-trim-'+[Guid]::NewGuid().ToString('N'))
$archive=Join-Path $stage 'skia-binaries'
New-Item -ItemType Directory -Path $archive | Out-Null
Get-ChildItem -LiteralPath $sourcePath -File | Copy-Item -Destination $archive
$original=Join-Path $sourcePath 'skia.lib'
$target=Join-Path $archive 'skia.lib'
$members=@(& $LibExe /NOLOGO /LIST $original | Where-Object { $_ -match '^obj[\\/]src[\\/]pdf[\\/]' })
if($LASTEXITCODE -or !$members.Count){throw 'No PDF objects found; refusing to report a trim'}
$rsp=Join-Path $stage 'trim.rsp'
@('/NOLOGO',('/OUT:"'+$target+'"'),('"'+$original+'"'))+@($members|ForEach-Object {'/REMOVE:"'+$_+'"'}) | Set-Content -LiteralPath $rsp -Encoding ascii
& $LibExe "@$rsp"
if($LASTEXITCODE){throw 'lib.exe trim failed'}
$after=@(& $LibExe /NOLOGO /LIST $target | Where-Object { $_ -match '^obj[\\/]src[\\/]pdf[\\/]' })
if($LASTEXITCODE -or $after.Count){throw 'PDF members remain in the trimmed archive'}
# The upstream C++ glue includes PDF calls in its base object. Replace only that member
# with the same version of bindings.cpp compiled without SK_SUPPORT_PDF.
$originalGlue=Join-Path $sourcePath 'skia-bindings.lib'
$base=@(& $LibExe /NOLOGO /LIST $originalGlue | Where-Object { $_ -match '(^|[\\/-])bindings\.(o|obj)$' })
if($LASTEXITCODE -or $base.Count -ne 1){throw 'Cannot identify the base C++ binding object'}
$rest=Join-Path $stage 'glue-rest.lib'
$glue=Join-Path $archive 'skia-bindings.lib'
& $LibExe /NOLOGO "/OUT:$rest" "/REMOVE:$($base[0])" $originalGlue
if($LASTEXITCODE){throw 'Could not remove PDF-enabled C++ glue'}
& $LibExe /NOLOGO "/OUT:$glue" $rest $BindingObject
if($LASTEXITCODE){throw 'Could not add the PDF-free C++ glue'}
$archiveSize=(Get-Item -LiteralPath $target).Length
$total=(Get-ChildItem -LiteralPath $archive -Filter '*.lib' -File | Measure-Object Length -Sum).Sum
& tar.exe -czf $Output -C $stage 'skia-binaries'
if($LASTEXITCODE){throw 'tar failed'}
[pscustomobject]@{ Original=(Get-Item -LiteralPath $original).Length; Trimmed=$archiveSize; TotalLibs=$total; Removed=$members.Count; Output=$Output }
