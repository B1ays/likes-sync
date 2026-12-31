# Builds the portable version of Likes Sync: a folder and a zip in .\dist that
# run on another computer without installing anything.
#
#   powershell -ExecutionPolicy Bypass -File scripts\build-portable.ps1 [-Quick] [-NoWeb] [-NoZip] [-Licenses]
#       [-Components cpu|gpu] [-Out <dir>]
#
#   -Quick  to try a change: builds much faster, the program is larger; no archive
#   -NoWeb  skip the library in a browser (no wasm32 target or Node.js needed)
#   -NoZip  only the folder, no archive
#   -Licenses  add the licenses of the Rust libraries (needs cargo-about); for releases
#   -Components  put the models and ONNX Runtime into the package too, so that it downloads
#           nothing: cpu, or gpu with what the graphics card needs. TensorRT RTX is still
#           downloaded. Read the licenses of the models before giving such a package to others
#   -Out    where to put the result (default .\dist)
#
# The folder holds the program (likes-sync.exe), the browser client, README files and the
# third-party licenses. The components folder has the classifier of folders; without
# -Components the program downloads the models and ONNX Runtime on first start.

param(
    [switch]$Quick,
    [switch]$NoWeb,
    [switch]$NoZip,
    [switch]$Licenses,
    [ValidateSet("", "cpu", "gpu")][string]$Components = "",
    [string]$Out = ""
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
if (-not $Out) { $Out = Join-Path $root "dist" }

# version from the workspace manifest
$manifest = Get-Content Cargo.toml -Raw
$m = [regex]::Match($manifest, '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"')
if (-not $m.Success) { throw "workspace version not found in Cargo.toml" }
$version = $m.Groups[1].Value
$name = "LikesSync-$version-win-x64"
if ($Components) { $name += "-full-$Components" }

Write-Host "== building $name"
$cargoProfile = if ($Quick) { "quick" } else { "release" }
& cargo build --profile $cargoProfile -p likes-ui
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

if (-not $NoWeb) {
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "build-web.ps1") -Profile $cargoProfile
    if ($LASTEXITCODE -ne 0) { throw "build-web.ps1 failed" }
}

$built = Join-Path $root "target\$cargoProfile"
$dir = Join-Path $Out $name
if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
New-Item -ItemType Directory -Force $dir | Out-Null

foreach ($exe in @("likes-sync.exe")) {
    $src = Join-Path $built $exe
    if (-not (Test-Path $src)) { throw "$exe not built" }
    Copy-Item $src $dir
}
if (-not $NoWeb) {
    $web = Join-Path $built "web"
    if (-not (Test-Path (Join-Path $web "pkg\likes_web_bg*.wasm"))) { throw "browser client not built" }
    Copy-Item -Recurse $web (Join-Path $dir "web")
}

# what the program looks for next to itself
$with = Join-Path $dir "components"
New-Item -ItemType Directory -Force $with | Out-Null
Copy-Item packaging\components\*.bin $with
if ($Components) {
    # kept between builds
    $cache = Join-Path $root "target\components-$Components"
    $fetch = @("run", "--profile", $cargoProfile, "-p", "likes-classifier", "--example", "fetch_components", "--", $cache)
    if ($Components -eq "gpu") { $fetch += "--gpu" }
    & cargo @fetch
    if ($LASTEXITCODE -ne 0) { throw "components not downloaded" }
    Copy-Item -Recurse (Join-Path $cache "*") $with
}

# README in English and Russian with the version filled in
foreach ($file in "README.txt", "README.ru.txt") {
    $readme = Get-Content (Join-Path $PSScriptRoot "portable\$file") -Raw -Encoding UTF8
    $readme = $readme.Replace("{VERSION}", $version)
    if ($NoWeb) { $readme = [regex]::Replace($readme, "(?s)<web>.*?</web>\r?\n?", "") }
    else { $readme = [regex]::Replace($readme, "</?web>\r?\n", "") }
    $readme = [regex]::Replace($readme, "\r?\n", "`r`n")
    [System.IO.File]::WriteAllText((Join-Path $dir $file), $readme, (New-Object System.Text.UTF8Encoding $true))
}

# licenses of what ships inside the programs
$lic = Join-Path $dir "licenses"
New-Item -ItemType Directory -Force $lic | Out-Null
Copy-Item LICENSE (Join-Path $lic "Likes-Sync.txt")
Copy-Item crates\web\fonts\Inter-LICENSE.txt (Join-Path $lic "Inter-OFL.txt")
Copy-Item crates\web\fonts\DejaVu-LICENSE.txt (Join-Path $lic "DejaVu.txt")
Copy-Item crates\core\assets\brands\NOTICE.txt (Join-Path $lic "Service-logos.txt")
$meta = & cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
$assets = $meta.packages | Where-Object { $_.name -eq "gpui-kit-assets" } | Select-Object -First 1
if ($assets) {
    $lucide = Join-Path (Split-Path -Parent $assets.manifest_path) "LICENSE-LUCIDE"
    if (Test-Path $lucide) { Copy-Item $lucide (Join-Path $lic "Lucide-icons.txt") }
}

if ($Licenses) {
    & cargo about generate --workspace --fail --locked -c packaging/licenses/about.toml -o (Join-Path $lic "Rust-libraries.txt") packaging/licenses/about.hbs
    if ($LASTEXITCODE -ne 0) { throw "cargo about failed" }
}

# an archive is for other people: only from the release build
if (-not $NoZip -and -not $Quick) {
    $zip = Join-Path $Out "$name.zip"
    if (Test-Path $zip) { Remove-Item -Force $zip }
    Compress-Archive -Path $dir -DestinationPath $zip -CompressionLevel Optimal
    Write-Host ("zip:    {0} ({1:N1} MB)" -f $zip, ((Get-Item $zip).Length / 1MB))
}
$size = (Get-ChildItem -Recurse -File $dir | Measure-Object -Property Length -Sum).Sum
Write-Host ("folder: {0} ({1:N1} MB)" -f $dir, ($size / 1MB))
