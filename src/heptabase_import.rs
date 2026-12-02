//! Materialize the supported All-Data records into a separate Paperroom backup.
use super::{Notebook, Result, MAX_NOTE_BYTES, MAX_TITLE_CHARS, attachments, board_objects,
    boards::create_board_on, insert, notion_handoff::windows_zip_path};
use crate::{archive::{MAX_ZIP_BYTES, read_bounded}, heptabase_preview};
use rusqlite::params;
use serde_json::Value;
use std::{collections::{BTreeMap, BTreeSet}, io::Cursor, path::Path};

const MAX_MEDIA_TOTAL: usize = 32 * 1024 * 1024;
const MAX_PLACEMENTS: usize = 128;
const MAX_BOARDS: usize = 512;
const CARD_SIZE: (i64, i64) = (232, 114);

#[derive(Default)]
struct Report {
    cards: usize,
    omitted_cards: usize,
    boards: usize,
    omitted_boards: usize,
    placements: usize,
    omitted_placements: usize,
    text_boxes: usize,
    omitted_text_boxes: usize,
    edges: usize,
    omitted_edges: usize,
    attachments: usize,
    missing_attachments: usize,
    unbound_files: usize,
    other_objects: usize,
    unknown_collections: usize,
    adapted_objects: usize,
}

impl Report {
    fn display(&self) -> String {
        format!(
            "這是隔離的紙間備份，使用已辨識的 All-Data 欄位。請保存原 ZIP。\n\n\
             卡片：已建立 {}，未轉換 {}。白板：已建立 {}，未轉換或原已刪除 {}。\n\
             卡片位置：已建立 {}，未轉換或未對應 {}。文字方塊：已建立 {}，未轉換 {}。\n\
             連線：已建立 {}，未轉換或端點未對應 {}。\n\
             附件：已保存 {} 份，缺少、路徑有歧義或不支援 {} 個參照；沒有綁定的檔案記錄 {} 筆。\n\
             未轉換的其他白板物件 {} 筆；未辨識的頂層欄位 {} 個。\n\
             {} 個物件使用紙間的固定尺寸或預設樣式。連線採紙間的無方向格式。\n\n\
             複雜區塊、群組、日誌、媒體白板物件、自訂欄位及未辨識的內容保留於原 ZIP。\
             只依來源 ID 和精確包內路徑配對。沒有原廠格式認證。",
            self.cards, self.omitted_cards, self.boards, self.omitted_boards,
            self.placements, self.omitted_placements, self.text_boxes, self.omitted_text_boxes,
            self.edges, self.omitted_edges, self.attachments, self.missing_attachments,
            self.unbound_files, self.other_objects, self.unknown_collections, self.adapted_objects,
        )
    }
}

pub(crate) struct ImportSession {
    workspace: Notebook,
    report: String,
}

impl ImportSession {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let snapshot = heptabase_preview::with_locked_zip(path, |file, length| {
            if length > MAX_ZIP_BYTES {
                return Err("寫入隔離備份的 ZIP 上限為 120 MiB。較大的 ZIP 仍可使用唯讀檢查。".into());
            }
            let bytes = read_bounded(file, MAX_ZIP_BYTES)?;
            if bytes.len() as u64 != length {
                return Err("ZIP 長度已變更。請等候匯出或同步完成後重試。".into());
            }
            Ok(bytes)
        })?;
        Self::from_snapshot(&snapshot)
    }

    fn from_snapshot(snapshot: &[u8]) -> Result<Self> {
        let (member, json) = heptabase_preview::read_all_data(Cursor::new(snapshot), snapshot.len() as u64)?;
        heptabase_preview::validate_import_json(&json)?;
        let data: Value = serde_json::from_slice(json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&json))?;
        let mut workspace = Notebook::open(Path::new(":memory:"), false)?;
        let report = import(&mut workspace, &data, &member, snapshot)?.display();
        Ok(Self { workspace, report })
    }

    pub(crate) fn report(&self) -> &str {
        &self.report
    }

    pub(crate) fn save_new(&self, destination: &Path) -> Result<()> {
        self.workspace.backup(destination)
    }
}

fn rows<'a>(data: &'a Value, name: &str) -> &'a [Value] {
    data[name].as_array().map_or(&[], Vec::as_slice)
}

fn field<'a>(record: &'a Value, key: &str) -> &'a str {
    // The shared validator has already checked the required record IDs.
    record[key].as_str().unwrap_or_default()
}

fn title<'a>(record: &'a Value, key: &str) -> Option<&'a str> {
    record[key].as_str().map(str::trim).filter(|text| {
        !text.is_empty() && text.chars().count() <= MAX_TITLE_CHARS
            && !text.chars().any(char::is_control)
    })
}

fn position(record: &Value) -> Option<(i64, i64)> {
    let axis = |key: &str, last: i64| {
        let number = record[key].as_f64()?;
        let value = number.round();
        (0.0..=last as f64).contains(&value).then_some(value as i64)
    };
    Some((axis("x", 10000)?, axis("y", 50000)?))
}

fn plain_text(input: &str, out: &mut String) {
    for character in input.chars() {
        if character.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(character);
    }
}

fn convert_content(raw: &str, markdown: bool, use_files: impl Fn(&str) -> Option<String>) -> Option<(String, BTreeSet<String>)> {
        let mut text = String::new();
    let mut files = BTreeSet::new();
    if !raw.trim_start().starts_with(['{', '[']) {
        if raw.contains('\0') {
            return None;
        }
        if markdown {
            plain_text(raw, &mut text);
        } else {
            text.push_str(raw);
        }
        return Some((text, files));
    }
    let doc = serde_json::from_str::<Value>(raw).ok()?;
    if doc["type"] != "doc" {
        return None;
    }
    let blocks = child_nodes(&doc)?;
    for (index, block) in blocks.iter().enumerate() {
        if index != 0 {
            text.push_str("\n\n");
        }
        match block["type"].as_str()? {
            "paragraph" | "heading" => {
                if markdown && block["type"] == "heading" {
                    let level = block["attrs"]["level"].as_u64().filter(|level| (1..=6).contains(level))?;
                    text.extend(std::iter::repeat_n('#', level as usize));
                    text.push(' ');
                }
                for child in child_nodes(block)? {
                    match child["type"].as_str()? {
                        "text" if child.get("marks").is_none_or(|marks| marks.as_array().is_some_and(Vec::is_empty)) => {
                            let value = child["text"].as_str()?.replace(['\r', '\n'], " ");
                            if markdown {
                                plain_text(&value, &mut text);
                            } else {
                                text.push_str(&value);
                            }
                        }
                        "hard_break" => text.push('\n'),
                        // A picture uses only a declared file ID. It is never fetched.
                        "image" if markdown => image_ref(&mut text, &mut files, child, &use_files)?,
                        _ => return None,
                    }
                }
            }
            "image" if markdown => image_ref(&mut text, &mut files, block, &use_files)?,
            _ => return None,
        }
    }
    (!text.contains('\0')).then_some((text, files))
}

fn child_nodes(node: &Value) -> Option<&[Value]> {
    node.get("content").map_or(Some(&[][..]), |nodes| nodes.as_array().map(Vec::as_slice))
}

fn image_ref(text: &mut String, files: &mut BTreeSet<String>, node: &Value, name: impl Fn(&str) -> Option<String>) -> Option<()> {
    let source_id = node["attrs"]["fileId"].as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))?;
    files.insert(source_id.to_owned());
    text.push_str("〔Heptabase 附件 ");
    plain_text(&name(source_id).unwrap_or_else(|| source_id.to_owned()), text);
    text.push('〕');
    Some(())
}

struct FileMember {
    name: String,
    kind: &'static str,
    bytes: Vec<u8>,
}
fn archive_files(
    snapshot: &[u8], member: &str, paths: &BTreeMap<&str, &str>, needed: &BTreeSet<&str>,
) -> Result<BTreeMap<String, FileMember>> {
    if needed.is_empty() {
        return Ok(BTreeMap::new());
    }
    let root = member.rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut known_paths = BTreeMap::<String, usize>::new();
    for path in paths.values() {
        *known_paths.entry(path.to_lowercase()).or_default() += 1;
    }
    let wanted: BTreeMap<_, _> = needed.iter().filter_map(|id| {
        let path = *paths.get(id)?;
        (windows_zip_path(path) && !path.contains('\\') && known_paths[&path.to_lowercase()] == 1)
            .then(|| (if root.is_empty() { path.to_owned() } else { format!("{root}/{path}") }, *id))
    }).collect();
    let mut archive = zip::unstable::read::ZipIterable::try_new(Cursor::new(snapshot), Default::default())?
        .enforce_header_consistency(true);
    let mut names = BTreeSet::new();
    let mut collisions = BTreeSet::new();
    let mut regular = BTreeSet::new();
    for entry in archive.files()? {
        let entry = entry?;
        let key = entry.name()?.replace('\\', "/").trim_end_matches('/').to_lowercase();
        if !entry.is_dir() { regular.insert(key.clone()); }
        if !names.insert(key.clone()) { collisions.insert(key); }
    }

    let mut budget = MAX_MEDIA_TOTAL;
    let mut source = Cursor::new(snapshot);
    let mut saved = BTreeMap::new();
    for entry in archive.files()? {
        let entry = entry?;
        let name = entry.name()?;
        let Some(&id) = wanted.get(name.as_ref()) else { continue; };
        let key = name.to_lowercase();
        let prefix = format!("{key}/");
        let limit = attachments::MAX_FILE_BYTES.min(budget) as u64;
        if entry.name_raw() != name.as_bytes() || !entry.is_file() || entry.encrypted()
            || entry.unix_mode().is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000))
            || !matches!(entry.compression(), zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated)
            || collisions.contains(&key) || key.match_indices('/').any(|(i, _)| regular.contains(&key[..i]))
            || names.range(prefix.clone()..).next().is_some_and(|other| other.starts_with(&prefix))
            || entry.size() == 0 || entry.size() > limit
        {
            continue;
        }
        let Ok(kind) = attachments::file_kind(Path::new(name.as_ref())) else { continue; };
        let leaf = name.rsplit('/').next().unwrap_or_default().to_owned();
        let size = entry.size();
        let bytes = read_bounded(entry.with_reader(&mut source, Default::default())?, size)?;
        if bytes.len() as u64 != size {
            return Err("Heptabase 附件解壓長度與 ZIP 目錄不符。".into());
        }
        budget -= bytes.len();
        if attachments::has_expected_signature(kind, &bytes) {
            saved.insert(id.to_owned(), FileMember { name: leaf, kind, bytes });
        }
    }
    Ok(saved)
}

fn unique_board_title(db: &rusqlite::Connection, name: &str) -> Result<String> {
    let mut taken = db.prepare_cached("SELECT EXISTS(SELECT 1 FROM boards WHERE title=?1)")?;
    for ordinal in 1..=MAX_BOARDS + 2 {
        let candidate = if ordinal == 1 {
            name.to_owned()
        } else {
            let suffix = format!(" ({ordinal})");
            let base: String = name.chars().take(MAX_TITLE_CHARS - suffix.len()).collect();
            format!("{base}{suffix}")
        };
        if !taken.query_row([&candidate], |row| row.get::<_, bool>(0))? {
            return Ok(candidate);
        }
    }
    Err("找不到可用的白板名稱。".into())
}

fn import(workspace: &mut Notebook, data: &Value, member: &str, snapshot: &[u8]) -> Result<Report> {
    let mut report = Report {
        other_objects: ["sections", "journalInstances", "mediaElements"].into_iter().map(|key| rows(data, key).len()).sum(),
        unknown_collections: data.as_object().map_or(0, |object| object.keys().filter(|name| {
            !matches!(name.as_str(), "cardList" | "whiteBoardList" | "cardInstances" | "connections"
                | "files" | "textElements" | "sections" | "journalInstances" | "mediaElements")
        }).count()),
        ..Report::default()
    };
    if rows(data, "whiteBoardList").len() > MAX_BOARDS || rows(data, "cardList").len() > crate::archive::MAX_ENTRIES {
        return Err("隔離匯入最多支援 512 張來源白板與 15,000 張來源卡片。未寫入任何檔案。".into());
    }
    let paths: BTreeMap<_, _> = rows(data, "files").iter().filter_map(|file| {
        Some((field(file, "id"), file["name"].as_str()?))
    }).collect();
    let mut cards = Vec::new();
    for card in rows(data, "cardList") {
        let content = card["content"].as_str().and_then(|raw| convert_content(raw, true, |id| {
            paths.get(id).filter(|name| windows_zip_path(name)).map(|name| name.to_string())
        }));
        if card["isTrashed"] != true
            && let (Some(title), Some((body, files))) = (title(card, "title"), content)
            && body.len() <= MAX_NOTE_BYTES
        {
            cards.push((field(card, "id"), title, body, files));
        } else {
            report.omitted_cards += 1;
        }
    }
    let needed = cards.iter().flat_map(|(_, _, _, ids)| ids.iter().map(String::as_str)).collect();
    let files = archive_files(snapshot, member, &paths, &needed)?;

    let tx = workspace.connection.transaction()?;
    let root = insert(&tx, None, "Heptabase 匯入", "")?;
    let mut note_ids = BTreeMap::new();
    let mut bound_files = BTreeSet::new();
    let mut storage = 0usize;
    for (source_id, title, body, references) in cards {
        let note = insert(&tx, Some(root), title, &body)?;
        note_ids.insert(source_id, note);
        let mut per_note = 0;
        for id in references {
            if let Some(file) = files.get(&id)
                && per_note < attachments::MAX_PER_NOTE
                && storage + file.bytes.len() <= attachments::MAX_STORAGE_BYTES as usize
            {
                tx.execute("INSERT INTO attachments(note_id,name,kind,content) VALUES(?1,?2,?3,?4)",
                    params![note, file.name, file.kind, file.bytes])?;
                per_note += 1;
                storage += file.bytes.len();
                report.attachments += 1;
                bound_files.insert(id);
            } else {
                report.missing_attachments += 1;
            }
        }
    }
    report.cards = note_ids.len();
    report.unbound_files = rows(data, "files").len() - bound_files.len();

    let mut boards = BTreeMap::new();
    for board in rows(data, "whiteBoardList") {
        if board["isTrashed"] != true && let Some(name) = title(board, "name") {
            let name = unique_board_title(&tx, name)?;
            boards.insert(field(board, "id"), create_board_on(&tx, &name)?);
        } else {
            report.omitted_boards += 1;
        }
    }
    report.boards = boards.len();

    let mut repetitions = BTreeMap::new();
    let placements = rows(data, "cardInstances");
    for place in placements {
        *repetitions.entry((field(place, "whiteboardId"), field(place, "cardId"))).or_insert(0usize) += 1;
    }
    let mut imported = BTreeMap::new();
    let mut totals = BTreeMap::new();
    for place in placements {
        let source_board = field(place, "whiteboardId");
        let source_card = field(place, "cardId");
        let count = totals.entry(source_board).or_insert(0);
        if let (Some(&board), Some(&note), Some((x, y))) = (boards.get(source_board), note_ids.get(source_card), position(place))
            && *count < MAX_PLACEMENTS
            && repetitions[&(source_board, source_card)] == 1
        {
            tx.execute("INSERT INTO board_cards(board_id,note_id,x,y) VALUES(?1,?2,?3,?4)",
                params![board, note, x, y])?;
            imported.insert((source_board, field(place, "id")), note);
            *count += 1;
            report.placements += 1;
            report.adapted_objects += usize::from(adapted(place, x, y));
        } else {
            report.omitted_placements += 1;
        }
    }

    let mut box_totals = BTreeMap::new();
    for box_record in rows(data, "textElements") {
        let board = field(box_record, "whiteboardId");
        let count = box_totals.entry(board).or_insert(0);
        let body = box_record["content"].as_str().and_then(|raw| convert_content(raw, false, |_| None));
        if let (Some(&board), Some((x, y)), Some((body, _))) = (boards.get(board), position(box_record), body)
            && *count < MAX_PLACEMENTS && !body.trim().is_empty() && body.chars().count() <= board_objects::TEXT_LIMIT
        {
            tx.execute("INSERT INTO board_objects(board_id,body,x,y) VALUES(?1,?2,?3,?4)",
                params![board, body, x, y])?;
            *count += 1;
            report.text_boxes += 1;
            report.adapted_objects += usize::from(adapted(box_record, x, y));
        } else {
            report.omitted_text_boxes += 1;
        }
    }

    let mut pairs = BTreeSet::new();
    for link in rows(data, "connections") {
        let board_id = field(link, "whiteboardId");
        let (from, to) = (field(link, "beginId"), field(link, "endId"));
        if let (Some(&board), Some(&a), Some(&b)) = (boards.get(board_id), imported.get(&(board_id, from)), imported.get(&(board_id, to)))
            && a != b && plain_connection(link) && pairs.insert((board, a.min(b), a.max(b)))
        {
            tx.execute("INSERT INTO board_edges(board_id,from_note,to_note) VALUES(?1,?2,?3)", params![board, a.min(b), a.max(b)])?;
            report.edges += 1;
        } else {
            report.omitted_edges += 1;
        }
    }
    if report.cards + report.boards == 0 {
        return Err("沒有可建立為紙間筆記或白板的資料。未寫入任何檔案。".into());
    }
    tx.execute("UPDATE notes SET body=?1 WHERE id=?2", params![report.display(), root])?;
    tx.commit()?;
    Ok(report)
}

fn adapted(record: &Value, x: i64, y: i64) -> bool {
    (record["width"].as_f64(), record["height"].as_f64()) != (Some(CARD_SIZE.0 as f64), Some(CARD_SIZE.1 as f64))
        || record["x"].as_f64() != Some(x as f64) || record["y"].as_f64() != Some(y as f64)
        || !record["color"].is_null()
}

fn plain_connection(record: &Value) -> bool {
    ["description", "color", "arrow", "beginArrow", "endArrow"].into_iter().all(|key| {
        record[key].is_null() || record[key].as_str().is_some_and(|value| value.trim().is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    const FIXTURE: &str = include_str!("../tests/fixtures/heptabase-synthetic/All-Data.json");
    const PIXEL: &[u8] = &[
        137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,4,0,0,0,181,28,12,2,
        0,0,0,11,73,68,65,84,120,218,99,252,255,31,0,3,3,2,0,239,151,223,97,0,0,0,0,73,69,78,68,174,66,96,130,
    ];

    fn synthetic_zip(path: &Path, raw: &str, collide: bool) -> Result<()> {
        let mut archive = zip::ZipWriter::new(fs::File::create(path)?);
        for (name, contents) in [("Wrapped/All-Data.json", raw.as_bytes()),
            ("Wrapped/assets/圖.png", PIXEL), ("Wrapped/圖.png", b"decoy")] {
            archive.start_file(name, zip::write::SimpleFileOptions::default())?;
            archive.write_all(contents)?;
        }
        if collide {
            archive.start_file("Wrapped/ASSETS/圖.PNG", zip::write::SimpleFileOptions::default())?;
            archive.write_all(PIXEL)?;
        }
        archive.finish()?;
        Ok(())
    }

    #[test]
    fn synthetic_direct_zip_creates_backup_with_exact_board_local_edges_and_attachment_bytes() -> Result<()> {
        let dir = super::super::tests::data_dir();
        let source = dir.join("heptabase.zip");
        synthetic_zip(&source, FIXTURE, false)?;
        let original = fs::read(&source)?;
        let session = ImportSession::open(&source)?;
        let target = dir.join("new.sqlite3");
        assert!(!target.exists());
        let report = session.report();
        for line in [
            "卡片：已建立 3，未轉換 1", "白板：已建立 2，未轉換或原已刪除 1",
            "卡片位置：已建立 4，未轉換或未對應 2", "文字方塊：已建立 1，未轉換 0",
            "連線：已建立 2，未轉換或端點未對應 2",
            "附件：已保存 1 份，缺少、路徑有歧義或不支援 1 個參照",
            "未轉換的其他白板物件 1 筆；未辨識的頂層欄位 1 個",
        ] {
            assert!(report.contains(line), "{line} missing in {report}");
        }
        session.save_new(&target)?;
        let exact = fs::read(&target)?;
        assert!(session.save_new(&target).is_err());
        assert_eq!(exact, fs::read(&target)?);
        assert!(session.save_new(&source).is_err());
        assert_eq!(original, fs::read(&source)?);
        drop(session);

        let saved = Notebook::open(&target, false)?;
        let original_cards: Vec<_> = saved.connection.prepare(
            "SELECT id,title,body FROM notes WHERE parent IS NOT NULL ORDER BY id",
        )?.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let [(shared, first, body), (peer, second, second_body), (third, _, _)] = original_cards.as_slice() else {
            panic!("unexpected persisted note results");
        };
        assert_eq!((first.as_str(), second.as_str(), second_body.as_str()), ("同名卡", "同名卡", "獨立正文乙"));
        assert!(body.starts_with("## 獨立正文甲") && body.contains("〔Heptabase 附件 missing〕"));
        assert_ne!(shared, peer);
        let boards = saved.list_boards()?;
        assert_eq!(boards.iter().map(|board| board.title.as_str()).collect::<Vec<_>>(), ["白板", "研究板", "研究板 (2)"]);
        for (board, other, x) in [(boards[1].id, *peer, 10), (boards[2].id, *third, 40)] {
            let cards = saved.cards_on(board)?;
            assert_eq!(cards.iter().map(|card| card.id).collect::<Vec<_>>(), [*shared, other]);
            assert_eq!(cards[0].x, x);
            assert_eq!(saved.edges_on(board)?.iter().map(|edge| (edge.from, edge.to)).collect::<Vec<_>>(), [(*shared, other)]);
        }
        let annotation = saved.objects_on(boards[1].id)?;
        assert_eq!(annotation[0].text, "合成白板文字");
        let media: Vec<u8> = saved.connection.query_row(
            "SELECT content FROM attachments WHERE note_id=?1 AND name='圖.png'", [shared], |row| row.get(0),
        )?;
        assert_eq!(media, PIXEL);
        let copy = dir.join("copy.sqlite3");
        saved.backup(&copy)?;
        drop(saved);
        let snapshot = Notebook::open(&copy, false)?;
        assert_eq!(snapshot.cards_on(boards[2].id)?[0].id, *shared);
        assert_eq!(snapshot.list_attachments(*shared)?.len(), 1);
        drop(snapshot);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn invalid_or_ambiguous_source_preserves_existing_workspace() -> Result<()> {
        let dir = super::super::tests::data_dir();
        let live = dir.join("live.sqlite3");
        drop(Notebook::open(&live, true)?);
        let before = fs::read(&live)?;
        let source = dir.join("heptabase.zip");
        let malformed = FIXTURE.replace("\"id\":\"card-peer\"", "\"id\":\"card-shared\"");
        synthetic_zip(&source, &malformed, false)?;
        assert!(ImportSession::open(&source).is_err());
        let duplicate = FIXTURE.replace("\"title\":\"同名卡\"", "\"title\":\"一\",\"title\":\"二\"");
        synthetic_zip(&source, &duplicate, false)?;
        assert!(ImportSession::open(&source).is_err());
        synthetic_zip(&source, FIXTURE, true)?;
        let session = ImportSession::open(&source)?;
        assert!(session.report().contains("附件：已保存 0 份，缺少、路徑有歧義或不支援 2 個參照"));
        assert!(session.save_new(&live).is_err());
        assert_eq!(before, fs::read(&live)?);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn repeated_native_placement_does_not_retarget_an_edge() -> Result<()> {
        let dir = super::super::tests::data_dir();
        let source = dir.join("heptabase.zip");
        let repeated = FIXTURE.replace(
            "\"id\":\"gone\",\"whiteboardId\":\"board-b\",\"cardId\":\"absent-card\"",
            "\"id\":\"gone\",\"whiteboardId\":\"board-b\",\"cardId\":\"card-shared\"",
        );
        synthetic_zip(&source, &repeated, false)?;
        let session = ImportSession::open(&source)?;
        assert!(session.report().contains("卡片位置：已建立 3，未轉換或未對應 3"));
        assert!(session.report().contains("連線：已建立 1，未轉換或端點未對應 3"));
        assert!(session.workspace.edges_on(3)?.is_empty());
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
