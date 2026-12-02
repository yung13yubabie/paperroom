use crate::archive::{MAX_ENTRIES, read_bounded, safe_archive_path};
use crate::store::Result;
use serde_core::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::{collections::{BTreeMap, BTreeSet}, fmt, fs::{Metadata, OpenOptions}, io::{self, Read, Seek, SeekFrom}, path::Path};

const ALL_DATA: &str = "All-Data.json";
// The ordinary import keeps its existing smaller in-memory snapshot limit.
const MAX_PREVIEW_ZIP_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_DIRECTORY_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ZIP_READ_BYTES: u64 = 32 * 1024 * 1024;
const MAX_JSON_COMPRESSED_BYTES: u64 = 12 * 1024 * 1024;
const MAX_JSON_BYTES: u64 = 8 * 1024 * 1024;
const MAX_RECORDS: usize = 50_000;

const LISTS: &[&str] = &[
    "cardList", "whiteBoardList", "cardInstances", "connections", "files",
    "textElements", "sections", "journalInstances", "mediaElements",
];
const ELEMENTS: &[&str] = &["cardInstances", "textElements", "sections", "journalInstances", "mediaElements"];
const FIELD_NAMES: &[&str] = &["id", "whiteboardId", "cardId", "beginId", "endId", "fileId", "isTrashed"];

#[derive(Default, Debug)]
pub(crate) struct Report {
    cards: usize,
    boards: usize,
    trashed_boards: usize,
    placements: usize,
    linked_placements: usize,
    multi_board_cards: usize,
    other_elements: usize,
    edges: usize,
    resolved_edges: usize,
    files: usize,
    unknown_top_level: usize,
    unresolved_files: usize,
    elements_without_board: usize,
    edges_without_board: usize,
}

impl Report {
    pub(crate) fn display(&self) -> String {
        format!(
            "唯讀檢查，未寫入工作區。這不是原廠格式認證，也沒有匯入或還原任何資料。\r\n\r\n\
             卡片：{}。白板：{}（含 {} 張標為已刪除）。\r\n\
             卡片位置：{}，其中 {} 筆可用 ID 對到卡片及白板。{} 張卡片跨白板使用。\r\n\
             其他已辨識的白板物件：{}。無對應白板的物件：{}。\r\n\
             連線：{}，其中 {} 筆兩端都能在同一白板找到，{} 筆無對應白板。\r\n\
             檔案記錄：{}。媒體物件沒有對應的檔案 ID：{}。\r\n\
             未辨識的頂層欄位：{}。\r\n\r\n\
             檢查只比對來源 ID，不讀取筆記或附件內容、不比對標題，也不驗證座標、白板排版或可匯入性。請保留原 ZIP。",
            self.cards, self.boards, self.trashed_boards, self.placements, self.linked_placements,
            self.multi_board_cards, self.other_elements, self.elements_without_board,
            self.edges, self.resolved_edges, self.edges_without_board, self.files,
            self.unresolved_files, self.unknown_top_level,
        )
    }
}

pub(crate) fn inspect_zip(path: &Path) -> Result<Report> {
    with_locked_zip(path, |file, length| inspect_source(file, length))
}

pub(crate) fn with_locked_zip<T>(path: &Path, read: impl FnOnce(&std::fs::File, u64) -> Result<T>) -> Result<T> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        // Disallow writers and replacing the selected source while this handle is open.
        options.share_mode(FILE_SHARE_READ);
    }
    let file = options.open(path)?;
    // Where sharing options do not exist, get a nonblocking advisory shared lock.
    #[cfg(not(windows))]
    file.try_lock_shared()
        .map_err(|_| "無法鎖定 ZIP 供唯讀檢查，請等候匯出或同步完成後重試。")?;
    let before = file.metadata()?;
    if !before.is_file() {
        return Err("請選擇一般的 ZIP 檔案。".into());
    }
    let result = read(&file, before.len())?;
    if !unchanged(&before, &file.metadata()?)? {
        return Err("檢查時 ZIP 已變更，請等候匯出或同步完成後重試。".into());
    }
    Ok(result)
}

fn unchanged(before: &Metadata, after: &Metadata) -> io::Result<bool> {
    let same = before.is_file() && after.is_file()
        && before.len() == after.len() && before.modified()? == after.modified()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Catch an in-place write even when a non-cooperating writer resets mtime.
        Ok(same && before.ctime() == after.ctime() && before.ctime_nsec() == after.ctime_nsec())
    }
    #[cfg(not(unix))]
    Ok(same)
}

struct ReadBudget<R> {
    source: R,
    remaining: u64,
}
impl<R: Read> Read for ReadBudget<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            return Err(io::Error::other("ZIP 檢查超過中繼資料與 JSON 讀取上限。"));
        }
        let length = bytes.len().min(self.remaining as usize);
        let read = self.source.read(&mut bytes[..length])?;
        self.remaining -= read as u64;
        Ok(read)
    }
}
impl<R: Seek> Seek for ReadBudget<R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.source.seek(position)
    }
}

fn inspect_source<R: Read + Seek>(source: R, length: u64) -> Result<Report> {
    let (_, contents) = read_all_data(source, length)?;
    inspect_json(&contents)
}

pub(crate) fn read_all_data<R: Read + Seek>(source: R, length: u64) -> Result<(String, Vec<u8>)> {
    if length > MAX_PREVIEW_ZIP_BYTES {
        return Err("ZIP 超過 2 GiB 的唯讀檢查上限。".into());
    }
    let mut source = ReadBudget { source, remaining: MAX_ZIP_READ_BYTES };
    let directory = directory_bounds(&mut source, length)?;
    let offsets = directory_headers(&mut source, &directory)?;
    let mut metadata_view = CanonicalTail::new(&mut source, &directory);
    let config = zip::read::Config { archive_offset: zip::read::ArchiveOffset::Known(0) };
    let mut archive = zip::unstable::read::ZipIterable::try_new(&mut metadata_view, config)?
        .enforce_header_consistency(true);
    if archive.len() != offsets.len() {
        return Err("ZIP 的目錄筆數不一致。".into());
    }
    let mut selected = None;
    for (entry, at) in archive.files()?.zip(offsets) {
        let entry = entry?;
        if entry.central_header_start() != at || entry.header_start() >= directory.start {
            return Err("ZIP 中繼資料指向不正確的位置。".into());
        }
        let name = entry.name()?;
        let basename = name.trim_end_matches('/').rsplit(['/', '\\']).next();
        if !basename.is_some_and(|name| name.eq_ignore_ascii_case(ALL_DATA)) {
            continue;
        }
        if entry.is_dir() || entry.is_symlink() || !safe_archive_path(&name)
            || name.contains('\\') || name.chars().any(char::is_control)
        {
            return Err("All-Data.json 的 ZIP 路徑或檔案類型無效。".into());
        }
        if selected.is_some() {
            return Err("ZIP 內有不只一份 All-Data.json，無法安全選擇。".into());
        }
        if entry.size() > MAX_JSON_BYTES || entry.compressed_size() > MAX_JSON_COMPRESSED_BYTES {
            return Err("All-Data.json 超過 8 MiB 解壓縮或 12 MiB 壓縮檢查上限。".into());
        }
        selected = Some(entry);
    }
    drop(archive);
    let entry = selected.ok_or("這個 ZIP 找不到 All-Data.json。不會進一步開啟內嵌 ZIP。")?;
    let name = entry.name()?.into_owned();
    let json_len = entry.size();
    source.seek(SeekFrom::Start(entry.header_start()))?;
    let local = zip::unstable::format::blocks::ZipLocalEntryBlock::parse(&mut source)?;
    let end = source.stream_position()?
        .checked_add(u64::from(local.file_name_length) + u64::from(local.extra_field_length))
        .and_then(|start| start.checked_add(entry.compressed_size()));
    if end.is_none_or(|end| end > directory.start) {
        return Err("All-Data.json 的資料範圍超出 ZIP 檔案區。".into());
    }
    let contents = read_bounded(entry.with_reader(&mut source, Default::default())?, MAX_JSON_BYTES)?;
    if contents.len() as u64 != json_len {
        return Err("All-Data.json 的解壓縮長度與 ZIP 目錄不一致。".into());
    }
    Ok((name, contents))
}

struct Directory {
    start: u64,
    size: u64,
    count: u64,
}

// Give the ZIP library exactly the directory that passed preflight. A virtual
// classic EOCD, with no comment, prevents seeking to another footer or loading
// ZIP64 extensible data. Limits guarantee these positions/counts fit in ZIP32;
// ZIP64 local/central extra fields stay in place for entry decoding.
struct CanonicalTail<R> {
    source: R,
    end: u64,
    position: u64,
    footer: [u8; 22],
}
impl<R> CanonicalTail<R> {
    fn new(source: R, dir: &Directory) -> Self {
        let mut footer = [0; 22];
        footer[..4].copy_from_slice(b"PK\x05\x06");
        footer[8..10].copy_from_slice(&(dir.count as u16).to_le_bytes());
        footer[10..12].copy_from_slice(&(dir.count as u16).to_le_bytes());
        footer[12..16].copy_from_slice(&(dir.size as u32).to_le_bytes());
        footer[16..20].copy_from_slice(&(dir.start as u32).to_le_bytes());
        Self { source, end: dir.start + dir.size, position: 0, footer }
    }
}
impl<R: Read + Seek> Read for CanonicalTail<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() || self.position >= self.end + self.footer.len() as u64 {
            return Ok(0);
        }
        let count = if self.position < self.end {
            let n = bytes.len().min((self.end - self.position) as usize);
            self.source.seek(SeekFrom::Start(self.position))?;
            self.source.read(&mut bytes[..n])?
        } else {
            let tail = &self.footer[(self.position - self.end) as usize..];
            let n = bytes.len().min(tail.len());
            bytes[..n].copy_from_slice(&tail[..n]);
            n
        };
        self.position += count as u64;
        Ok(count)
    }
}
impl<R> Seek for CanonicalTail<R> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let position = match from {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
            SeekFrom::End(offset) => (self.end + self.footer.len() as u64).checked_add_signed(offset),
        };
        self.position = position.ok_or_else(|| io::Error::other("ZIP seek offset out of range"))?;
        Ok(self.position)
    }
}

fn directory_bounds(source: &mut (impl Read + Seek), length: u64) -> Result<Directory> {
    use zip::unstable::format::blocks::{Zip32CentralDirectoryEnd, Zip64CentralDirectoryEndLocator};
    const EOCD: [u8; 4] = *b"PK\x05\x06";
    const LOCATOR: [u8; 4] = *b"PK\x06\x07";
    const END64: [u8; 4] = *b"PK\x06\x06";
    let bad = || -> Box<dyn std::error::Error> { "ZIP 的結尾或中央目錄範圍不一致。".into() };
    let mut suffix = [0; 22];
    let footer = if let Some(start) = length.checked_sub(22) {
        source.seek(SeekFrom::Start(start))?;
        source.read_exact(&mut suffix)?;
        if suffix[..4] == EOCD && suffix[20..] == [0, 0] {
            start
        } else {
            // The only scan is the ZIP-defined maximum EOCD comment window.
            let count = length.min(22 + u64::from(u16::MAX));
            let tail_start = length - count;
            source.seek(SeekFrom::Start(tail_start))?;
            let mut tail = vec![0; count as usize];
            source.read_exact(&mut tail)?;
            let mut matches = (0..=tail.len() - 22).filter(|&at| {
                tail[at..at + 4] == EOCD
                    && usize::from(u16::from_le_bytes([tail[at + 20], tail[at + 21]]))
                        == tail.len() - at - 22
            });
            let at = matches.next().ok_or_else(bad)?;
            if matches.next().is_some() {
                return Err(bad());
            }
            tail_start + at as u64
        }
    } else {
        return Err(bad());
    };
    source.seek(SeekFrom::Start(footer))?;
    let end = Zip32CentralDirectoryEnd::parse(source)?;
    if end.disk_number != 0 || end.disk_with_central_directory != 0
        || end.number_of_files_on_this_disk != end.number_of_files
    {
        return Err("唯讀檢查不支援分卷 ZIP。".into());
    }

    let basic = Directory {
        start: u64::from(end.central_directory_offset),
        size: u64::from(end.central_directory_size),
        count: u64::from(end.number_of_files),
    };
    let limit_marker = end.central_directory_size == u32::MAX
        || end.central_directory_offset == u32::MAX || end.number_of_files == u16::MAX;

    // When the classic directory spans exactly to the footer, the preceding bytes
    // belong to that directory, not to a ZIP64 locator.
    let (dir, upper) = if !limit_marker && basic.start.checked_add(basic.size) == Some(footer) {
        (basic, footer)
    } else {
        let locator_start = footer.checked_sub(20).ok_or_else(bad)?;
        source.seek(SeekFrom::Start(locator_start))?;
        let mut signature = [0; 4];
        source.read_exact(&mut signature)?;
        if signature != LOCATOR {
            return Err(bad());
        }
        source.seek(SeekFrom::Start(locator_start))?;
        let locator = Zip64CentralDirectoryEndLocator::parse(source)?;
        let end64 = locator.end_of_central_directory_offset;
        if locator.disk_with_central_directory != 0 || locator.number_of_disks != 1
            || end64.checked_add(56) != Some(locator_start)
        {
            return Err(bad());
        }
        source.seek(SeekFrom::Start(end64))?;
        let mut record = [0; 56];
        source.read_exact(&mut record)?;
        let u32_at = |at| u32::from_le_bytes(record[at..at + 4].try_into().unwrap());
        let u64_at = |at| u64::from_le_bytes(record[at..at + 8].try_into().unwrap());
        if record[..4] != END64 || u64_at(4) != 44 || u32_at(16) != 0
            || u32_at(20) != 0 || u64_at(24) != u64_at(32)
        {
            return Err(bad());
        }
        let dir = Directory { start: u64_at(48), size: u64_at(40), count: u64_at(32) };
        if (end.central_directory_offset != u32::MAX && basic.start != dir.start)
            || (end.central_directory_size != u32::MAX && basic.size != dir.size)
            || (end.number_of_files != u16::MAX && basic.count != dir.count)
        {
            return Err(bad());
        }
        (dir, end64)
    };
    if dir.size > MAX_DIRECTORY_BYTES || dir.count > MAX_ENTRIES as u64 {
        return Err("ZIP 中央目錄超過 8 MiB 或 15,000 個項目。".into());
    }
    if dir.count > dir.size / 46 || dir.start.checked_add(dir.size) != Some(upper) {
        return Err(bad());
    }
    Ok(dir)
}

fn directory_headers(source: &mut (impl Read + Seek), dir: &Directory) -> Result<Vec<u64>> {
    use zip::unstable::format::blocks::ZipCentralEntryBlock;
    let mut offsets = Vec::with_capacity(dir.count as usize);
    let end = dir.start + dir.size;
    let mut at = dir.start;
    for _ in 0..dir.count {
        if end - at < 46 {
            return Err("ZIP 中央目錄缺少完整項目。".into());
        }
        offsets.push(at);
        source.seek(SeekFrom::Start(at))?;
        let block = ZipCentralEntryBlock::parse(source)?;
        if block.disk_number != 0 {
            return Err("唯讀檢查不支援分卷 ZIP。".into());
        }
        at += 46 + u64::from(block.file_name_length) + u64::from(block.extra_field_length)
            + u64::from(block.file_comment_length);
        if at > end {
            return Err("ZIP 中央目錄項目超出目錄範圍。".into());
        }
    }
    if at != end {
        return Err("ZIP 中央目錄含有未計入的項目或額外資料。".into());
    }
    Ok(offsets)
}

#[cfg(test)]
fn inspect_snapshot(snapshot: &[u8]) -> Result<Report> {
    inspect_source(std::io::Cursor::new(snapshot), snapshot.len() as u64)
}

// Inspect an export shape observed in publicly readable conversion code, not an official schema.
// Unknown fields and card bodies are syntax-checked and skipped, never shown or interpreted.
enum Scalar { Text(Option<String>), Trashed(Option<bool>) }
type Record = BTreeMap<String, Scalar>;
struct Fields<const IMPORT: bool>(Record);
impl<'de, const IMPORT: bool> Deserialize<'de> for Fields<IMPORT> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct RecordVisitor<const IMPORT: bool>;
        impl<'de, const IMPORT: bool> Visitor<'de> for RecordVisitor<IMPORT> {
            type Value = Fields<IMPORT>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("record object") }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> std::result::Result<Fields<IMPORT>, M::Error> {
                let mut fields = BTreeMap::new();
                let mut extra = BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if FIELD_NAMES.contains(&key.as_str()) {
                        if fields.contains_key(&key) {
                            return Err(de::Error::custom("duplicate record field"));
                        }
                        let value = if key == "isTrashed" {
                            Scalar::Trashed(map.next_value()?)
                        } else {
                            Scalar::Text(map.next_value()?)
                        };
                        fields.insert(key, value);
                    } else {
                        if IMPORT && matches!(key.as_str(),
                            "title" | "name" | "content" | "x" | "y" | "width" | "height" |
                            "description" | "color" | "arrow" | "beginArrow" | "endArrow")
                            && !extra.insert(key)
                        {
                            return Err(de::Error::custom("duplicate import field"));
                        }
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Fields(fields))
            }
        }
        d.deserialize_map(RecordVisitor::<IMPORT>)
    }
}

struct BoundedRecords<const IMPORT: bool>(Vec<Fields<IMPORT>>);
impl<'de, const IMPORT: bool> Deserialize<'de> for BoundedRecords<IMPORT> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct RecordsVisitor<const IMPORT: bool>;
        impl<'de, const IMPORT: bool> Visitor<'de> for RecordsVisitor<IMPORT> {
            type Value = BoundedRecords<IMPORT>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("record array") }
            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> std::result::Result<BoundedRecords<IMPORT>, S::Error> {
                let mut records = Vec::new();
                while let Some(record) = seq.next_element()? {
                    if records.len() == MAX_RECORDS {
                        return Err(de::Error::custom("too many records"));
                    }
                    records.push(record);
                }
                Ok(BoundedRecords(records))
            }
        }
        d.deserialize_seq(RecordsVisitor::<IMPORT>)
    }
}

#[derive(Default)]
struct Lists<const IMPORT: bool> {
    by_name: BTreeMap<String, Vec<Fields<IMPORT>>>,
    unknown_top_level: usize,
}
impl<'de, const IMPORT: bool> Deserialize<'de> for Lists<IMPORT> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct ListsVisitor<const IMPORT: bool>;
        impl<'de, const IMPORT: bool> Visitor<'de> for ListsVisitor<IMPORT> {
            type Value = Lists<IMPORT>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("All-Data object") }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> std::result::Result<Lists<IMPORT>, M::Error> {
                let mut lists = Lists::default();
                let mut total = 0;
                while let Some(key) = map.next_key::<String>()? {
                    if LISTS.contains(&key.as_str()) {
                        if lists.by_name.contains_key(&key) {
                            return Err(de::Error::custom("duplicate collection"));
                        }
                        let BoundedRecords(records) = map.next_value::<BoundedRecords<IMPORT>>()?;
                        total += records.len();
                        if total > MAX_RECORDS {
                            return Err(de::Error::custom("too many records"));
                        }
                        lists.by_name.insert(key, records);
                    } else {
                        lists.unknown_top_level += 1;
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(lists)
            }
        }
        d.deserialize_map(ListsVisitor::<IMPORT>)
    }
}

fn id<'a>(record: &'a Record, field: &str) -> Result<&'a str> {
    record.get(field).and_then(|value| match value {
        Scalar::Text(text) => text.as_deref(),
        Scalar::Trashed(_) => None,
    })
        .filter(|v| !v.trim().is_empty() && v.len() <= 256 && !v.chars().any(char::is_control))
        .ok_or_else(|| format!("All-Data.json 含有無效或缺少的來源欄位：{field}。").into())
}

fn index<const IMPORT: bool>(records: &[Fields<IMPORT>]) -> Result<BTreeSet<&str>> {
    let mut unique = BTreeSet::new();
    for Fields(record) in records {
        if !unique.insert(id(record, "id")?) {
            return Err("All-Data.json 同一類資料含有重複來源 ID，無法安全配對。".into());
        }
    }
    Ok(unique)
}

fn inspect_json(bytes: &[u8]) -> Result<Report> {
    inspect_json_for::<false>(bytes)
}

pub(crate) fn validate_import_json(bytes: &[u8]) -> Result<()> {
    inspect_json_for::<true>(bytes).map(|_| ())
}

fn inspect_json_for<const IMPORT: bool>(bytes: &[u8]) -> Result<Report> {
    let lists = serde_json::from_slice::<Lists<IMPORT>>(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
        .map_err(|_| "無法讀取 All-Data.json：JSON 無效、集合型別不符、已知欄位重複，或超過 50,000 筆。")?;
    if ["cardList", "whiteBoardList", "cardInstances"].iter().any(|name| !lists.by_name.contains_key(*name)) {
        return Err("不支援此 All-Data.json 結構：缺少卡片、白板或卡片位置集合。".into());
    }
    let records = |name: &str| lists.by_name.get(name).map_or(&[][..], Vec::as_slice);
    let cards = index(records("cardList"))?;
    let boards = index(records("whiteBoardList"))?;
    let files = index(records("files"))?;
    let trashed_boards = records("whiteBoardList").iter()
        .filter(|Fields(r)| matches!(r.get("isTrashed"), Some(Scalar::Trashed(Some(true))))).count();
    let mut report = Report {
        cards: cards.len(), boards: boards.len(), trashed_boards, files: files.len(),
        placements: records("cardInstances").len(), edges: records("connections").len(),
        unknown_top_level: lists.unknown_top_level, ..Report::default()
    };
    let mut locations = BTreeSet::new();
    let mut card_boards: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for &kind in ELEMENTS {
        for Fields(record) in records(kind) {
            let board = id(record, "whiteboardId")?;
            let placement = id(record, "id")?;
            if !locations.insert((board, placement)) {
                return Err("All-Data.json 白板上的物件 ID 重複，無法安全配對連線。".into());
            }
            let known_board = boards.contains(board);
            report.elements_without_board += usize::from(!known_board);
            if kind == "cardInstances" {
                let card = id(record, "cardId")?;
                if known_board && cards.contains(card) {
                    report.linked_placements += 1;
                    card_boards.entry(card).or_default().insert(board);
                }
            } else {
                report.other_elements += 1;
                if kind == "mediaElements" && matches!(record.get("fileId"), Some(Scalar::Text(Some(_))))
                    && !files.contains(id(record, "fileId")?)
                {
                    report.unresolved_files += 1;
                }
            }
        }
    }
    report.multi_board_cards = card_boards.values().filter(|set| set.len() > 1).count();

    let mut edges = BTreeSet::new();
    for Fields(record) in records("connections") {
        let board = id(record, "whiteboardId")?;
        if !edges.insert((board, id(record, "id")?)) {
            return Err("All-Data.json 同一白板有重複連線 ID，無法安全配對。".into());
        }
        let begin = id(record, "beginId")?;
        let end = id(record, "endId")?;
        let known_board = boards.contains(board);
        report.edges_without_board += usize::from(!known_board);
        if known_board && locations.contains(&(board, begin)) && locations.contains(&(board, end)) {
            report.resolved_edges += 1;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    fn zip(entries: &[(&str, &[u8])]) -> Result<Vec<u8>> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())?;
            zip.write_all(bytes)?;
        }
        Ok(zip.finish()?.into_inner())
    }

    const EMPTY: &[u8] = br#"{"cardList":[],"whiteBoardList":[],"cardInstances":[]}"#;

    // Synthetic schema fixtures only; these run the actual bounded archive parser.
    #[test]
    fn real_preview_entry_leaves_archive_intact_and_uses_distinct_id_namespaces() -> Result<()> {
        let payload = br#"{
          "cardList":[{"id":"c1","title":"private title","content":"private body"},
                      {"id":"c2","title":"private title"}],
          "whiteBoardList":[{"id":"w1"},{"id":"w2","isTrashed":true}],
          "cardInstances":[{"id":"p1","cardId":"c1","whiteboardId":"w1"},
                           {"id":"p2","cardId":"c1","whiteboardId":"w2"},
                           {"id":"p3","cardId":"c2","whiteboardId":"w1"},
                           {"id":"p4","cardId":"missing","whiteboardId":"w1"}],
          "connections":[{"id":"e1","whiteboardId":"w1","beginId":"p1","endId":"p3"},
                         {"id":"e2","whiteboardId":"w1","beginId":"p1","endId":"p2"},
                         {"id":"e3","whiteboardId":"w1","beginId":"p1","endId":"c1"},
                         {"id":"e4","whiteboardId":"missing","beginId":"p1","endId":"p3"},
                         {"id":"e5","whiteboardId":"w1","beginId":"p1","endId":"t1"}],
          "textElements":[{"id":"t1","whiteboardId":"w1"}],
          "files":[{"id":"f1","name":"private attachment"}],
          "mediaElements":[{"id":"m1","whiteboardId":"w1","fileId":"missing"}],
          "private extension":{"anything":"private"}
        }"#;
        let bytes = zip(&[("Export/All-Data.json", payload), ("Card Library/card.md", b"private")])?;
        let dir = std::env::temp_dir().join(format!("paperroom-heptabase-preview-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("archive.zip");
        std::fs::write(&path, &bytes)?;
        let result = inspect_zip(&path);
        let unchanged = std::fs::read(&path)? == bytes;
        let file_count = std::fs::read_dir(&dir)?.count();
        std::fs::remove_dir_all(&dir)?;
        let r = result?;
        assert!(unchanged);
        assert_eq!(file_count, 1);
        assert_eq!((r.cards, r.boards, r.trashed_boards), (2, 2, 1));
        assert_eq!((r.placements, r.linked_placements, r.multi_board_cards), (4, 3, 1));
        assert_eq!((r.edges, r.resolved_edges, r.edges_without_board), (5, 2, 1));
        assert_eq!((r.files, r.unresolved_files, r.unknown_top_level, r.other_elements), (1, 1, 1, 2));
        assert!(!r.display().contains("private"));
        Ok(())
    }

    #[test]
    fn rejects_ambiguous_or_unsafe_archive_members() -> Result<()> {
        for entries in [
            vec![("All-Data.json", EMPTY), ("Wrapped/all-data.JSON", EMPTY)],
            vec![("../All-Data.json", EMPTY)],
            vec![("Wrapped\\All-Data.json", EMPTY)],
            vec![("All-Data.json/", EMPTY)],
            vec![("All-Data.json.bak", EMPTY)],
        ] {
            assert!(inspect_snapshot(&zip(&entries)?).is_err());
        }
        let oversized = vec![b' '; MAX_JSON_BYTES as usize + 1];
        assert!(inspect_snapshot(&zip(&[("All-Data.json", &oversized)])?).is_err());
        Ok(())
    }

    #[test]
    fn rejects_bad_schema_duplicates_and_cross_kind_id_collisions() {
        for json in [
            r#"[]"#,
            r#"{"cardList":[],"cardList":[],"whiteBoardList":[],"cardInstances":[]}"#,
            r#"{"cardList":[],"whiteBoardList":[]}"#,
            r#"{"cardList":[{"id":"first","id":"second"}],"whiteBoardList":[],"cardInstances":[]}"#,
            r#"{"cardList":[{"id":"c"},{"id":"c"}],"whiteBoardList":[],"cardInstances":[]}"#,
            r#"{"cardList":[],"whiteBoardList":[],"cardInstances":[{"id":"x","whiteboardId":"b","cardId":"c"}],"textElements":[{"id":"x","whiteboardId":"b"}]}"#,
            r#"{"cardList":[{"id":{"wrong":"type"}}],"whiteBoardList":[],"cardInstances":[]}"#,
            r#"{"cardList":[],"whiteBoardList":[{"id":"b","isTrashed":"false"}],"cardInstances":[]}"#,
            r#"{"cardList":[],"whiteBoardList":[],"cardInstances":[]} {}"#,
        ] {
            assert!(inspect_json(json.as_bytes()).is_err(), "{json}");
        }
    }
    #[test]
    fn preview_caps_records_and_accepts_bom_on_empty_schema() -> Result<()> {
        let mut bom = vec![0xef,0xbb,0xbf];
        bom.extend_from_slice(EMPTY);
        let report = inspect_json(&bom)?;
        assert_eq!((report.cards, report.boards, report.placements, report.edges), (0, 0, 0, 0));

        let records = "{},".repeat(MAX_RECORDS / 2);
        let split = format!(r#"{{"cardList":[{records}{{}}],"whiteBoardList":[{records}{{}}],"cardInstances":[]}}"#);
        assert!(inspect_json(split.as_bytes()).unwrap_err().to_string().contains("50,000"));
        let one = format!(r#"{{"cardList":[{records}{records}{{}}],"whiteBoardList":[],"cardInstances":[]}}"#);
        assert!(inspect_json(one.as_bytes()).unwrap_err().to_string().contains("50,000"));
        Ok(())
    }

    #[test]
    fn previews_a_file_backed_141_mib_zip_without_streaming_attachments() -> Result<()> {
        use std::cell::Cell;
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        struct CountReads<'a, R>(R, &'a Cell<u64>);
        impl<R: Read> Read for CountReads<'_, R> {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                let n = self.0.read(bytes)?;
                self.1.set(self.1.get() + n as u64);
                Ok(n)
            }
        }
        impl<R: Seek> Seek for CountReads<'_, R> {
            fn seek(&mut self, position: SeekFrom) -> io::Result<u64> { self.0.seek(position) }
        }
        let path = std::env::temp_dir().join(format!("paperroom-large-heptabase-preview-{}.zip", std::process::id()));
        let file = OpenOptions::new().write(true).create_new(true).open(&path)?;
        let _cleanup = Cleanup(path.clone());
        let mut archive = zip::ZipWriter::new(file);
        let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        archive.start_file("assets/large-attachment.bin", stored)?;
        let mut padding = io::repeat(0).take(141 * 1024 * 1024);
        io::copy(&mut padding, &mut archive)?;
        archive.start_file("All-Data.json", stored)?;
        archive.write_all(EMPTY)?;
        drop(archive.finish()?);

        let file = std::fs::File::open(&path)?;
        let before = file.metadata()?;
        assert!(before.len() > crate::archive::MAX_ZIP_BYTES);
        // The unrelated importer retains its old rejection limit and still has no side effects.
        assert!(crate::archive::bounded_zip_snapshot(&path).is_err());
        let report = inspect_zip(&path)?;
        assert_eq!(report.cards, 0);
        assert!(unchanged(&before, &file.metadata()?)?);

        let observed = Cell::new(0);
        inspect_source(CountReads(file, &observed), before.len())?;
        assert!(observed.get() < 1024 * 1024, "reader consumed {} bytes", observed.get());
        Ok(())
    }

    #[test]
    fn rejects_false_directory_counts_bounds_and_entry_metadata() -> Result<()> {
        let original = zip(&[("All-Data.json", EMPTY), ("report.txt", b"ordinary attachment")])?;
        let footer = original.len() - 22;
        let central = u32::from_le_bytes(original[footer + 16..footer + 20].try_into()?) as usize;
        let mut undercount = original.clone();
        undercount[footer + 8..footer + 12].copy_from_slice(&[1, 0, 1, 0]);
        let mut oversize = original.clone();
        oversize[footer + 12..footer + 16].copy_from_slice(&((MAX_DIRECTORY_BYTES + 1) as u32).to_le_bytes());
        let mut field_spill = original.clone();
        field_spill[central + 28..central + 30].copy_from_slice(&u16::MAX.to_le_bytes());
        let mut wrong_disk = original.clone();
        wrong_disk[central + 34..central + 36].copy_from_slice(&1_u16.to_le_bytes());
        let mut trailing = original.clone();
        trailing.push(0);
        let mut corrupt_json = original;
        // Both headers agree on the wrong CRC; only consuming and checking
        // the selected decompressed body can detect this case.
        corrupt_json[14] ^= 1;
        corrupt_json[central + 16] ^= 1;
        for malformed in [undercount, oversize, field_spill, wrong_disk, trailing, corrupt_json] {
            assert!(inspect_snapshot(&malformed).is_err());
        }
        assert!(inspect_source(Cursor::new([]), MAX_PREVIEW_ZIP_BYTES + 1)
            .unwrap_err().to_string().contains("2 GiB"));
        Ok(())
    }

    #[test]
    fn accepts_bounded_comment_and_fixed_zip64_footer() -> Result<()> {
        let original = zip(&[("All-Data.json", EMPTY)])?;
        let footer = original.len() - 22;
        let mut commented = original.clone();
        commented[footer + 20..footer + 22].copy_from_slice(&4_u16.to_le_bytes());
        commented.extend_from_slice(b"note");
        assert_eq!(inspect_snapshot(&commented)?.cards, 0);

        // Reuse a small real directory and give it a well-formed ZIP64 footer.
        let mut zip64 = original[..footer].to_vec();
        zip64.extend_from_slice(b"PK\x06\x06");
        zip64.extend_from_slice(&44_u64.to_le_bytes());
        zip64.extend_from_slice(&[45, 0, 45, 0]);
        zip64.extend_from_slice(&[0; 8]);
        zip64.extend_from_slice(&1_u64.to_le_bytes());
        zip64.extend_from_slice(&1_u64.to_le_bytes());
        for offset in [12, 16] {
            let value = u32::from_le_bytes(original[footer + offset..footer + offset + 4].try_into()?);
            zip64.extend_from_slice(&u64::from(value).to_le_bytes());
        }
        zip64.extend_from_slice(b"PK\x06\x07");
        zip64.extend_from_slice(&0_u32.to_le_bytes());
        zip64.extend_from_slice(&(footer as u64).to_le_bytes());
        zip64.extend_from_slice(&1_u32.to_le_bytes());
        zip64.extend_from_slice(&original[footer..]);
        assert_eq!(inspect_snapshot(&zip64)?.cards, 0);
        zip64[footer + 4..footer + 12].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(inspect_snapshot(&zip64).is_err());
        Ok(())
    }

}
