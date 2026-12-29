<#
.SYNOPSIS
Updates ONLY the native Settings executable in a migrated Mewon's test install.
Does not stop the shell, change the startup task, or modify user configuration.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$InstallDir,
    [string]$PackageDir = $PSScriptRoot,
    [switch]$Launch
)
$ErrorActionPreference = 'Stop'
$dir = (Get-Item -LiteralPath $InstallDir).FullName
$pkg = (Get-Item -LiteralPath $PackageDir).FullName
$source = Join-Path $pkg 'norbanner-native-settings.exe'
$dest = Join-Path $dir 'norbanner-settings.exe'
$legacy = Join-Path $dir 'norbanner-settings-legacy.exe'
$oldNative = Join-Path $dir 'norbanner-native-settings.exe'
if ($dir -eq $pkg) { throw 'Extract the update in a different folder from the installation.' }
foreach ($file in @($source,$dest,$legacy,(Join-Path $dir 'norbanner.exe'))) {
    if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Required file not found: $file" }
}
# This version deliberately supports the migrated V2/V3 layout only.
# Never remove or overwrite an unrelated experimental executable.
if (Test-Path -LiteralPath $oldNative) { throw 'Old independent Settings executable found. Use the documented migration first.' }
$expected = ((Get-Content -LiteralPath (Join-Path $pkg 'SHA256.txt') -Raw).Trim() -split '\s+')[0]
if ($expected -notmatch '^[0-9a-fA-F]{64}$') { throw 'Invalid SHA256 manifest.' }
if ((Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash -ne $expected) { throw 'Package checksum mismatch. Nothing was changed.' }

# Detect only Settings processes in this specific installation. Do not kill any.
$active = @(Get-CimInstance Win32_Process -Filter "Name='norbanner-settings.exe' OR Name='norbanner-settings-legacy.exe' OR Name='norbanner-native-settings.exe'" |
    Where-Object { $_.ExecutablePath -and $_.ExecutablePath -in @($dest,$legacy,$oldNative) })
if ($active.Count -gt 0) {
    $names = ($active | ForEach-Object { "$($_.Name) (PID $($_.ProcessId))" }) -join ', '
    throw "Close Settings and retry: $names. No files were replaced."
}

# Serialize updates to the same folder. The empty lock file is not a process.
$lockPath = Join-Path $dir '.settings-update.lock'
$lock = [IO.File]::Open($lockPath,[IO.FileMode]::OpenOrCreate,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None)
$stage = $null
try {
    $previous = (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash
    if ($previous -eq $expected) {
        Write-Host 'Settings already updated.'
    } else {
        $suffix = [Guid]::NewGuid().ToString('N')
        $stage = Join-Path $dir ('.settings-update-' + $suffix + '.exe')
        $backupDir = Join-Path $dir ('backup-settings-' + (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + $suffix)
        $null = New-Item -ItemType Directory -Path $backupDir
        $backup = Join-Path $backupDir 'norbanner-settings.exe'

        Copy-Item -LiteralPath $source -Destination $stage
        if ((Get-FileHash -LiteralPath $stage -Algorithm SHA256).Hash -ne $expected) {
            throw 'The staged file failed verification. Nothing was replaced.'
        }

        # Single-file replacement on the same volume, preserving the previous file.
        # If another process locks the EXE between the check and replacement,
        # the OS refuses the operation; never kill it or overwrite in place.
        try {
            [IO.File]::Replace($stage,$dest,$backup)
        } catch {
            # Handle unusual OS partial-replacement failures conservatively.
            if ((Test-Path -LiteralPath $backup -PathType Leaf) -and
                !(Test-Path -LiteralPath $dest)) {
                [IO.File]::Move($backup,$dest)
            }
            throw
        }
        if ((Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash -ne $expected) {
            if ((Get-FileHash -LiteralPath $backup -Algorithm SHA256).Hash -ne $previous) {
                throw "Verification failed; backup needs manual inspection: $backup"
            }
            [IO.File]::Replace($backup,$dest,(Join-Path $backupDir 'rejected.exe'))
            throw 'Verification failed; previous version restored.'
        }
        Write-Host "Settings updated. Backup: $backup" -ForegroundColor Green
    }
} finally {
    if ($stage -and (Test-Path -LiteralPath $stage)) { Remove-Item -LiteralPath $stage -Force }
    $lock.Dispose()
}
if ($Launch) { Start-Process -FilePath $dest -WorkingDirectory $dir }
