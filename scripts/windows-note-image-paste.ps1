# Run from an isolated interactive Windows desktop:
# pwsh -STA -File scripts/windows-note-image-paste.ps1 -Exe <file> -ExeSha256 <sha> -EvidenceDirectory <empty-folder>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][ValidatePattern('\A[0-9a-fA-F]{64}\z')][string]$ExeSha256,
    [Parameter(Mandatory)][string]$EvidenceDirectory,
    [switch]$RequireEditableImage,
    [switch]$RequireDraftPreview,
    [switch]$RequireWorkspaceChrome
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA' -or
    ![Environment]::UserInteractive -or [Diagnostics.Process]::GetCurrentProcess().SessionId -eq 0) {
    throw 'Use pwsh -STA on an unlocked, interactive Windows test desktop.'
}

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
public static class PaperroomImagePasteGui {
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] private struct GuiThread {
        public uint Size, Flags;
        public IntPtr Active, Focus, Capture, MenuOwner, MoveSize, Caret;
        public Rect CaretRect;
    }
    [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr hwnd, int id);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint process);
    [DllImport("user32.dll")] private static extern bool GetGUIThreadInfo(uint thread, ref GuiThread info);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect region);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hwnd, int command);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hwnd, out Rect region);
    [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr hwnd, int x, int y, int width, int height, bool repaint);
    [DllImport("user32.dll")] private static extern uint CountClipboardFormats();
    [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber();
    [DllImport("user32.dll")] public static extern bool IsClipboardFormatAvailable(uint format);
    [DllImport("user32.dll")] public static extern bool OpenClipboard(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool CloseClipboard();
    [DllImport("user32.dll")] private static extern bool EmptyClipboard();
    [DllImport("user32.dll", SetLastError=true)] private static extern IntPtr SetClipboardData(uint format, IntPtr memory);
    [DllImport("kernel32.dll", SetLastError=true)] private static extern IntPtr GlobalAlloc(uint flags, UIntPtr size);
    [DllImport("kernel32.dll", SetLastError=true)] private static extern IntPtr GlobalLock(IntPtr memory);
    [DllImport("kernel32.dll", SetLastError=true)] private static extern bool GlobalUnlock(IntPtr memory);
    [DllImport("kernel32.dll")] private static extern IntPtr GlobalFree(IntPtr memory);
    [DllImport("user32.dll", ExactSpelling=true)] public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll", ExactSpelling=true)] private static extern IntPtr SendMessageTimeoutW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr result);
    [DllImport("user32.dll", EntryPoint="SendMessageTimeoutW", CharSet=CharSet.Unicode, ExactSpelling=true)]
    private static extern IntPtr ReadText(IntPtr hwnd, uint msg, IntPtr w, StringBuilder l, uint flags, uint timeout, out IntPtr result);
    [DllImport("user32.dll", EntryPoint="SendMessageTimeoutW", CharSet=CharSet.Unicode, ExactSpelling=true)]
    private static extern IntPtr WriteText(IntPtr hwnd, uint msg, IntPtr w, string l, uint flags, uint timeout, out IntPtr result);
    public static void Send(IntPtr hwnd, uint msg, IntPtr w, IntPtr l) {
        if (SendMessageTimeoutW(hwnd, msg, w, l, 0x23, 3000, out _) == IntPtr.Zero)
            throw new InvalidOperationException("Native message timed out: " + msg);
    }
    public static string Read(IntPtr hwnd) {
        var text = new StringBuilder(4096);
        if (ReadText(hwnd, 13, (IntPtr)text.Capacity, text, 0x23, 3000, out IntPtr chars) == IntPtr.Zero ||
            chars.ToInt64() >= text.Capacity - 1) throw new InvalidOperationException("Unable to read native text.");
        return text.ToString();
    }
    public static void Write(IntPtr hwnd, string text) {
        if (WriteText(hwnd, 12, IntPtr.Zero, text, 0x23, 3000, out IntPtr changed) == IntPtr.Zero ||
            changed == IntPtr.Zero) throw new InvalidOperationException("Unable to write native editor.");
    }
    public static bool InForeground(IntPtr hwnd) { return GetForegroundWindow() == hwnd; }
    public static bool FocusedEditor(IntPtr root, IntPtr editor) {
        uint thread = GetWindowThreadProcessId(root, out _);
        var state = new GuiThread { Size = (uint)Marshal.SizeOf<GuiThread>() };
        return InForeground(root) && GetGUIThreadInfo(thread, ref state) && state.Focus == editor;
    }
    public static uint PutDibIntoEmptyClipboard(IntPtr owner, byte[] dib) {
        if (!OpenClipboard(owner)) throw new InvalidOperationException("Cannot acquire OS clipboard.");
        IntPtr memory = IntPtr.Zero;
        try {
            if (CountClipboardFormats() != 0) throw new InvalidOperationException("Test requires an empty clipboard; user contents were not changed.");
            if (!EmptyClipboard()) throw new InvalidOperationException("Cannot initialize empty OS clipboard.");
            memory = GlobalAlloc(2, (UIntPtr)(uint)dib.Length);
            if (memory == IntPtr.Zero) throw new Win32Exception();
            IntPtr address = GlobalLock(memory);
            if (address == IntPtr.Zero) throw new Win32Exception();
            try { Marshal.Copy(dib, 0, address, dib.Length); }
            finally { GlobalUnlock(memory); }
            if (SetClipboardData(8, memory) == IntPtr.Zero) throw new Win32Exception();
            memory = IntPtr.Zero; // Ownership passed to Windows.
        } finally {
            if (memory != IntPtr.Zero) GlobalFree(memory);
            CloseClipboard();
        }
        return GetClipboardSequenceNumber();
    }
    public static void ClearFixtureClipboard(IntPtr owner, uint sequence) {
        if (!OpenClipboard(owner)) throw new InvalidOperationException("Cannot acquire clipboard for fixture cleanup.");
        try {
            if (GetClipboardSequenceNumber() != sequence) return;
            if (!EmptyClipboard()) throw new InvalidOperationException("Cannot clean test fixture clipboard.");
        } finally { CloseClipboard(); }
    }
}
'@

function Wait-For([string]$Description,[scriptblock]$Check) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while ($timer.Elapsed.TotalSeconds -lt 12) {
        if ($process -and $process.HasExited) { throw "Paperroom exited before: $Description." }
        $found = & $Check
        if ($found) { return $found }
        Start-Sleep -Milliseconds 100
    }
    throw "Timed out waiting for $Description."
}
function Control([int]$Id) {
    $child = [PaperroomImagePasteGui]::GetDlgItem($window,$Id)
    if ($child -eq [IntPtr]::Zero) { throw "Missing native control #$Id." }
    return $child
}
function Command([int]$Id) {
    # Use the real native button notification rather than altering the model.
    if (![PaperroomImagePasteGui]::PostMessageW($window,0x0111,[IntPtr]$Id,(Control $Id))) {
        throw "Unable to press native button #$Id."
    }
}
function Start-Notebook {
    $script:process = Start-Process -FilePath $copy -ArgumentList '--portable' -WorkingDirectory $root -PassThru
    $script:window = Wait-For 'Paperroom native window' {
        $process.Refresh()
        if ($process.MainWindowHandle -ne [IntPtr]::Zero) { $process.MainWindowHandle }
    }
    $null = [PaperroomImagePasteGui]::ShowWindow($window,3)
    $null = [PaperroomImagePasteGui]::SetForegroundWindow($window)
    $null = Wait-For 'Paperroom foreground' { [PaperroomImagePasteGui]::InForeground($window) }
}
function Stop-Notebook {
    if (![PaperroomImagePasteGui]::PostMessageW($window,0x0010,[IntPtr]::Zero,[IntPtr]::Zero) -or
        !$process.WaitForExit(10000) -or $process.ExitCode -ne 0) { throw 'Paperroom did not close cleanly.' }
    $process.Dispose()
    $script:process = $null
}
function New-FixtureDib {
    $side = 64
    $stride = $side * 3
    $data = [byte[]]::new(40 + $side * $stride)
    [BitConverter]::GetBytes([int]40).CopyTo($data,0)
    [BitConverter]::GetBytes([int]$side).CopyTo($data,4)
    [BitConverter]::GetBytes([int]$side).CopyTo($data,8)
    [BitConverter]::GetBytes([uint16]1).CopyTo($data,12)
    [BitConverter]::GetBytes([uint16]24).CopyTo($data,14)
    [BitConverter]::GetBytes([int]($side * $stride)).CopyTo($data,20)
    for ($y=0; $y -lt $side; $y++) {
        for ($x=0; $x -lt $side; $x++) {
            $i = 40 + $y * $stride + $x * 3
            if ($x -lt 32) { $data[$i] = 227; $data[$i+1] = 14; $data[$i+2] = 251 }
            else { $data[$i] = 93; $data[$i+1] = 245; $data[$i+2] = 19 }
        }
    }
    return ,$data
}
function Measure-VisibleFixture([IntPtr]$Control,[string]$Name) {
    if (![PaperroomImagePasteGui]::InForeground($window) -or ![PaperroomImagePasteGui]::IsWindowVisible($Control)) {
        throw "Cannot capture inactive native content pane: $Name."
    }
    $rect = [PaperroomImagePasteGui+Rect]::new()
    if (![PaperroomImagePasteGui]::GetWindowRect($Control,[ref]$rect)) { throw 'Cannot locate native content pane.' }
    $width = $rect.Right - $rect.Left
    $height = $rect.Bottom - $rect.Top
    if ($width -lt 120 -or $height -lt 120) { throw 'Native content pane is too small for visual QA.' }
    $bmp = [Drawing.Bitmap]::new($width,$height)
    $graphics = [Drawing.Graphics]::FromImage($bmp)
    try {
        $graphics.CopyFromScreen($rect.Left,$rect.Top,0,0,$bmp.Size)
        $magenta = 0
        $green = 0
        $magentaMinX = $width
        $greenMinX = $width
        $firstFixtureY = $height
        $lastFixtureY = -1
        $ink = [Collections.Generic.List[int]]::new()
        # The fixture is placed on a short note, within the upper part of the pane.
        for ($y=0; $y -lt [Math]::Min(320,$height); $y++) {
            for ($x=0; $x -lt [Math]::Min(480,$width-20); $x++) {
                $pixel = $bmp.GetPixel($x,$y)
                if ($pixel.R -ge 245 -and $pixel.G -le 21 -and $pixel.B -ge 218 -and $pixel.B -le 237) {
                    $magenta++
                    $magentaMinX = [Math]::Min($magentaMinX,$x)
                    $firstFixtureY = [Math]::Min($firstFixtureY,$y)
                    $lastFixtureY = [Math]::Max($lastFixtureY,$y)
                }
                if ($pixel.R -le 27 -and $pixel.G -ge 237 -and $pixel.B -ge 84 -and $pixel.B -le 103) {
                    $green++
                    $greenMinX = [Math]::Min($greenMinX,$x)
                    $firstFixtureY = [Math]::Min($firstFixtureY,$y)
                    $lastFixtureY = [Math]::Max($lastFixtureY,$y)
                }
                # Dark glyph strokes excluding the outer border and both fixture colors.
                if ($x -ge 3 -and $y -ge 3 -and $pixel.R -lt 105 -and $pixel.G -lt 105 -and $pixel.B -lt 105) {
                    $ink.Add($y)
                }
            }
        }
        $bmp.Save((Join-Path $evidence "$Name.png"),[Drawing.Imaging.ImageFormat]::Png)
        $inkAbove = 0
        $inkBelow = 0
        if ($lastFixtureY -ge 0) {
            foreach ($row in $ink) {
                if ($row -lt $firstFixtureY - 2) { $inkAbove++ }
                if ($row -gt $lastFixtureY + 2) { $inkBelow++ }
            }
        }
        return [ordered]@{ magenta=$magenta; green=$green; firstMagentaX=$magentaMinX; firstGreenX=$greenMinX;
            firstFixtureY=$firstFixtureY; lastFixtureY=$lastFixtureY; inkAbove=$inkAbove; inkBelow=$inkBelow }
    } finally { $graphics.Dispose(); $bmp.Dispose() }
}
function Assert-DisplayedOrder([IntPtr]$View) {
    $value = [PaperroomImagePasteGui]::Read($View)
    $a = $value.IndexOf($before,[StringComparison]::Ordinal)
    $b = $value.IndexOf($after,[StringComparison]::Ordinal)
    if ($a -lt 0 -or $b -le $a) { throw 'Surrounding text missing or out of order.' }
}
function Assert-FixturePixels($Pixels,[string]$Phase) {
    if ($Pixels.magenta -lt 32 -or $Pixels.green -lt 32 -or $Pixels.firstMagentaX -ge $Pixels.firstGreenX) {
        throw "Fixture pixels were not proven in the visible content pane: $Phase."
    }
    if ($Pixels.inkAbove -lt 32 -or $Pixels.inkBelow -lt 32) {
        throw "Fixture pixels are not between the two visible text rows: $Phase."
    }
}


function Get-WorkspaceSize([string]$Stage) {
    $outer= New-Object PaperroomImagePasteGui+Rect
    $client= New-Object PaperroomImagePasteGui+Rect
    if (![PaperroomImagePasteGui]::GetWindowRect($window,[ref]$outer) -or
        ![PaperroomImagePasteGui]::GetClientRect($window,[ref]$client)) { throw 'Cannot read window geometry.' }
    $dpi = [PaperroomImagePasteGui]::GetDpiForWindow($window)
    $harnessDpi = [PaperroomImagePasteGui]::GetDpiForWindow($owner.Handle)
    $work = [Windows.Forms.Screen]::FromHandle($window).WorkingArea
    $data = [ordered]@{
        stage=$Stage; clientWidth=$client.Right; clientHeight=$client.Bottom
        outerWidth=($outer.Right-$outer.Left); outerHeight=($outer.Bottom-$outer.Top)
        appDpi=$dpi; harnessDpi=$harnessDpi; monitorWorkWidth=$work.Width; monitorWorkHeight=$work.Height
        zoomed=[PaperroomImagePasteGui]::IsZoomed($window)
        titleVisible=[PaperroomImagePasteGui]::IsWindowVisible((Control 103))
        bodyVisible=[PaperroomImagePasteGui]::IsWindowVisible((Control 104))
        renderedVisible=[PaperroomImagePasteGui]::IsWindowVisible($preview)
        infoVisible=[PaperroomImagePasteGui]::IsWindowVisible((Control 124))
    }
    Write-Host ($data | ConvertTo-Json -Compress)
    Add-Content -LiteralPath (Join-Path $evidence 'workspace-geometry.jsonl') -Value ($data | ConvertTo-Json -Compress)
    return [int]([Math]::Floor(96.0 * $client.Right / $dpi))
}
function Assert-WorkspaceChrome {
    $dpi = [PaperroomImagePasteGui]::GetDpiForWindow($window)
    if ($dpi -lt 96) { throw 'Cannot determine the actual Paperroom DPI.' }
    $null = [PaperroomImagePasteGui]::ShowWindow($window,9)
    $null = Wait-For 'restored window before resize' { ![PaperroomImagePasteGui]::IsZoomed($window) }
    $height = [int](620 * $dpi / 96)
    $wide = [int](1400 * $dpi / 96)
    $narrow = [int](940 * $dpi / 96)
    if (![PaperroomImagePasteGui]::MoveWindow($window,0,0,$wide,$height,$true)) { throw 'Cannot set a wide test window.' }
    $toggle = Control 124
    $panel = Control 128
    if ((Get-WorkspaceSize 'wide request') -lt 1060) { throw 'Wide test did not obtain a 1060 logical pixel client area.' }
    if ([PaperroomImagePasteGui]::IsWindowVisible($panel)) { throw 'Information panel should start collapsed.' }
    $null = Wait-For 'information button in wide layout' { [PaperroomImagePasteGui]::IsWindowVisible($toggle) }
    [PaperroomImagePasteGui]::Send($toggle,0x00F5,[IntPtr]::Zero,[IntPtr]::Zero) # BM_CLICK, native button
    $null = Wait-For 'visible information panel' { [PaperroomImagePasteGui]::IsWindowVisible($panel) }
    $previewRect = New-Object PaperroomImagePasteGui+Rect
    $panelRect = New-Object PaperroomImagePasteGui+Rect
    if (![PaperroomImagePasteGui]::GetWindowRect($preview,[ref]$previewRect) -or
        ![PaperroomImagePasteGui]::GetWindowRect($panel,[ref]$panelRect) -or $previewRect.Right -ge $panelRect.Left) {
        throw 'Note reading pane overlaps the information panel.'
    }
    if (![PaperroomImagePasteGui]::MoveWindow($window,0,0,$narrow,$height,$true)) { throw 'Cannot set a narrow test window.' }
    if ((Get-WorkspaceSize 'narrow request') -ge 1060) { throw 'Narrow test did not cross the docking threshold.' }
    $null = Wait-For 'panel hidden but information still reachable at narrow width' {
        ![PaperroomImagePasteGui]::IsWindowVisible($panel) -and [PaperroomImagePasteGui]::IsWindowVisible($toggle)
    }
    if (![PaperroomImagePasteGui]::MoveWindow($window,0,0,$wide,$height,$true)) { throw 'Cannot re-expand the test window.' }
    if ((Get-WorkspaceSize 'expanded request') -lt 1060) { throw 'Expanded test did not cross the docking threshold.' }
    $null = Wait-For 'expanded layout restores opted-in panel' { [PaperroomImagePasteGui]::IsWindowVisible($panel) }
    [PaperroomImagePasteGui]::Send($toggle,0x00F5,[IntPtr]::Zero,[IntPtr]::Zero)
    $null = Wait-For 'information panel closes on user toggle' { ![PaperroomImagePasteGui]::IsWindowVisible($panel) }
    $null = [PaperroomImagePasteGui]::ShowWindow($window,3)
    Write-Host 'Real native note-information button, panel geometry, and narrow-to-wide restoration verified.'
}

$exePath = (Resolve-Path -LiteralPath $Exe).ProviderPath
if ((Get-FileHash -LiteralPath $exePath -Algorithm SHA256).Hash -ine $ExeSha256) { throw 'EXE SHA-256 mismatch.' }
$evidence = [IO.Path]::GetFullPath($EvidenceDirectory)
$null = [IO.Directory]::CreateDirectory($evidence)
if ([IO.Directory]::EnumerateFileSystemEntries($evidence).GetEnumerator().MoveNext()) { throw 'Use a new, empty evidence directory.' }
$root = Join-Path ([IO.Path]::GetTempPath()) ('paperroom-image-paste-' + [Guid]::NewGuid().ToString('n'))
$null = [IO.Directory]::CreateDirectory($root)
$copy = Join-Path $root 'Paperroom.exe'
$process = $null
$window = [IntPtr]::Zero
$owner = $null
$sequence = $null
$originalDpi = [PaperroomImagePasteGui]::SetThreadDpiAwarenessContext([IntPtr](-4))
try {
    Copy-Item -LiteralPath $exePath -Destination $copy
    if ((Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash -ine $ExeSha256) { throw 'Copied EXE SHA-256 mismatch.' }
    Start-Notebook
    $preview = Control 121
    $null = Wait-For 'initial seed note in reading mode' { [PaperroomImagePasteGui]::IsWindowVisible($preview) }
    $baseline = Measure-VisibleFixture $preview '01-before-edit'
    if ($baseline.magenta -ne 0 -or $baseline.green -ne 0) { throw 'Unexpected fixture colors in the baseline reading pane.' }

    Command 110
    $editor = Control 104
    $null = Wait-For 'actual native editor focus' { [PaperroomImagePasteGui]::FocusedEditor($window,$editor) }
    $before = 'PAPERROOM_QA_BEFORE'
    $after = 'PAPERROOM_QA_AFTER'
    $prefix = "$before`r`n`r`n"
    $body = "$prefix`r`n`r`n$after"
    [PaperroomImagePasteGui]::Write($editor,$body)
    $caret = [IntPtr]($prefix.Replace("`n",'').Length)
    [PaperroomImagePasteGui]::Send($editor,0x00B1,$caret,$caret) # EM_SETSEL
    $owner = [Windows.Forms.NativeWindow]::new()
    $owner.CreateHandle([Windows.Forms.CreateParams]::new())
    $sequence = [PaperroomImagePasteGui]::PutDibIntoEmptyClipboard($owner.Handle,(New-FixtureDib))
    if (![PaperroomImagePasteGui]::IsClipboardFormatAvailable(8) -or
        ![PaperroomImagePasteGui]::FocusedEditor($window,$editor)) { throw 'Lost clipboard fixture or real editor focus.' }
    [Windows.Forms.SendKeys]::SendWait('^v')
    $null = Wait-For 'the image paste saved without leaving the editor' {
        [PaperroomImagePasteGui]::FocusedEditor($window,$editor) -and
        [PaperroomImagePasteGui]::Read((Control 116)) -ceq '已儲存至此電腦'
    }
    if ([PaperroomImagePasteGui]::IsWindowVisible($preview)) { throw 'Image paste forced a separate preview pane.' }
    Assert-DisplayedOrder $editor
    $editable = Measure-VisibleFixture $editor '02-pasted-editing'
    Assert-FixturePixels $editable 'same editing surface'
    $continued = 'PAPERROOM_QA_CONTINUED'
    [Windows.Forms.SendKeys]::SendWait("{ENTER}$continued")
    $null = Wait-For 'physical typing after the image in the same active editor' {
        [PaperroomImagePasteGui]::FocusedEditor($window,$editor) -and
        [PaperroomImagePasteGui]::Read($editor).Contains($continued)
    }
    $null = Wait-For 'autosave after physical typing' {
        [PaperroomImagePasteGui]::Read((Control 116)) -ceq '已儲存至此電腦'
    }
    $continuedPixels = Measure-VisibleFixture $editor '02b-typed-below-image'
    Assert-FixturePixels $continuedPixels 'same editing surface after typing'
    $draft = $null
    if ($RequireDraftPreview) {
        Command 122
        $null = Wait-For 'automatic mixed-content draft preview during editing' {
            [PaperroomImagePasteGui]::IsWindowVisible($editor) -and
            [PaperroomImagePasteGui]::IsWindowVisible($preview) -and
            [PaperroomImagePasteGui]::Read($preview).Contains($after)
        }
        Start-Sleep -Milliseconds 350
        Assert-DisplayedOrder $preview
        $draft = Measure-VisibleFixture $preview '02b-pasted-draft-preview'
        Assert-FixturePixels $draft 'draft preview while editing'
    }
    [PaperroomImagePasteGui]::ClearFixtureClipboard($owner.Handle,$sequence)
    $sequence = $null

    Command 110
    $null = Wait-For 'reading preview after native Save' { [PaperroomImagePasteGui]::IsWindowVisible($preview) }
    Start-Sleep -Milliseconds 350
    Assert-DisplayedOrder $preview
    $saved = Measure-VisibleFixture $preview '03-saved-reading'
    Assert-FixturePixels $saved 'after save'
    Stop-Notebook

    if (!(Test-Path -LiteralPath (Join-Path $root 'paperroom-data/notes.sqlite3') -PathType Leaf)) { throw 'Expected portable workspace not created.' }
    Start-Notebook
    $preview = Control 121
    $null = Wait-For 'saved note after process restart' {
        [PaperroomImagePasteGui]::IsWindowVisible($preview) -and [PaperroomImagePasteGui]::Read($preview).Contains($before)
    }
    Start-Sleep -Milliseconds 350
    Assert-DisplayedOrder $preview
    $reopened = Measure-VisibleFixture $preview '04-reopened-reading'
    Assert-FixturePixels $reopened 'after process restart'
    Command 110
    $editor = Control 104
    $null = Wait-For 'continued text and original image both available in edit mode after restarting' {
        [PaperroomImagePasteGui]::FocusedEditor($window,$editor) -and
        [PaperroomImagePasteGui]::Read($editor).Contains($continued)
    }
    $reopenedEditable = Measure-VisibleFixture $editor '05-reopened-editing'
    Assert-FixturePixels $reopenedEditable 'same editing surface after reopening'
    Command 110
    $workspaceError = $null
    if ($RequireWorkspaceChrome) {
        try { Assert-WorkspaceChrome }
        catch { $workspaceError = $_; Write-Warning ("Workspace chrome: " + $_.Exception.Message) }
    }
    Stop-Notebook

    $editablePixels = $editable.magenta -ge 32 -and $editable.green -ge 32 -and $editable.firstMagentaX -lt $editable.firstGreenX
    [ordered]@{
        exeSha256=$ExeSha256.ToLowerInvariant()
        clipboard='real CF_DIB and real Ctrl+V'
        workspaceChromeVerified=($RequireWorkspaceChrome -and $null -eq $workspaceError)
        readingPixelsVerified=$true
        restartPixelsVerified=$true
        draftPreviewPixelsVerified=($null -ne $draft)
        draftPreview=$draft
        editableImagePixelsVerified=$editablePixels
        editableImageObjectOperationsTested=$false
        physicalTypingAfterImageVerified=$true
        reopenedEditorPixelsVerified=$true
        readingImageBetweenTextVerified=$true
        baseline=$baseline; editor=$editable; savedReading=$saved; reopenedReading=$reopened
    } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $evidence 'result.json') -Encoding utf8
    if ($workspaceError) { throw $workspaceError }
    if ($RequireEditableImage -and !$editablePixels) { throw 'Readable/reopened inline image verified but direct image display in the editor is absent.' }
    Write-Host "Reading and restart image pixels verified. Inline editor pixels verified: $editablePixels."
} finally {
    if ($owner) {
        try { if ($null -ne $sequence) { [PaperroomImagePasteGui]::ClearFixtureClipboard($owner.Handle,$sequence) } }
        catch { Write-Warning "Fixture clipboard cleanup failed; do not reuse this desktop without checking it: $_" }
        finally { $owner.DestroyHandle() }
    }
    if ($process) {
        if (!$process.HasExited) { $process.Kill(); [void]$process.WaitForExit(5000) }
        $process.Dispose()
    }
    if ($originalDpi -ne [IntPtr]::Zero) { $null = [PaperroomImagePasteGui]::SetThreadDpiAwarenessContext($originalDpi) }
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
