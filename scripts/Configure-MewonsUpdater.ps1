# Release-runner only. Never write the private signing key to disk or logs.
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($env:MEWONS_UPDATE_PUBLIC_KEY)) {
    throw 'Set the repository variable MEWONS_UPDATE_PUBLIC_KEY to the public key you generated for Mewons.'
}
if ([string]::IsNullOrWhiteSpace($env:TAURI_SIGNING_PRIVATE_KEY)) {
    throw 'Set the repository secret TAURI_SIGNING_PRIVATE_KEY. No release was enabled.'
}
$encoded = $env:MEWONS_UPDATE_PUBLIC_KEY.Trim()
$decoded = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($encoded))
$lines = $decoded -split '\r?\n'
if ($lines.Count -lt 2 -or $lines[0] -notmatch '^untrusted comment:') { throw 'Invalid Tauri public key format.' }
$key = [Convert]::FromBase64String($lines[1].Trim())
if ($key.Length -ne 42) { throw 'Invalid Tauri public key length.' }
$path = Join-Path (Split-Path -Parent $PSScriptRoot) 'apps/settings/src-tauri/tauri.conf.json'
$config = Get-Content -LiteralPath $path -Raw | ConvertFrom-Json
$config.plugins.updater.pubkey = $encoded
$config.plugins.updater.endpoints = @('https://github.com/hidekiOMG/Norbanner/releases/latest/download/latest.json')
$config | ConvertTo-Json -Depth 32 | Set-Content -LiteralPath $path -Encoding utf8NoBOM
Write-Host 'Mewons public update key configured. Release signature will be checked before publication.'
