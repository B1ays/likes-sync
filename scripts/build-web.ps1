# Builds the library-in-a-browser client (crates/web) and puts it next to the
# daemon: target\<profile>\web. The daemon serves it when web access is on.
#
#   powershell -ExecutionPolicy Bypass -File scripts\build-web.ps1 [-Profile release|debug]
#
# Needs the wasm32-unknown-unknown target (rustup target add wasm32-unknown-unknown).
# wasm-bindgen-cli of the version in Cargo.lock is installed into .\tools on first use.

param([ValidateSet("release", "debug")][string]$Profile = "release")
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$args_ = @("build", "-p", "likes-web", "--target", "wasm32-unknown-unknown")
if ($Profile -eq "release") { $args_ += "--release" }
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

$out = Join-Path $root "target\$Profile\web"
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null
& $bindgen --target web --no-typescript --out-dir (Join-Path $out "pkg") "target\wasm32-unknown-unknown\$Profile\likes_web.wasm"
if ($LASTEXITCODE -ne 0) { throw "wasm-bindgen failed" }
Copy-Item -Recurse crates\web\static\* $out

# icons the components draw, from the gpui-kit-assets crate
$meta = & cargo metadata --format-version 1 --filter-platform wasm32-unknown-unknown | ConvertFrom-Json
$assets = $meta.packages | Where-Object { $_.name -eq "gpui-kit-assets" } | Select-Object -First 1
if (-not $assets) { throw "gpui-kit-assets not found" }
$icons = Join-Path (Split-Path -Parent $assets.manifest_path) "assets\icons"
New-Item -ItemType Directory -Force (Join-Path $out "assets") | Out-Null
Copy-Item -Recurse $icons (Join-Path $out "assets\icons")
Write-Host "web client: $out"
