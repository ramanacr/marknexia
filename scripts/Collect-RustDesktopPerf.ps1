#requires -Version 7.0
<#
.SYNOPSIS
Collects live desktop startup samples for the Rust shell on this machine.

.DESCRIPTION
Launches the native shell repeatedly and times three milestones from process
start: the visible top-level shell window, the shell's named
`Local\Marknexia.WebViewReady.<pid>` event (active WebView2 controller exists),
and `Local\Marknexia.FirstRender.<pid>` (active document navigation completed).
After first render it records host private bytes and the summed working set of
the WebView2 process tree separately, then closes the shell with WM_CLOSE.

Every launch runs in its own Windows job object (kill-on-close). Cleanup ends
only the processes in that job: the shell and the WebView2 processes it
started. The collector never walks parent process IDs and never stops a
process by name. After each run it logs the job's process count and peak
memory, free system memory and system process counts, so a leak shows up as
growth from run to run.

Cold runs use a fresh WebView2 user-data folder per run (no profile cache).
Warm runs share one profile that is primed by a discarded run. Neither phase
flushes the OS file cache, so "cold" is a profile-cold approximation; the
output records that definition.

Scenarios: empty-shell starts with no document. small-document passes the
pinned fixture as the command-line argument; large-document generates its
file in %TEMP% exactly as the scenario describes, hashes it, and passes that.
FirstRender then means the opened document's navigation completed, and a run
fails fast when the shell signals Local\Marknexia.StartupFailed.<pid>. The
provenance fixtureDigest is the SHA-256 of the file actually opened, and it
must equal the artifact measurement's fixtureDigest. repository-scan is not
collectable yet (no repository sidebar).

The output is a samples file for Measure-RustDesktopPerf.ps1, bound to the
supplied artifact measurement (commit, hardware, OS, native artifact SHA-256).
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$ArtifactMeasurementPath,
    [Parameter(Mandatory)][string]$ArtifactsRoot,
    [Parameter(Mandatory)][string]$Scenario,
    [Parameter(Mandatory)][string]$OutputPath,
    [ValidateRange(1, 1000)][int]$Runs = 30,
    [ValidateRange(1000, 120000)][int]$TimeoutMs = 30000,
    # The whole collection stops (with a diagnostic) before the CI step's own
    # 15-minute limit would kill it silently.
    [ValidateRange(1, 600)][int]$TotalTimeoutMinutes = 12
)

$ErrorActionPreference = 'Stop'
$artifact = Get-Content -LiteralPath $ArtifactMeasurementPath -Raw | ConvertFrom-Json -AsHashtable
$scenarioData = Get-Content -LiteralPath $Scenario -Raw | ConvertFrom-Json -AsHashtable
$repositoryRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$exe = [IO.Path]::GetFullPath((Join-Path $ArtifactsRoot $artifact.nativeArtifact.path))
$exeHash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
$exeName = [IO.Path]::GetFileName($exe)
$record = @($artifact.artifacts.files | Where-Object { $_.path -ceq $artifact.nativeArtifact.path })
if ($record.Count -ne 1 -or $record[0].sha256 -cne $exeHash) {
    throw 'Native artifact on disk does not match the artifact measurement record.'
}

function Get-Sha256Hex([string]$Path) {
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

# The document the shell opens on its command line, and the digest of exactly
# those bytes. empty-shell opens nothing and keeps the artifact's digest.
$documentPath = $null
$generatedDocument = $null
switch ($scenarioData.id) {
    'empty-shell' { $fixtureDigest = $artifact.fixtureDigest }
    'small-document' {
        $documentPath = [IO.Path]::GetFullPath((Join-Path $repositoryRoot $scenarioData.fixture))
        if (-not (Test-Path -LiteralPath $documentPath -PathType Leaf)) { throw "Scenario fixture not found: $documentPath" }
        $fixtureDigest = Get-Sha256Hex $documentPath
    }
    'large-document' {
        $fixture = $scenarioData.fixture
        $source = [IO.Path]::GetFullPath((Join-Path $repositoryRoot $fixture.source))
        if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw "Scenario fixture source not found: $source" }
        $repeat = [int]$fixture.repeat
        if ($repeat -lt 1) { throw 'large-document fixture.repeat must be positive.' }
        # "Concatenate the UTF-8 source with one newline separator per repeat":
        # each repeat is the source bytes followed by one LF, written byte for
        # byte (no BOM, no newline translation).
        $sourceBytes = [IO.File]::ReadAllBytes($source)
        $unit = [byte[]]::new($sourceBytes.Length + 1)
        [Array]::Copy($sourceBytes, $unit, $sourceBytes.Length)
        $unit[$sourceBytes.Length] = 0x0A
        $generatedDocument = Join-Path ([IO.Path]::GetTempPath()) "marknexia-perf-large-document-$([Guid]::NewGuid().ToString('N')).md"
        $stream = [IO.File]::Open($generatedDocument, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
        try { foreach ($index in 1..$repeat) { $stream.Write($unit, 0, $unit.Length) } }
        finally { $stream.Dispose() }
        $documentPath = $generatedDocument
        # Hash the generated file before any capture run.
        $fixtureDigest = Get-Sha256Hex $documentPath
        Write-Host "Generated large-document fixture ($((Get-Item -LiteralPath $documentPath).Length) bytes, sha256 $fixtureDigest): $documentPath"
    }
    'repository-scan' {
        throw "Scenario 'repository-scan' needs a repository sidebar scan, which the Rust shell does not implement yet; collect empty-shell, small-document or large-document."
    }
    default { throw "Unknown scenario '$($scenarioData.id)'." }
}
if ($fixtureDigest -cne $artifact.fixtureDigest) {
    if ($generatedDocument) { Remove-Item -LiteralPath $generatedDocument -Force -ErrorAction SilentlyContinue }
    throw "Artifact measurement fixtureDigest '$($artifact.fixtureDigest)' does not match the '$($scenarioData.id)' fixture digest '$fixtureDigest'; record the artifact measurement with -FixtureDigest $fixtureDigest."
}

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.ComponentModel;
using System.Runtime.InteropServices;
// One job object per launch. The shell starts suspended, joins the job, then
// resumes, so the shell and every process it starts (the WebView2 tree) are in
// the job and nothing else is. Ending the job ends exactly those processes.
public sealed class ShellJob : IDisposable {
    [StructLayout(LayoutKind.Sequential)]
    private struct BasicLimit {
        public long PerProcessUserTimeLimit; public long PerJobUserTimeLimit; public uint LimitFlags;
        public UIntPtr MinimumWorkingSetSize; public UIntPtr MaximumWorkingSetSize; public uint ActiveProcessLimit;
        public UIntPtr Affinity; public uint PriorityClass; public uint SchedulingClass;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct IoCounters { public ulong R, W, O, RB, WB, OB; }
    [StructLayout(LayoutKind.Sequential)]
    private struct ExtendedLimit {
        public BasicLimit Basic; public IoCounters Io; public UIntPtr ProcessMemoryLimit; public UIntPtr JobMemoryLimit;
        public UIntPtr PeakProcessMemoryUsed; public UIntPtr PeakJobMemoryUsed;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct BasicAccounting {
        public long TotalUserTime, TotalKernelTime, ThisPeriodTotalUserTime, ThisPeriodTotalKernelTime;
        public uint TotalPageFaultCount, TotalProcesses, ActiveProcesses, TotalTerminatedProcesses;
    }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct StartupInfo {
        public int cb; public string lpReserved, lpDesktop, lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags;
        public short wShowWindow, cbReserved2; public IntPtr lpReserved2, hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct ProcessInformation { public IntPtr hProcess, hThread; public uint dwProcessId, dwThreadId; }
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] private static extern IntPtr CreateJobObjectW(IntPtr attributes, string name);
    [DllImport("kernel32.dll", SetLastError = true, EntryPoint = "SetInformationJobObject")] private static extern bool SetLimit(IntPtr job, int infoClass, ref ExtendedLimit info, uint length);
    [DllImport("kernel32.dll", SetLastError = true, EntryPoint = "QueryInformationJobObject")] private static extern bool QueryLimit(IntPtr job, int infoClass, out ExtendedLimit info, uint length, IntPtr returned);
    [DllImport("kernel32.dll", SetLastError = true, EntryPoint = "QueryInformationJobObject")] private static extern bool QueryAccounting(IntPtr job, int infoClass, out BasicAccounting info, uint length, IntPtr returned);
    [DllImport("kernel32.dll", SetLastError = true, EntryPoint = "QueryInformationJobObject")] private static extern bool QueryIdList(IntPtr job, int infoClass, IntPtr buffer, uint length, IntPtr returned);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern bool TerminateJobObject(IntPtr job, uint exitCode);
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] private static extern bool CreateProcessW(string application, StringBuilder commandLine, IntPtr processAttributes, IntPtr threadAttributes, bool inheritHandles, uint flags, IntPtr environment, string directory, ref StartupInfo startup, out ProcessInformation information);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern uint ResumeThread(IntPtr thread);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern bool TerminateProcess(IntPtr process, uint exitCode);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern bool GetExitCodeProcess(IntPtr process, out uint exitCode);
    [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr handle);
    private IntPtr job;
    private IntPtr shell;
    public ShellJob() {
        job = CreateJobObjectW(IntPtr.Zero, null);
        if (job == IntPtr.Zero) { throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateJobObject failed"); }
        var limit = new ExtendedLimit();
        limit.Basic.LimitFlags = 0x2000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        if (!SetLimit(job, 9, ref limit, (uint)Marshal.SizeOf(typeof(ExtendedLimit)))) {
            int error = Marshal.GetLastWin32Error();
            CloseHandle(job); job = IntPtr.Zero;
            throw new Win32Exception(error, "SetInformationJobObject failed");
        }
    }
    // Starts the shell inside the job and returns its process ID. The process
    // handle stays open until Dispose, so the ID cannot be reused meanwhile.
    public int Launch(string exe, string argument) {
        var command = new StringBuilder("\"" + exe + "\"" + (string.IsNullOrEmpty(argument) ? "" : " \"" + argument + "\""));
        var startup = new StartupInfo(); startup.cb = Marshal.SizeOf(typeof(StartupInfo));
        ProcessInformation information;
        // CREATE_SUSPENDED: the shell cannot start a child before it is in the job.
        if (!CreateProcessW(exe, command, IntPtr.Zero, IntPtr.Zero, false, 0x4, IntPtr.Zero, null, ref startup, out information)) {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateProcess failed for " + exe);
        }
        if (!AssignProcessToJobObject(job, information.hProcess)) {
            int error = Marshal.GetLastWin32Error();
            TerminateProcess(information.hProcess, 1);
            CloseHandle(information.hThread); CloseHandle(information.hProcess);
            throw new Win32Exception(error, "AssignProcessToJobObject failed");
        }
        shell = information.hProcess;
        ResumeThread(information.hThread);
        CloseHandle(information.hThread);
        return (int)information.dwProcessId;
    }
    public long ShellExitCode {
        get {
            uint code;
            if (shell == IntPtr.Zero || !GetExitCodeProcess(shell, out code)) { return -1L; }
            return (long)code;
        }
    }
    private BasicAccounting Accounting() {
        BasicAccounting info;
        if (!QueryAccounting(job, 1, out info, (uint)Marshal.SizeOf(typeof(BasicAccounting)), IntPtr.Zero)) { return new BasicAccounting(); }
        return info;
    }
    public int ActiveProcesses { get { return (int)Accounting().ActiveProcesses; } }
    public int TotalProcesses { get { return (int)Accounting().TotalProcesses; } }
    public long PeakJobMemoryBytes {
        get {
            ExtendedLimit info;
            if (!QueryLimit(job, 9, out info, (uint)Marshal.SizeOf(typeof(ExtendedLimit)), IntPtr.Zero)) { return -1; }
            return (long)info.PeakJobMemoryUsed.ToUInt64();
        }
    }
    // IDs of the processes in the job now (the shell included while it runs).
    public int[] ProcessIds() {
        const int capacity = 1024;
        int size = 8 + IntPtr.Size * capacity;
        IntPtr buffer = Marshal.AllocHGlobal(size);
        try {
            if (!QueryIdList(job, 3, buffer, (uint)size, IntPtr.Zero)) { return new int[0]; }
            int count = Marshal.ReadInt32(buffer, 4);
            var ids = new int[count];
            for (int index = 0; index < count; index++) { ids[index] = (int)Marshal.ReadIntPtr(buffer, 8 + index * IntPtr.Size).ToInt64(); }
            return ids;
        }
        finally { Marshal.FreeHGlobal(buffer); }
    }
    // True when no process of the job runs any more; polls, never blocks longer.
    public bool WaitForEmpty(int milliseconds) {
        var clock = System.Diagnostics.Stopwatch.StartNew();
        while (ActiveProcesses > 0) {
            if (clock.ElapsedMilliseconds >= milliseconds) { return false; }
            System.Threading.Thread.Sleep(50);
        }
        return true;
    }
    public void Terminate() { TerminateJobObject(job, 1); }
    public void Dispose() {
        if (shell != IntPtr.Zero) { CloseHandle(shell); shell = IntPtr.Zero; }
        // Kill-on-close: closing the last handle ends anything still in the job.
        if (job != IntPtr.Zero) { CloseHandle(job); job = IntPtr.Zero; }
    }
}
public static class PerfWindowProbe {
    private delegate bool EnumWindowsProc(IntPtr window, IntPtr data);
    [DllImport("user32.dll")] private static extern bool EnumWindows(EnumWindowsProc callback, IntPtr data);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassName(IntPtr window, StringBuilder name, int capacity);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] private static extern bool IsWindowEnabled(IntPtr window);
    [DllImport("user32.dll")] private static extern bool IsHungAppWindow(IntPtr window);
    [DllImport("user32.dll")] private static extern IntPtr GetWindow(IntPtr window, uint command);
    // Never sends a message, so a hung shell cannot block the dump.
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int InternalGetWindowText(IntPtr window, StringBuilder text, int capacity);
    public static string DescribeWindows(uint processId) {
        var lines = new StringBuilder();
        EnumWindows((window, _) => {
            uint owner;
            GetWindowThreadProcessId(window, out owner);
            if (owner != processId) { return true; }
            var name = new StringBuilder(64);
            GetClassName(window, name, name.Capacity);
            var text = new StringBuilder(256);
            InternalGetWindowText(window, text, text.Capacity);
            lines.AppendFormat("  0x{0:X} class={1} title=\"{2}\" visible={3} enabled={4} hung={5} owner=0x{6:X}\n",
                window.ToInt64(), name, text, IsWindowVisible(window), IsWindowEnabled(window),
                IsHungAppWindow(window), GetWindow(window, 4).ToInt64());
            return true;
        }, IntPtr.Zero);
        return lines.Length == 0 ? "  (no top-level windows)\n" : lines.ToString();
    }
    // Process list from a Toolhelp snapshot: no WMI, so it cannot stall the
    // way Win32_Process queries can after many launches on a hosted runner.
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct ProcessEntry {
        public uint dwSize; public uint cntUsage; public uint th32ProcessID; public IntPtr th32DefaultHeapID;
        public uint th32ModuleID; public uint cntThreads; public uint th32ParentProcessID; public int pcPriClassBase;
        public uint dwFlags; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string szExeFile;
    }
    [DllImport("kernel32.dll", SetLastError = true)] private static extern IntPtr CreateToolhelp32Snapshot(uint flags, uint processId);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] private static extern bool Process32FirstW(IntPtr snapshot, ref ProcessEntry entry);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] private static extern bool Process32NextW(IntPtr snapshot, ref ProcessEntry entry);
    [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr handle);
    public static string[] Processes() {
        var result = new System.Collections.Generic.List<string>();
        IntPtr snapshot = CreateToolhelp32Snapshot(2, 0);
        if (snapshot == new IntPtr(-1)) { return result.ToArray(); }
        try {
            var entry = new ProcessEntry { dwSize = (uint)Marshal.SizeOf(typeof(ProcessEntry)) };
            for (bool more = Process32FirstW(snapshot, ref entry); more; more = Process32NextW(snapshot, ref entry)) {
                result.Add(entry.th32ProcessID + "|" + entry.th32ParentProcessID + "|" + entry.szExeFile);
            }
        }
        finally { CloseHandle(snapshot); }
        return result.ToArray();
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct MemoryStatus {
        public uint dwLength; public uint dwMemoryLoad; public ulong ullTotalPhys, ullAvailPhys, ullTotalPageFile, ullAvailPageFile,
            ullTotalVirtual, ullAvailVirtual, ullAvailExtendedVirtual;
    }
    [DllImport("kernel32.dll", SetLastError = true)] private static extern bool GlobalMemoryStatusEx(ref MemoryStatus status);
    public static string SystemMemory() {
        var status = new MemoryStatus { dwLength = (uint)Marshal.SizeOf(typeof(MemoryStatus)) };
        if (!GlobalMemoryStatusEx(ref status)) { return "memory unavailable"; }
        return string.Format("memory load {0}%, {1:N0} MB physical free, {2:N0} MB commit free",
            status.dwMemoryLoad, status.ullAvailPhys >> 20, status.ullAvailPageFile >> 20);
    }
    private static System.Threading.Timer watchdog;
    // What the collector was doing last, named in the watchdog message.
    public static volatile string Phase = "starting";
    // Ends the collector process if it has not finished in time. Pure .NET
    // timer callback: no PowerShell runspace is needed on the timer thread.
    public static void StartWatchdog(int minutes) {
        watchdog = new System.Threading.Timer(_ => {
            Console.Error.WriteLine("Collector watchdog: no completion within " + minutes + " minutes; a call blocked without a timeout. Last phase: " + Phase);
            Environment.Exit(3);
        }, null, TimeSpan.FromMinutes(minutes), System.Threading.Timeout.InfiniteTimeSpan);
    }
    public static IntPtr FindVisibleShell(uint processId) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((window, _) => {
            uint owner;
            GetWindowThreadProcessId(window, out owner);
            if (owner != processId || !IsWindowVisible(window)) { return true; }
            var name = new StringBuilder(64);
            GetClassName(window, name, name.Capacity);
            if (name.ToString() == "MarknexiaRustWindow") { found = window; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
'@

# One line per run, so a leak or memory pressure shows as growth across runs:
# this run's job, the whole system, and the collector process itself.
function Get-RunHealth([ShellJob]$Job) {
    $names = @([PerfWindowProbe]::Processes() | ForEach-Object { $_.Split('|', 3)[2] })
    $webViews = @($names | Where-Object { $_ -ieq 'msedgewebview2.exe' }).Count
    $shells = @($names | Where-Object { $_ -ieq $exeName }).Count
    $self = Get-Process -Id $PID
    $jobPart = if ($Job) { "job $($Job.TotalProcesses) processes, peak $([math]::Round($Job.PeakJobMemoryBytes / 1MB)) MB; " } else { '' }
    return ('{0}system {1}, {2} processes ({3} msedgewebview2, {4} shell); collector {5:N0} MB, {6} handles' -f
        $jobPart, [PerfWindowProbe]::SystemMemory(), $names.Count, $webViews, $shells, ($self.WorkingSet64 / 1MB), $self.HandleCount)
}

function Test-EventSignaled([string]$Name) {
    $handle = $null
    if (-not [System.Threading.EventWaitHandle]::TryOpenExisting($Name, [ref]$handle)) { return $false }
    try { return $handle.WaitOne(0) } finally { $handle.Dispose() }
}

# What the shell process is doing: its state and its top-level windows (a
# modal dialog or a message box shows up here), so a stall is never silent.
function Get-ShellDiagnostic([Diagnostics.Process]$Process) {
    try {
        $Process.Refresh()
        $state = if ($Process.HasExited) { "exited with code $($Process.ExitCode)" }
        else { "running, responding=$($Process.Responding), threads=$($Process.Threads.Count)" }
        $windows = if ($Process.HasExited) { '' } else { [PerfWindowProbe]::DescribeWindows([uint32]$Process.Id) }
        return "shell $($Process.Id) $state`n$windows"
    }
    catch { return "shell diagnostic unavailable: $_" }
}

function Invoke-Run([string]$UserData) {
    $env:MARKNEXIA_WEBVIEW2_USER_DATA = $UserData
    # Default settings for every run: never the user's settings file.
    $env:MARKNEXIA_SETTINGS_PATH = Join-Path $UserData 'settings.json'
    # Own single-instance key: never hand off to another running shell.
    $env:MARKNEXIA_INSTANCE_KEY = "mnx-perf-$PID-$([Guid]::NewGuid().ToString('N'))"
    [PerfWindowProbe]::Phase = "$script:runLabel launch"
    # CreateProcess directly: no ShellExecuteEx (Start-Process), which depends
    # on the desktop shell and can wait without a timeout. The environment
    # variables above are inherited. The shell runs in its own job object.
    $job = [ShellJob]::new()
    $process = $null
    $sample = [ordered]@{}
    $window = [IntPtr]::Zero
    $clock = [Diagnostics.Stopwatch]::StartNew()
    try {
        $id = $job.Launch($exe, $documentPath)
        try { $process = [Diagnostics.Process]::GetProcessById($id) }
        catch { throw "Shell exited early with code $($job.ShellExitCode)." }
        while (-not $sample.Contains('firstRenderMs')) {
            if ($clock.ElapsedMilliseconds -gt $TimeoutMs) {
                throw "Run timed out; reached: $($sample.Keys -join ', ')`n$(Get-ShellDiagnostic $process)"
            }
            if ($process.HasExited) { throw "Shell exited early with code $($process.ExitCode)." }
            if (Test-EventSignaled "Local\Marknexia.StartupFailed.$id") {
                throw "The shell signalled StartupFailed (no startup document or placeholder can render); its status bar names the error."
            }
            if (-not $sample.Contains('shellVisibleMs')) {
                $window = [PerfWindowProbe]::FindVisibleShell([uint32]$id)
                if ($window -ne [IntPtr]::Zero) { $sample.shellVisibleMs = [double]$clock.Elapsed.TotalMilliseconds }
            }
            if (-not $sample.Contains('webViewReadyMs') -and (Test-EventSignaled "Local\Marknexia.WebViewReady.$id")) {
                $sample.webViewReadyMs = [double]$clock.Elapsed.TotalMilliseconds
            }
            if ($sample.Contains('webViewReadyMs') -and (Test-EventSignaled "Local\Marknexia.FirstRender.$id")) {
                $sample.firstRenderMs = [double]$clock.Elapsed.TotalMilliseconds
            }
            Start-Sleep -Milliseconds 2
        }
        [PerfWindowProbe]::Phase = "$script:runLabel memory sample"
        # Let post-render work settle before sampling memory.
        Start-Sleep -Milliseconds 1500
        $process.Refresh()
        $sample.hostPrivateBytes = [double]$process.PrivateMemorySize64
        # The WebView2 processes are the job's members other than the shell. No
        # parent process ID walk: a stale parent ID can match a reused PID.
        $webViewSet = 0.0
        foreach ($memberId in $job.ProcessIds()) {
            if ($memberId -eq $id) { continue }
            $live = Get-Process -Id $memberId -ErrorAction SilentlyContinue
            if ($live -and $live.ProcessName -ieq 'msedgewebview2') { $webViewSet += [double]$live.WorkingSet64 }
        }
        if ($webViewSet -le 0) { throw 'No WebView2 process found in the job of the shell.' }
        $sample.webView2WorkingSetBytes = $webViewSet
        return $sample
    }
    finally {
        [PerfWindowProbe]::Phase = "$script:runLabel close"
        if ($window -ne [IntPtr]::Zero) { [void][PerfWindowProbe]::PostMessage($window, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) }
        if ($process -and -not $process.WaitForExit(10000)) {
            Write-Host "The shell did not exit within 10 s of WM_CLOSE; ending its job.`n$(Get-ShellDiagnostic $process)"
        }
        elseif (-not $job.WaitForEmpty(10000)) {
            # WebView2 normally exits within a few seconds of its host.
            $left = @($job.ProcessIds() | ForEach-Object { (Get-Process -Id $_ -ErrorAction SilentlyContinue).ProcessName })
            Write-Host "$($left.Count) process(es) of the run's job still running 10 s after the shell closed ($($left -join ', ')); ending the job."
        }
        # Ends only this run's job: the shell and the processes it started.
        $job.Terminate()
        if (-not $job.WaitForEmpty(10000)) {
            Write-Host "::warning::$($job.ActiveProcesses) process(es) of the run's job still running 10 s after TerminateJobObject."
        }
        $script:runHealth = Get-RunHealth $job
        if ($process) { $process.Dispose() }
        $job.Dispose()
        Remove-Item Env:\MARKNEXIA_WEBVIEW2_USER_DATA -ErrorAction SilentlyContinue
        Remove-Item Env:\MARKNEXIA_SETTINGS_PATH -ErrorAction SilentlyContinue
        Remove-Item Env:\MARKNEXIA_INSTANCE_KEY -ErrorAction SilentlyContinue
    }
}

# A launch can fail transiently on hosted runners (e.g. STATUS_DLL_INIT_FAILED
# 0xC0000142 when desktop resources run low). Retry such a run at most three times, with back-off;
# every retry is recorded in the samples so nothing is hidden.
$script:retries = [System.Collections.Generic.List[object]]::new()
$script:collection = [Diagnostics.Stopwatch]::StartNew()
$script:runHealth = ''
Write-Host "Before the first run: $(Get-RunHealth $null)"
# Hard backstop: if any call blocks past the overall deadline, end the
# collector with a clear error instead of running into the CI step timeout.
[PerfWindowProbe]::StartWatchdog($TotalTimeoutMinutes + 1)
function Invoke-MeasuredRun([string]$UserData, [string]$Label) {
    if ($script:collection.Elapsed.TotalMinutes -gt $TotalTimeoutMinutes) {
        throw "Collection exceeded $TotalTimeoutMinutes minutes before run $Label."
    }
    for ($attempt = 1; ; $attempt++) {
        try {
            $script:runLabel = "$Label attempt $attempt"
            [PerfWindowProbe]::Phase = "$script:runLabel wait for first render"
            $run = [Diagnostics.Stopwatch]::StartNew()
            $sample = Invoke-Run $UserData
            Write-Host ("{0}: first render {1:N0} ms, run {2:N1} s; {3}" -f $Label, $sample.firstRenderMs, $run.Elapsed.TotalSeconds, $script:runHealth)
            return $sample
        }
        catch {
            Write-Host "$Label attempt $attempt failed: $_`n  $script:runHealth"
            if ($attempt -ge 4 -or "$_" -notmatch 'Shell exited early') { throw }
            $script:retries.Add([ordered]@{ run = $Label; attempt = $attempt; reason = "$_" })
            # Back off: on hosted runners the 0xC0000142 launch failures came
            # in bursts right after a run whose WebView2 processes were slow
            # to exit (CI runs 42369583603, 42391046714, 42391048861), and a
            # 2-second pause was not enough for the desktop to recover.
            Start-Sleep -Seconds (5 * $attempt * $attempt)
        }
    }
}

$profileRoot = Join-Path ([IO.Path]::GetTempPath()) "marknexia-perf-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $profileRoot | Out-Null
try {
    $cold = foreach ($index in 1..$Runs) {
        $folder = Join-Path $profileRoot "cold-$index"
        Invoke-MeasuredRun $folder "cold-$index"
        # WebView2 can still be deleting profile files; a vanished file raises a
        # terminating error despite SilentlyContinue, and the folder is temporary.
        [PerfWindowProbe]::Phase = "cold-$index profile cleanup"
        try { Remove-Item -LiteralPath $folder -Recurse -Force -ErrorAction SilentlyContinue } catch { }
    }
    $warmFolder = Join-Path $profileRoot 'warm'
    [void](Invoke-MeasuredRun $warmFolder 'warm-prime')
    $warm = foreach ($index in 1..$Runs) { Invoke-MeasuredRun $warmFolder "warm-$index" }
}
finally {
    try { Remove-Item -LiteralPath $profileRoot -Recurse -Force -ErrorAction SilentlyContinue } catch { }
    if ($generatedDocument) { Remove-Item -LiteralPath $generatedDocument -Force -ErrorAction SilentlyContinue }
}

$samples = [ordered]@{
    sampleSource = 'collected-local'
    coldDefinition = 'fresh WebView2 user-data folder per run; OS file cache not flushed'
    warmDefinition = 'shared WebView2 user-data folder primed by one discarded run'
    webViewResidency = 'separate-process'
    retriedRuns = @($script:retries)
    provenance = [ordered]@{
        commit = $artifact.commit
        fixtureDigest = $fixtureDigest
        scenario = [ordered]@{
            id = $scenarioData.id
            sha256 = (Get-FileHash -LiteralPath $Scenario -Algorithm SHA256).Hash.ToLowerInvariant()
        }
        architecture = $artifact.architecture
        nativeArtifact = $artifact.nativeArtifact
        nativeArtifactSha256 = $exeHash
        hardware = $artifact.hardware
        operatingSystem = $artifact.operatingSystem
    }
    cold = @($cold)
    warm = @($warm)
}
[IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($OutputPath))) | Out-Null
$samples | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $OutputPath -Encoding utf8NoBOM
Write-Host "Collected $Runs cold and $Runs warm samples to $OutputPath."
