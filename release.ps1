# Publishes a new KeyStats version on GitHub Releases, where the app looks for updates.
#
# Before running: raise the version in Cargo.toml, res/app.rc (4 places) and res/app.manifest,
# commit and push. `cargo test` checks that the three files agree.
#
#   .\release.ps1
#
# Builds the release, runs the tests, and creates the release vX.Y.Z with keystats.exe and
# keystats.exe.sha256 (the app refuses a download it cannot verify).

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

# Rust is not always on the PATH. The build script (embed-resource) runs `rustc` by name, so
# the toolchain folder has to be on the PATH, not just the full path to cargo.
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $toolchain = Join-Path $env:USERPROFILE '.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin'
    if (-not (Test-Path (Join-Path $toolchain 'cargo.exe'))) { throw "Rust was not found (looked in $toolchain)." }
    $env:Path = "$toolchain;$env:Path"
}
$cargo = 'cargo'

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$tag = "v$version"

if (git status --porcelain) { throw 'There are uncommitted changes: commit them first.' }
git fetch --tags --quiet
if (git tag --list $tag) { throw "The tag $tag already exists: raise the version in Cargo.toml first." }

& $cargo test
if ($LASTEXITCODE -ne 0) { throw 'The tests failed.' }
& $cargo build --release
if ($LASTEXITCODE -ne 0) { throw 'The build failed.' }

$exe = 'target\release\keystats.exe'
$sum = 'target\release\keystats.exe.sha256'
$hash = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLower()
Set-Content -Path $sum -Value "$hash  keystats.exe" -Encoding ascii -NoNewline

gh release create $tag $exe $sum --title "KeyStats $version" --generate-notes --target (git rev-parse HEAD)
if ($LASTEXITCODE -ne 0) { throw 'Could not create the release.' }
Write-Host "Published $tag ($hash)"
