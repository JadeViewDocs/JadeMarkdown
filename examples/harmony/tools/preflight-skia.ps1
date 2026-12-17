[CmdletBinding()]
param(
  [Parameter(Mandatory)][string]$SdkNative,
  [Parameter(Mandatory)][string]$SkiaSource,
  [string]$Gn,
  [ValidateSet('x86_64', 'aarch64')][string]$Arch = 'x86_64'
)

$ErrorActionPreference = 'Stop'
$target = "$Arch-unknown-linux-ohos"
$triple = "$Arch-linux-ohos"
$wanted = 'be6e1e7c0e0aa59be3cc8fd280ea479ce2c3f000'
$required = [ordered]@{
  'Official SDK C/C++' = Join-Path $SdkNative 'llvm/bin/clang++.exe'
  'Official SDK libclang' = Join-Path $SdkNative 'llvm/bin/libclang.dll'
  'Official SDK Ninja' = Join-Path $SdkNative 'build-tools/cmake/bin/ninja.exe'
  'SDK C++ ABI' = Join-Path $SdkNative "llvm/lib/$triple/libc++abi.a"
  'SDK Window' = Join-Path $SdkNative "sysroot/usr/lib/$triple/libnative_window.so"
  'SDK native buffers' = Join-Path $SdkNative "sysroot/usr/lib/$triple/libnative_buffer.so"
  'SDK Node-API' = Join-Path $SdkNative "sysroot/usr/lib/$triple/libace_napi.z.so"
  'Skia source' = Join-Path $SkiaSource 'BUILD.gn'
  'HarfBuzz' = Join-Path $SkiaSource 'third_party/externals/harfbuzz/src/hb.h'
  'ICU' = Join-Path $SkiaSource 'third_party/externals/icu/source/common/unicode/utypes.h'
  'FreeType' = Join-Path $SkiaSource 'third_party/externals/freetype/include/freetype/freetype.h'
  'JPEG' = Join-Path $SkiaSource 'third_party/externals/libjpeg-turbo/CMakeLists.txt'
  'PNG' = Join-Path $SkiaSource 'third_party/externals/libpng/png.h'
  'zlib' = Join-Path $SkiaSource 'third_party/externals/zlib/zlib.h'
}
if (-not $Gn) { $Gn = Join-Path $SkiaSource 'bin/gn.exe' }
$required['GN'] = $Gn
$issues = @()
foreach ($item in $required.GetEnumerator()) {
  $ok = Test-Path -LiteralPath $item.Value
  if (-not $ok) { $issues += $item.Key }
  [PSCustomObject]@{Verified=$ok; Component=$item.Key; Path=$item.Value}
}
if ((rustup target list --installed) -notcontains $target) {
  $issues += "Rust target $target"
}
if (Test-Path -LiteralPath (Join-Path $SkiaSource '.git')) {
  $rev = (git -C $SkiaSource rev-parse HEAD).Trim()
  if ($rev -ne $wanted) { $issues += "unexpected Skia revision $rev" }
  "Skia revision: $rev"
} else {
  $issues += 'm159.1 Git revision not verified'
}
if ($issues.Count -gt 0) {
  Write-Warning ('Not ready: ' + ($issues -join ', '))
  exit 2
}
'Preflight passed. No downloads or builds were performed.'
