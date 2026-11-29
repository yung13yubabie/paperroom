use std::time::Duration;

const DURATION: Duration = Duration::from_millis(144);
const MAX_WEIGHT: u32 = 84;

pub(crate) fn weight(elapsed: Duration) -> u32 {
    // Smooth ease-out using elapsed wall time, not the number of timer messages.
    let left = DURATION.as_micros().saturating_sub(elapsed.as_micros());
    let full = DURATION.as_micros();
    (u128::from(MAX_WEIGHT) * left * left / (full * full)) as u32
}

pub(crate) fn mix_color(base: u32, accent: u32, weight: u32) -> u32 {
    let weight = weight.min(255);
    let channel = |shift: u32| {
        let base = (base >> shift) & 255;
        let accent = (accent >> shift) & 255;
        ((base * (255 - weight) + accent * weight + 127) / 255) << shift
    };
    channel(0) | channel(8) | channel(16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_weight_decays_without_underflow_and_ends_on_time() {
        assert_eq!(weight(Duration::ZERO), MAX_WEIGHT);
        let halfway = weight(DURATION / 2);
        assert_eq!(halfway, 21);
        assert!(weight(DURATION / 4) > halfway);
        assert_eq!(weight(DURATION), 0);
        assert_eq!(weight(Duration::from_secs(30)), 0);
    }

    #[test]
    fn border_keeps_exact_static_colors_and_does_not_mix_win32_channels() {
        let color = |r: u32, g: u32, b: u32| r | (g << 8) | (b << 16);
        let base = color(0, 255, 20);
        let accent = color(255, 0, 20);
        assert_eq!(mix_color(base, accent, 0), base);
        assert_eq!(mix_color(base, accent, 255), accent);
        assert_eq!(mix_color(base, accent, 300), accent);
        assert_eq!(mix_color(base, accent, 64), color(64, 191, 20));
    }
}
