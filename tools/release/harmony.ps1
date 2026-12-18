param(
    [Parameter(Mandatory)][ValidatePattern('^[A-Za-z0-9][A-Za-z0-9.-]*$')][string]$Label,
    [Parameter()][ValidateSet('arm64-v8a','x86_64')][string[]]$Architectures = @('arm64-v8a','x86_64'),
    [Parameter()][switch]$ConfigureOnly
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Invoke-Required([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed with exit code $LASTEXITCODE" }
}

$root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
if (-not $env:JADE_DEVECO_SDK) { throw 'Set JADE_DEVECO_SDK to the official DevEco SDK default directory.' }
$sdk = (Resolve-Path -LiteralPath $env:JADE_DEVECO_SDK).Path
$ohos = Join-Path $sdk 'openharmony/native'
$hmos = Join-Path $sdk 'hms/native'
$cmake = Join-Path $ohos 'build-tools/cmake/bin/cmake.exe'
$ninja = Join-Path $ohos 'build-tools/cmake/bin/ninja.exe'
$readelf = Join-Path $ohos 'llvm/bin/llvm-readelf.exe'
$strip = Join-Path $ohos 'llvm/bin/llvm-strip.exe'
$toolchain = Join-Path $hmos 'build/cmake/hmos.toolchain.cmake'
foreach ($file in @($cmake, $ninja, $readelf, $strip, $toolchain)) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing official SDK file: $file" }
}
if (-not $env:SKIA_SOURCE_DIR -or -not (Test-Path (Join-Path $env:SKIA_SOURCE_DIR 'BUILD.gn'))) {
    throw 'Set SKIA_SOURCE_DIR to the preflighted isolated Skia source tree.'
}
if (-not $ConfigureOnly) {
    $pin = 'commit=be6e1e7c0e0aa59be3cc8fd280ea479ce2c3f000'
    $marker = Join-Path $env:SKIA_SOURCE_DIR '.jade-skia-source'
    if (-not (Test-Path -LiteralPath $marker) -or (Get-Content -LiteralPath $marker) -notcontains $pin) {
        throw 'Preflight the pinned m159.1 Skia sources before building release packages.'
    }
    if (-not $env:SKIA_GN_COMMAND -or -not (Test-Path -LiteralPath $env:SKIA_GN_COMMAND -PathType Leaf)) {
        throw 'Set SKIA_GN_COMMAND to the preflighted gn.exe.'
    }
    $tools = Join-Path $root 'target/harmony-sdk/tools'
    New-Item -ItemType Directory -Path $tools -Force | Out-Null
    $python = (Get-Command python.exe -ErrorAction Stop).Source
    $llvm = Join-Path $ohos 'llvm/bin'
    Set-Content -Encoding ascii -LiteralPath (Join-Path $tools 'ar.cmd') -Value ('@echo off', ('"{0}" %*' -f (Join-Path $llvm 'llvm-ar.exe')))
    Set-Content -Encoding ascii -LiteralPath (Join-Path $tools 'python3.cmd') -Value ('@echo off', ('"{0}" %*' -f $python))
    $env:SKIA_NINJA_COMMAND = Join-Path $tools 'ninja-limited.cmd'
    $ninjaCommand = '"{0}" -j2 %*' -f $ninja
    $env:SKIA_GN_ARGS = 'skia_use_gl=false skia_use_egl=false skia_enable_ganesh=false skia_enable_graphite=false skia_use_freetype=true skia_use_system_freetype2=false skia_use_freetype_woff2=false skia_enable_fontmgr_custom_directory=true skia_enable_fontmgr_custom_empty=true'
    $env:Path = "$tools;$llvm;$(Split-Path -Parent $ninja);$env:Path"
    $env:SDKTARGETSYSROOT = Join-Path $ohos 'sysroot'
    $env:LIBCLANG_PATH = $llvm
    $env:CLANGCC = (Join-Path $llvm 'clang.exe').Replace('\','/')
    $env:CLANGCXX = (Join-Path $llvm 'clang++.exe').Replace('\','/')
    if (-not $env:JADE_OHOS_CARGO_CACHE) { $env:JADE_OHOS_CARGO_CACHE = Join-Path $root 'target/harmony-sdk/cargo' }
}
$env:CMAKE_BUILD_PARALLEL_LEVEL = '2'
$env:CARGO_BUILD_JOBS = '2'
$staging = Join-Path $root "dist/harmony/$Label"
$types = Join-Path $root 'examples/harmony/entry/src/main/cpp/types/libjademarkdown'
foreach ($abi in $Architectures) {
    if (-not $ConfigureOnly) {
        $wrapper = @('@echo off')
        if ($abi -eq 'arm64-v8a') {
            $patch = Join-Path $PSScriptRoot 'harmony-arm-crc.py'
            $wrapper += @(('"{0}" "{1}" "%~2"' -f $python,$patch), 'if errorlevel 1 exit /b 1')
        }
        Set-Content -Encoding ascii -LiteralPath $env:SKIA_NINJA_COMMAND -Value ($wrapper + $ninjaCommand)
        $arch = if ($abi -eq 'arm64-v8a') { 'aarch64' } else { 'x86_64' }
        $targetVars = "${arch}_unknown_linux_ohos"
        [Environment]::SetEnvironmentVariable("CC_$targetVars", $env:CLANGCC)
        [Environment]::SetEnvironmentVariable("CXX_$targetVars", $env:CLANGCXX)
        [Environment]::SetEnvironmentVariable("AR_$targetVars", (Join-Path $llvm 'llvm-ar.exe').Replace('\','/'))
        $env:CARGO_ENCODED_RUSTFLAGS = "-L$([char]31)native=$(Join-Path $ohos "llvm/lib/$arch-linux-ohos")"
    }
    $build = Join-Path $root "target/harmony-sdk/$abi"
    Invoke-Required $cmake -Arguments @('-G','Ninja','-S',(Join-Path $root 'platform/harmony/cpp'),'-B',$build,
        '-DCMAKE_BUILD_TYPE=Release', "-DCMAKE_MAKE_PROGRAM=$ninja", "-DCMAKE_TOOLCHAIN_FILE=$toolchain",
        "-DOHOS_SDK_NATIVE=$ohos", "-DHMOS_SDK_NATIVE=$hmos", "-DOHOS_ARCH=$abi")
    if ($ConfigureOnly) { continue }
    Invoke-Required $cmake -Arguments @('--build',$build,'--target','jademarkdown')
    $library = Join-Path $build 'libjademarkdown.so'
    $dest = Join-Path $staging "libs/$abi"
    New-Item -ItemType Directory -Path $dest -Force | Out-Null
    $output = Join-Path $dest 'libjademarkdown.so'
    Invoke-Required $strip -Arguments @('--strip-unneeded','-o',$output,$library)
    $machine = if ($abi -eq 'arm64-v8a') { 'AArch64' } else { 'X86-64' }
    $header = Invoke-Required $readelf -Arguments @('--file-header',$output)
    $symbols = Invoke-Required $readelf -Arguments @('--dyn-syms','-W',$output)
    if (-not ($header -match "Machine:.*$machine") -or -not ($symbols -match '\bnapi_module_register\b')) {
        throw "Invalid ELF machine or Node-API import: $output"
    }
}
if ($ConfigureOnly) { return }

$typesOut = Join-Path $staging 'types/libjademarkdown'
New-Item -ItemType Directory -Path $typesOut -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $types 'index.d.ts'), (Join-Path $types 'oh-package.json5') -Destination $typesOut
Copy-Item -LiteralPath (Join-Path $root 'LICENSE'), (Join-Path $root 'LICENSE.marknative'), (Join-Path $root 'docs/developer-sdk.md') -Destination $staging
$archive = Join-Path $root "dist/JadeMarkdown-HarmonyOS-$Label.zip"
$files = @($Architectures | ForEach-Object { "libs/$_/libjademarkdown.so" })
Push-Location -LiteralPath $staging
try {
    Invoke-Required 'tar.exe' -Arguments (@('-a','-cf',$archive) + $files + @('types','LICENSE','LICENSE.marknative','developer-sdk.md'))
} finally {
    Pop-Location
}
