#requires -Version 7.0
<#
.SYNOPSIS
Suppresses Windows toast notifications on a GitHub-hosted runner for the whole CI job.

.DESCRIPTION
On the hosted windows-11-arm image (and at times x64), ShellExperienceHost shows a
"New notification" toast (window class Windows.UI.Core.CoreWindow). It holds the
foreground, so the key-sending UI gates fail with "the shell must own the foreground
to send keys" (CI runs 48957001328, 48972981412).

This script (1) sets the per-user and policy registry values that turn toasts off,
(2) restarts ShellExperienceHost once so it reads them (Windows starts it again on
demand; explorer.exe is never touched), and (3) with -Watch keeps hiding and closing
any "New notification" window until the job ends. Every action is written to the
console, and to the log in -Watch mode.

CI ONLY: it refuses to run outside GitHub Actions, so it never changes the registry
of a developer machine.
#>
param(
    [switch]$Watch,
    [string]$LogPath
)

$onActions = $env:GITHUB_ACTIONS -eq 'true' -and $env:CI -eq 'true' -and $env:RUNNER_TEMP -and (Test-Path -LiteralPath $env:RUNNER_TEMP)
if (-not $onActions) {
    Write-Error 'Disable-RunnerToasts.ps1 runs only on a GitHub Actions runner.'
    exit 2
}

function Write-ToastLog([string]$Message) {
    $line = '{0:o} {1}' -f [DateTime]::UtcNow, $Message
    if ($LogPath) { Add-Content -LiteralPath $LogPath -Value $line } else { Write-Host $line }
}

Add-Type -Namespace Marknexia -Name ToastWin -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, System.IntPtr p);
public delegate bool EnumProc(System.IntPtr h, System.IntPtr p);
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)] public static extern int GetWindowText(System.IntPtr h, System.Text.StringBuilder s, int n);
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)] public static extern int GetClassName(System.IntPtr h, System.Text.StringBuilder s, int n);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr h, out uint pid);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool PostMessage(System.IntPtr h, uint m, System.IntPtr w, System.IntPtr l);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int cmd);
'@

# Returns a description for each toast window found, after trying to close and hide it.
function Close-ToastWindows {
    $found = [System.Collections.Generic.List[string]]::new()
    $callback = [Marknexia.ToastWin+EnumProc]{
        param($hwnd, $unused)
        $title = [System.Text.StringBuilder]::new(256)
        [void][Marknexia.ToastWin]::GetWindowText($hwnd, $title, 256)
        if ($title.ToString() -eq 'New notification') {
            $class = [System.Text.StringBuilder]::new(256)
            [void][Marknexia.ToastWin]::GetClassName($hwnd, $class, 256)
            $windowPid = 0
            [void][Marknexia.ToastWin]::GetWindowThreadProcessId($hwnd, [ref]$windowPid)
            $owner = (Get-Process -Id $windowPid -ErrorAction SilentlyContinue).ProcessName
            $found.Add(('hwnd 0x{0:x} class {1} process {2}' -f [int64]$hwnd, $class, $owner))
            [void][Marknexia.ToastWin]::PostMessage($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) # WM_CLOSE
            [void][Marknexia.ToastWin]::ShowWindow($hwnd, 0) # SW_HIDE
        }
        $true
    }
    [void][Marknexia.ToastWin]::EnumWindows($callback, [IntPtr]::Zero)
    $found
}

if (-not $Watch) {
    $values = @(
        # Per-user: toasts off (Settings > Notifications).
        @{ Path = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\PushNotifications'; Name = 'ToastEnabled'; Value = 0 },
        @{ Path = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings'; Name = 'NOC_GLOBAL_SETTING_TOASTS_ENABLED'; Value = 0 },
        @{ Path = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings'; Name = 'NOC_GLOBAL_SETTING_ALLOW_TOASTS_ABOVE_LOCK'; Value = 0 },
        @{ Path = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings'; Name = 'NOC_GLOBAL_SETTING_ALLOW_NOTIFICATION_SOUND'; Value = 0 },
        # Policy: no toast notifications, no notification center.
        @{ Path = 'HKCU:\Software\Policies\Microsoft\Windows\CurrentVersion\PushNotifications'; Name = 'NoToastApplicationNotification'; Value = 1 },
        @{ Path = 'HKCU:\Software\Policies\Microsoft\Windows\Explorer'; Name = 'DisableNotificationCenter'; Value = 1 }
    )
    foreach ($entry in $values) {
        try {
            if (-not (Test-Path -LiteralPath $entry.Path)) { New-Item -Path $entry.Path -Force | Out-Null }
            New-ItemProperty -Path $entry.Path -Name $entry.Name -Value $entry.Value -PropertyType DWord -Force | Out-Null
            Write-ToastLog "set $($entry.Path)\$($entry.Name) = $($entry.Value)"
        }
        catch { Write-ToastLog "FAILED $($entry.Path)\$($entry.Name): $($_.Exception.Message)" }
    }
    # ShellExperienceHost reads the values at start. Windows starts it again on demand.
    foreach ($process in @(Get-Process -Name ShellExperienceHost -ErrorAction SilentlyContinue)) {
        Write-ToastLog "restarting ShellExperienceHost $($process.Id)"
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    }
    foreach ($toast in Close-ToastWindows) { Write-ToastLog "closed existing toast: $toast" }
    exit 0
}

$createdNew = $false
$mutex = [System.Threading.Mutex]::new($true, 'Global\MarknexiaRunnerToastWatcher', [ref]$createdNew)
if (-not $createdNew) { Write-ToastLog "toast watcher already running (pid $PID exits)"; exit 0 }
Write-ToastLog "toast watcher started (pid $PID)"
while ($true) {
    foreach ($toast in Close-ToastWindows) { Write-ToastLog "closed toast: $toast" }
    Start-Sleep -Milliseconds 500
}
