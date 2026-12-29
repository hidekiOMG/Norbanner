$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ('mewons-polish-test-' + [Guid]::NewGuid().ToString('N'))
try {
    $dir = Join-Path $root 'install'
    $pkg = Join-Path $root 'package'
    $null = New-Item -ItemType Directory -Path $dir,$pkg -Force
    $dest = Join-Path $dir 'norbanner-settings.exe'
    $source = Join-Path $pkg 'norbanner-settings.exe'
    $shell = Join-Path $dir 'norbanner.exe'
    $cfg = Join-Path $dir 'shell.json'
    $manifest = Join-Path $pkg 'SHA256.txt'
    $installer = Join-Path $PSScriptRoot 'Install-MewonsSettingsTest.ps1'
    Set-Content -LiteralPath $dest -Value 'old'
    Set-Content -LiteralPath $source -Value 'new'
    Set-Content -LiteralPath $shell -Value 'shell'
    Set-Content -LiteralPath $cfg -Value 'prefs'
    (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash | Set-Content -LiteralPath $manifest
    & $installer -InstallDir $dir -PackageDir $pkg
    if ((Get-Content -LiteralPath $dest -Raw).Trim() -ne 'new') { throw 'Update failed.' }
    $backup = @(Get-ChildItem -LiteralPath $dir -Filter 'backup-settings-polish-*' -Directory)
    if ($backup.Count -ne 1 -or (Get-Content -LiteralPath (Join-Path $backup[0].FullName 'norbanner-settings.exe') -Raw).Trim() -ne 'old') { throw 'Backup missing.' }
    & $installer -InstallDir $dir -PackageDir $pkg
    Set-Content -LiteralPath $source -Value 'corrupt'
    $rejected = $false
    try { & $installer -InstallDir $dir -PackageDir $pkg } catch { $rejected = $true }
    if (!$rejected -or (Get-Content -LiteralPath $dest -Raw).Trim() -ne 'new') { throw 'Corrupt package modified install.' }
    if ((Get-Content -LiteralPath $shell -Raw).Trim() -ne 'shell' -or (Get-Content -LiteralPath $cfg -Raw).Trim() -ne 'prefs') { throw 'Unrelated files modified.' }
    Write-Host 'PASS: backup, install, idempotency, corruption rejection, shell and config preservation'
} finally { if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force } }
