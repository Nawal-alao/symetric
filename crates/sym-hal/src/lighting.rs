use crate::sysfs::{named_subdirs, read_u64, round1};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BacklightInfo {
    pub name: String,
    pub brightness: u64,
    pub max_brightness: u64,
    pub percent: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LightingInfo {
    pub backlight: Option<BacklightInfo>,
    pub keyboard_led: Option<String>,
    pub keyboard_brightness_pct: Option<f64>,
}

fn pct_of(brightness: u64, max: u64) -> Option<f64> {
    if max == 0 {
        None
    } else {
        Some(round1(brightness as f64 / max as f64 * 100.0))
    }
}

pub fn read_lighting(sys_root: &Path) -> LightingInfo {
    let backlights = named_subdirs(&sys_root.join("class/backlight"));
    let chosen = backlights
        .iter()
        .find(|(name, _)| name == "intel_backlight")
        .or_else(|| backlights.first());

    let backlight = chosen.and_then(|(name, dir)| {
        let b = read_u64(&dir.join("brightness"))?;
        let m = read_u64(&dir.join("max_brightness"))?;
        Some(BacklightInfo {
            name: name.clone(),
            brightness: b,
            max_brightness: m,
            percent: pct_of(b, m),
        })
    });

    let leds = named_subdirs(&sys_root.join("class/leds"));
    let kbd = leds.iter().find(|(name, _)| name.contains("kbd_backlight"));
    let (keyboard_led, keyboard_brightness_pct) = match kbd {
        Some((name, dir)) => {
            let pct = read_u64(&dir.join("brightness"))
                .zip(read_u64(&dir.join("max_brightness")))
                .and_then(|(b, m)| pct_of(b, m));
            (Some(name.clone()), pct)
        }
        None => (None, None),
    };

    LightingInfo {
        backlight,
        keyboard_led,
        keyboard_brightness_pct,
    }
}
