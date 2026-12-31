# Builds booru-manager and packs it for Windows: as an installer, and as a zip to
# unpack anywhere.
#
# Usage: powershell -ExecutionPolicy Bypass -File assets\windows\package.ps1 [<folder>] [-ZipOnly]
# The files are put into <folder>, or without one into dist\ in Cargo's target
# folder. Needs Rust, the MSVC build tools and, for the installer, Inno Setup 6:
#   winget install --id JRSoftware.InnoSetup -e
param(
    [string]$Destination,
    [switch]$ZipOnly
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
Push-Location (Join-Path $PSScriptRoot '..\..')
try {
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'The build failed. Nothing was packed.' }
    $metadata = cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
} finally {
    Pop-Location
}
$built = Join-Path $metadata.target_directory 'release'
$version = ($metadata.packages | Where-Object name -eq 'booru-manager').version
if (-not $Destination) { $Destination = Join-Path $metadata.target_directory 'dist' }
New-Item -ItemType Directory -Force $Destination | Out-Null

# The files as they lie once installed.
$assembly = Join-Path $metadata.target_directory 'package-windows'
$files = Join-Path $assembly 'booru-manager'
if (Test-Path $assembly) { Remove-Item $assembly -Recurse -Force }
New-Item -ItemType Directory -Force $files | Out-Null
Copy-Item (Join-Path $built 'booru-manager.exe') $files
# What runs the automatic taggers on the graphics card is a library beside the
# program.
Copy-Item (Join-Path $built '*.dll') $files
$runtime | Copy-Item -Destination $files

$zip = Join-Path $Destination "booru-manager-$version-windows-x64.zip"
Compress-Archive -Path $files -DestinationPath $zip -Force
Write-Host "Made $zip"

if (-not $ZipOnly) {
    & $compiler /Q "/DVersion=$version" "/DFiles=$files" "/DOut=$Destination" (Join-Path $PSScriptRoot 'installer.iss')
    if ($LASTEXITCODE -ne 0) { throw 'Inno Setup could not make the installer.' }
    Write-Host "Made $(Join-Path $Destination "booru-manager-$version-windows-x64-setup.exe")"
}
