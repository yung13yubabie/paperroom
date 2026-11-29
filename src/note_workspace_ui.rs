// Keep workspace chrome, contextual navigation and metadata separate from the note editor.
use super::*;

#[derive(Default)]
pub(super) struct NoteWorkspace {
    pub(super) visible: bool,
    backlinks: Vec<i64>,
}

impl App {
    pub(super) fn details_available(&self) -> bool {
        !self.extras.board && !self.draft_preview &&
            self.current.as_ref().is_some_and(|n| n.row.trash_root.is_none())
    }

    pub(super) fn details_visible(&self, width: i32) -> bool {
        reading::inspector_visible(width, self.note_workspace.visible, self.draft_preview, self.details_available())
    }

    pub(super) unsafe fn toggle_note_details(&mut self) {
        unsafe {
            if !self.details_available() { return; }
            self.note_workspace.visible = !self.note_workspace.visible;
            label(self.widgets.details, if self.note_workspace.visible { "收起資訊" } else { "筆記資訊" });
            self.refresh_note_details();
            self.layout();
            InvalidateRect(self.hwnd, null(), 1);
        }
    }

    pub(super) unsafe fn refresh_note_details(&mut self) {
        unsafe {
            let list = self.widgets.backlinks;
            let previous = SendMessageW(list, LB_GETCURSEL, 0, 0);
            let former = usize::try_from(previous).ok()
                .and_then(|index| self.note_workspace.backlinks.get(index).copied());
            self.note_workspace.backlinks.clear();
            SendMessageW(list, LB_RESETCONTENT, 0, 0);
            let mut selected = -1;
            let mut heading = "反向連結".to_owned();
            if self.note_workspace.visible && self.details_available() && let Some(note) = &self.current {
                match self.notebook.related(note) {
                    Ok((_, mut incoming)) => {
                        incoming.sort_by(|a, b| a.title.cmp(&b.title).then(a.id.cmp(&b.id)));
                        // Keep a deterministic one-to-one list-to-id mapping even on allocation failure.
                        let result_count = incoming.len();
                        for row in incoming.into_iter().take(100) {
                            let id = row.id;
                            let title = row.title.replace(['\r', '\n', '\t', '\0'], " ");
                            let result = SendMessageW(list, LB_ADDSTRING, 0, wide(&title).as_ptr() as isize);
                            if result != self.note_workspace.backlinks.len() as isize { break; }
                            if Some(id) == former { selected = result; }
                            self.note_workspace.backlinks.push(id);
                        }
                        heading = if result_count == 0 { "沒有反向連結".to_owned() }
                            else if result_count == self.note_workspace.backlinks.len() { format!("反向連結（{result_count}）") }
                            else { format!("反向連結（前 {} 筆）", self.note_workspace.backlinks.len()) };
                    }
                    Err(_) => heading = "無法載入反向連結".to_owned(),
                }
            }
            label(self.widgets.details_link_heading, &heading);
            let populated = !self.note_workspace.backlinks.is_empty();
            EnableWindow(list, i32::from(populated));
            EnableWindow(self.widgets.open_backlink, i32::from(populated));
            if populated { SendMessageW(list, LB_SETCURSEL, selected.max(0) as usize, 0); }
        }
    }

    pub(super) unsafe fn open_details_backlink(&mut self) {
        unsafe {
            let index = SendMessageW(self.widgets.backlinks, LB_GETCURSEL, 0, 0);
            if let Some(id) = usize::try_from(index).ok().and_then(|i| self.note_workspace.backlinks.get(i).copied()) {
                self.select(id);
            }
        }
    }

    pub(super) unsafe fn tree_note_context(&mut self, lp: LPARAM) {
        unsafe {
            let tree = self.widgets.tree;
            let keyboard = lp == -1;
            let (item, point) = if keyboard {
                let item = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_CARET as usize, 0) as HTREEITEM;
                if item == 0 { return; }
                let mut bounds: RECT = std::mem::zeroed();
                // TVM_GETITEMRECT takes the HTREEITEM in the first pointer-width bytes.
                std::ptr::write_unaligned((&raw mut bounds).cast::<HTREEITEM>(), item);
                if SendMessageW(tree, TVM_GETITEMRECT, 1, (&raw mut bounds) as isize) == 0 { return; }
                let mut pt = POINT { x: bounds.left, y: bounds.bottom };
                ClientToScreen(tree, &mut pt);
                (item, pt)
            } else {
                let point = POINT { x: lp as i16 as i32, y: (lp >> 16) as i16 as i32 };
                let mut hit = TVHITTESTINFO { pt: point, ..std::mem::zeroed() };
                ScreenToClient(tree, &mut hit.pt);
                let item = SendMessageW(tree, TVM_HITTEST, 0, (&raw mut hit) as isize) as HTREEITEM;
                if item == 0 || hit.flags & (TVHT_ONITEM as u32) == 0 { return; }
                (item, point)
            };
            let Some(id) = self.tree_items.iter().find_map(|(&id, &handle)| (handle == item).then_some(id)) else { return; };
            self.select(id);
            // Failed autosave leaves the original note selected. Never apply the clicked note's
            // commands to that original note, or to a note that disappeared during selection.
            if self.current.as_ref().is_some_and(|note| note.row.id == id) && !self.extras.board {
                self.more_menu(tree, Some(point));
            }
        }
    }
}
