// Geometry is expressed in 96-DPI logical pixels. Scale once at the Win32 boundary.
pub const SIDEBAR_WIDTH: i32 = 250;
pub const TOOLBAR_TOP: i32 = 119;
pub const TOOLBAR_HEIGHT: i32 = 35;
pub const NOTE_RULE_TOP: i32 = 170;
pub const BODY_TOP: i32 = 191;
pub const INSPECTOR_WIDTH: i32 = 232;
pub const INSPECTOR_MIN_CLIENT: i32 = 1060;
pub const INSPECTOR_BUTTON_WIDTH: i32 = 100;

pub fn inspector_visible(width: i32, opted_in: bool, comparing: bool, active_note: bool) -> bool {
    width >= INSPECTOR_MIN_CLIENT && opted_in && !comparing && active_note
}

pub const FOOTER_HEIGHT: i32 = 40;
pub const TOOLBAR: [(i32, i32); 6] =
    [(0, 65), (72, 80), (159, 80), (246, 56), (309, 58), (374, 95)];

#[derive(Clone, Copy)]
pub struct ReadingColumn {
    pub left: i32,
    pub width: i32,
}

pub fn reading_column(client_width: i32) -> ReadingColumn {
    let available = (client_width - SIDEBAR_WIDTH).max(1);
    let gutter = (available / 12).clamp(26, 64);
    let width = (available - 2 * gutter).clamp(1, 770);
    ReadingColumn {
        left: SIDEBAR_WIDTH + (available - width) / 2,
        width,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Pane {
    pub x: i32, pub y: i32, pub w: i32, pub h: i32,
}

pub fn editing_panes(client_width: i32, body_height: i32, compare: bool) -> (Pane, Option<Pane>) {
    let col = reading_column(client_width);
    let primary = Pane { x: col.left, y: BODY_TOP, w: col.width, h: body_height.max(1) };
    if !compare { return (primary, None); }
    if client_width >= 1100 {
        let gutter = 32;
        let width = (client_width - SIDEBAR_WIDTH - gutter * 2).min(1190);
        let x = SIDEBAR_WIDTH + (client_width - SIDEBAR_WIDTH - width) / 2;
        let left = (width - 27) / 2;
        let source = Pane { x, w: left, ..primary };
        return (source, Some(Pane {
            x: x + left + 27, w: width - left - 27, ..primary
        }));
    }
    let top = (primary.h.saturating_sub(20) / 2).max(1);
    (Pane { h: top, ..primary }, Some(Pane {
        y: primary.y + top + 20, h: (primary.h - top - 20).max(1), ..primary
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_does_not_squeeze_the_editor_or_compare() {
        assert!(!inspector_visible(INSPECTOR_MIN_CLIENT - 1, true, false, true));
        assert!(!inspector_visible(1130, true, true, true));
        assert!(!inspector_visible(1130, true, false, false));
        assert!(!inspector_visible(1130, false, false, true));
        assert!(inspector_visible(INSPECTOR_MIN_CLIENT, true, false, true));
        for width in [INSPECTOR_MIN_CLIENT, 1130, 1440, 1920] {
            let doc = reading_column(width - INSPECTOR_WIDTH);
            let (offset, button) = TOOLBAR[5];
            assert!(offset + button <= doc.width);
            assert!(doc.left + doc.width < width - INSPECTOR_WIDTH);
        }
    }

    #[test]
    fn toolbar_fits_at_minimum_client_width() {
        let column = reading_column(820);
        let (last_start, last_width) = TOOLBAR[TOOLBAR.len() - 1];
        assert!(last_start + last_width <= column.width);
        assert!(TOOLBAR.windows(2).all(|w| w[0].0 + w[0].1 < w[1].0));
    }

    #[test]
    fn reading_column_stays_centered_and_caps_line_length() {
        for client in [820, 960, 1130, 1440, 1920, 2560, 3840] {
            let col = reading_column(client);
            assert!((1..=770).contains(&col.width));
            let left_gutter = col.left - SIDEBAR_WIDTH;
            let right_gutter = client - col.left - col.width;
            assert!((left_gutter - right_gutter).abs() <= 1);
            assert!(left_gutter >= 26);
        }
    }

    #[test]
    fn editor_and_rendered_preview_do_not_overlap() {
        for w in [820, 1024, 1100, 1920] {
            let (a, b) = editing_panes(w, 325, true);
            let b = b.unwrap();
            assert!(a.x >= SIDEBAR_WIDTH && b.x + b.w < w);
            assert!(a.x + a.w < b.x || a.y + a.h < b.y);
            assert!(b.y + b.h <= BODY_TOP + 325);
        }
    }

    #[test]
    fn note_tools_clear_the_rule_and_body() {
        let bars = [TOOLBAR_TOP + TOOLBAR_HEIGHT, NOTE_RULE_TOP, BODY_TOP];
        assert!(bars.windows(2).all(|pair| pair[1] - pair[0] >= 16));
    }
}
