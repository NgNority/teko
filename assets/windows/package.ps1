# Builds Teko and packs it for Windows: as an installer, and as a zip to
# unpack anywhere.
#
# Usage: powershell -ExecutionPolicy Bypass -File assets\windows\package.ps1 [<folder>] [-ZipOnly]
#            [-FFmpeg <folder>]
# The files are put into <folder>, or without one into dist\ in Cargo's target
# folder. Needs Rust, the MSVC build tools and, for the installer, Inno Setup 6:
#   winget install --id JRSoftware.InnoSetup -e
# The FFmpeg that reads videos goes in too. It is built on Linux, such as in
# WSL, with assets/ffmpeg/build.sh --windows. -FFmpeg says where that put its
# files; without it they are looked for in ffmpeg\windows\ in Cargo's target
# folder, and if they are not there the packages are made without video.
param(
    [string]$Destination,
    [switch]$ZipOnly,
    [string]$FFmpeg
)
$ErrorActionPreference = 'Stop'

# Found before the build, so that a missing tool is known of at once.
$compiler = $null
if (-not $ZipOnly) {
    $places = @(
        (Get-Command iscc.exe -ErrorAction SilentlyContinue).Source
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
    )
    $compiler = $places | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    if (-not $compiler) {
        throw 'The installer needs Inno Setup 6 (winget install --id JRSoftware.InnoSetup -e). -ZipOnly makes only the zip.'
    }
}

# The Visual C++ runtime, which not every computer has. It goes beside the
# program, as Microsoft allows.
$redist = $env:VCToolsRedistDir
if (-not $redist) {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $vswhere) {
        $redist = & $vswhere -latest -products * -find 'VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT\vcruntime140.dll' |
            Sort-Object | Select-Object -Last 1 |
            ForEach-Object { Split-Path (Split-Path (Split-Path $_)) }
    }
}
$runtime = @()
if ($redist) {
    $runtime = @(Get-ChildItem (Join-Path $redist 'x64\Microsoft.VC*.CRT\*.dll'))
}
if (-not $runtime) {
    throw 'The Visual C++ runtime files were not found. They come with the C++ build tools.'
}

if ($Destination) {
    $Destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
}
if ($FFmpeg) {
    $FFmpeg = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($FFmpeg)
}
Push-Location (Join-Path $PSScriptRoot '..\..')
try {
    $metadata = cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
    # Found before the build too, as the tools are.
    $asked = [bool]$FFmpeg
    if (-not $asked) { $FFmpeg = Join-Path $metadata.target_directory 'ffmpeg\windows' }
    $videoFiles = @('ffmpeg.exe', 'ffprobe.exe', 'ffmpeg-licenses.txt' | ForEach-Object { Join-Path $FFmpeg $_ })
    if ($videoFiles | Where-Object { -not (Test-Path $_) }) {
        $missing = "FFmpeg for Windows is not in $FFmpeg. Build it on Linux with assets/ffmpeg/build.sh --windows, and say where with -FFmpeg."
        if ($asked) { throw $missing }
        Write-Warning "$missing Packing without it: videos will then need an FFmpeg installed on the computer."
        $videoFiles = @()
    }
    # Nobody's folder names go into what is handed out.
    $env:CARGO_ENCODED_RUSTFLAGS = @(
        "--remap-path-prefix=$env:USERPROFILE=~"
        "--remap-path-prefix=$((Get-Location).Path)=."
        '-Clink-arg=/PDBALTPATH:%_PDB%'
    ) -join [char]0x1f
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'The build failed. Nothing was packed.' }
} finally {
    Pop-Location
}
$built = Join-Path $metadata.target_directory 'release'
$version = ($metadata.packages | Where-Object name -eq 'teko').version
if (-not $Destination) { $Destination = Join-Path $metadata.target_directory 'dist' }
New-Item -ItemType Directory -Force $Destination | Out-Null

# The files as they lie once installed.
$assembly = Join-Path $metadata.target_directory 'package-windows'
$files = Join-Path $assembly 'Teko'
if (Test-Path $assembly) { Remove-Item $assembly -Recurse -Force }
New-Item -ItemType Directory -Force $files | Out-Null
Copy-Item (Join-Path $built 'teko.exe') $files
# What runs the automatic taggers on the graphics card is a library beside the
# program.
Copy-Item (Join-Path $built '*.dll') $files
$videoFiles | Copy-Item -Destination $files
$runtime | Copy-Item -Destination $files
$repository = Join-Path $PSScriptRoot '..\..'
Copy-Item (Join-Path $repository 'LICENSE') $files
python (Join-Path $repository 'assets\notices.py') (Join-Path $files 'third-party-notices.txt')
if ($LASTEXITCODE -ne 0) { throw 'The licences could not be gathered. Nothing was packed.' }

$zip = Join-Path $Destination "teko-$version-windows-x64.zip"
Compress-Archive -Path $files -DestinationPath $zip -Force
Write-Host "Made $zip"

if (-not $ZipOnly) {
    & $compiler /Q "/DVersion=$version" "/DFiles=$files" "/DOut=$Destination" (Join-Path $PSScriptRoot 'installer.iss')
    if ($LASTEXITCODE -ne 0) { throw 'Inno Setup could not make the installer.' }
    Write-Host "Made $(Join-Path $Destination "teko-$version-windows-x64-setup.exe")"
}
