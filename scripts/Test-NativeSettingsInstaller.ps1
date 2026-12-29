$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ('mewons-update-test-' + [Guid]::NewGuid().ToString('N'))
function Assert-Text($Path,$Expected) {
    if ((Get-Content -LiteralPath $Path -Raw).Trim() -ne $Expected) { throw "Unexpected contents: $Path" }
}
try {
    $dir = Join-Path $root 'install'
    $pkg = Join-Path $root 'package'
    $null = New-Item -ItemType Directory -Path $dir,$pkg -Force
    $dest = Join-Path $dir 'norbanner-settings.exe'
    $legacy = Join-Path $dir 'norbanner-settings-legacy.exe'
    $shell = Join-Path $dir 'norbanner.exe'
    $config = Join-Path $dir 'config.json'
    $source = Join-Path $pkg 'norbanner-native-settings.exe'
    $manifest = Join-Path $pkg 'SHA256.txt'
    $installer = Join-Path $PSScriptRoot 'Install-NativeSettings.ps1'
    Set-Content -LiteralPath $dest -Value 'previous'
    Set-Content -LiteralPath $legacy -Value 'classic'
    Set-Content -LiteralPath $shell -Value 'shell-untouched'
    Set-Content -LiteralPath $config -Value 'config-untouched'
    Set-Content -LiteralPath $source -Value 'native-v3'
    (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash | Set-Content -LiteralPath $manifest
    & $installer -InstallDir $dir -PackageDir $pkg
    Assert-Text $dest 'native-v3'
    Assert-Text $legacy 'classic'
    $backups = @(Get-ChildItem -LiteralPath $dir -Filter 'backup-settings-*' -Directory)
    if ($backups.Count -ne 1) { throw 'Expected one backup.' }
    Assert-Text (Join-Path $backups[0].FullName 'norbanner-settings.exe') 'previous'
    & $installer -InstallDir $dir -PackageDir $pkg
    if (@(Get-ChildItem -LiteralPath $dir -Filter 'backup-settings-*' -Directory).Count -ne 1) { throw 'Repeated update created a backup.' }

    Set-Content -LiteralPath $source -Value 'native-next'
    $rejected = $false
    try { & $installer -InstallDir $dir -PackageDir $pkg } catch { $rejected = $true }
    if (!$rejected) { throw 'Bad hash was accepted.' }
    Assert-Text $dest 'native-v3'

    (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash | Set-Content -LiteralPath $manifest
    $handle = [IO.File]::Open($dest,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::None)
    try {
        $rejected = $false
        try { & $installer -InstallDir $dir -PackageDir $pkg } catch { $rejected = $true }
        if (!$rejected) { throw 'Locked file was replaced.' }
    } finally { $handle.Dispose() }
    Assert-Text $dest 'native-v3'
    & $installer -InstallDir $dir -PackageDir $pkg
    Assert-Text $dest 'native-next'
    Assert-Text $legacy 'classic'
    Assert-Text $shell 'shell-untouched'
    Assert-Text $config 'config-untouched'
    if (@(Get-ChildItem -LiteralPath $dir -Filter '.settings-update-*.exe' -Force).Count -ne 0) { throw 'Staging file leaked.' }
    Write-Host 'PASS: update, repeated update, checksum rejection, locked-file rejection, backup and preservation.'
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
