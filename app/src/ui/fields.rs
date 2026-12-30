//! The numeric settings that are shown as sliders.

use openglow_core::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Brightness,
    Smoothing,
    Ambience,
    Vividness,
    Saturation,
    Gamma,
    BlackLevel,
    Fps,
    Red,
    Green,
    Blue,
    PowerLimit,
    Depth,
}

impl Field {
    pub const ALL: [Field; 13] = [
        Field::Brightness,
        Field::Smoothing,
        Field::Ambience,
        Field::Vividness,
        Field::Saturation,
        Field::Gamma,
        Field::BlackLevel,
        Field::Fps,
        Field::Red,
        Field::Green,
        Field::Blue,
        Field::PowerLimit,
        Field::Depth,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Field::Brightness => "Brightness",
            Field::Smoothing => "Smoothing",
            Field::Ambience => "Ambience",
            Field::Vividness => "Vividness",
            Field::Saturation => "Saturation",
            Field::Gamma => "Contrast",
            Field::BlackLevel => "Black level",
            Field::Fps => "Updates per second",
            Field::Red => "Red",
            Field::Green => "Green",
            Field::Blue => "Blue",
            Field::PowerLimit => "Power limit",
            Field::Depth => "Edge depth",
        }
    }

    /// Minimum, maximum and step of the slider.
    pub fn range(self) -> (f32, f32, f32) {
        match self {
            Field::Smoothing => (0., 1000., 5.),
            Field::Saturation => (0., 2., 0.01),
            Field::Gamma => (0.5, 2.5, 0.05),
            Field::BlackLevel => (0., 0.2, 0.005),
            Field::Fps => (15., 120., 1.),
            Field::PowerLimit => (0.05, 1., 0.01),
            Field::Depth => (0.03, 0.4, 0.01),
            Field::Brightness
            | Field::Ambience
            | Field::Vividness
            | Field::Red
            | Field::Green
            | Field::Blue => (0., 1., 0.01),
        }
    }

    pub fn get(self, s: &Settings) -> f32 {
        match self {
            Field::Brightness => s.brightness,
            Field::Smoothing => s.smoothing_ms,
            Field::Ambience => s.ambience,
            Field::Vividness => s.vivid,
            Field::Saturation => s.saturation,
            Field::Gamma => s.gamma,
            Field::BlackLevel => s.black_level,
            Field::Fps => s.fps as f32,
            Field::Red => s.white_balance[0],
            Field::Green => s.white_balance[1],
            Field::Blue => s.white_balance[2],
            Field::PowerLimit => s.power_limit,
            Field::Depth => s.layout.depth,
        }
    }

    pub fn set(self, s: &mut Settings, value: f32) {
        match self {
            Field::Brightness => s.brightness = value,
            Field::Smoothing => s.smoothing_ms = value,
            Field::Ambience => s.ambience = value,
            Field::Vividness => s.vivid = value,
            Field::Saturation => s.saturation = value,
            Field::Gamma => s.gamma = value,
            Field::BlackLevel => s.black_level = value,
            Field::Fps => s.fps = value.round() as u32,
            Field::Red => s.white_balance[0] = value,
            Field::Green => s.white_balance[1] = value,
            Field::Blue => s.white_balance[2] = value,
            Field::PowerLimit => s.power_limit = value,
            Field::Depth => s.layout.depth = value,
        }
    }

    pub fn format(self, value: f32) -> String {
        match self {
            Field::Smoothing => format!("{value:.0} ms"),
            Field::Gamma => format!("{value:.2}"),
            Field::Fps => format!("{value:.0}"),
            Field::BlackLevel => format!("{:.1} %", value * 100.),
            _ => format!("{:.0} %", value * 100.),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_field_changes_only_its_own_setting() {
        for field in Field::ALL {
            let (min, max, _) = field.range();
            for value in [min, max] {
                let mut settings = Settings::default();
                field.set(&mut settings, value);
                let settings = settings.sanitized();
                assert!(
                    (field.get(&settings) - value).abs() < 1e-4,
                    "{field:?} keeps {value}"
                );
                for other in Field::ALL.into_iter().filter(|other| *other != field) {
                    assert_eq!(
                        other.get(&settings),
                        other.get(&Settings::default()),
                        "{field:?} changed {other:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn values_read_naturally() {
        assert_eq!(Field::Brightness.format(0.8), "80 %");
        assert_eq!(Field::Smoothing.format(40.), "40 ms");
        assert_eq!(Field::BlackLevel.format(0.045), "4.5 %");
        assert_eq!(Field::Gamma.format(1.2), "1.20");
    }
}
