#requires -Version 7.0
<#
.SYNOPSIS
Keeps the hosted runner image's WSL terminal closed for the whole CI job.

.DESCRIPTION
The windows-11-arm runner image (20261115 and later, and at times the x64 image)
starts Windows Terminal running wsl.exe at some point during the job. A one-off
stop at the start of the job is not enough: it came back during the UI gates and
took the foreground (CI run 47816472234), and runners stalled or lost
communication in the desktop performance step (CI runs 47640757985, 48072773494).

This script runs detached, hidden, for the rest of the job and stops wsl, wslhost,
wslrelay and any Windows Terminal window titled ...wsl.exe every second. Each
stop is appended to the log. The runner ends the process with the job ("Cleaning up
orphan processes"). It refuses to run outside GitHub Actions, so it never touches a
developer machine.
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$LogPath
)

$onActions = $env:GITHUB_ACTIONS -eq 'true' -and $env:CI -eq 'true' -and $env:RUNNER_TEMP -and (Test-Path -LiteralPath $env:RUNNER_TEMP)
if (-not $onActions) {
    Write-Error 'Watch-RunnerWsl.ps1 runs only on a GitHub Actions runner.'
    exit 2
}

$createdNew = $false
$mutex = [System.Threading.Mutex]::new($true, 'Global\MarknexiaRunnerWslWatcher', [ref]$createdNew)
if (-not $createdNew) {
    Add-Content -LiteralPath $LogPath -Value ('{0:o} watcher already running (pid {1} exits)' -f [DateTime]::UtcNow, $PID)
    exit 0
}
Add-Content -LiteralPath $LogPath -Value ("{0:o} watcher started (pid {1})" -f [DateTime]::UtcNow, $PID)
while ($true) {
    $targets = @(Get-Process -Name wsl, wslhost, wslrelay -ErrorAction SilentlyContinue) +
        @(Get-Process -Name WindowsTerminal -ErrorAction SilentlyContinue |
            Where-Object { $_.MainWindowTitle -like '*wsl.exe' })
    foreach ($process in $targets) {
        try {
            Stop-Process -Id $process.Id -Force -ErrorAction Stop
            Add-Content -LiteralPath $LogPath -Value ("{0:o} stopped {1} {2} '{3}'" -f [DateTime]::UtcNow, $process.Id, $process.ProcessName, $process.MainWindowTitle)
        }
        catch { }
    }
    Start-Sleep -Milliseconds 1000
}
