$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ('mewons-visual-polish-test-' + [Guid]::NewGuid().ToString('N'))
try {
    $dir = Join-Path $root 'install'
    $pkg = Join-Path $root 'package'
    $null = New-Item -ItemType Directory -Path $dir,$pkg -Force
    $files = @('norbanner-settings.exe','norbanner.exe')
    foreach ($file in $files) {
        Set-Content -LiteralPath (Join-Path $dir $file) -Value "old-$file"
        Set-Content -LiteralPath (Join-Path $pkg $file) -Value "new-$file"
    }
    $cfg = Join-Path $dir 'shell.json'
    Set-Content -LiteralPath $cfg -Value 'prefs'
    $manifest = Join-Path $pkg 'SHA256.txt'
    $files | ForEach-Object { (Get-FileHash -LiteralPath (Join-Path $pkg $_)).Hash + '  ' + $_ } | Set-Content -LiteralPath $manifest
    $installer = Join-Path $PSScriptRoot 'Install-MewonsVisualPolishTest.ps1'
    $handle = [IO.File]::Open((Join-Path $dir 'norbanner.exe'),[IO.FileMode]::Open,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None)
    try {
        $blocked = $false
        try { & $installer -InstallDir $dir -PackageDir $pkg } catch { $blocked = $true }
        if (!$blocked -or (Get-Content -LiteralPath (Join-Path $dir 'norbanner-settings.exe') -Raw).Trim() -ne 'old-norbanner-settings.exe') {
            throw 'Locked shell should prevent any replacement.'
        }
    } finally { $handle.Dispose() }
    & $installer -InstallDir $dir -PackageDir $pkg
    $backups = @(Get-ChildItem -LiteralPath $dir -Filter 'backup-visual-polish-*' -Directory)
    if ($backups.Count -ne 1) { throw 'Backup directory missing.' }
    foreach ($file in $files) {
        if ((Get-Content -LiteralPath (Join-Path $dir $file) -Raw).Trim() -ne "new-$file") { throw "Replacement failed: $file" }
        if ((Get-Content -LiteralPath (Join-Path $backups[0].FullName $file) -Raw).Trim() -ne "old-$file") { throw "Backup missing: $file" }
    }
    & $installer -InstallDir $dir -PackageDir $pkg
    Set-Content -LiteralPath (Join-Path $pkg 'norbanner.exe') -Value 'corrupt'
    $rejected = $false
    try { & $installer -InstallDir $dir -PackageDir $pkg } catch { $rejected = $true }
    if (!$rejected) { throw 'Corrupt package accepted.' }
    foreach ($file in $files) {
        if ((Get-Content -LiteralPath (Join-Path $dir $file) -Raw).Trim() -ne "new-$file") { throw "Corrupt package changed $file" }
    }
    if ((Get-Content -LiteralPath $cfg -Raw).Trim() -ne 'prefs') { throw 'Configuration changed.' }
    Write-Host 'PASS: locked binary refusal, both backups, both replacements, idempotency, corruption rejection and preference preservation.'
} finally { if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force } }
