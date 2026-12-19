#requires -Version 7.0
<#
.SYNOPSIS
Runs the native (ignored) Rust feasibility gates on an interactive Windows host.

.DESCRIPTION
Runs the WebView2 environment and session native tests, the browser-process
exit recovery test (terminating only the WebView2 browser process that the
test itself started), the UI Automation smoke test against the built shell,
the native accessibility gate (DPI awareness and target size, UIA structure
events, and the high-contrast palette, read only), the WebView2
missing-runtime state (read only), the runtime high-contrast switch (GitHub
Actions only; restored afterwards), the keyboard reachability audit, and the
shell visibility contract.
Intended for local evidence hosts and for CI runners with an interactive
desktop, on x64 and native ARM64.

Writes a JSON summary to -OutputPath. Exits non-zero if any gate fails.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Target,
    [Parameter(Mandatory)][string]$OutputPath
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$results = [ordered]@{}

function Invoke-Gate([string]$Name, [scriptblock]$Body, [int]$Attempts = 1) {
    # Desktop-input gates may be retried: hosted runners intermittently refuse
    # the foreground to a background process. Every failed attempt is kept in
    # the summary, so a retry never hides a failure.
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $failures = @()
    for ($attempt = 1; $attempt -le $Attempts; $attempt++) {
        try {
            & $Body
            if ($LASTEXITCODE -ne 0) { throw "exit code $LASTEXITCODE" }
            $results[$Name] = [ordered]@{ passed = $true; seconds = [math]::Round($clock.Elapsed.TotalSeconds, 1); attempts = $attempt; failedAttempts = $failures }
            return
        }
        catch {
            $failures += "attempt ${attempt}: $_"
        }
    }
    $results[$Name] = [ordered]@{ passed = $false; seconds = [math]::Round($clock.Elapsed.TotalSeconds, 1); attempts = $Attempts; failedAttempts = $failures; error = $failures[-1] }
}

# The hosted windows-11-arm image can raise a "Microsoft account" sign-in
# prompt (a system CoreWindow) at any time; it takes the foreground, and
# Windows then refuses to activate the shell under test (run 42106410645).
# On GitHub Actions only, a watcher closes that prompt's process while the
# gates run and logs each close. The ephemeral runner never signs in.
#
# The same image can also show a Windows toast ("New notification", a
# ShellExperienceHost CoreWindow) that keeps the foreground for a whole run, so
# every desktop gate fails all its attempts (main run 48979775081, ARM64).
# Turning toasts off in the registry did not remove one already showing, and
# the toast's title is not the process's MainWindowTitle (PR #34's runs). So
# the watcher also reads the foreground window itself: when it is that toast,
# it stops ShellExperienceHost, which Windows starts again by itself.
$promptWatcher = $null
if ($env:GITHUB_ACTIONS -eq 'true') {
    $pushNotifications = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\PushNotifications'
    # `New-Item -Force` on the existing key is refused ("unauthorized
    # operation", PR #34's first run), so the key is created only when it is
    # missing. Turning toasts off only helps: if Windows refuses it, the gates
    # still run and the watcher below still closes a toast.
    try {
        if (-not (Test-Path $pushNotifications)) {
            New-Item -Path $pushNotifications | Out-Null
        }
        Set-ItemProperty -Path $pushNotifications -Name ToastEnabled -Type DWord -Value 0
        "turned toasts off: ToastEnabled = $((Get-ItemProperty -Path $pushNotifications).ToastEnabled)"
    }
    catch {
        Write-Host "::warning::Could not turn toasts off: $_"
    }
    Add-Type -Namespace MarknexiaGates -Name Foreground -MemberDefinition @'
[DllImport("user32.dll")] public static extern System.IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr window, out uint processId);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(System.IntPtr window, System.Text.StringBuilder text, int count);
'@
    $promptWatcher = Start-ThreadJob {
        while ($true) {
            foreach ($prompt in Get-Process | Where-Object { $_.MainWindowTitle -eq 'Microsoft account' }) {
                "closed sign-in prompt: $($prompt.Id) $($prompt.ProcessName) $($prompt.Path)"
                Stop-Process -Id $prompt.Id -Force -ErrorAction SilentlyContinue
            }
            $window = [MarknexiaGates.Foreground]::GetForegroundWindow()
            if ($window -ne [IntPtr]::Zero) {
                $title = [Text.StringBuilder]::new(256)
                [void][MarknexiaGates.Foreground]::GetWindowText($window, $title, $title.Capacity)
                $owner = 0
                [void][MarknexiaGates.Foreground]::GetWindowThreadProcessId($window, [ref]$owner)
                $process = Get-Process -Id $owner -ErrorAction SilentlyContinue
                if ($title.ToString() -eq 'New notification' -and $process.ProcessName -eq 'ShellExperienceHost') {
                    "closed notification toast: $($process.Id) $($process.ProcessName)"
                    Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
                }
            }
            Start-Sleep -Milliseconds 500
        }
    }
}

Invoke-Gate 'webview-environment' {
    cargo test --locked --target $Target -p marknexia-webview --test environment -- --ignored --test-threads=1
}
Invoke-Gate 'webview-session' {
    cargo test --locked --target $Target -p marknexia-webview --lib -- --ignored --test-threads=1 --skip native_browser_exit
}

Invoke-Gate 'webview-browser-exit-recovery' {
    $log = Join-Path ([IO.Path]::GetTempPath()) "marknexia-browser-exit-$PID.log"
    $test = Start-Process -FilePath cargo -NoNewWindow -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err" -ArgumentList @(
        'test', '--locked', '--target', $Target, '-p', 'marknexia-webview', '--lib', '--', '--ignored', '--exact',
        'session::native_tests::native_browser_exit_recreates_environment_and_immutable_tabs', '--test-threads=1')
    $deadline = (Get-Date).AddMinutes(10)
    $killed = $false
    while (-not $test.HasExited -and -not $killed -and (Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 2
        $host_ = Get-CimInstance Win32_Process -Filter "Name LIKE 'marknexia_webview-%.exe'" | Select-Object -First 1
        if (-not $host_) { continue }
        $browser = Get-CimInstance Win32_Process -Filter "Name = 'msedgewebview2.exe' AND ParentProcessId = $($host_.ProcessId)" |
            Where-Object { $_.CommandLine -notmatch '--type=' } | Select-Object -First 1
        if (-not $browser) { continue }
        Start-Sleep -Seconds 8
        Stop-Process -Id $browser.ProcessId -Force
        $killed = $true
    }
    $test.WaitForExit(600000) | Out-Null
    Get-Content $log | Select-String 'test result'
    if (-not $killed) { throw 'browser process was never observed' }
    if ($test.ExitCode -ne 0) { throw "browser-exit test failed ($($test.ExitCode))" }
    $global:LASTEXITCODE = 0
}

Invoke-Gate 'shell-build' { cargo build --locked --release --target $Target -p marknexia-win32 }
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$exe = Join-Path $targetDir "$Target\release\marknexia-win32.exe"
Invoke-Gate 'uia-smoke' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test automation_smoke -- --ignored --test-threads=1
} -Attempts 3
# DPI awareness and 44-DIP tab targets, UIA structure events on tab close,
# and the palette against the current (read-only) high-contrast state.
Invoke-Gate 'uia-native-accessibility' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_accessibility -- --ignored --test-threads=1 --nocapture
} -Attempts 3
# Toolbar, menu, sidebar, repository tree, settings and diagnostics bar
# through the native controls' UIA proxies (isolated settings and profile).
Invoke-Gate 'uia-native-chrome' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_chrome -- --ignored --test-threads=1 --nocapture
} -Attempts 3
# Tab close through UIA Invoke, single-instance hand-off, find in page and
# drag reorder. Retried like the other desktop-input gates: hosted runners
# can give the foreground to a terminal or a system window mid-test (main
# run 48861671606, ARM64: a wsl.exe terminal took it during the drag).
Invoke-Gate 'uia-native-input' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_input -- --ignored --test-threads=1 --nocapture
} -Attempts 3
# The WebView2 missing-runtime state, through UIA only (no keys, no clicks):
# WEBVIEW2_BROWSER_EXECUTABLE_FOLDER points at a missing folder, so the
# installed runtime is untouched and Install is never pressed.
Invoke-Gate 'uia-native-runtime' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_runtime -- --ignored --test-threads=1 --nocapture
} -Attempts 1
# Link navigation in a two-file wiki repository: relative links followed by
# UIA Invoke on the page's hyperlinks, anchors, Back and the mouse back
# button (WM_APPCOMMAND), the hovered-link status text, the .NET messages for
# missing and escaping links, and click-to-first-render timings. The Enter
# test sends one key only while the launched shell owns the foreground.
Invoke-Gate 'uia-native-links' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_links -- --ignored --test-threads=1 --nocapture
} -Attempts 2
# Runtime high contrast: SPI_SETHIGHCONTRAST on and off with a
# WM_SETTINGCHANGE broadcast; chrome and page colors from DWM captures, the
# original state restored by a drop guard. The test changes the setting only
# on GitHub Actions (CI, GITHUB_ACTIONS and RUNNER_TEMP) and skips elsewhere.
Invoke-Gate 'uia-native-high-contrast' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_high_contrast -- --ignored --test-threads=1 --nocapture
} -Attempts 2
# Keyboard reachability audit: Tab and Shift+Tab through the chrome (outline
# view, find bar, repository view); every stop named, of a fitting control
# type and keyboard-focused; the tab order is printed. Keys are sent only
# while the launched shell owns the foreground.
Invoke-Gate 'uia-native-keyboard' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_keyboard -- --ignored --test-threads=1 --nocapture
} -Attempts 2
# Document statistics: the status bar facts (and that the status text stays
# out of the tab order), then File > Document details posted as the menu bar
# would send it: the dialog's labelled read-only text holds every fact, Close
# is a full-size target, and Escape closes it (the one key sent, only while
# the launched shell owns the foreground).
Invoke-Gate 'uia-native-details' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_details -- --ignored --test-threads=1 --nocapture
} -Attempts 2
# Favorites, section bookmarks, the library and the home page (COL-1 to
# COL-6): menu commands posted as the menu bar would send them save to the
# isolated library.json; the Library dialog's controls are named, its rows
# and buttons are full-size targets, and Close works through UIA Invoke; the
# home page's links (UIA Invoke) open the library and a favorite. No key is
# sent.
Invoke-Gate 'uia-native-library' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_library -- --ignored --test-threads=1 --nocapture
} -Attempts 2
# View > Search documents (FTS-1 to FTS-12): the dialog's controls are named
# for UIA and its buttons are full-size targets; a search (query set through
# the UIA Value pattern, Search through Invoke) lists the match of the
# document's folder with its heading and line, the query joins the shared
# history in library.json, and Open opens the document in a new tab. No key
# is sent. Two attempts like the other dialog gates: the WebView2 start-up
# can be slow on a cold runner.
Invoke-Gate 'uia-native-search' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_search -- --ignored --test-threads=1 --nocapture
} -Attempts 2
# Side-by-side reading (SBS-1 to SBS-9): View > Side by side, posted as the
# menu bar would send it, shows panes named "Left document" and "Right
# document" and a keyboard-focusable divider (a thumb); an arrow key posted
# to the divider widens the left pane within the minimum widths; the command
# again restores one pane. No input is synthesized.
Invoke-Gate 'uia-native-split' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_split -- --ignored --test-threads=1 --nocapture
} -Attempts 3
# Optional editing (EDIT-1 to EDIT-12): with EnableEditing on, File > Edit
# source (posted as the menu bar would send it) opens an edit control named
# "Markdown source"; its text is set with WM_SETTEXT and File > Save changes
# writes it with the file's byte order mark and CRLF line endings; WM_CLOSE
# with unsaved text asks first and Cancel (UIA Invoke) keeps the window; a
# file over 4 MiB opens no editor; with the setting off nothing opens. No
# input is synthesized. Every file written is a .md text file.
Invoke-Gate 'uia-native-editing' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_editing -- --ignored --test-threads=1 --nocapture
} -Attempts 2
# The handbook and the per-screen help (HELP-1 to HELP-8): Help > Handbook
# and Help for this screen posted as the menu bar would send them, the
# handbook's page links (UIA Invoke), the Help button of the Document
# details, Collections and Reading preferences dialogs (UIA Invoke), and F1
# in the Document details dialog (the only key: a key-down and a key-up,
# sent only while the launched shell owns the foreground).
Invoke-Gate 'uia-native-help' {
    $env:MARKNEXIA_SHELL_EXE = $exe
    cargo test --locked --target $Target -p marknexia-win32 --test native_help -- --ignored --test-threads=1 --nocapture
} -Attempts 2
Invoke-Gate 'shell-visible-contract' {
    pwsh -NoProfile -NonInteractive -File (Join-Path $PSScriptRoot 'Test-RustNativeShell.ps1') -ExePath $exe
}

$closedPrompts = @()
if ($promptWatcher) {
    Stop-Job $promptWatcher
    $closedPrompts = @(Receive-Job $promptWatcher)
    Remove-Job $promptWatcher
    $closedPrompts | ForEach-Object { $_ }
}

$summary = [ordered]@{
    schemaVersion = 'rust-native-gates-v1'
    closedSignInPrompts = $closedPrompts
    target = $Target
    commit = (git rev-parse HEAD).Trim()
    operatingSystem = (Get-CimInstance Win32_OperatingSystem | Select-Object Caption, BuildNumber, OSArchitecture)
    processor = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name.Trim()
    webView2Runtime = (Get-ItemProperty 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}' -ErrorAction SilentlyContinue).pv
    gates = $results
}
[IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($OutputPath))) | Out-Null
$summary | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $OutputPath -Encoding utf8NoBOM
$results.GetEnumerator() | ForEach-Object { "{0}: {1}" -f $_.Key, ($(if ($_.Value.passed) { 'PASS' } else { "FAIL $($_.Value.error)" })) }
if ($results.Values | Where-Object { -not $_.passed }) { exit 1 }
