param(
    [Parameter(Mandatory)][ValidateSet('x86','x64','arm64')][string]$Architecture,
    [Parameter(Mandatory)][ValidatePattern('^[A-Za-z0-9][A-Za-z0-9.-]*$')][string]$Label,
    [Parameter()][string]$LibraryDirectory,
    [Parameter()][switch]$VerifyOnly
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Invoke-Required([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed with exit code $LASTEXITCODE" }
}

$root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$project = Join-Path $root 'platform/windows/sdk'
$manifest = Join-Path $project 'Cargo.toml'
$header = Join-Path $project 'include/jade_markdown.h'
$readme = Join-Path $project 'README.md'
$smoke = Join-Path $root 'examples/windows/c-sdk/smoke.c'
$fixture = Join-Path $root 'tests/fixtures/sdk-load'
if ($VerifyOnly -and -not $LibraryDirectory) { throw 'Specify the extracted Windows SDK using -LibraryDirectory.' }
foreach ($file in @($manifest, $header, $readme, $smoke, (Join-Path $fixture 'document.md'), (Join-Path $fixture 'pixel.png'))) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing SDK input: $file" }
}

$triple = @{x86='i686';x64='x86_64';arm64='aarch64'}[$Architecture] + '-pc-windows-msvc'
$vcArch = if ($Architecture -eq 'x64') { 'amd64' } else { $Architecture }
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$install = Invoke-Required $vswhere -Arguments @('-latest','-products','*','-property','installationPath')
$nativeArm = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq 'Arm64'
$devShell = Join-Path $install 'Common7/Tools/Launch-VsDevShell.ps1'
if ($nativeArm -and $Architecture -eq 'arm64') {
    & $devShell -Arch arm64 -SkipAutomaticLocation
} else {
    & $devShell -Arch $vcArch -HostArch amd64 -SkipAutomaticLocation
}
if ($Architecture -eq 'arm64' -and (-not $env:VCToolsVersion -or [version]$env:VCToolsVersion -lt [version]'14.51')) {
    throw 'The ARM64 Skia prebuilt needs a newer MSVC ARM64 STL (14.51+). Use the maintained Windows-on-ARM runner or update ARM64 Build Tools.'
}
Get-Command cl.exe, dumpbin.exe -ErrorAction Stop | Out-Null
$env:CARGO_BUILD_JOBS = '2'
$target = if ($env:CARGO_TARGET_DIR) { [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR) } else { Join-Path $root 'target/windows-sdk' }
if ($LibraryDirectory) {
    $release = (Resolve-Path -LiteralPath $LibraryDirectory).Path
} else {
    $build = @('build','--release','--locked','--manifest-path',$manifest,'--target',$triple,'--target-dir',$target)
    # rust-skia 0.159 publishes no 32-bit Windows binary cache. Build that target from source.
    if ($Architecture -eq 'x86') {
        # VS prepends its own Clang. Keep the x86 binding compiler, resource
        # headers and Skia's standalone LLVM in one installation.
        $llvm = if ($env:LLVM_HOME) { $env:LLVM_HOME } else { Join-Path $env:ProgramFiles 'LLVM' }
        $llvmBin = Join-Path $llvm 'bin'
        $clang = Join-Path $llvmBin 'clang.exe'
        foreach ($file in @($clang, (Join-Path $llvmBin 'clang-cl.exe'), (Join-Path $llvmBin 'libclang.dll'))) {
            if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
                throw "Windows x86 SDK source builds need standalone LLVM; set LLVM_HOME. Missing: $file"
            }
        }
        $resource = Invoke-Required $clang -Arguments @('-print-resource-dir')
        if (-not (Test-Path -LiteralPath (Join-Path $resource 'include/mmintrin.h') -PathType Leaf)) {
            throw "Missing Clang intrinsic headers in $resource"
        }
        $env:LLVM_HOME = $llvm
        $env:CLANG_PATH = $clang
        $env:LIBCLANG_PATH = $llvmBin
        $env:Path = "$llvmBin;$env:Path"
        $bindgenVar = "BINDGEN_EXTRA_CLANG_ARGS_$triple"
        $bindgenArgs = [Environment]::GetEnvironmentVariable($bindgenVar)
        if (-not $bindgenArgs) {
            $bindgenArgs = [Environment]::GetEnvironmentVariable($bindgenVar.Replace('-','_'))
        }
        if (-not $bindgenArgs) { $bindgenArgs = $env:BINDGEN_EXTRA_CLANG_ARGS }
        $resourceArg = '-resource-dir="{0}"' -f $resource.Replace('\','/')
        [Environment]::SetEnvironmentVariable($bindgenVar, "$bindgenArgs $resourceArg".Trim())

        # Skia's dependency clones include deep paths to HarfBuzz and SPIR-V fixtures.
        # This applies to the Git subprocesses only; no machine or user config changes.
        $gitConfigCount = [int]$env:GIT_CONFIG_COUNT
        [Environment]::SetEnvironmentVariable("GIT_CONFIG_KEY_$gitConfigCount", 'core.longpaths')
        [Environment]::SetEnvironmentVariable("GIT_CONFIG_VALUE_$gitConfigCount", 'true')
        $env:GIT_CONFIG_COUNT = [string]($gitConfigCount + 1)
        Write-Output "x86 Skia LLVM: $clang; Clang resources: $resource"
    } else {
        $build += @('--features','prebuilt-only')
    }
    Invoke-Required rustup -Arguments @('target','add',$triple)
    Invoke-Required cargo -Arguments $build
    $release = Join-Path $target "$triple/release"
}
$staging = Join-Path $root "dist/windows/$Architecture"
New-Item -ItemType Directory -Path $staging -Force | Out-Null
$dll = Join-Path $release 'jade_markdown.dll'
$lib = Join-Path $release 'jade_markdown.dll.lib'
if ($VerifyOnly) {
    $lib = Join-Path $release 'jade_markdown.lib'
    $header = Join-Path $release 'jade_markdown.h'
}
$machine = @{x86=0x14c;x64=0x8664;arm64=0xaa64}[$Architecture]
$pe = [IO.File]::ReadAllBytes($dll)
$offset = [BitConverter]::ToInt32($pe, 60)
if ([BitConverter]::ToUInt32($pe, $offset) -ne 0x4550 -or [BitConverter]::ToUInt16($pe, $offset + 4) -ne $machine) {
    throw "Wrong PE architecture: $dll"
}

$dllOut = Join-Path $staging 'jade_markdown.dll'
$libOut = Join-Path $staging 'jade_markdown.lib'
Copy-Item -LiteralPath $dll -Destination $dllOut
Copy-Item -LiteralPath $lib -Destination $libOut
Copy-Item -LiteralPath $header,$readme,(Join-Path $root 'LICENSE'),(Join-Path $root 'LICENSE.marknative'),(Join-Path $root 'docs/developer-sdk.md') -Destination $staging

$check = Join-Path $target "verify-$Architecture"
New-Item -ItemType Directory -Path $check -Force | Out-Null
$exe = Join-Path $check 'smoke.exe'
Copy-Item -LiteralPath $dllOut -Destination $check
Invoke-Required 'cl.exe' -Arguments @('/nologo','/W4','/WX',"/I$staging",$smoke,$libOut,'user32.lib','gdi32.lib','ole32.lib','windowscodecs.lib','uuid.lib',"/Fo$check/smoke.obj","/Fe$exe")
if ($Architecture -ne 'arm64' -or $nativeArm) {
    Invoke-Required $exe -Arguments @()
    $evidence = Join-Path $root "dist/sdk-evidence/windows-$Architecture"
    New-Item -ItemType Directory -Path $evidence -Force | Out-Null
    $png = Join-Path $evidence 'document.png'
    if (Test-Path -LiteralPath $png) { Remove-Item -LiteralPath $png }
    Invoke-Required $exe -Arguments @('--document',$fixture,$png)
    if (!(Test-Path -LiteralPath $png -PathType Leaf) -or (Get-Item -LiteralPath $png).Length -le 100) {
        throw 'Missing Windows SDK screenshot'
    }
} else {
    if ($VerifyOnly) { throw 'ARM64 SDK runtime verification needs Windows on ARM.' }
    Write-Output 'ARM64 C consumer linked successfully; runtime needs an ARM64 Windows host.'
}
Invoke-Required 'dumpbin.exe' -Arguments @('/dependents',$dllOut)
if ($VerifyOnly) { return }
$zip = Join-Path $root "dist/JadeMarkdown-Windows-$Architecture-$Label.zip"
Compress-Archive -LiteralPath $dllOut,$libOut,(Join-Path $staging 'jade_markdown.h'),(Join-Path $staging 'README.md'),(Join-Path $staging 'LICENSE'),(Join-Path $staging 'LICENSE.marknative'),(Join-Path $staging 'developer-sdk.md') -DestinationPath $zip -Force
