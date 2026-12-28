//! What the player can change on the mod's page of Options > Mods (`ClientConfig`,
//! `ServerConfig`), each at ProjectE's own value until then.

use mod_api::*;

use super::{ConsoleLevel, NS, log_later};

/// A setting that is on or off, with its first value.
#[derive(Clone, Copy)]
pub struct Switch(&'static str, bool);

pub const EMC: Switch = Switch("tooltip_emc", true);
pub const EMC_SHIFT: Switch = Switch("tooltip_emc_shift", false);
pub const LEARNED_SHIFT: Switch = Switch("tooltip_learned_shift", true);
pub const PEDESTAL: Switch = Switch("tooltip_pedestal", true);
pub const PULSE: Switch = Switch("pulsating_overlay", false);
pub const OFFENSIVE: Switch = Switch("offensive_abilities", false);
pub const UNSAFE_KEYS: Switch = Switch("unsafe_key_binds", false);
pub const TIME_WATCH: Switch = Switch("time_watch", true);
pub const OP_EVERTIDE: Switch = Switch("op_evertide", false);
pub const MONSTERS_ONLY: Switch = Switch("interdiction_mode", true);
pub const NO_RADIUS: Switch = Switch("disable_all_radius_mining", false);
pub const EMC_DISPLAY: Switch = Switch("emc_display", true);

const SWITCHES: [Switch; 12] = [
    EMC,
    EMC_SHIFT,
    LEARNED_SHIFT,
    PEDESTAL,
    PULSE,
    OFFENSIVE,
    UNSAFE_KEYS,
    TIME_WATCH,
    OP_EVERTIDE,
    MONSTERS_ONLY,
    NO_RADIUS,
    EMC_DISPLAY,
];

/// The corner the player's EMC is shown in.
const CORNER: &str = "emc_display_corner";
const CORNERS: [&str; 4] = ["top_left", "top_right", "bottom_left", "bottom_right"];

const AURA: &str = "katar_death_aura";
const AURA_FIRST: f64 = 1000.0;
/// ProjectE has no real top; no creature of the game has more health than this.
const AURA_MOST: f64 = 2000.0;

pub fn register(registrar: &mut dyn Registrar) {
    let label = |key: &str| format!("{NS}.horizon.setting.{key}");
    let mut specs: Vec<SettingSpec> = SWITCHES
        .iter()
        .map(|Switch(key, first)| SettingSpec::toggle(*key, label(key), *first))
        .collect();
    let aura = SettingSpec::range(AURA, label(AURA), 0.0, AURA_MOST, 50.0, AURA_FIRST);
    specs.push(aura);
    let corners = CORNERS.map(|corner| label(&format!("{CORNER}.{corner}")));
    specs.push(SettingSpec::choice(CORNER, label(CORNER), corners, 0));
    for spec in specs {
        let tooltip = format!("{}.tooltip", spec.label);
        if let Err(error) = registrar.register_setting(spec.tooltip(tooltip)) {
            log_later(ConsoleLevel::Warn, format!("setting refused: {error:?}"));
        }
    }
}

pub fn on(host: &dyn Host, switch: Switch) -> bool {
    chosen(host.setting(NS, switch.0).as_deref(), switch.1)
}

/// The corner's place among `CORNERS`.
pub fn display_corner(host: &dyn Host) -> usize {
    corner(host.setting(NS, CORNER).as_deref())
}

fn corner(saved: Option<&str>) -> usize {
    saved
        .and_then(|text| text.parse().ok())
        .filter(|corner| *corner < CORNERS.len())
        .unwrap_or(0)
}

fn chosen(saved: Option<&str>, first: bool) -> bool {
    match saved {
        Some("true") => true,
        Some("false") => false,
        _ => first,
    }
}

/// What the katar's strike around does to each (`katarDeathAura`).
pub fn death_aura(host: &dyn Host) -> f32 {
    aura(host.setting(NS, AURA).as_deref())
}

fn aura(saved: Option<&str>) -> f32 {
    saved
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|damage| (0.0..=AURA_MOST).contains(damage))
        .unwrap_or(AURA_FIRST) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_keeps_its_first_value_until_the_player_picks_one() {
        assert!(chosen(None, true) && !chosen(None, false));
        assert!(chosen(Some("true"), false) && !chosen(Some("false"), true));
        assert!(chosen(Some("broken"), true));
        assert_eq!([None, Some("3"), Some("4")].map(corner), [0, 3, 0]);
        assert_eq!(aura(None), 1000.0);
        assert_eq!(aura(Some("50")), 50.0);
        assert_eq!(aura(Some("-3")), 1000.0);
        assert_eq!(aura(Some("NaN")), 1000.0);
    }

    #[test]
    fn every_setting_has_its_words() {
        for text in [
            include_str!("../assets/transmuta/lang/en_us.json"),
            include_str!("../assets/transmuta/lang/fr_fr.json"),
        ] {
            for key in SWITCHES.iter().map(|s| s.0).chain([AURA, CORNER]) {
                let label = format!("\"{NS}.horizon.setting.{key}\"");
                let tooltip = format!("\"{NS}.horizon.setting.{key}.tooltip\"");
                assert!(text.contains(&label) && text.contains(&tooltip), "{key}");
            }
            for corner in CORNERS {
                assert!(text.contains(&format!("{CORNER}.{corner}\"")), "{corner}");
            }
        }
    }
}
