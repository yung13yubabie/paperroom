use crate::archive::{MAX_ENTRIES, bounded_zip_snapshot, read_bounded, safe_archive_path};
use crate::store::Result;
use serde_core::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::{collections::{BTreeMap, BTreeSet}, fmt, io::Cursor, path::Path};

const ALL_DATA: &str = "All-Data.json";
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
    inspect_snapshot(&bounded_zip_snapshot(path)?)
}

fn inspect_snapshot(snapshot: &[u8]) -> Result<Report> {
    let mut archive = zip::unstable::read::ZipIterable::try_new(Cursor::new(snapshot), Default::default())?
        .enforce_header_consistency(true);
    if archive.len() > MAX_ENTRIES {
        return Err("ZIP 內的項目數量超過 15,000。".into());
    }
    let mut bodies = Cursor::new(snapshot);
    let mut contents = None;
    for entry in archive.files()? {
        let entry = entry?;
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
        if contents.is_some() {
            return Err("ZIP 內有不只一份 All-Data.json，無法安全選擇。".into());
        }
        if entry.size() > MAX_JSON_BYTES {
            return Err("All-Data.json 超過 8 MB 檢查上限。".into());
        }
        contents = Some(read_bounded(entry.with_reader(&mut bodies, Default::default())?, MAX_JSON_BYTES)?);
    }
    let contents = contents.ok_or("這個 ZIP 找不到 All-Data.json。不會進一步開啟內嵌 ZIP。")?;
    inspect_json(&contents)
}

// Inspect an export shape observed in publicly readable conversion code, not an official schema.
// Unknown fields and card bodies are syntax-checked and skipped, never shown or interpreted.
enum Scalar { Text(Option<String>), Trashed(Option<bool>) }
type Record = BTreeMap<String, Scalar>;
struct Fields(Record);
impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct RecordVisitor;
        impl<'de> Visitor<'de> for RecordVisitor {
            type Value = Fields;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("record object") }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> std::result::Result<Fields, M::Error> {
                let mut fields = BTreeMap::new();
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
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Fields(fields))
            }
        }
        d.deserialize_map(RecordVisitor)
    }
}

struct BoundedRecords(Vec<Fields>);
impl<'de> Deserialize<'de> for BoundedRecords {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct RecordsVisitor;
        impl<'de> Visitor<'de> for RecordsVisitor {
            type Value = BoundedRecords;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("record array") }
            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> std::result::Result<BoundedRecords, S::Error> {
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
        d.deserialize_seq(RecordsVisitor)
    }
}

#[derive(Default)]
struct Lists {
    by_name: BTreeMap<String, Vec<Fields>>,
    unknown_top_level: usize,
}
impl<'de> Deserialize<'de> for Lists {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct ListsVisitor;
        impl<'de> Visitor<'de> for ListsVisitor {
            type Value = Lists;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("All-Data object") }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> std::result::Result<Lists, M::Error> {
                let mut lists = Lists::default();
                let mut total = 0;
                while let Some(key) = map.next_key::<String>()? {
                    if LISTS.contains(&key.as_str()) {
                        if lists.by_name.contains_key(&key) {
                            return Err(de::Error::custom("duplicate collection"));
                        }
                        let BoundedRecords(records) = map.next_value()?;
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
        d.deserialize_map(ListsVisitor)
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

fn index(records: &[Fields]) -> Result<BTreeSet<&str>> {
    let mut unique = BTreeSet::new();
    for Fields(record) in records {
        if !unique.insert(id(record, "id")?) {
            return Err("All-Data.json 同一類資料含有重複來源 ID，無法安全配對。".into());
        }
    }
    Ok(unique)
}

fn inspect_json(bytes: &[u8]) -> Result<Report> {
    let lists = serde_json::from_slice::<Lists>(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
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
    use std::io::Write;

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

}
