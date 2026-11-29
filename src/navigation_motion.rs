// Navigation only. Keep native focus, hitboxes, layout, and content untouched.
use super::*;
use crate::navigation_motion_palette::{mix_color, weight};
use std::time::Instant;
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};

pub(super) const NAV_MOTION_TIMER: usize = 4;
const TICK_MS: u32 = 16;

#[derive(Clone, Copy)]
pub(super) struct NavigationMotion {
    target: View,
    started_at: Instant,
}

pub(super) fn navigation_border(
    base: u32,
    accent: u32,
    motion: Option<NavigationMotion>,
    selected: u16,
) -> u32 {
    let Some(motion) = motion else { return base; };
    if !matches!(
        (selected, motion.target),
        (ALL, View::All) | (PINNED, View::Pinned) | (TRASH, View::Trash)
    ) {
        return base;
    }
    let weight = weight(motion.started_at.elapsed());
    if weight == 0 || !unsafe { system_allows_motion() } {
        return base;
    }
    mix_color(base, accent, weight)
}

impl App {
    fn motion_control(&self, view: View) -> HWND {
        match view {
            View::All => self.widgets.all,
            View::Pinned => self.widgets.pinned,
            View::Trash => self.widgets.trash,
        }
    }

    pub(super) unsafe fn stop_navigation_motion(&mut self) {
        unsafe {
            if let Some(previous) = self.navigation_motion.take() {
                KillTimer(self.hwnd, NAV_MOTION_TIMER);
                InvalidateRect(self.motion_control(previous.target), null(), 0);
            }
        }
    }

    pub(super) unsafe fn start_navigation_motion(&mut self, target: View) {
        unsafe {
            self.stop_navigation_motion();
            if IsIconic(self.hwnd) != 0 || !system_allows_motion() {
                return;
            }
            if SetTimer(self.hwnd, NAV_MOTION_TIMER, TICK_MS, None) != 0 {
                self.navigation_motion = Some(NavigationMotion {
                    target,
                    started_at: Instant::now(),
                });
            }
        }
    }

    pub(super) unsafe fn tick_navigation_motion(&mut self) {
        unsafe {
            match self.navigation_motion {
                Some(m)
                    if weight(m.started_at.elapsed()) > 0
                        && self.view == m.target
                        && system_allows_motion() =>
                {
                    InvalidateRect(self.motion_control(m.target), null(), 0);
                    if SetTimer(self.hwnd, NAV_MOTION_TIMER, TICK_MS, None) == 0 {
                        self.stop_navigation_motion();
                    }
                }
                Some(_) => self.stop_navigation_motion(),
                // KillTimer doesn't remove an already queued WM_TIMER.
                None => {}
            }
        }
    }
}

unsafe fn system_allows_motion() -> bool {
    unsafe {
        let mut enabled: BOOL = 0;
        let mut contrast: HIGHCONTRASTW = std::mem::zeroed();
        contrast.cbSize = std::mem::size_of::<HIGHCONTRASTW>() as u32;
        // An unavailable preference fails closed. Do not interpolate high-contrast colors.
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut enabled as *mut BOOL).cast(), 0) != 0
            && enabled != 0
            && SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                contrast.cbSize,
                (&mut contrast as *mut HIGHCONTRASTW).cast(),
                0,
            ) != 0
            && contrast.dwFlags & HCF_HIGHCONTRASTON == 0
    }
}
