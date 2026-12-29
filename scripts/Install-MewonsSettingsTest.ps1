[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$InstallDir,
    [string]$PackageDir = $PSScriptRoot
)
$ErrorActionPreference = 'Stop'
$dir = (Get-Item -LiteralPath $InstallDir).FullName
$pkg = (Get-Item -LiteralPath $PackageDir).FullName
if ($dir -eq $pkg) { throw 'Extract the package into a separate folder.' }
$exe = 'norbanner-settings.exe'
$source = Join-Path $pkg $exe
$dest = Join-Path $dir $exe
foreach ($file in @($source,$dest,(Join-Path $dir 'norbanner.exe'))) {
    if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Required file missing: $file" }
}
$expected = ((Get-Content -LiteralPath (Join-Path $pkg 'SHA256.txt') -Raw).Trim() -split '\s+')[0]
if ($expected -notmatch '^[0-9a-fA-F]{64}$' -or (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash -ne $expected) {
    throw 'Package verification failed. No files changed.'
}
if (Get-Process norbanner-settings,norbanner-settings-legacy,norbanner-native-settings -ErrorAction SilentlyContinue) {
    throw 'Close Settings before updating. The desktop need not be closed.'
}
$lock = [IO.File]::Open((Join-Path $dir '.settings-update.lock'),[IO.FileMode]::OpenOrCreate,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None)
$stage = $null
try {
    if ((Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash -eq $expected) {
        Write-Host 'Settings already updated.'
        return
    }
    $id = [Guid]::NewGuid().ToString('N')
    $stage = Join-Path $dir "settings-stage-$id.tmp"
    $backupDir = Join-Path $dir "backup-settings-polish-$id"
    $null = New-Item -ItemType Directory -Path $backupDir
    $backup = Join-Path $backupDir $exe
    Copy-Item -LiteralPath $source -Destination $stage
    if ((Get-FileHash -LiteralPath $stage -Algorithm SHA256).Hash -ne $expected) { throw 'Staging verification failed.' }
    try { [IO.File]::Replace($stage,$dest,$backup) }
    catch {
        if ((Test-Path -LiteralPath $backup -PathType Leaf) -and !(Test-Path -LiteralPath $dest)) { [IO.File]::Move($backup,$dest) }
        throw
    }
    if ((Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash -ne $expected) {
        [IO.File]::Replace($backup,$dest,(Join-Path $backupDir 'rejected.exe'))
        throw 'Verification failed; previous Settings restored.'
    }
    Write-Host "Settings updated. Backup: $backup" -ForegroundColor Green
} finally {
    if ($stage -and (Test-Path -LiteralPath $stage)) { Remove-Item -LiteralPath $stage -Force }
    $lock.Dispose()
}
