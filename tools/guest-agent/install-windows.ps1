# Install the RayNu-V guest agent. Offline and safe to rerun.
#Requires -Version 5.1
#Requires -RunAsAdministrator

$ErrorActionPreference = "Stop"
$Task = "RayNuGuestAgent"
$Dir = "C:\ProgramData\RayNu"
$Dest = "C:\ProgramData\RayNu\raynu-guest-agent.ps1"

if (Get-ScheduledTask -TaskName $Task -ErrorAction SilentlyContinue) {
    Stop-ScheduledTask -TaskName $Task -ErrorAction SilentlyContinue
    Unregister-ScheduledTask -TaskName $Task -Confirm:$false
}

New-Item -ItemType Directory -Path $Dir -Force | Out-Null
# SYSTEM runs this script, so only Administrators and SYSTEM may write here.
icacls $Dir /inheritance:r /grant:r "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-18:(OI)(CI)F" | Out-Null
if ($LASTEXITCODE -ne 0) { throw "Could not secure $Dir" }
Copy-Item -Path (Join-Path $PSScriptRoot "raynu-guest-agent.ps1") -Destination $Dest -Force
Set-ItemProperty -Path $Dest -Name IsReadOnly -Value $false

$Action = New-ScheduledTaskAction -Execute "powershell.exe" `
    -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File C:\ProgramData\RayNu\raynu-guest-agent.ps1"
$Trigger = New-ScheduledTaskTrigger -AtStartup
$Principal = New-ScheduledTaskPrincipal -UserId "NT AUTHORITY\SYSTEM" -LogonType ServiceAccount -RunLevel Highest
$Settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
Register-ScheduledTask -TaskName $Task -Action $Action -Trigger $Trigger `
    -Principal $Principal -Settings $Settings -Force | Out-Null
Start-ScheduledTask -TaskName $Task
Start-Sleep -Seconds 2
Write-Host ("{0}: {1}" -f $Task, (Get-ScheduledTask -TaskName $Task).State)
