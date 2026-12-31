[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$InstallDir,
    [string]$PackageDir = ""
)
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($PackageDir)) { $PackageDir = $PSScriptRoot }
$dir = (Get-Item -LiteralPath $InstallDir).FullName
$pkg = (Get-Item -LiteralPath $PackageDir).FullName
if ($dir -eq $pkg) { throw 'Extract the package into a separate folder.' }
$files = @('norbanner-settings.exe','norbanner.exe')
$expected = @{}
foreach ($line in Get-Content -LiteralPath (Join-Path $pkg 'SHA256.txt')) {
    if ($line -notmatch '^([0-9a-fA-F]{64})\s+(norbanner(?:-settings)?\.exe)$') { throw 'Invalid checksum manifest.' }
    if ($expected.ContainsKey($Matches[2])) { throw 'Duplicate checksum.' }
    $expected[$Matches[2]] = $Matches[1]
}
foreach ($file in $files) {
    $src = Join-Path $pkg $file
    $dst = Join-Path $dir $file
    if (!(Test-Path -LiteralPath $src -PathType Leaf) -or !(Test-Path -LiteralPath $dst -PathType Leaf)) {
        throw "Required file missing: $file"
    }
    if (!$expected.ContainsKey($file) -or (Get-FileHash -LiteralPath $src -Algorithm SHA256).Hash -ne $expected[$file]) {
        throw "Package verification failed: $file. No files changed."
    }
}
function Assert-MewonsClosed {
    if (Get-Process norbanner,norbanner-settings,norbanner-settings-legacy,norbanner-native-settings -ErrorAction SilentlyContinue) {
        throw 'Return to Windows normally, close Settings, and wait for Mewons and its guard to exit. No processes will be terminated by this updater.'
    }
}
Assert-MewonsClosed
$lock = [IO.File]::Open((Join-Path $dir '.settings-update.lock'),[IO.FileMode]::OpenOrCreate,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None)
$id = [Guid]::NewGuid().ToString('N')
$backup = Join-Path $dir "backup-visual-polish-$id"
$stages = @{}
$original = @{}
try {
    foreach ($file in $files) {
        $dst = Join-Path $dir $file
        $handle = [IO.File]::Open($dst,[IO.FileMode]::Open,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None)
        $handle.Dispose()
        $original[$file] = (Get-FileHash -LiteralPath $dst -Algorithm SHA256).Hash
    }
    if (@($files | Where-Object { $original[$_] -ne $expected[$_] }).Count -eq 0) {
        Write-Host 'Both executables are already updated.'
        return
    }
    $null = New-Item -ItemType Directory -Path $backup
    foreach ($file in $files) {
        $stage = Join-Path $dir "visual-stage-$id-$file.tmp"
        $stages[$file] = $stage
        Copy-Item -LiteralPath (Join-Path $pkg $file) -Destination $stage
        if ((Get-FileHash -LiteralPath $stage -Algorithm SHA256).Hash -ne $expected[$file]) { throw 'Staging verification failed.' }
        Copy-Item -LiteralPath (Join-Path $dir $file) -Destination (Join-Path $backup $file)
        if ((Get-FileHash -LiteralPath (Join-Path $backup $file) -Algorithm SHA256).Hash -ne $original[$file]) { throw 'Backup verification failed.' }
    }
    Assert-MewonsClosed
    try {
        foreach ($file in $files) {
            [IO.File]::Replace($stages[$file], (Join-Path $dir $file), (Join-Path $backup "replaced-$file"))
        }
        foreach ($file in $files) {
            if ((Get-FileHash -LiteralPath (Join-Path $dir $file) -Algorithm SHA256).Hash -ne $expected[$file]) { throw 'Installed file verification failed.' }
        }
    } catch {
        $failure = $_
        $failedRollback = @()
        foreach ($file in $files) {
            $dst = Join-Path $dir $file
            try {
                if ((Test-Path -LiteralPath $dst -PathType Leaf) -and (Get-FileHash -LiteralPath $dst -Algorithm SHA256).Hash -eq $original[$file]) { continue }
                $restore = Join-Path $dir "visual-restore-$id-$file.tmp"
                $stages["restore-$file"] = $restore
                Copy-Item -LiteralPath (Join-Path $backup $file) -Destination $restore
                if (Test-Path -LiteralPath $dst) {
                    [IO.File]::Replace($restore,$dst,(Join-Path $backup "rejected-$file"))
                } else { [IO.File]::Move($restore,$dst) }
                if ((Get-FileHash -LiteralPath $dst -Algorithm SHA256).Hash -ne $original[$file]) { throw 'Rollback verification failed.' }
            } catch { $failedRollback += $file }
        }
        if ($failedRollback.Count) { throw "Rollback needs attention: $($failedRollback -join ', '). Original files are in $backup. Do not start Mewons yet." }
        throw "Update cancelled and both original executables restored. $failure"
    }
    Write-Host "Both executables updated. Verified backup: $backup" -ForegroundColor Green
} finally {
    foreach ($stage in $stages.Values) {
        if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Force -ErrorAction SilentlyContinue }
    }
    $lock.Dispose()
}
