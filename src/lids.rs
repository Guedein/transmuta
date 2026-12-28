//! The lid of the Alchemical Chest and the Energy Condensers (`EmcChestBlockEntity`,
//! `ChestRenderer`): it opens while someone looks inside. The block's own model is the chest
//! without its lid; the lid is drawn here.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

use mod_api::*;

use super::NS;

/// In the chest's data: whether its lid is up.
const OPEN: &str = "open";
/// How much the lid moves each tick (`ChestLidController`).
const STEP: f64 = 0.1;
/// Where the lid starts, in sixteenths of a block, and the chest's own sides.
const RIM: f32 = 9.0;
const TOP: f32 = 14.0;
const SIDES: [f32; 2] = [1.0, 15.0];
/// The part of the side's picture the lid wears; the chest's model wears the rest.
const SKIRT: f32 = 16.0 * (TOP - RIM) / TOP;

/// The chests someone looks into.
static WATCHED: Mutex<BTreeSet<[i32; 3]>> = Mutex::new(BTreeSet::new());
/// The chest whose lid has just moved in its tick, until the end of that tick.
static MOVED: Mutex<Option<([i32; 3], bool)>> = Mutex::new(None);
/// How open each lid is on this player's screen, and when that was.
type Shown = HashMap<[i32; 3], (f64, f64)>;
static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

pub fn viewers(event: &ModContainerViewersEvent<'_>) {
    watch(event.pos, event.viewers > 0);
}

/// Whether someone looks into the chest at `pos`.
pub fn watch(pos: [i32; 3], seen: bool) {
    if let Ok(mut watched) = WATCHED.lock() {
        if seen {
            watched.insert(pos);
        } else {
            watched.remove(&pos);
        }
    }
}

pub fn forget_all() {
    if let Ok(mut watched) = WATCHED.lock() {
        watched.clear();
    }
    if let Ok(mut moved) = MOVED.lock() {
        *moved = None;
    }
}

pub fn forget_shown() {
    if let Ok(mut shown) = SHOWN.lock() {
        *shown = None;
    }
}

fn is_open(data: &Compound) -> bool {
    matches!(data.get(&OPEN.into()), Some(Tag::Byte(value)) if *value != 0)
}

/// The chest's tick: its data follows who looks inside. A lid left up by a closed game comes
/// down too. True when the data changed.
pub fn tick(event: &mut BlockEntityTickEvent<'_>) -> bool {
    let open = WATCHED
        .lock()
        .is_ok_and(|watched| watched.contains(&event.pos));
    if is_open(&event.entity.nbt) == open {
        return false;
    }
    let state = Tag::Byte(i8::from(open));
    event.entity.nbt.insert(OPEN.into(), state);
    if let Ok(mut moved) = MOVED.lock() {
        *moved = Some((event.pos, open));
    }
    true
}

/// The end of the chest's tick: the players hear and see the lid.
pub fn tick_post(host: &mut dyn ServerHost, entity: BlockEntityRef) {
    let moved = MOVED.lock().ok().and_then(|mut moved| moved.take());
    let Some((pos, open)) = moved else {
        return;
    };
    if entity.position(&*host) != Some(pos) {
        return;
    }
    host.block_entity_sync(pos);
    if let Some(level) = entity.level(&*host) {
        let sound = if open {
            "minecraft:block.chest.open"
        } else {
            "minecraft:block.chest.close"
        };
        let draw = level.with_random(host, |random| random.next_float());
        let pitch = draw.unwrap_or(0.5) * 0.1 + 0.9;
        let middle = pos.map(|v| f64::from(v) + 0.5);
        let _ = level.play_sound(host, sound, middle, SoundSource::Blocks, 0.5, pitch);
    }
}

pub fn update_tag(event: &BlockEntityUpdateTagEvent<'_>) -> Compound {
    let open = Tag::Byte(i8::from(is_open(&event.entity.nbt)));
    [(OPEN.into(), open)].into()
}

/// The front of the chest is on the side of who places it, never up or down.
pub fn placed(level: &dyn LevelHost, event: &StateForPlacementEvent<'_>) -> Option<BlockState> {
    let states = level.block_states();
    event
        .state
        .with(&states, "facing", front(event.context.yaw))
        .ok()
}

/// The side that faces a player who looks along `yaw`.
fn front(yaw: f32) -> &'static str {
    let quarter = (yaw / 90.0 + 0.5).floor().rem_euclid(4.0) as usize;
    ["north", "east", "south", "west"][quarter.min(3)]
}

/// Where a lid goes in `passed` ticks.
fn moved(from: f64, open: bool, passed: f64) -> f64 {
    let step = STEP * passed.max(0.0);
    if open {
        (from + step).min(1.0)
    } else {
        (from - step).max(0.0)
    }
}

/// How far the lid is turned, in degrees (`ChestRenderer`).
fn angle(open: f64) -> f32 {
    let left = 1.0 - open;
    ((1.0 - left * left * left) * 90.0) as f32
}

/// The hinge of a chest by its front: the axis and the way the lid turns, and the line it turns
/// about, in blocks.
fn hinge(front: &str) -> ([f32; 3], f32, [f32; 3]) {
    let [low, high] = SIDES.map(|v| v / 16.0);
    let y = RIM / 16.0;
    match front {
        "south" => ([1.0, 0.0, 0.0], -1.0, [0.5, y, low]),
        "west" => ([0.0, 0.0, 1.0], -1.0, [high, y, 0.5]),
        "east" => ([0.0, 0.0, 1.0], 1.0, [low, y, 0.5]),
        _ => ([1.0, 0.0, 0.0], 1.0, [0.5, y, high]),
    }
}

/// Draws the lid of `name`, with the pictures the chest's model wears.
pub fn submit(host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>, name: &str) {
    let draw = &mut *event.draw;
    let now = draw.animation_time();
    let open = is_open(&event.entity.nbt);
    let part = {
        let Ok(mut shown) = SHOWN.lock() else {
            return;
        };
        let shown = shown.get_or_insert_with(HashMap::new);
        // Those far behind: a chest seen again starts closed.
        if shown.len() > 4096 {
            shown.clear();
        }
        let (part, since) = shown.entry(event.pos).or_insert((0.0, now));
        *part = moved(*part, open, now - *since);
        *since = now;
        *part
    };
    let states = host.block_states();
    let facing = event.state.property(&states, "facing");
    let (axis, way, line) = hinge(facing.ok().flatten().unwrap_or("north"));
    let [side, top, inside] = ["side", "top", "inside"].map(|what| {
        let of = match what {
            // The condensers have one bottom, and so one inside.
            "inside" if name.contains("_advanced_") => "alchemical_chest",
            "inside" => name.split("_mk").next().unwrap_or(name),
            _ => name,
        };
        format!("{NS}:block/{of}_{what}")
    });
    let whole = [0.0, 0.0, 16.0, 16.0];
    let skirt = Some(CubeFace::new(&side).with_uv([0.0, 0.0, 16.0, SKIRT]));
    let faces = [
        Some(CubeFace::new(&inside).with_uv(whole)),
        Some(CubeFace::new(&top).with_uv(whole)),
        skirt,
        skirt,
        skirt,
        skirt,
    ];
    let [low, high] = SIDES;
    draw.push();
    if part > 0.0 {
        draw.rotate_about(axis, way * angle(part), line);
    }
    draw.cube([low, RIM, low], [high, TOP, high], faces, 0xFF_FFFF);
    draw.pop();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lid_takes_ten_ticks_each_way() {
        assert!((moved(0.0, true, 5.0) - 0.5).abs() < 1e-9);
        assert_eq!(moved(0.0, true, 12.0), 1.0);
        assert_eq!(moved(1.0, false, 12.0), 0.0);
        // The clock of another world may be behind.
        assert_eq!(moved(0.3, true, -900.0), 0.3);
        assert_eq!((angle(0.0), angle(1.0)), (0.0, 90.0));
    }

    #[test]
    fn the_front_is_on_the_players_side() {
        // Yaw 0 looks south, 90 west, 180 north, 270 east.
        let all = [0.0, 90.0, 180.0, 270.0, -90.0, 359.0, -44.0].map(front);
        let sides = ["north", "east", "south", "west", "west", "north", "north"];
        assert_eq!(all, sides);
    }

    #[test]
    fn the_front_of_the_lid_goes_up() {
        for (front, edge) in [
            ("north", [0.5, 1.0 / 16.0]),
            ("south", [0.5, 15.0 / 16.0]),
            ("west", [1.0 / 16.0, 0.5]),
            ("east", [15.0 / 16.0, 0.5]),
        ] {
            let (axis, way, line) = hinge(front);
            // A quarter turn by the right hand about the axis.
            let (dx, dz) = (edge[0] - line[0], edge[1] - line[2]);
            let up = way * if axis[0] == 1.0 { -dz } else { dx };
            assert!((up - 14.0 / 16.0).abs() < 1e-6, "{front} goes {up}");
        }
    }

    #[test]
    fn the_model_and_the_lid_make_the_whole_chest() {
        for name in [
            "alchemical_chest",
            "condenser_mk1",
            "condenser_mk2",
            "condenser_mk3",
        ] {
            let path = format!("assets/{NS}/models/block/{name}_open.json");
            let model = std::fs::read_to_string(&path).unwrap();
            assert!(model.contains(&format!("{SKIRT:.3}")), "{path}");
            for what in ["side", "top"] {
                let picture = format!("assets/{NS}/textures/block/{name}_{what}.png");
                assert!(std::path::Path::new(&picture).exists(), "{picture}");
            }
        }
        for name in ["alchemical_chest", "condenser"] {
            let picture = format!("assets/{NS}/textures/block/{name}_inside.png");
            assert!(std::path::Path::new(&picture).exists(), "{picture}");
        }
    }
}
