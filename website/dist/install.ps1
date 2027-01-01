# Zia installer for Windows x64 (Windows PowerShell 5.1+ or PowerShell 7).
# Usage: .\install.ps1 [-Version vX.Y.Z] [-InstallDir <path>] [-NoPathUpdate]
[CmdletBinding()]
param(
    [string]$Version = $(if ($env:ZIA_VERSION) { $env:ZIA_VERSION } else { 'latest' }),
    [string]$InstallDir = $(if ($env:ZIA_INSTALL_DIR) { $env:ZIA_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\Zia\bin' }),
    [switch]$NoPathUpdate
)
$ErrorActionPreference = 'Stop'

if ($env:OS -ne 'Windows_NT') { throw 'This installer is for Windows.' }
$arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
if ($arch -ne 'AMD64') { throw 'Only Windows x64 binaries are published. See https://spellsaif.github.io/zia/docs/#installation' }
if (-not [System.IO.Path]::IsPathRooted($InstallDir)) { throw 'InstallDir must be an absolute path.' }
$InstallDir = [System.IO.Path]::GetFullPath($InstallDir)
if ($InstallDir.Contains(';')) { throw 'InstallDir must not contain a semicolon.' }

$repo = 'https://github.com/spellsaif/zia'
if ($Version -eq 'latest') {
    $release = Invoke-RestMethod -Uri 'https://api.github.com/repos/spellsaif/zia/releases/latest' -Headers @{ 'User-Agent' = 'Zia-Installer' }
    $Version = [string]$release.tag_name
}
if ($Version -cnotmatch '^v[0-9]+\.[0-9]+\.[0-9]+([.-][A-Za-z0-9.-]+)?$') { throw "Invalid release version: $Version (expected vX.Y.Z)" }

$asset = 'zia-x86_64-pc-windows-msvc.zip'
$baseUrl = "$repo/releases/download/$Version"
$tempDir = Join-Path ([System.IO.Path]::GetTempPath()) ('zia-install-' + [Guid]::NewGuid().ToString('N'))
$stage = $null
try {
    New-Item -ItemType Directory -Path $tempDir | Out-Null
    $archive = Join-Path $tempDir $asset
    $checksum = "$archive.sha256"
    Write-Host "Installing Zia $Version (Windows x64)"
    Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$asset" -OutFile $archive
    Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$asset.sha256" -OutFile $checksum
    $checksumText = (Get-Content -LiteralPath $checksum -Raw).Trim()
    if ($checksumText -notmatch '^([0-9a-fA-F]{64})(?:\s|$)') { throw 'Invalid SHA-256 checksum file.' }
    $expected = $Matches[1]
    $actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
    if ($actual -ine $expected) { throw 'SHA-256 verification failed; nothing installed.' }

    $extractDir = Join-Path $tempDir 'extract'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($archive)
    try {
        if ($zip.Entries.Count -ne 1 -or $zip.Entries[0].FullName -cne 'zia.exe') { throw 'Unexpected archive contents.' }
    } finally {
        $zip.Dispose()
    }
    Expand-Archive -LiteralPath $archive -DestinationPath $extractDir
    $binary = Join-Path $extractDir 'zia.exe'
    if ((Get-Item -LiteralPath $binary).Length -eq 0) { throw 'Empty binary.' }
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $destination = Join-Path $InstallDir 'zia.exe'
    if (Test-Path -LiteralPath $destination -PathType Container) { throw "$destination is a directory." }
    $stage = Join-Path $InstallDir ('.zia-install-' + [Guid]::NewGuid().ToString('N') + '.exe')
    Copy-Item -LiteralPath $binary -Destination $stage
    if (Test-Path -LiteralPath $destination) {
        # PowerShell may bind $null to an empty string for the .NET backup path.
        $backup = Join-Path $InstallDir ('.zia-backup-' + [Guid]::NewGuid().ToString('N') + '.exe')
        [System.IO.File]::Replace($stage, $destination, $backup)
        Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
    } else {
        [System.IO.File]::Move($stage, $destination)
    }
    $stage = $null

    if (-not $NoPathUpdate) {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $entries = @($userPath -split ';' | Where-Object { $_ })
        if ($entries -notcontains $InstallDir) {
            [Environment]::SetEnvironmentVariable('Path', (($entries + $InstallDir) -join ';'), 'User')
        }
        if (($env:Path -split ';') -notcontains $InstallDir) { $env:Path = "$InstallDir;$env:Path" }
    }
    Write-Host "Installed: $destination"
    & $destination --version
    if ($LASTEXITCODE -ne 0) { throw 'Zia was installed but its version check failed.' }
    if ($NoPathUpdate) { Write-Host "Add $InstallDir to PATH if desired." }
    else { Write-Host 'Open a new terminal if zia is not found.' }
} finally {
    if ($stage -and (Test-Path -LiteralPath $stage)) { Remove-Item -LiteralPath $stage -Force -ErrorAction SilentlyContinue }
    if (Test-Path -LiteralPath $tempDir) { Remove-Item -LiteralPath $tempDir -Recurse -Force -ErrorAction SilentlyContinue }
}
