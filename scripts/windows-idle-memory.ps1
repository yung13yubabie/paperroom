# Windows desktop session, PowerShell 7, and Python 3 with sqlite3 required. Use a trusted portable paperroom.exe.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [ValidateRange(10,600)][int]$SettleSeconds = 30,
    [ValidateRange(30,3600)][int]$IdleSeconds = 300,
    [ValidateRange(1,10)][int]$IntervalSeconds = 2
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::UserInteractive) { throw 'Run from PowerShell 7 in an interactive Windows desktop session.' }
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$hash = (Get-FileHash -LiteralPath $Exe -Algorithm SHA256).Hash
$OutputDirectory = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
if (Test-Path -LiteralPath $OutputDirectory) { throw 'Use a new output directory to avoid mixing evidence.' }
$null = New-Item -Path $OutputDirectory -ItemType Directory
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class PaperroomIdleWin32 {
    [DllImport("user32.dll", SetLastError=true)] static extern uint GetGuiResources(IntPtr process, uint flags);
    [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr window, int id);
    [DllImport("user32.dll", EntryPoint="SendMessageW")] public static extern IntPtr Send(IntPtr hwnd, uint message, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", EntryPoint="SendMessageW", CharSet=CharSet.Unicode)] public static extern IntPtr Set(IntPtr hwnd, uint message, IntPtr wParam, string text);
    [DllImport("user32.dll", EntryPoint="SendMessageW", CharSet=CharSet.Unicode)] public static extern IntPtr Get(IntPtr hwnd, uint message, IntPtr wParam, StringBuilder text);
    public static long GuiCount(IntPtr process, uint flags) {
        uint value = GetGuiResources(process, flags);
        return value == 0 && Marshal.GetLastWin32Error() != 0 ? -1 : value;
    }
}
'@
function New-Case([string]$Name) {
    $folder = Join-Path $OutputDirectory $Name
    foreach ($part in 'bin', 'local', 'temp') { $null = New-Item -Path (Join-Path $folder $part) -ItemType Directory -Force }
    Copy-Item -LiteralPath $Exe -Destination (Join-Path $folder 'bin/paperroom.exe')
    return $folder
}
function Start-Case([string]$Folder) {
    $bin = Join-Path $Folder 'bin'
    $info = [Diagnostics.ProcessStartInfo]::new((Join-Path $bin 'paperroom.exe'))
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $bin
    $info.Environment['LOCALAPPDATA'] = Join-Path $Folder 'local'
    $info.Environment['TEMP'] = Join-Path $Folder 'temp'
    $info.Environment['TMP'] = Join-Path $Folder 'temp'
    $info.ArgumentList.Add('--portable')
    return [Diagnostics.Process]::Start($info)
}
function Stop-Case([Diagnostics.Process]$Process, [switch]$RequireNormal) {
    try {
        $normal = $false
        if (!$Process.HasExited) {
            $normal = $Process.CloseMainWindow() -and $Process.WaitForExit(10000) -and $Process.ExitCode -eq 0
            if (!$Process.HasExited) { $Process.Kill(); $Process.WaitForExit() }
        }
        if ($RequireNormal -and !$normal) { throw 'Paperroom did not close normally.' }
    } finally { $Process.Dispose() }
}
function Get-Editor([Diagnostics.Process]$Process) {
    $Process.Refresh()
    if ($Process.HasExited) { throw "Paperroom exited early (code $($Process.ExitCode))." }
    return [PaperroomIdleWin32]::GetDlgItem($Process.MainWindowHandle, 103)
}
function Read-Control([IntPtr]$Control) {
    $buffer = [Text.StringBuilder]::new(512)
    $null = [PaperroomIdleWin32]::Get($Control, 13, [IntPtr]512, $buffer)
    return $buffer.ToString()
}
function Read-FileBytes([string]$Path) {
    $file = Get-Item -LiteralPath $Path -ErrorAction SilentlyContinue
    if ($null -eq $file) { return $null }
    return $file.Length
}
function Measure-Idle([string]$Name, [string]$Folder) {
    $db = Join-Path $Folder 'bin/paperroom-data/notes.sqlite3'
    $rows = [Collections.Generic.List[object]]::new()
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $process = Start-Case $Folder
    $readyAt = $null
    $healthy = $false
    try {
        do {
            $editor = Get-Editor $process
            $seconds = $clock.Elapsed.TotalSeconds
            if ($null -eq $readyAt -and $editor -ne [IntPtr]::Zero) { $readyAt = $seconds }
            $phase = if ($null -eq $readyAt) { 'startup' } elseif ($seconds -lt ($readyAt + $SettleSeconds)) { 'settle' } else { 'idle' }
            $gdi = [PaperroomIdleWin32]::GuiCount($process.Handle, 0)
            $user = [PaperroomIdleWin32]::GuiCount($process.Handle, 1)
            # Snapshot filesystem length only; don't open SQLite/WAL or force GC/checkpoints during sampling.
            $rows.Add([pscustomobject]@{
                Run = $Name; Phase = $phase; ElapsedSeconds = [Math]::Round($seconds,3)
                ProcessId = $process.Id
                EditorReady = ($editor -ne [IntPtr]::Zero)
                PrivateBytes = $process.PrivateMemorySize64; WorkingSetBytes = $process.WorkingSet64
                HandleCount = $process.HandleCount; GdiObjects = $gdi; UserObjects = $user
                CpuMilliseconds = [Math]::Round($process.TotalProcessorTime.TotalMilliseconds,3)
                DbBytes = Read-FileBytes $db; WalBytes = Read-FileBytes "${db}-wal"; ShmBytes = Read-FileBytes "${db}-shm"
            })
            if ($null -eq $readyAt -and $seconds -gt 30) { throw "Editor did not open for $Name." }
            if ($null -ne $readyAt -and $seconds -ge ($readyAt + $SettleSeconds + $IdleSeconds)) { break }
            # Before the editor appears, take fast birth samples to help distinguish startup allocations.
            if ($null -eq $readyAt) { Start-Sleep -Milliseconds 150 }
            else { Start-Sleep -Seconds $IntervalSeconds }
        } while ($true)
        $healthy = $true
    } finally {
        try { $rows | Export-Csv -LiteralPath (Join-Path $OutputDirectory "$Name.csv") -NoTypeInformation }
        finally { Stop-Case $process -RequireNormal:$healthy }
    }
    if (!(Test-Path -LiteralPath $db -PathType Leaf)) { throw "Expected a portable DB for $Name." }
    $idle = @($rows | Where-Object Phase -eq 'idle')
    if ($idle.Count -lt 3 -or @($idle | Where-Object { $_.GdiObjects -lt 0 -or $_.UserObjects -lt 0 }).Count) {
        throw "Insufficient hold samples or unavailable GUI counters for $Name. Inspect CSV."
    }
    $first = $idle[0]
    $mid = $idle[[int][Math]::Floor($idle.Count/2)]
    $last = $idle[-1]
    return [pscustomobject]@{
        Run = $Name; ReadySeconds = [Math]::Round($readyAt,3); SettleSeconds = $SettleSeconds
        IdleObservedSeconds = [Math]::Round($last.ElapsedSeconds - $first.ElapsedSeconds,3)
        IdleSamples = $idle.Count
        FirstIdle = $first; MidIdle = $mid; LastIdle = $last
        IdleDeltaPrivateBytes = ($last.PrivateBytes - $first.PrivateBytes)
        LateDeltaPrivateBytes = ($last.PrivateBytes - $mid.PrivateBytes)
        IdleDeltaWorkingSetBytes = ($last.WorkingSetBytes - $first.WorkingSetBytes)
        IdleDeltaHandleCount = ($last.HandleCount - $first.HandleCount)
        IdleDeltaGdiObjects = ($last.GdiObjects - $first.GdiObjects)
        IdleDeltaUserObjects = ($last.UserObjects - $first.UserObjects)
        IdleDeltaCpuMilliseconds = ($last.CpuMilliseconds - $first.CpuMilliseconds)
    }
}
$summary = [Collections.Generic.List[object]]::new()
$complete = $false
try {
    $clean = New-Case 'clean-portable'
    $summary.Add((Measure-Idle 'clean-portable' $clean))
    # Populate a separate synthetic workspace through the real native app, with no user files.
    $seed = New-Case 'synthetic-source'
    $process = Start-Case $seed
    try {
        $deadline = [DateTime]::UtcNow.AddSeconds(30)
        while ((Get-Editor $process) -eq [IntPtr]::Zero) {
            if ([DateTime]::UtcNow -gt $deadline) { throw 'Synthetic editor did not open.' }
            Start-Sleep -Milliseconds 100
        }
        $window = $process.MainWindowHandle
        for ($i = 1; $i -le 24; $i++) {
            $title = "Synthetic idle QA note $i"
            # WM_COMMAND / NEW (108), not EDIT (110), which toggles the current note.
            $null = [PaperroomIdleWin32]::Send($window, 273, [IntPtr]108, [IntPtr]::Zero)
            $editor = Get-Editor $process
            if ((Read-Control $editor) -cne '未命名筆記') { throw "NEW did not open a separate editable note for fixture row $i." }
            $null = [PaperroomIdleWin32]::Set($editor, 12, [IntPtr]::Zero, $title)
            $status = [PaperroomIdleWin32]::GetDlgItem($window, 116)
            # These stable native controls are also exercised by scripts/windows-storage.ps1.
            if ((Read-Control $editor) -cne $title -or (Read-Control $status) -cne '有尚未儲存的修改…') { throw "Synthetic title $i was not committed to the editor." }
            $deadline = [DateTime]::UtcNow.AddSeconds(10)
            while ((Read-Control $status) -cne '已儲存至此電腦') {
                if ([DateTime]::UtcNow -gt $deadline) { throw "Synthetic title $i was not saved." }
                Start-Sleep -Milliseconds 100
            }
        }
    } finally { Stop-Case $process -RequireNormal }
    $seedData = Join-Path $seed 'bin/paperroom-data'
    foreach ($leaf in 'notes.sqlite3-wal','notes.sqlite3-shm') {
        if (Test-Path -LiteralPath (Join-Path $seedData $leaf)) {
            throw "The source workspace left behind $leaf after closing. Don't take a potentially inconsistent DB-only snapshot."
        }
    }
    $copied = New-Case 'copied-workspace'
    Copy-Item -LiteralPath $seedData -Destination (Join-Path $copied 'bin/paperroom-data') -Recurse
    $copiedDb = Join-Path $copied 'bin/paperroom-data/notes.sqlite3'
    $fixtureVerifier = @'
from pathlib import Path
from contextlib import closing
import sqlite3
import sys

path = Path(sys.argv[1]).resolve()
with closing(sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)) as con:
    assert con.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
    rows = con.execute(
        "SELECT title, parent, trash_root FROM notes WHERE title LIKE ?",
        ("Synthetic idle QA note %",),
    ).fetchall()
expected = [(f"Synthetic idle QA note {i}", None, None) for i in range(1, 25)]
assert sorted(rows) == sorted(expected), (len(rows), len(expected))
print("Verified 24 distinct root notes in copied workspace.")
'@
    $fixtureVerifier | python - $copiedDb
    if ($LASTEXITCODE -ne 0) { throw 'Copied fixture did not contain all 24 native notes.' }
    $summary.Add((Measure-Idle 'copied-workspace' $copied))
    $complete = $true
} finally {
    [pscustomobject]@{
        Sha256 = $hash; WindowsVersion = [Environment]::OSVersion.VersionString
        SampleIntervalSeconds = $IntervalSeconds
        Complete = $complete
        Runs = $summary.ToArray()
        Caveat = 'Diagnostic only. Repeat and compare the same host and fixture conditions before drawing a leak conclusion.'
    } | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $OutputDirectory 'summary.json') -Encoding utf8
}
