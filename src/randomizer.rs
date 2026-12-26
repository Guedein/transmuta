//! What the Philosopher's Stone throws (`EntityMobRandomizer`): a creature it hits turns into
//! another, a peaceful one into a peaceful one and a hostile one into a hostile one.

use std::sync::OnceLock;

use mod_api::*;

use super::{ConsoleLevel, log_later, powers, rings};
use crate::nature::Dice;

/// What a change costs, in EMC, from the player's stars and fuels.
const COST: u64 = 384;
/// The rabbit that bites (`Rabbit.Variant.EVIL`).
const KILLER: i32 = 99;
const RABBIT: &str = "minecraft:rabbit";
static POOF: OnceLock<ParticleKey> = OnceLock::new();
static PORTAL: OnceLock<ParticleKey> = OnceLock::new();

pub fn register(registrar: &mut dyn Registrar) {
    let _ = POOF.set(registrar.particle_key("minecraft:poof"));
    let _ = PORTAL.set(registrar.particle_key("minecraft:portal"));
}

/// `transmuta:randomizer/peaceful`.
const PEACEFUL: [&str; 36] = [
    "armadillo",
    "bat",
    "bee",
    "camel",
    "cat",
    "chicken",
    "cod",
    "cow",
    "dolphin",
    "donkey",
    "fox",
    "frog",
    "glow_squid",
    "goat",
    "horse",
    "llama",
    "mooshroom",
    "mule",
    "ocelot",
    "panda",
    "parrot",
    "pig",
    "polar_bear",
    "pufferfish",
    "rabbit",
    "salmon",
    "sheep",
    "squid",
    "strider",
    "tadpole",
    "trader_llama",
    "tropical_fish",
    "turtle",
    "villager",
    "wandering_trader",
    "wolf",
];
/// `transmuta:randomizer/hostile`. Its rabbit is the killer one.
const HOSTILE: [&str; 33] = [
    "blaze",
    "bogged",
    "breeze",
    "creeper",
    "drowned",
    "enderman",
    "endermite",
    "evoker",
    "ghast",
    "guardian",
    "hoglin",
    "husk",
    "phantom",
    "piglin",
    "piglin_brute",
    "pillager",
    "rabbit",
    "shulker",
    "silverfish",
    "skeleton",
    "skeleton_horse",
    "slime",
    "spider",
    "stray",
    "vex",
    "vindicator",
    "witch",
    "wither_skeleton",
    "zoglin",
    "zombie",
    "zombie_horse",
    "zombie_villager",
    "zombified_piglin",
];

/// What a creature may turn into: its list, and whether that is the hostile one.
fn list(kind: &str, killer: bool) -> Option<(&'static [&'static str], bool)> {
    let name = kind.strip_prefix("minecraft:")?;
    if PEACEFUL.contains(&name) && !killer {
        Some((&PEACEFUL, false))
    } else if HOSTILE.contains(&name) {
        Some((&HOSTILE, true))
    } else {
        None
    }
}

/// Another of the list, never the same.
fn another(kind: &str, killer: bool, dice: &mut Dice) -> Option<(&'static str, bool)> {
    let (list, hostile) = list(kind, killer)?;
    let own = list
        .iter()
        .position(|name| kind.strip_prefix("minecraft:") == Some(*name))?;
    let mut n = dice.below(list.len() as u32 - 1) as usize;
    if n >= own {
        n += 1;
    }
    Some((list[n], hostile))
}

/// The stone's throw met a creature.
pub fn change(host: &mut dyn ServerHost, player: PlayerRef, level: LevelRef, id: u32) {
    let Some(old) = host.entity(id).filter(|old| host.mob(*old).is_some()) else {
        return;
    };
    let (Some(kind), Some(at)) = (old.kind(&*host), old.position(&*host)) else {
        return;
    };
    let kind = kind.id(&*host).to_string();
    let data = old.nbt(host).unwrap_or_default();
    let killer = kind == RABBIT
        && matches!(data.get(&"RabbitType".into()), Some(Tag::Int(kind)) if *kind == KILLER);
    let mut dice = powers::dice(host, level);
    let Some((new, hostile)) = another(&kind, killer, &mut dice) else {
        return;
    };
    let new = format!("minecraft:{new}");
    let made = if hostile && new == RABBIT {
        let data = [("RabbitType".into(), Tag::Int(KILLER))].into();
        let made = host.summon(level.dimension_id(), &new, at, data);
        made.and_then(|id| host.entity(id))
    } else {
        level.spawn_mob(host, &new, at, SpawnReason::Conversion)
    };
    let Some(made) = made else {
        log_later(ConsoleLevel::Warn, format!("no {new} came of the {kind}"));
        return;
    };
    if !rings::burn_fuel(host, player, COST) {
        let _ = made.discard(host);
        return;
    }
    let turned = match data.get(&"Rotation".into()) {
        Some(Tag::List(both)) => match both[..] {
            [Tag::Float(yaw), Tag::Float(pitch)] => {
                Some((f32::from_bits(yaw), f32::from_bits(pitch)))
            }
            _ => None,
        },
        _ => None,
    };
    if let Some((yaw, pitch)) = turned {
        made.set_rotation(host, yaw, pitch);
    }
    puff(host, level, POOF.get(), at, 20, [0.4, 0.5, 0.4], 0.02);
    let _ = old.discard(host);
}

/// The sparks of the throw where it ends.
pub fn sparks(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3]) {
    puff(
        host,
        level,
        PORTAL.get(),
        [at[0], at[1] + 1.0, at[2]],
        8,
        [0.1, 0.5, 0.1],
        1.0,
    );
}

fn puff(
    host: &mut dyn ServerHost,
    level: LevelRef,
    key: Option<&ParticleKey>,
    at: [f64; 3],
    count: i32,
    spread: [f64; 3],
    speed: f64,
) {
    if let Some(key) = key {
        let look = ParticleOptions::simple(*key);
        level.send_particles(host, &look, None, at, spread, speed, count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_creature_becomes_another_of_its_own_side() {
        let mut dice = Dice(7);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..4_000 {
            let (cow, hostile) = another("minecraft:cow", false, &mut dice).unwrap();
            assert!(!hostile && cow != "cow" && PEACEFUL.contains(&cow));
            seen.insert(cow);
            let (zombie, hostile) = another("minecraft:zombie", false, &mut dice).unwrap();
            assert!(hostile && zombie != "zombie" && HOSTILE.contains(&zombie));
        }
        assert_eq!(seen.len(), PEACEFUL.len() - 1);
    }

    #[test]
    fn the_killer_rabbit_is_hostile_and_bosses_never_change() {
        let mut dice = Dice(1);
        assert!(!another(RABBIT, false, &mut dice).unwrap().1);
        assert!(another(RABBIT, true, &mut dice).unwrap().1);
        for boss in ["minecraft:wither", "minecraft:ender_dragon", "other:cow"] {
            assert_eq!(another(boss, false, &mut dice), None);
        }
    }
}
