//! The Interdiction Torch (`InterdictionBlockEntity`): it pushes monsters and shots away, each
//! tick, from as far as eight blocks around it.

use std::sync::OnceLock;

use mod_api::*;

use super::{ConsoleLevel, log_later, nature, settings, tools, watch};

pub const NAME: &str = "interdiction_torch";
/// Its form on a wall, which has no item of its own.
pub const WALL: &str = "wall_interdiction_torch";
/// How far from its block it reaches.
const REACH: f64 = 8.0;
/// How often a torch near the player shows a flame, by tick (`ClientLevel.animateTick`: 667 looks
/// among the blocks within 16, and 667 within 32).
const FLAMES: f32 = 667.0 / 32_768.0 + 667.0 / 262_144.0;

struct Looks {
    smoke: ParticleKey,
    flame: ParticleKey,
}
static LOOKS: OnceLock<Looks> = OnceLock::new();

pub fn register(registrar: &mut dyn Registrar) {
    let kind = registrar
        .block_entity_type(NAME)
        .blocks(&[NAME, WALL])
        .build();
    if let Err(error) = registrar.block_entity_part(&kind, Torch) {
        log_later(ConsoleLevel::Warn, format!("{NAME} refused: {error:?}"));
    }
    let _ = LOOKS.set(Looks {
        smoke: registrar.particle_key("minecraft:smoke"),
        flame: registrar.particle_key("minecraft:soul_fire_flame"),
    });
}

struct Torch;

#[mod_api::horizon_part]
impl BlockPart for Torch {}

#[mod_api::horizon_part]
impl BlockEntityPart for Torch {
    fn block_entity_ticks(&self, _host: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// It keeps nothing: there is nothing to save.
    fn block_entity_tick(&self, _host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = BlockEntityTickReply::Unchanged;
    }

    fn block_entity_tick_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut BlockEntityTickPostEvent<'_>,
    ) {
        let (Some(level), Some(pos)) = (event.entity.level(&*host), event.entity.position(&*host))
        else {
            return;
        };
        for _ in 0..=watch::bonus(pos) {
            repel(host, level, pos);
        }
        burn(host, level, pos);
    }
}

/// Where it pushes from, and the box it looks in.
fn reach(pos: [i32; 3]) -> ([f64; 3], [[f64; 3]; 2]) {
    let low = pos.map(f64::from);
    let block = [low, low.map(|v| v + 1.0)];
    (low.map(|v| v + 0.5), tools::inflate(block, [REACH; 3]))
}

/// Monsters, or every creature by the setting, and the shots that still fly, whoever threw them.
fn repel(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    let (from, [min, max]) = reach(pos);
    let monsters = settings::on(&*host, settings::MONSTERS_ONLY);
    for entity in level.entities_in(&*host, min, max).unwrap_or_default() {
        let pushed = if host.projectile(entity).is_some() {
            entity.on_ground(&*host) != Some(true)
        } else {
            host.mob(entity).is_some()
                && (!monsters
                    || entity.kind(&*host).is_some_and(|kind| {
                        let id = kind.id(&*host).to_string();
                        host.entity_type_is_enemy(&id)
                    }))
        };
        if let Some(at) = entity.position(&*host).filter(|_| pushed) {
            entity.push(host, nature::away(from, at));
        }
    }
}

/// Where the flame is (`TorchBlock`, `WallTorchBlock`), by the side a wall torch looks at.
fn tip(pos: [i32; 3], facing: Option<&str>) -> [f64; 3] {
    let [x, y, z] = pos.map(f64::from);
    let (x, y, z) = (x + 0.5, y + 0.7, z + 0.5);
    match facing {
        Some("north") => [x, y + 0.22, z + 0.27],
        Some("south") => [x, y + 0.22, z - 0.27],
        Some("west") => [x + 0.27, y + 0.22, z],
        Some("east") => [x - 0.27, y + 0.22, z],
        _ => [x, y, z],
    }
}

/// The game gives flames to its own torches only.
fn burn(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    let draw = level.with_random(host, |random| random.next_float());
    if draw.is_none_or(|draw| draw >= FLAMES) {
        return;
    }
    let (Some(looks), Some(state)) = (LOOKS.get(), level.block_state(&*host, pos)) else {
        return;
    };
    let at = {
        let states = host.block_states();
        tip(pos, state.property(&states, "facing").ok().flatten())
    };
    for look in [looks.smoke, looks.flame] {
        let look = ParticleOptions::simple(look);
        level.send_particles(host, &look, None, at, [0.0; 3], 0.0, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reaches_eight_blocks_past_its_own() {
        let (from, [min, max]) = reach([10, 64, -3]);
        assert_eq!(from, [10.5, 64.5, -2.5]);
        assert_eq!((min, max), ([2.0, 56.0, -11.0], [19.0, 73.0, 6.0]));
        // What stands beside it goes away from it, by two thirds of a block or less.
        let push = nature::away(from, [13.5, 64.5, -2.5]);
        assert!(push[0] > 0.6 && push[0] < 2.0 / 3.0 && push[1] == 0.0);
    }

    #[test]
    fn the_flame_of_a_wall_torch_is_near_its_wall() {
        assert_eq!(tip([0; 3], None), [0.5, 0.7, 0.5]);
        for (facing, side) in [("north", 2), ("south", 2), ("west", 0), ("east", 0)] {
            let at = tip([0; 3], Some(facing));
            let behind = matches!(facing, "north" | "west");
            assert_eq!(at[side] > 0.5, behind, "{facing}");
            assert!((at[1] - 0.92).abs() < 1e-9);
        }
    }
}
