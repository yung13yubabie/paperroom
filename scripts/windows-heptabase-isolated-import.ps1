# Runs inside the common GUI driver. All files and workspaces are synthetic.
[void][IO.Directory]::CreateDirectory((Join-Path $live 'paperroom-data'))
[IO.File]::Copy($Exe, (Join-Path $live 'Paperroom.exe'))
$sourceZip = Join-Path $root 'synthetic-heptabase.zip'
$invalidZip = Join-Path $root 'invalid-heptabase.zip'
$isolatedBackup = Join-Path $root 'heptabase-candidate.sqlite3'
$fixture = Join-Path (Split-Path -Parent $PSScriptRoot) 'tests/fixtures/heptabase-synthetic/All-Data.json'
@'
from pathlib import Path
import base64, sys, zipfile
source, invalid, document = map(Path, sys.argv[1:])
pixel = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X32EAAAAASUVORK5CYII=")
with zipfile.ZipFile(source, "x", zipfile.ZIP_DEFLATED) as out:
    out.write(document, "Wrapped/All-Data.json")
    out.writestr("Wrapped/assets/圖.png", pixel)
    out.writestr("Wrapped/圖.png", b"wrong member")
with zipfile.ZipFile(invalid, "x") as out:
    out.writestr("ordinary.md", b"missing All-Data")
'@ | python -B - $sourceZip $invalidZip $fixture
if ($LASTEXITCODE -ne 0) { throw 'Synthetic ZIP setup failed.' }

function Get-OpenImportFileHash([string]$Path) {
    # Match SQLite's shared handles without closing or checkpointing the live database.
    $share = [IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete
    $stream = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, $share)
    try {
        return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream))
    } finally {
        $stream.Dispose()
    }
}
$process = Start-Notebook $live
$window = $process.MainWindowHandle
$initial = Get-OpenImportFileHash $liveDb
$activeWal = "$liveDb-wal"
$wal = Get-OpenImportFileHash $activeWal
$sourceHash = (Get-FileHash -LiteralPath $sourceZip).Hash.ToLowerInvariant()
$menu = '匯入 Heptabase All-Data ZIP 到獨立備份…'
$success = '已另存 Heptabase 隔離備份，可從檔案選單還原。'
function Open-HeptabaseCandidate {
    Native-File 45 $menu $sourceZip '' -NextDialog 'Heptabase 隔離匯入'
}
$preview = Open-HeptabaseCandidate
$previewText = [PaperroomHighlightGui]::Read((Control $preview 101))
foreach ($expected in @('卡片：已建立 3，未轉換 1','卡片位置：已建立 4，未轉換或未對應 2',
    '連線：已建立 2，未轉換或端點未對應 2','附件：已保存 1 份',
    '未轉換的其他白板物件 1 筆；未辨識的頂層欄位 1 個')) {
    if (!$previewText.Contains($expected)) { throw "Import preview omitted $expected." }
}
Finish-Revision $preview 2
if (Test-Path -LiteralPath $isolatedBackup) { throw 'Cancellation published a backup.' }
Native-File 45 $menu $invalidZip '' -ExpectedError '這個 ZIP 找不到 All-Data.json'
$preview = Open-HeptabaseCandidate
Finish-Revision $preview 1
Native-File 45 $menu $isolatedBackup $success -AlreadyOpened -SaveName 'heptabase-import.sqlite3'

if ((Get-OpenImportFileHash $liveDb) -cne $initial -or
    (Get-OpenImportFileHash $activeWal) -cne $wal -or
    (Get-FileHash -LiteralPath $sourceZip).Hash.ToLowerInvariant() -cne $sourceHash) {
    throw 'Import changed the live database, its journal or the source ZIP.'
}
Close-Notebook $process
$process.Dispose()
$process = $null

$isolated = Join-Path $root 'heptabase-isolated'
$isolatedData = Join-Path $isolated 'paperroom-data'
$isolatedDb = Join-Path $isolatedData 'notes.sqlite3'
[void][IO.Directory]::CreateDirectory($isolatedData)
[IO.File]::Copy($Exe, (Join-Path $isolated 'Paperroom.exe'))
[IO.File]::Copy($isolatedBackup, $isolatedDb)
$process = Start-Notebook $isolated
$window = $process.MainWindowHandle
Select-Note '其他筆記'
$null = Wait-For 'real reopened isolated note retains the source text' {
    [PaperroomHighlightGui]::Read((Control $window 121)).Contains('第二白板的另一個端點')
}
Close-Notebook $process
$process.Dispose()
$process = $null

@'
from contextlib import closing
from pathlib import Path
import sqlite3, sys, zipfile
backup, reopened, source = map(Path, sys.argv[1:])
with zipfile.ZipFile(source) as z:
    data = z.read("Wrapped/assets/圖.png")
for location in [backup, reopened]:
    with closing(sqlite3.connect(location.resolve().as_uri()+"?mode=ro&immutable=1",uri=True)) as db:
        assert db.execute("PRAGMA integrity_check").fetchall()==[("ok",)]
        assert db.execute("PRAGMA foreign_key_check").fetchall()==[]
        shared, peer = db.execute("SELECT id,body FROM notes WHERE title='同名卡' ORDER BY id").fetchall()
        assert shared[1].startswith("## 獨立正文甲") and peer[1]=="獨立正文乙"
        other, = db.execute("SELECT id FROM notes WHERE title='其他筆記'").fetchone()
        assert db.execute("""SELECT b.title,c.note_id,c.x,c.y FROM board_cards c
            JOIN boards b ON b.id=c.board_id WHERE c.note_id=? ORDER BY b.title""",(shared[0],)).fetchall() == [
                ("研究板", shared[0], 10, 20),("研究板 (2)",shared[0],40,50)]
        assert db.execute("""SELECT b.title,e.from_note,e.to_note FROM board_edges e
            JOIN boards b ON b.id=e.board_id ORDER BY b.title""").fetchall() == [
                ("研究板",shared[0],peer[0]),("研究板 (2)",shared[0],other)]
        assert db.execute("SELECT name,content FROM attachments").fetchall()==[("圖.png",data)]
        assert db.execute("SELECT body FROM board_objects").fetchall()==[("合成白板文字",)]
        assert not db.execute("SELECT id FROM notes WHERE title='有未知區塊'").fetchall()
'@ | python -B - $isolatedBackup $isolatedDb $sourceZip
if ($LASTEXITCODE -ne 0) { throw 'Read-only synthetic backup or reopen verification failed.' }

@{
    exe_sha256=$ExeSha256
    os=(Get-CimInstance Win32_OperatingSystem).Caption
    synthetic_zip_sha256=$sourceHash
    backup_sha256=(Get-FileHash -LiteralPath $isolatedBackup).Hash.ToLowerInvariant()
    scenarios=@('native file menu and preview of a synthetic Heptabase All-Data ZIP',
        'cancelled preview and rejected ZIP without writes to the live workspace',
        'native Save dialog publishes a new SQLite backup without modifying source or live workspace',
        'isolated GUI reopen and readback of separate same-title notes, board-local edges, text box and attachment bytes')
} | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $env:PAPERROOM_UNIFIED_RECEIPT -Encoding utf8
Write-Host "PASS: direct synthetic Heptabase ZIP to separate backup and real GUI reopen. EXE SHA-256 $ExeSha256."
