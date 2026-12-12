# Builds Drift for Windows to test it locally: dist\Drift with drift.exe, mpv.exe and
# yt-dlp.exe, the same files the Release workflow puts in the portable zip.
#
#   powershell -ExecutionPolicy Bypass -File bin\build-windows.ps1 [-Run]
#
# -Run starts the build, after stopping the Drift that runs: only one runs at a time, and a
# second launch would just bring the first one's window up. The build uses the installed
# Drift's settings (%APPDATA%\drift).
#
# mpv and yt-dlp are fetched only if dist\Drift has none: copied from the installed Drift,
# or else downloaded. Delete them there to get them again.
param([switch]$Run)

$ErrorActionPreference = 'Stop'
# Windows PowerShell draws a progress bar that slows downloads down many times over.
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$root = Split-Path $PSScriptRoot
$dist = Join-Path $root 'dist\Drift'
$exe = Join-Path $dist 'drift.exe'
$target = 'x86_64-pc-windows-msvc'

function Stop-Drift($processes) {
    foreach ($p in $processes) {
        Write-Host "Stopping $($p.Path)"
        Stop-Process $p -Force
        $p.WaitForExit()
    }
}

# As the workflow builds it, with the C runtime linked in.
$flags = $env:RUSTFLAGS
try {
    $env:RUSTFLAGS = '-C target-feature=+crt-static'
    cargo build --release -p drift-slint --target $target --target-dir "$root\rust\target" --manifest-path "$root\rust\Cargo.toml"
    if ($LASTEXITCODE) { throw "cargo build failed ($LASTEXITCODE)" }
} finally {
    $env:RUSTFLAGS = $flags
}

New-Item -ItemType Directory -Force $dist | Out-Null
# Windows doesn't let a running drift.exe be replaced.
Stop-Drift (Get-Process drift -ErrorAction SilentlyContinue | Where-Object Path -eq $exe)
Copy-Item "$root\rust\target\$target\release\drift.exe" $exe -Force

$installed = Join-Path $env:LOCALAPPDATA 'Programs\Drift'
foreach ($tool in 'yt-dlp.exe', 'mpv.exe') {
    $file = Join-Path $dist $tool
    if (Test-Path $file) { continue }
    if (Test-Path "$installed\$tool") {
        Write-Host "Copying $tool from $installed"
        Copy-Item "$installed\$tool" $file
        continue
    }
    Write-Host "Downloading $tool"
    if ($tool -eq 'yt-dlp.exe') {
        # To another name first, so a download cut short isn't taken for the real one next time.
        Invoke-WebRequest https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe -OutFile "$file.part" -UseBasicParsing
        Move-Item "$file.part" $file -Force
    } else {
        $7z = "$env:ProgramFiles\7-Zip\7z.exe"
        if (-not (Test-Path $7z)) { throw "mpv comes as a .7z: install 7-Zip, or put mpv.exe in $dist" }
        $asset = (Invoke-RestMethod https://api.github.com/repos/shinchiro/mpv-winbuild-cmake/releases/latest).assets |
            Where-Object name -like 'mpv-x86_64-2*.7z' | Select-Object -First 1
        if (-not $asset) { throw "No mpv-x86_64 build in shinchiro/mpv-winbuild-cmake's latest release" }
        $archive = Join-Path $env:TEMP $asset.name
        Invoke-WebRequest $asset.browser_download_url -OutFile $archive -UseBasicParsing
        & $7z e $archive "-o$dist" mpv.exe -y | Out-Null
        if ($LASTEXITCODE) { throw "7z failed ($LASTEXITCODE)" }
        Remove-Item $archive
    }
}

Write-Host "Built $exe"
if ($Run) {
    Stop-Drift (Get-Process drift -ErrorAction SilentlyContinue)
    Start-Process $exe
}
