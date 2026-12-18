# Prepare the pinned inputs for JadeMarkdown's CPU-only HarmonyOS Skia build.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$CacheDirectory
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$cache = [IO.Path]::GetFullPath($CacheDirectory)
$env:SKIA_SOURCE_DIR = Join-Path $cache 'skia'
$rev = 'be6e1e7c0e0aa59be3cc8fd280ea479ce2c3f000'
if (Test-Path -LiteralPath $env:SKIA_SOURCE_DIR) {
    $pin = Join-Path $env:SKIA_SOURCE_DIR '.jade-skia-source'
    $env:SKIA_GN_COMMAND = Join-Path $cache 'gn/gn.exe'
    if ((Test-Path -LiteralPath $pin -PathType Leaf) -and
        (Get-Content -LiteralPath $pin) -contains "commit=$rev" -and
        (Test-Path -LiteralPath $env:SKIA_GN_COMMAND -PathType Leaf) -and
        ((git -C $env:SKIA_SOURCE_DIR rev-parse HEAD) -eq $rev)) {
        Write-Host 'Using the existing verified JadeMarkdown Skia cache.'
        return
    }
    throw 'This Skia cache is incomplete or not verified. Choose a new -CacheDirectory.'
}
New-Item -ItemType Directory -Path $env:SKIA_SOURCE_DIR -Force | Out-Null
git -C $env:SKIA_SOURCE_DIR init -q
git -C $env:SKIA_SOURCE_DIR -c core.longpaths=true fetch --depth 1 https://github.com/rust-skia/skia.git $rev
git -C $env:SKIA_SOURCE_DIR -c core.longpaths=true checkout --detach FETCH_HEAD
if ((git -C $env:SKIA_SOURCE_DIR rev-parse HEAD) -ne $rev) { throw 'Skia revision mismatch' }

$deps = Get-Content (Join-Path $env:SKIA_SOURCE_DIR 'DEPS') -Raw
$cpu = 'harfbuzz','icu','freetype','libjpeg-turbo','libpng','zlib','wuffs','brotli','expat'
foreach ($name in $cpu) {
    $pattern = '"third_party/externals/' + [regex]::Escape($name) + '"\s*:\s*"(https://[^"@]+)@([0-9a-f]{40})"'
    $match = [regex]::Match($deps, $pattern)
    if (!$match.Success) { throw "Missing DEPS entry: $name" }
    $uri = $match.Groups[1].Value.TrimEnd('/') + '/+archive/' + $match.Groups[2].Value + '.tar.gz'
    $tar = Join-Path $cache "$name.tar.gz"
    $dst = Join-Path $env:SKIA_SOURCE_DIR "third_party/externals/$name"
    New-Item -ItemType Directory -Path $dst -Force | Out-Null
    curl.exe --fail --location --proto '=https' --output $tar $uri
    tar.exe -xzf $tar -C $dst
}

$gnZip = Join-Path $cache 'gn.zip'
$gnDir = Join-Path $cache 'gn'
curl.exe --fail --location --proto '=https' --output $gnZip 'https://chrome-infra-packages.appspot.com/dl/gn/gn/windows-amd64/+/git_revision:b2afae122eeb6ce09c52d63f67dc53fc517dbdc8'
if ((Get-FileHash $gnZip -Algorithm SHA256).Hash -ne '7249f55d6f22b55affa68aaf19d2f597c39946299216e12d78eac6cc1469f8a1') {
    throw 'GN SHA-256 mismatch'
}
Expand-Archive -LiteralPath $gnZip -DestinationPath $gnDir
$env:SKIA_GN_COMMAND = Join-Path $gnDir 'gn.exe'
Write-Host "Prepared JadeMarkdown Skia sources in $env:SKIA_SOURCE_DIR."
