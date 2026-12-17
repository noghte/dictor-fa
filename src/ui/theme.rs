use crate::hotkey::binding::{HotkeyBinding, TriggerMode, vk_label};
use crate::storage::config::LanguageMode;

/// Активная тема оформления, определяемая по системным настройкам ОС.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Light,
    Dark,
}

/// Нормализованный цвет sRGBA (`0.0..=1.0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: 1.0,
        }
    }

    pub const fn from_rgba(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a,
        }
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        let k = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * k,
            g: self.g + (other.g - self.g) * k,
            b: self.b + (other.b - self.b) * k,
            a: self.a + (other.a - self.a) * k,
        }
    }

    /// GDI / DWM `COLORREF` (`0x00BBGGRR`).
    pub fn to_colorref(self) -> u32 {
        let r = (self.r.clamp(0.0, 1.0) * 255.0).round() as u32;
        let g = (self.g.clamp(0.0, 1.0) * 255.0).round() as u32;
        let b = (self.b.clamp(0.0, 1.0) * 255.0).round() as u32;
        r | (g << 8) | (b << 16)
    }

    pub fn relative_luminance(self) -> f32 {
        fn lin(c: f32) -> f32 {
            let c = c.clamp(0.0, 1.0);
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    pub fn contrast_ratio(self, other: Self) -> f32 {
        let l1 = self.relative_luminance();
        let l2 = other.relative_luminance();
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }
}

/// Единая семантическая палитра для окон Настроек и Импорта на Windows и macOS.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemePalette {
    pub mode: ThemeMode,
    pub window_bg: Rgba,
    pub card_bg: Rgba,
    pub card_hover_bg: Rgba,
    pub subtle_bg: Rgba,
    pub subtle_hover_bg: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub accent_soft: Rgba,
    pub accent_fg: Rgba,
    pub warning: Rgba,
    pub warning_soft: Rgba,
    pub danger: Rgba,
    pub danger_soft: Rgba,
}

impl ThemePalette {
    pub const fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self {
                mode,
                window_bg: Rgba::rgb(243, 245, 248),
                card_bg: Rgba::rgb(255, 255, 255),
                card_hover_bg: Rgba::rgb(246, 248, 251),
                subtle_bg: Rgba::rgb(233, 237, 242),
                subtle_hover_bg: Rgba::rgb(220, 226, 234),
                border: Rgba::rgb(222, 227, 235),
                border_strong: Rgba::rgb(179, 189, 204),
                text_primary: Rgba::rgb(18, 22, 31),
                text_secondary: Rgba::rgb(82, 91, 107),
                text_muted: Rgba::rgb(124, 134, 150),
                accent: Rgba::rgb(10, 129, 94),
                accent_hover: Rgba::rgb(8, 112, 82),
                accent_soft: Rgba::from_rgba(14, 159, 118, 0.12),
                accent_fg: Rgba::rgb(255, 255, 255),
                warning: Rgba::rgb(161, 92, 0),
                warning_soft: Rgba::from_rgba(245, 158, 11, 0.14),
                danger: Rgba::rgb(200, 42, 42),
                danger_soft: Rgba::from_rgba(220, 38, 38, 0.11),
            },
            ThemeMode::Dark => Self {
                mode,
                window_bg: Rgba::rgb(24, 26, 32),
                card_bg: Rgba::rgb(32, 35, 43),
                card_hover_bg: Rgba::rgb(39, 43, 53),
                subtle_bg: Rgba::rgb(42, 46, 57),
                subtle_hover_bg: Rgba::rgb(52, 57, 70),
                border: Rgba::rgb(49, 54, 66),
                border_strong: Rgba::rgb(73, 81, 99),
                text_primary: Rgba::rgb(242, 244, 248),
                text_secondary: Rgba::rgb(156, 165, 181),
                text_muted: Rgba::rgb(105, 114, 130),
                accent: Rgba::rgb(52, 211, 153),
                accent_hover: Rgba::rgb(74, 222, 170),
                accent_soft: Rgba::from_rgba(52, 211, 153, 0.15),
                accent_fg: Rgba::rgb(9, 25, 19),
                warning: Rgba::rgb(251, 191, 36),
                warning_soft: Rgba::from_rgba(251, 191, 36, 0.14),
                danger: Rgba::rgb(248, 113, 113),
                danger_soft: Rgba::from_rgba(248, 113, 113, 0.15),
            },
        }
    }
}

/// Метрики компактного окна Настроек (логические DIP / pt).
pub struct SettingsLayoutMetrics;

impl SettingsLayoutMetrics {
    pub const WIDTH: f32 = 460.0;
    /// Includes the DICTATE NOW card + System paths line (Windows Settings).
    pub const HEIGHT: f32 = 690.0;
    pub const PAD_X: f32 = 16.0;
    pub const PAD_Y: f32 = 14.0;
    pub const CARD_GAP: f32 = 10.0;
    pub const CARD_RADIUS: f32 = 12.0;
    pub const CONTROL_RADIUS: f32 = 8.0;
    pub const KEYCAP_RADIUS: f32 = 6.0;
}

/// Метрики двухблочного окна Импорта (логические DIP / pt).
pub struct ImportLayoutMetrics;

impl ImportLayoutMetrics {
    pub const WIDTH: f32 = 590.0;
    pub const HEIGHT: f32 = 456.0;
    pub const PAD_X: f32 = 16.0;
    pub const PAD_Y: f32 = 14.0;
    pub const CARD_GAP: f32 = 12.0;
    pub const CARD_RADIUS: f32 = 12.0;
    pub const CONTROL_RADIUS: f32 = 8.0;
}

/// Состояние сглаженной 7-полосной волны для плавающего оверлея.
#[derive(Clone, Debug)]
pub struct OverlayWaveState {
    pub bars: [f32; 7],
    pub tick: u32,
}

impl Default for OverlayWaveState {
    fn default() -> Self {
        Self {
            bars: [0.14; 7],
            tick: 0,
        }
    }
}

impl OverlayWaveState {
    pub fn reset(&mut self) {
        self.bars = [0.14; 7];
        self.tick = 0;
    }

    /// Обновляет высоты полос с быстрой атакой и плавным спадом на 33 мс тике.
    pub fn step(&mut self, level_rms: f32) {
        self.tick = self.tick.wrapping_add(1);
        let level = level_rms.clamp(0.0, 1.0);
        const ENVELOPE: [f32; 7] = [0.46, 0.66, 0.86, 1.0, 0.86, 0.66, 0.46];
        let phase = (self.tick as f32) * 0.38;

        for (idx, bar) in self.bars.iter_mut().enumerate() {
            let ripple = 0.86 + 0.14 * (phase + idx as f32 * 0.85).sin();
            let base = 0.12 + 0.04 * (phase * 0.55 + idx as f32 * 0.6).sin().abs();
            let target = (base + level * 0.88 * ENVELOPE[idx] * ripple).clamp(0.10, 1.0);
            let alpha = if target > *bar { 0.44 } else { 0.22 };
            *bar += (target - *bar) * alpha;
            *bar = bar.clamp(0.10, 1.0);
        }
    }
}

/// Плавное сглаживание уровня микрофона для VU-метра.
pub fn smooth_level(current: f32, target: f32) -> f32 {
    let t = target.clamp(0.0, 1.0);
    let c = current.clamp(0.0, 1.0);
    let alpha = if t > c { 0.48 } else { 0.20 };
    (c + (t - c) * alpha).clamp(0.0, 1.0)
}

/// Разбивает горячее сочетание на отдельные метки для кейкапов.
pub fn hotkey_keycaps(binding: &HotkeyBinding) -> Vec<String> {
    if *binding == HotkeyBinding::default() {
        #[cfg(target_os = "macos")]
        return vec!["⌥ Option".into(), "⌘ Command".into()];
        #[cfg(not(target_os = "macos"))]
        return vec!["Ctrl".into(), "Win".into()];
    }

    let mut parts: Vec<String> = binding
        .modifiers
        .iter()
        .map(|m| m.label().to_string())
        .collect();
    if let Some(vk) = binding.key {
        parts.push(vk_label(vk));
    }
    if parts.is_empty() {
        parts.push("Not set".into());
    }
    parts
}

/// Короткие подписи режима активации для компактного сегментного переключателя.
pub fn trigger_mode_segment_label(mode: TriggerMode) -> &'static str {
    match mode {
        TriggerMode::Hybrid => "ترکیبی",
        TriggerMode::PushToTalk => "نگه‌داشتن",
        TriggerMode::Toggle => "روشن/خاموش",
    }
}

/// Короткие подписи языка распознавания для сегментного переключателя.
pub fn language_segment_label(lang: LanguageMode) -> &'static str {
    match lang {
        LanguageMode::Auto => "Auto",
        LanguageMode::Fa => "FA",
        LanguageMode::En => "EN",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::binding::ModifierKey;

    #[test]
    fn palettes_meet_wcag_contrast_targets() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let p = ThemePalette::for_mode(mode);
            assert!(
                p.text_primary.contrast_ratio(p.card_bg) >= 12.0,
                "primary text contrast too low for {mode:?}"
            );
            assert!(
                p.text_secondary.contrast_ratio(p.card_bg) >= 4.5,
                "secondary text contrast too low for {mode:?}"
            );
            assert!(
                p.accent_fg.contrast_ratio(p.accent) >= 4.5,
                "accent foreground contrast too low for {mode:?}"
            );
        }
    }

    #[test]
    fn hotkey_keycaps_splits_modifiers_and_key() {
        let default_caps = hotkey_keycaps(&HotkeyBinding::default());
        assert_eq!(default_caps.len(), 2);

        let custom = HotkeyBinding {
            modifiers: vec![ModifierKey::LCtrl, ModifierKey::LShift],
            key: Some(b'K' as u32),
        };
        let caps = hotkey_keycaps(&custom);
        assert_eq!(caps.len(), 3);
        assert_eq!(caps.last().map(String::as_str), Some("K"));

        let empty = HotkeyBinding {
            modifiers: Vec::new(),
            key: None,
        };
        assert_eq!(hotkey_keycaps(&empty), vec!["Not set".to_string()]);
    }

    #[test]
    fn overlay_wave_state_interpolates_smoothly_and_resets() {
        let mut wave = OverlayWaveState::default();
        for _ in 0..10 {
            wave.step(0.85);
            for b in wave.bars {
                assert!((0.10..=1.0).contains(&b));
            }
        }
        // Центральный столбик в среднем выше крайних при громком сигнале.
        assert!(wave.bars[3] > wave.bars[0]);

        let peak = wave.bars[3];
        wave.step(0.0);
        // Плавный спад, а не резкое падение в 0.
        assert!(wave.bars[3] < peak && wave.bars[3] > 0.40);

        wave.reset();
        assert_eq!(wave.tick, 0);
        assert!(wave.bars.iter().all(|&b| (b - 0.14).abs() < 1e-6));
    }

    #[test]
    fn smooth_level_has_fast_attack_and_gentle_release() {
        let risen = smooth_level(0.0, 1.0);
        assert!((risen - 0.48).abs() < 1e-5);
        let decayed = smooth_level(1.0, 0.0);
        assert!((decayed - 0.80).abs() < 1e-5);
    }

    #[test]
    fn segment_labels_cover_all_variants() {
        assert_eq!(TriggerMode::all().map(trigger_mode_segment_label).len(), 3);
        assert_eq!(LanguageMode::all().map(language_segment_label), ["Auto", "FA", "EN"]);
    }
}
