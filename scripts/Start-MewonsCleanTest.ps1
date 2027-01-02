# Start only verified binaries from this package in a brand-new portable profile.
# Keeps old installations, preferences and disabled startup tasks for rollback.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$source = $PSScriptRoot
$manifest = Join-Path $source 'SHA256.txt'
if (!(Test-Path -LiteralPath $manifest -PathType Leaf)) { throw 'SHA256.txt missing.' }
$names = @('norbanner.exe','norbanner-settings.exe')
foreach ($name in $names) {
    $file = Join-Path $source $name
    $pattern = '^([0-9a-fA-F]{64})\s+' + [regex]::Escape($name) + '$'
    $lines = @(Get-Content -LiteralPath $manifest | Where-Object { $_ -match $pattern })
    if ($lines.Count -ne 1) { throw "Missing checksum: $name" }
    $match = [regex]::Match($lines[0], $pattern)
    if (!$match.Success) { throw "Invalid checksum: $name" }
    $hash = $match.Groups[1].Value
    if (!(Test-Path -LiteralPath $file -PathType Leaf) -or (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $hash) {
        throw "Checksum mismatch: $name"
    }
}
$root = Join-Path $env:LOCALAPPDATA ('Mewons-Clean-Tests\' + (Get-Date -Format yyyyMMdd-HHmmss) + '-' + [guid]::NewGuid().ToString('N').Substring(0,8))
New-Item -ItemType Directory -Path $root -Force | Out-Null
foreach ($name in $names) { Copy-Item -LiteralPath (Join-Path $source $name) -Destination $root }
Copy-Item -LiteralPath $manifest -Destination $root
'{}' | Set-Content -LiteralPath (Join-Path $root 'shell.json') -Encoding ASCII
New-Item -ItemType File -Path (Join-Path $root 'mewons-clean-profile.marker') | Out-Null
New-Item -ItemType File -Path (Join-Path $root 'mewons-welcome-v1.seen') | Out-Null
$seed = Start-Process -FilePath (Join-Path $root 'norbanner.exe') -ArgumentList '--initialize-clean-profile' -WorkingDirectory $root -Wait -PassThru
if ($seed.ExitCode -ne 0) { throw 'Could not seed the minimal desktop. Previous versions remain untouched.' }
$initial = Get-Content -LiteralPath (Join-Path $root 'shell.json') -Raw | ConvertFrom-Json
if ($initial.bar.side -ne 'bottom' -or $initial.bar.distribution -ne 'balanced' -or
    $initial.theme.musicPalette -ne $true -or $initial.appearance.neonFrame -ne $true -or
    $initial.osd.side -ne 'left' -or $initial.desktop.icons -ne $false -or @($initial.desktop.widgets).Count -ne 4) {
    throw 'Minimal desktop initialization failed. Previous versions remain untouched.'
}

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$user = $identity.Name
$sid = $identity.User.Value
$project = '^(Norbanner|Mewons?|Menio)([-\s(]|$)'
$oldTasks = @(Get-ScheduledTask | Where-Object {
    $_.TaskName -match $project -and $_.State -ne 'Disabled' -and
    $_.Principal.UserId -in @($user,$sid,$env:USERNAME)
})
$oldTasks | Select-Object TaskName,TaskPath,State | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $root 'PreviousTasks.json') -Encoding UTF8
# Per-user Run entries only. Preserve their exact data before removing them.
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$run = Get-ItemProperty -LiteralPath $runKey -ErrorAction SilentlyContinue
$previousRun = @{}
if ($run) {
    foreach ($prop in $run.PSObject.Properties) {
        if ($prop.Name -match $project) { $previousRun[$prop.Name] = $prop.Value }
    }
}
$previousRun | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $root 'PreviousRun.json') -Encoding UTF8
# Exit the shell normally before disabling previous startup entries.
Get-Process norbanner-settings -ErrorAction SilentlyContinue | ForEach-Object { [void]$_.CloseMainWindow() }
$running = @(Get-Process norbanner -ErrorAction SilentlyContinue | Where-Object { $_.Path } | Select-Object -ExpandProperty Path -Unique)
foreach ($exe in $running) {
    if (Test-Path -LiteralPath $exe -PathType Leaf) { Start-Process -FilePath $exe -ArgumentList '--quit' -WorkingDirectory (Split-Path $exe) }
}
for ($i=0; $i -lt 30 -and (Get-Process norbanner,norbanner-settings -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Seconds 1 }
if (Get-Process norbanner,norbanner-settings -ErrorAction SilentlyContinue) { throw 'Close Mewons and its Settings before retrying. No startup entries were changed.' }
$exe = Join-Path $root 'norbanner.exe'
$taskName = 'Mewons-Clean-Test-' + (Split-Path $root -Leaf)
$action = New-ScheduledTaskAction -Execute $exe -WorkingDirectory $root
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Seconds 0)
$registered = $false
try {
    foreach ($task in $oldTasks) { Disable-ScheduledTask -TaskName $task.TaskName -TaskPath $task.TaskPath | Out-Null }
    foreach ($name in $previousRun.Keys) { Remove-ItemProperty -LiteralPath $runKey -Name $name }
    Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Description 'Isolated Mewons test profile' | Out-Null
    $registered = $true
    Start-Process -FilePath $exe -WorkingDirectory $root
} catch {
    if ($registered) { Unregister-ScheduledTask -TaskName $taskName -Confirm:$false -ErrorAction SilentlyContinue }
    foreach ($task in $oldTasks) { Enable-ScheduledTask -TaskName $task.TaskName -TaskPath $task.TaskPath -ErrorAction SilentlyContinue | Out-Null }
    foreach ($name in $previousRun.Keys) { Set-ItemProperty -LiteralPath $runKey -Name $name -Value $previousRun[$name] -ErrorAction SilentlyContinue }
    throw
}
Write-Host "Clean profile: $root" -ForegroundColor Green
Write-Host "Startup task: $taskName" -ForegroundColor Green
Write-Host 'Previous versions and Windows wallpaper were preserved.'
