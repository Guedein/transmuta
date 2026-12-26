//! The rules of the Watch of Flowing Time (`TimeWatch`), without the game.

use mod_api::{Compound, Tag};

/// The watch's highest charge.
pub const CHARGES: u8 = 2;
/// How far from the player's body it acts.
pub const REACH: f64 = 8.0;

/// What a charge does: the ticks added to each tick, what is left of a creature's speed, and the
/// EMC a tick costs.
pub fn power(charge: u8) -> (u32, f64, f64) {
    match charge {
        0 => (8, 0.25, 1.0),
        1 => (12, 0.16, 1.5),
        _ => (16, 0.12, 2.0),
    }
}

/// The way the watch moves the time of day (`TimeWatchMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Off,
    Forward,
    Back,
}

impl Flow {
    pub fn of(index: i32) -> Self {
        match index {
            1 => Self::Forward,
            2 => Self::Back,
            _ => Self::Off,
        }
    }

    pub fn index(self) -> i32 {
        match self {
            Self::Off => 0,
            Self::Forward => 1,
            Self::Back => 2,
        }
    }

    pub fn next(self) -> Self {
        Self::of((self.index() + 1) % 3)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "time_off",
            Self::Forward => "time_forward",
            Self::Back => "time_back",
        }
    }

    /// The time of day a tick later.
    pub fn moved(self, now: i64, charge: u8) -> i64 {
        let by = 4 * (i64::from(charge) + 1);
        match self {
            Self::Off => now,
            Self::Forward => now.saturating_add(by),
            Self::Back => (now - by).max(0),
        }
    }
}

fn number(data: &Compound, name: &str) -> i32 {
    match data.get(&name.into()) {
        Some(Tag::Int(n)) => *n,
        Some(Tag::Short(n)) => i32::from(*n),
        _ => 0,
    }
}

fn like(old: Option<&Tag>, value: i32) -> Tag {
    match old {
        Some(Tag::Short(_)) => Tag::Short(i16::try_from(value).unwrap_or(i16::MAX)),
        _ => Tag::Int(value),
    }
}

/// Whether `advance` knows this kind of block.
pub fn hurried(kind: &str) -> bool {
    kind.strip_prefix("minecraft:").is_some_and(|kind| {
        [
            "furnace",
            "blast_furnace",
            "smoker",
            "brewing_stand",
            "hopper",
            "mob_spawner",
            "campfire",
        ]
        .contains(&kind)
    })
}

/// What changes in a block of the game's own when `bonus` ticks go by at once. It always stops
/// one tick before something happens, so that the game's own tick does it.
pub fn advance(kind: &str, lit: bool, data: &Compound, bonus: u32) -> Option<Compound> {
    let bonus = i32::try_from(bonus).ok()?;
    let mut out = Compound::new();
    let mut set = |name: &str, value: i32| {
        let old = data.get(&name.into());
        out.insert(name.into(), like(old, value));
    };
    match kind.strip_prefix("minecraft:")? {
        "furnace" | "blast_furnace" | "smoker" => {
            let burning = number(data, "lit_time_remaining");
            let spent = number(data, "cooking_time_spent");
            let mut by = bonus.min(burning - 1);
            if spent > 0 {
                by = by.min(number(data, "cooking_total_time") - 1 - spent);
            }
            if by <= 0 {
                return None;
            }
            set("lit_time_remaining", burning - by);
            if spent > 0 {
                set("cooking_time_spent", spent + by);
            }
        }
        "brewing_stand" => {
            let left = number(data, "BrewTime");
            if left <= 1 {
                return None;
            }
            set("BrewTime", (left - bonus).max(1));
        }
        "hopper" => {
            let wait = number(data, "TransferCooldown");
            if wait <= 0 {
                return None;
            }
            set("TransferCooldown", (wait - bonus).max(0));
        }
        "mob_spawner" => {
            let wait = number(data, "Delay");
            if wait <= 1 {
                return None;
            }
            set("Delay", (wait - bonus).max(1));
        }
        "campfire" if lit => {
            let (Some(Tag::IntArray(times)), Some(Tag::IntArray(totals))) = (
                data.get(&"CookingTimes".into()),
                data.get(&"CookingTotalTimes".into()),
            ) else {
                return None;
            };
            let new: Vec<i32> = times
                .iter()
                .zip(totals.iter())
                .map(|(&time, &total)| {
                    if time > 0 {
                        (time + bonus).min(total - 1).max(time)
                    } else {
                        time
                    }
                })
                .collect();
            if new[..] == times[..] {
                return None;
            }
            out.insert("CookingTimes".into(), Tag::IntArray(new));
        }
        _ => return None,
    }
    Some(out)
}

/// Whether the block of this state changes by itself now and then, and is no plant: those are
/// the Harvest Goddess Band's (`isRandomlyTicking`, `WorldHelper.isCrop`). Flowing lava is left
/// alone, as in ProjectE.
pub fn ages(state: &str) -> bool {
    let (name, rest) = state.split_once('[').unwrap_or((state, ""));
    let Some(name) = name.strip_prefix("minecraft:") else {
        return false;
    };
    let has = |property: &str| rest.trim_end_matches(']').split(',').any(|p| p == property);
    match name {
        "grass_block" | "mycelium" | "crimson_nylium" | "warped_nylium" | "farmland" | "ice"
        | "snow" | "budding_amethyst" | "turtle_egg" | "nether_portal" | "pointed_dripstone"
        | "chorus_flower" => true,
        "lava" => has("level=0"),
        "redstone_ore" | "deepslate_redstone_ore" => has("lit=true"),
        // Bone meal works on these leaves, which makes them a plant.
        "mangrove_leaves" => false,
        _ if name.ends_with("_leaves") => has("distance=7") && has("persistent=false"),
        _ => {
            (name.contains("copper") || name.ends_with("lightning_rod"))
                && !["waxed", "oxidized", "ore", "raw", "torch"]
                    .iter()
                    .any(|word| name.contains(word))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(values: &[(&str, i32)]) -> Compound {
        let mut out = Compound::new();
        for (name, value) in values {
            out.insert((*name).into(), Tag::Int(*value));
        }
        out
    }

    #[test]
    fn the_watch_moves_the_day() {
        assert_eq!(Flow::Off.next(), Flow::Forward);
        assert_eq!(Flow::Forward.next(), Flow::Back);
        assert_eq!(Flow::Back.next(), Flow::Off);
        assert_eq!(Flow::Forward.moved(1000, 0), 1004);
        assert_eq!(Flow::Forward.moved(i64::MAX, 2), i64::MAX);
        assert_eq!(Flow::Back.moved(1000, 2), 988);
        assert_eq!(Flow::Back.moved(3, 0), 0);
        assert_eq!(Flow::Off.moved(5, 2), 5);
    }

    #[test]
    fn a_furnace_gains_ticks_but_never_skips_an_item() {
        let furnace = |lit, spent| {
            let data = data(&[
                ("lit_time_remaining", lit),
                ("cooking_time_spent", spent),
                ("cooking_total_time", 200),
            ]);
            advance("minecraft:furnace", false, &data, 8).map(|out| {
                (
                    number(&out, "lit_time_remaining"),
                    number(&out, "cooking_time_spent"),
                )
            })
        };
        assert_eq!(furnace(1000, 50), Some((992, 58)));
        assert_eq!(furnace(1000, 195), Some((996, 199)));
        assert_eq!(furnace(1000, 199), None);
        assert_eq!(furnace(5, 50), Some((1, 54)));
        // Out of fuel, it cools by itself.
        assert_eq!(furnace(0, 50), None);
        // Nothing to cook: the fuel still burns.
        assert_eq!(furnace(1000, 0), Some((992, 0)));
    }

    #[test]
    fn the_other_blocks_gain_ticks() {
        let one = |kind: &str, name: &str, value| {
            advance(kind, false, &data(&[(name, value)]), 12).map(|out| number(&out, name))
        };
        assert_eq!(one("minecraft:brewing_stand", "BrewTime", 400), Some(388));
        assert_eq!(one("minecraft:brewing_stand", "BrewTime", 5), Some(1));
        assert_eq!(one("minecraft:brewing_stand", "BrewTime", 0), None);
        assert_eq!(one("minecraft:hopper", "TransferCooldown", 8), Some(0));
        assert_eq!(one("minecraft:hopper", "TransferCooldown", -1), None);
        assert_eq!(one("minecraft:mob_spawner", "Delay", 100), Some(88));
        assert_eq!(one("minecraft:chest", "Delay", 100), None);
        let mut fire = Compound::new();
        fire.insert("CookingTimes".into(), Tag::IntArray(vec![0, 100, 595, 599]));
        fire.insert("CookingTotalTimes".into(), Tag::IntArray(vec![600; 4]));
        let out = advance("minecraft:campfire", true, &fire, 8).unwrap();
        let times = out.get(&"CookingTimes".into());
        assert_eq!(times, Some(&Tag::IntArray(vec![0, 108, 599, 599])));
        assert!(advance("minecraft:campfire", false, &fire, 8).is_none());
    }

    #[test]
    fn only_blocks_that_age_are_hurried() {
        assert!(ages("minecraft:grass_block[snowy=false]"));
        assert!(ages("minecraft:ice"));
        assert!(ages("minecraft:lava[level=0]"));
        assert!(!ages("minecraft:lava[level=3]"));
        assert!(ages(
            "minecraft:oak_leaves[distance=7,persistent=false,waterlogged=false]"
        ));
        assert!(!ages(
            "minecraft:oak_leaves[distance=2,persistent=false,waterlogged=false]"
        ));
        assert!(ages("minecraft:exposed_cut_copper"));
        assert!(!ages("minecraft:waxed_exposed_cut_copper"));
        assert!(!ages("minecraft:wheat[age=3]"));
        assert!(!ages("minecraft:stone"));
    }
}
