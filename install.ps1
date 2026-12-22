$ErrorActionPreference = "Stop"

if ($env:OS -ne "Windows_NT") {
    throw "This installer script is for Windows. Use install.sh on macOS or Linux."
}

$banner = @'
  _____  _              _     __  __
 |  ___|| |  __ _  ___ | |__ |  \/  |  __ _  _ __
 | |_   | | / _` |/ __|| '_ \| |\/| | / _` || '_ \
 |  _|  | || (_| |\__ \| | | | |  | || (_| || |_) |
 |_|    |_| \__,_||___/|_| |_|_|  |_|\__,_|| .__/
                                           |_|
'@
Write-Host $banner
Write-Host ""

if ($env:OS -eq "Windows_NT") {
    $scriptRoot = if ($PSScriptRoot) { $PSScriptRoot } else { (Get-Location).Path }
    if (-not (Test-Path (Join-Path $scriptRoot "crates\flashmap-cli\Cargo.toml"))) {
        $sourceTemp = Join-Path ([System.IO.Path]::GetTempPath()) ("flashmap-install-" + [guid]::NewGuid().ToString("N"))
        $archive = Join-Path $sourceTemp "flashmap.zip"
        $extract = Join-Path $sourceTemp "source"
        $archiveUrl = "https://github.com/TvogInc/FlashMap/archive/refs/heads/main.zip"
        try {
            New-Item -ItemType Directory -Path $extract -Force | Out-Null
            Write-Host "Downloading FlashMap source from $archiveUrl..."
            Invoke-WebRequest -Uri $archiveUrl -OutFile $archive
            Expand-Archive -LiteralPath $archive -DestinationPath $extract -Force
            $sourceRoot = Get-ChildItem -LiteralPath $extract -Directory | Select-Object -First 1
            if (-not $sourceRoot -or -not (Test-Path (Join-Path $sourceRoot.FullName "Cargo.toml"))) {
                throw "The downloaded GitHub archive does not contain the FlashMap project."
            }
            & (Join-Path $sourceRoot.FullName "install.ps1")
            if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) {
                throw "FlashMap installation failed with exit code $LASTEXITCODE."
            }
            return
        }
        finally {
            if (Test-Path -LiteralPath $sourceTemp) {
                Remove-Item -LiteralPath $sourceTemp -Recurse -Force
            }
        }
    }
}

function Confirm-Install {
    param([Parameter(Mandatory = $true)][string]$Message)

    $answer = Read-Host "$Message [Y/N]"
    return $answer -match '^(?i:y|yes)$'
}

function Find-VsInstallPath {
    if ($env:VSINSTALLDIR -and (Test-Path $env:VSINSTALLDIR)) {
        return $env:VSINSTALLDIR
    }

    $vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
    if (-not (Test-Path $vswhere)) {
        return $null
    }

    $path = & $vswhere -latest -products "*" -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if ($LASTEXITCODE -ne 0) {
        return $null
    }
    return ($path | Select-Object -First 1)
}

function Invoke-WingetInstall {
    param(
        [Parameter(Mandatory = $true)][string]$PackageId,
        [string]$Override
    )

    $arguments = @("install", "--id", $PackageId, "-e", "--accept-package-agreements", "--accept-source-agreements")
    if ($Override) {
        $arguments += @("--override", $Override)
    }
    & winget @arguments
    if ($LASTEXITCODE -ne 0) {
        throw "winget failed to install $PackageId (exit code $LASTEXITCODE)."
    }
}

function Add-CargoToPath {
    $cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
    if (Test-Path $cargoBin) {
        $env:PATH = "$cargoBin;$env:PATH"
    }
}

function Import-VsDevEnvironment {
    param([Parameter(Mandatory = $true)][string]$InstallPath)

    $devCmd = Join-Path $InstallPath "Common7\Tools\VsDevCmd.bat"
    if (-not (Test-Path $devCmd)) {
        throw "Visual Studio C++ Build Tools were found, but VsDevCmd.bat is missing at $devCmd."
    }

    $environment = & $env:ComSpec /d /s /c "`"$devCmd`" -no_logo -arch=x64 -host_arch=x64 && set"
    if ($LASTEXITCODE -ne 0) {
        throw "Could not initialize the Visual Studio C++ build environment."
    }
    foreach ($line in $environment) {
        $separator = $line.IndexOf("=")
        if ($separator -gt 0) {
            $name = $line.Substring(0, $separator)
            $value = $line.Substring($separator + 1)
            [Environment]::SetEnvironmentVariable($name, $value, "Process")
        }
    }
    if (-not (Get-Command cl.exe -ErrorAction SilentlyContinue) -or
        -not (Get-Command link.exe -ErrorAction SilentlyContinue)) {
        throw "Visual Studio C++ tools were installed but cl.exe/link.exe are not available."
    }
}

$needsRust = -not (Get-Command cargo -ErrorAction SilentlyContinue)
$vsInstallPath = Find-VsInstallPath
$needsBuildTools = -not $vsInstallPath
$missing = @()
if ($needsRust) { $missing += "Rust/Cargo" }
if ($needsBuildTools) { $missing += "Visual Studio C++ Build Tools (MSVC)" }

if ($missing.Count -gt 0) {
    if (-not (Confirm-Install "Missing $($missing -join ' and '). Install them with winget now?")) {
        throw "Install $($missing -join ' and '), then rerun install.ps1."
    }
    if (-not (Get-Command winget -ErrorAction SilentlyContinue)) {
        throw "winget is not available. Install $($missing -join ' and ') manually, then rerun install.ps1."
    }
    if ($needsRust) {
        Invoke-WingetInstall -PackageId "Rustlang.Rustup"
    }
    if ($needsBuildTools) {
        Invoke-WingetInstall -PackageId "Microsoft.VisualStudio.2022.BuildTools" `
            -Override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
    }
}

Add-CargoToPath
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "Rust was installed, but Cargo is not available in this PowerShell session. Open a new PowerShell window and rerun install.ps1."
}

$vsInstallPath = Find-VsInstallPath
if (-not $vsInstallPath) {
    throw "Visual Studio C++ Build Tools are not available. Install the MSVC C++ workload and rerun install.ps1."
}
Import-VsDevEnvironment -InstallPath $vsInstallPath

$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Push-Location $root
try {
    cargo build --release -p flashmap-cli --features desktop
    if ($LASTEXITCODE -ne 0) {
        throw "FlashMap build failed with exit code $LASTEXITCODE."
    }

    & "$root\target\release\flashmap.exe" install --app
    if ($LASTEXITCODE -ne 0) {
        throw "FlashMap installation failed with exit code $LASTEXITCODE."
    }
}
finally {
    Pop-Location
}
