# Builds the library-in-a-browser client (crates/web) and puts it next to the
# daemon: target\<profile>\web. The daemon serves it when web access is on.
#
#   powershell -ExecutionPolicy Bypass -File scripts\build-web.ps1 [-Profile release|debug]
#
# Needs Node.js 18+, npm and the wasm32-unknown-unknown Rust target.
# wasm-bindgen-cli of the version in Cargo.lock is installed into .\tools on first use.

param([ValidateSet("release", "debug")][string]$Profile = "release")
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$args_ = @("build", "-p", "likes-web", "--target", "wasm32-unknown-unknown")
$cargoProfile = $Profile
$bindFlags = @()
if ($Profile -eq "release") {
    $cargoProfile = "web-release"
    $args_ += @("--profile", $cargoProfile)
    $bindFlags = @("--remove-name-section", "--remove-producers-section")
    if (-not $env:WASM_OPT -and -not (Test-Path "scripts/wasm/node_modules/binaryen/bin/wasm-opt")) {
        Push-Location scripts/wasm
        try {
            & npm.cmd ci --ignore-scripts --no-audit --no-fund
            if ($LASTEXITCODE -ne 0) { throw "Binaryen installation failed" }
        } finally { Pop-Location }
    }
}
& cargo @args_
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

# wasm-bindgen must match the library version exactly
$lock = Get-Content Cargo.lock -Raw
$m = [regex]::Match($lock, 'name = "wasm-bindgen"\r?\nversion = "([^"]+)"')
if (-not $m.Success) { throw "wasm-bindgen not found in Cargo.lock" }
$ver = $m.Groups[1].Value
$bindgen = Join-Path $root "tools\bin\wasm-bindgen.exe"
$have = if (Test-Path $bindgen) { (& $bindgen --version) -replace "wasm-bindgen ", "" } else { "" }
if ($have -ne $ver) {
    & cargo install wasm-bindgen-cli --version $ver --locked --force --root (Join-Path $root "tools")
    if ($LASTEXITCODE -ne 0) { throw "cargo install wasm-bindgen-cli failed" }
}

$dest = Join-Path $root "target\$Profile\web"
$out = Join-Path $root "target\$Profile\web-build-$PID"
# a folder left by an earlier run with the same PID is stale
if (Test-Path -LiteralPath $out) { Remove-Item -LiteralPath $out -Recurse -Force }
New-Item -ItemType Directory $out | Out-Null
try {
    & $bindgen --target web --no-typescript @bindFlags --out-dir (Join-Path $out "pkg") "target\wasm32-unknown-unknown\$cargoProfile\likes_web.wasm"
    if ($LASTEXITCODE -ne 0) { throw "wasm-bindgen failed" }
    Copy-Item -Recurse crates\web\static\* $out
    & node scripts/wasm/pack.mjs $out $Profile
    if ($LASTEXITCODE -ne 0) { throw "Web packaging failed" }

    # icons the components draw, from the gpui-kit-assets crate
    $meta = & cargo metadata --format-version 1 --filter-platform wasm32-unknown-unknown | ConvertFrom-Json
    $assets = $meta.packages | Where-Object { $_.name -eq "gpui-kit-assets" } | Select-Object -First 1
    if (-not $assets) { throw "gpui-kit-assets not found" }
    $icons = Join-Path (Split-Path -Parent $assets.manifest_path) "assets\icons"
    New-Item -ItemType Directory -Force (Join-Path $out "assets") | Out-Null
    Copy-Item -Recurse $icons (Join-Path $out "assets\icons")
    if (Test-Path -LiteralPath $dest) {
        $old = Get-Item -LiteralPath $dest
        if ($old.LinkType -or $old.FullName -ne $dest) { throw "Unexpected web directory: $dest" }
        Remove-Item -LiteralPath $dest -Recurse -Force
    }
    Move-Item -LiteralPath $out -Destination $dest
} finally {
    # a failed build leaves no partial copy behind
    if (Test-Path -LiteralPath $out) { Remove-Item -LiteralPath $out -Recurse -Force }
}
Write-Host "web client: $dest"
