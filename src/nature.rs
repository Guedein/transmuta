//! The plain rules of the Ignition Ring, the Zero Ring, the Harvest Goddess Band and Archangel's
//! Smite: which blocks they reach, when a plant is ripe, what lights, how an arrow turns. No game
//! here, so they are tested alone.

/// What a burning or harvesting ring spends each tick (`Ignition`, `HarvestGoddess`).
pub const TICK_COST: f64 = 0.32;
/// The fuel burnt at once when such a ring runs dry.
pub const REFILL: u64 = 64;
/// `Zero.getNumCharges`.
pub const ZERO_CHARGES: u8 = 4;
/// `ArchangelSmite.fireVolley`.
pub const VOLLEY: u32 = 10;
/// How fast an arrow leaves, and how fast it flies once it has a target.
pub const ARROW_SPEED: f64 = 3.0;
/// The full layers of a snow block.
const SNOW_LAYERS: u8 = 8;

/// Random draws made here, from a seed of the level's own, as thousands are needed each tick
/// (`SplitMix64`).
pub struct Dice(pub u64);

impl Dice {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, bound: u32) -> u32 {
        (((self.next() >> 32) * u64::from(bound)) >> 32) as u32
    }

    /// In `[0, 1)`.
    pub fn part(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }
}

/// The blocks a box touches, by their lowest and highest corner (`WorldHelper.getPositionsInBox`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cells {
    pub min: [i32; 3],
    pub max: [i32; 3],
}

impl Cells {
    pub fn of([min, max]: [[f64; 3]; 2]) -> Self {
        Self {
            min: min.map(|v| v.floor() as i32),
            max: max.map(|v| v.floor() as i32),
        }
    }

    /// The square around `at`, on its own height (`WorldHelper.horizontalPositionsAround`).
    pub fn flat(at: [i32; 3], reach: i32) -> Self {
        let [x, y, z] = at;
        Self {
            min: [x - reach, y, z - reach],
            max: [x + reach, y, z + reach],
        }
    }

    /// The cube around `at`.
    pub fn around(at: [i32; 3], reach: i32) -> Self {
        Self {
            min: at.map(|v| v - reach),
            max: at.map(|v| v + reach),
        }
    }

    pub fn get(&self, n: usize) -> Option<[i32; 3]> {
        let size: [usize; 3] =
            std::array::from_fn(|i| usize::try_from(self.max[i] - self.min[i] + 1).unwrap_or(0));
        if n >= size.iter().product() {
            return None;
        }
        let step = [n % size[0], n / size[0] % size[1], n / size[0] / size[1]];
        Some(std::array::from_fn(|i| self.min[i] + step[i] as i32))
    }

    pub fn iter(self) -> impl Iterator<Item = [i32; 3]> {
        (0..).map_while(move |n| self.get(n))
    }
}

/// When the band picks a plant (`WorldHelper.shouldHarvest`, and `isValidBonemealTarget` for the
/// plants bone meal still helps).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    Never,
    Now,
    /// When the block `up` blocks above it is `block`: the foot of a cane stays.
    Beside {
        up: i32,
        block: &'static str,
    },
    /// A cactus goes from its lowest block, when another stands on it.
    Cactus,
    /// Kelp and the Nether's vines: once the tip can't grow, all but the base.
    Climber {
        up: i32,
        water: bool,
        tip: &'static str,
        body: &'static str,
    },
    Bamboo,
    /// Grass with something on top.
    Covered {
        water: bool,
    },
    /// A Nether fungus off its own nylium.
    Uprooted {
        soil: &'static str,
    },
}

/// What the band does with a block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Plant {
    Water,
    /// Bone meal helps it.
    Fed(When),
    /// Bone meal does not: it gets extra random ticks if it has any.
    Wild {
        ticks: bool,
        when: When,
    },
}

/// The value of a property in a block state's text.
fn value<'a>(state: &'a str, name: &str) -> Option<&'a str> {
    state
        .split_once('[')?
        .1
        .trim_end_matches(']')
        .split(',')
        .find_map(|pair| pair.split_once('=').filter(|(key, _)| *key == name))
        .map(|(_, value)| value)
}

fn id(state: &str) -> &str {
    state.split('[').next().unwrap_or(state)
}

/// What the block is to the band; `fed` when the game takes bone meal on it, and whether it is in
/// the leaves and flowers tags.
pub fn plant(state: &str, fed: bool, leaves: bool, flower: bool) -> Option<Plant> {
    let name = id(state).strip_prefix("minecraft:").unwrap_or("");
    let grown = |max: &str| {
        if value(state, "age") == Some(max) {
            When::Now
        } else {
            When::Never
        }
    };
    let climber = |up, water, tip, body| When::Climber {
        up,
        water,
        tip,
        body,
    };
    let when = match name {
        "water" => return Some(Plant::Water),
        "grass_block"
        | "crimson_nylium"
        | "warped_nylium"
        | "moss_block"
        | "pale_moss_block"
        | "lily_pad"
        | "attached_melon_stem"
        | "attached_pumpkin_stem" => return None,
        "wheat" | "carrots" | "potatoes" => grown("7"),
        "beetroots" | "sweet_berry_bush" | "nether_wart" => grown("3"),
        "cocoa" => grown("2"),
        "pitcher_crop" => grown("4"),
        "chorus_flower" => grown("5"),
        "mangrove_propagule" if value(state, "hanging") == Some("true") => grown("4"),
        "kelp" | "kelp_plant" => climber(1, true, "minecraft:kelp", "minecraft:kelp_plant"),
        "twisting_vines" | "twisting_vines_plant" => climber(
            1,
            false,
            "minecraft:twisting_vines",
            "minecraft:twisting_vines_plant",
        ),
        "weeping_vines" | "weeping_vines_plant" => climber(
            -1,
            false,
            "minecraft:weeping_vines",
            "minecraft:weeping_vines_plant",
        ),
        "cave_vines" | "cave_vines_plant" if value(state, "berries") == Some("true") => {
            When::Beside {
                up: 1,
                block: "minecraft:cave_vines_plant",
            }
        }
        "bamboo" => When::Bamboo,
        "short_grass" | "fern" => When::Covered { water: false },
        "seagrass" => When::Covered { water: true },
        "crimson_fungus" => When::Uprooted {
            soil: "minecraft:crimson_nylium",
        },
        "warped_fungus" => When::Uprooted {
            soil: "minecraft:warped_nylium",
        },
        "sugar_cane" => When::Beside {
            up: -1,
            block: "minecraft:sugar_cane",
        },
        "vine" => When::Beside {
            up: 1,
            block: "minecraft:vine",
        },
        "cactus" => When::Cactus,
        "pumpkin" | "melon" | "dead_bush" | "tall_grass" | "large_fern" | "tall_seagrass"
        | "crimson_roots" | "warped_roots" | "nether_sprouts" => When::Now,
        _ if fed => When::Never,
        _ if leaves => {
            let falls = value(state, "persistent") == Some("false")
                && value(state, "distance") == Some("7");
            return falls.then_some(Plant::Wild {
                ticks: true,
                when: When::Now,
            });
        }
        _ if flower => When::Now,
        _ => return None,
    };
    if fed {
        return Some(Plant::Fed(when));
    }
    let ticks = matches!(
        name,
        "sugar_cane" | "cactus" | "vine" | "nether_wart" | "chorus_flower"
    );
    Some(Plant::Wild { ticks, when })
}

/// Whether the plant is to be picked. `block` gives the id of the block so many above it.
pub fn ripe(when: When, block: impl Fn(i32) -> String) -> bool {
    let free = |id: &str, water: bool| {
        id == if water {
            "minecraft:water"
        } else {
            "minecraft:air"
        }
    };
    match when {
        When::Never => false,
        When::Now => true,
        When::Beside { up, block: wanted } => block(up) == wanted,
        When::Cactus => block(-1) != "minecraft:cactus" && block(1) == "minecraft:cactus",
        When::Climber {
            up,
            water,
            tip,
            body,
        } => {
            if block(-up) != body {
                return false;
            }
            // Bone meal on any part grows the tip.
            let end = (1..=64)
                .map(|n| block(up * n))
                .find(|id| id != body && id != tip)
                .unwrap_or_default();
            !free(&end, water)
        }
        When::Bamboo => {
            if block(-1) != "minecraft:bamboo" {
                return false;
            }
            let tall = |way: i32| {
                (1..16)
                    .take_while(|n| block(way * n) == "minecraft:bamboo")
                    .count() as i32
            };
            let above = tall(1);
            above + tall(-1) + 1 >= 16 || !free(&block(above + 1), false)
        }
        When::Covered { water } => !free(&block(1), water),
        When::Uprooted { soil } => block(-1) != soil,
    }
}

/// What a snow layer's block becomes with one more, or nothing when it is full or not snow.
pub fn more_snow(state: &str) -> Option<String> {
    if id(state) != "minecraft:snow" {
        return None;
    }
    let layers: u8 = value(state, "layers")?.parse().ok()?;
    (layers < SNOW_LAYERS).then(|| format!("minecraft:snow[layers={}]", layers + 1))
}

/// The campfire, candle or candle cake lit, if a flame lights it.
pub fn lit(state: &str) -> Option<String> {
    let name = id(state);
    let lights =
        name.ends_with("campfire") || name.ends_with("candle") || name.ends_with("candle_cake");
    let dry = value(state, "waterlogged") != Some("true");
    (lights && dry && value(state, "lit") == Some("false"))
        .then(|| state.replace("lit=false", "lit=true"))
}

fn length(v: [f64; 3]) -> f64 {
    v.iter().map(|c| c * c).sum::<f64>().sqrt()
}

/// An arrow's first speed: the way looked, a little beside it, and the shooter's own movement
/// (`Projectile.shootFromRotation`).
pub fn shoot(look: [f64; 3], inaccuracy: f64, moving: [f64; 3], dice: &mut Dice) -> [f64; 3] {
    let size = length(look).max(1.0e-6);
    std::array::from_fn(|i| {
        let beside = 0.0172275 * inaccuracy * (dice.part() - dice.part());
        (look[i] / size + beside) * ARROW_SPEED + moving[i]
    })
}

/// Yaw and pitch of something flying this way, in degrees (`Projectile.shoot`).
pub fn facing([x, y, z]: [f64; 3]) -> [f64; 2] {
    [x.atan2(z).to_degrees(), y.atan2(x.hypot(z)).to_degrees()]
}

/// The arrow's speed turned towards its target, a quarter turn a tick at most, at one block a
/// tick (`EntityHomingArrow.transform`).
pub fn homing(motion: [f64; 3], to: [f64; 3]) -> [f64; 3] {
    let size = length(motion);
    if size < 1.0e-6 {
        return motion;
    }
    let way = motion.map(|v| v / size);
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let turn = cross(way, to);
    let sine = length(turn);
    if sine < 1.0e-5 {
        return way;
    }
    let axis = turn.map(|v| v / sine);
    let along: f64 = (0..3).map(|i| way[i] * to[i]).sum();
    let angle = sine.atan2(along).min(std::f64::consts::FRAC_PI_2);
    let side = cross(axis, way);
    std::array::from_fn(|i| way[i] * angle.cos() + side[i] * angle.sin())
}

/// What is left to pay after a tick, and what to take from the ring now: the cost is gathered so
/// the ring changes now and then, not each tick.
pub fn owe(owed: f64, cost: f64, batch: f64) -> (f64, u64) {
    let owed = owed + cost;
    if owed < batch {
        return (owed, 0);
    }
    (owed - owed.floor(), owed.floor() as u64)
}

/// How the Rending Gale's shield pushes what stands at `at`, in a tick (`repelEntity`).
pub fn away(from: [f64; 3], at: [f64; 3]) -> [f64; 3] {
    let path: [f64; 3] = std::array::from_fn(|i| at[i] - from[i]);
    let far = path.iter().map(|v| v * v).sum::<f64>().sqrt() + 0.1;
    path.map(|v| v / (1.5 * far))
}

/// The speed of a creature the Rending Gale's shot hit: a knockback of 5 along the shot's way, as
/// if it stood on the ground, thrown up three times as hard.
pub fn blown(old: [f64; 3], shot: [f64; 3], resistance: f64) -> [f64; 3] {
    let strength = 5.0 * (1.0 - resistance);
    let flat = shot[0].hypot(shot[2]);
    if strength <= 0.0 {
        return [old[0], old[1] * 3.0, old[2]];
    }
    let way = |v: f64| {
        if flat > 1e-5 {
            v / flat * strength
        } else {
            0.0
        }
    };
    [
        old[0] / 2.0 + way(shot[0]),
        (old[1] / 2.0 + strength).min(0.4) * 3.0,
        old[2] / 2.0 + way(shot[2]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shield_pushes_away() {
        let push = away([0.0; 3], [3.0, 0.0, 0.0]);
        assert!((push[0] - 3.0 / (1.5 * 3.1)).abs() < 1e-12 && push[1] == 0.0);
        assert!(away([0.0; 3], [-1.0, 0.0, 0.0])[0] < 0.0);
        assert_eq!(away([1.0; 3], [1.0; 3]), [0.0; 3]);
    }

    #[test]
    fn the_gust_throws_along_its_way() {
        let thrown = blown([0.0; 3], [1.5, 0.0, 0.0], 0.0);
        assert!((thrown[0] - 5.0).abs() < 1e-9 && (thrown[1] - 1.2).abs() < 1e-9);
        assert_eq!(blown([0.0; 3], [1.5, 0.0, 0.0], 1.0), [0.0; 3]);
        assert_eq!(blown([0.0; 3], [0.0, -1.5, 0.0], 0.0)[0], 0.0);
    }

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1.0e-6)
    }

    #[test]
    fn cells_cover_the_box() {
        let cells = Cells::of([[-0.3, 63.0, 0.2], [1.2, 64.8, 0.8]]);
        let all: Vec<_> = cells.iter().collect();
        assert_eq!(all.len(), 3 * 2);
        assert_eq!(all[0], [-1, 63, 0]);
        assert_eq!(all[5], [1, 64, 0]);
        assert_eq!(Cells::flat([0, 5, 0], 8).iter().count(), 17 * 17);
        assert_eq!(Cells::around([0, 5, 0], 2).iter().count(), 125);
    }

    #[test]
    fn dice_are_even() {
        let mut dice = Dice(7);
        let hits = (0..128_000).filter(|_| dice.below(128) == 0).count();
        assert!((850..1150).contains(&hits), "{hits}");
        assert!((0..1000).all(|_| (0.0..1.0).contains(&dice.part())));
    }

    #[test]
    fn plants_are_known() {
        let wheat = |age| plant(&format!("minecraft:wheat[age={age}]"), true, false, false);
        assert_eq!(wheat(6), Some(Plant::Fed(When::Never)));
        assert_eq!(wheat(7), Some(Plant::Fed(When::Now)));
        let wart = plant("minecraft:nether_wart[age=3]", false, false, false);
        let ripe = Plant::Wild {
            ticks: true,
            when: When::Now,
        };
        assert_eq!(wart, Some(ripe));
        assert_eq!(
            plant("minecraft:grass_block[snowy=false]", true, false, false),
            None
        );
        assert_eq!(plant("minecraft:stone", false, false, false), None);
        assert_eq!(plant("minecraft:lily_pad", false, false, false), None);
        let stem = plant("minecraft:melon_stem[age=7]", true, false, false);
        assert_eq!(stem, Some(Plant::Fed(When::Never)));
        let sapling = plant("minecraft:oak_sapling[stage=0]", true, false, false);
        assert_eq!(sapling, Some(Plant::Fed(When::Never)));
        let leaves = |d, p| {
            let text =
                format!("minecraft:oak_leaves[distance={d},persistent={p},waterlogged=false]");
            plant(&text, false, true, false)
        };
        assert_eq!(leaves(7, false), Some(ripe));
        assert_eq!(leaves(7, true), None);
        assert_eq!(leaves(3, false), None);
        let poppy = plant("minecraft:poppy", false, false, true);
        assert_eq!(
            poppy,
            Some(Plant::Wild {
                ticks: false,
                when: When::Now
            })
        );
    }

    #[test]
    fn tall_plants_keep_their_foot() {
        let column = |blocks: &'static [&'static str], at: i32| {
            move |up: i32| {
                let n = usize::try_from(at + up).ok();
                let id = n.and_then(|n| blocks.get(n)).copied().unwrap_or("air");
                format!("minecraft:{id}")
            }
        };
        let cane = When::Beside {
            up: -1,
            block: "minecraft:sugar_cane",
        };
        let canes = &["sand", "sugar_cane", "sugar_cane"];
        assert!(!ripe(cane, column(canes, 1)));
        assert!(ripe(cane, column(canes, 2)));
        let cacti = &["sand", "cactus", "cactus"];
        assert!(ripe(When::Cactus, column(cacti, 1)));
        assert!(!ripe(When::Cactus, column(cacti, 2)));
        assert!(!ripe(When::Cactus, column(&["sand", "cactus"], 1)));
        let Some(Plant::Fed(kelp)) = plant("minecraft:kelp_plant", true, false, false) else {
            panic!("kelp takes bone meal");
        };
        let growing = &["sand", "kelp_plant", "kelp_plant", "kelp", "water"];
        let grown = &["sand", "kelp_plant", "kelp_plant", "kelp", "air"];
        assert!(!ripe(kelp, column(growing, 2)));
        assert!(ripe(kelp, column(grown, 2)));
        assert!(!ripe(kelp, column(grown, 1)));
        let roofed = &["dirt", "bamboo", "bamboo", "stone"];
        assert!(ripe(When::Bamboo, column(roofed, 2)));
        assert!(!ripe(When::Bamboo, column(roofed, 1)));
        assert!(!ripe(
            When::Bamboo,
            column(&["dirt", "bamboo", "bamboo"], 2)
        ));
    }

    #[test]
    fn snow_piles_up() {
        assert_eq!(
            more_snow("minecraft:snow[layers=1]").as_deref(),
            Some("minecraft:snow[layers=2]")
        );
        assert_eq!(more_snow("minecraft:snow[layers=8]"), None);
        assert_eq!(more_snow("minecraft:snow_block"), None);
    }

    #[test]
    fn flames_light_only_what_can() {
        let fire = "minecraft:campfire[facing=north,lit=false,signal_fire=false,waterlogged=false]";
        assert_eq!(
            lit(fire).as_deref(),
            Some("minecraft:campfire[facing=north,lit=true,signal_fire=false,waterlogged=false]")
        );
        assert_eq!(
            lit("minecraft:candle[candles=1,lit=false,waterlogged=true]"),
            None
        );
        assert_eq!(lit("minecraft:candle_cake[lit=true]"), None);
        assert_eq!(lit("minecraft:redstone_lamp[lit=false]"), None);
    }

    #[test]
    fn arrows_leave_where_one_looks() {
        let mut dice = Dice(3);
        let speed = shoot([0.0, 0.0, 1.0], 1.0, [0.0; 3], &mut dice);
        assert!((speed[2] - 3.0).abs() < 0.06 && speed[0].abs() < 0.06);
        assert_eq!(facing([0.0, 0.0, 1.0]), [0.0, 0.0]);
        assert_eq!(facing([1.0, 0.0, 0.0]), [90.0, 0.0]);
        assert_eq!(facing([0.0, 2.0, 0.0])[1], 90.0);
    }

    #[test]
    fn arrows_turn_a_quarter_at_most() {
        assert!(close(
            homing([3.0, 0.0, 0.0], [5.0, 0.0, 0.0]),
            [1.0, 0.0, 0.0]
        ));
        assert!(close(
            homing([3.0, 0.0, 0.0], [0.0, 0.0, 4.0]),
            [0.0, 0.0, 1.0]
        ));
        let half = homing([1.0, 0.0, 0.0], [2.0, 2.0, 0.0]);
        assert!(close(half, [0.5_f64.sqrt(), 0.5_f64.sqrt(), 0.0]));
        assert!(close(
            homing([1.0, 0.0, 0.0], [-9.0, 0.1, 0.0]),
            [0.0, 1.0, 0.0]
        ));
    }

    #[test]
    fn costs_are_gathered() {
        let (mut owed, mut paid) = (0.0, 0);
        let mut changes = 0;
        for _ in 0..1000 {
            let (left, now) = owe(owed, TICK_COST, 64.0);
            owed = left;
            paid += now;
            changes += u32::from(now > 0);
        }
        assert!((owed + paid as f64 - 320.0).abs() < 0.01);
        assert!(changes <= 5);
    }
}
