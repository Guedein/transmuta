//! The matter tools, without the game: their charge, the pickaxe's modes and the areas
//! their powers reach, as ProjectE's `ToolHelper`, `WorldHelper` and tool classes do it.

/// The highest charge any matter tool has.
pub const MAX_CHARGE: u8 = 4;
/// The speed of a matter pickaxe or hammer on a matter block it may mine.
pub const MATTER_SPEED: f32 = 1_200_000.0;
/// The most blocks one vein gives (`Constants.MAX_VEIN_SIZE`).
pub const MAX_VEIN: usize = 250;

/// What a tool is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pick,
    Axe,
    Shovel,
    Sword,
    Hoe,
    Shears,
    Hammer,
    /// Axe, hoe, shears and sword in one, of red matter only.
    Katar,
    /// Hammer, pickaxe and shovel in one, of red matter only.
    MorningStar,
}

/// A matter tool: what it is, and whether it is of red matter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tool {
    pub kind: Kind,
    pub red: bool,
}

const BOTH: [Kind; 7] = [
    Kind::Pick,
    Kind::Axe,
    Kind::Shovel,
    Kind::Sword,
    Kind::Hoe,
    Kind::Shears,
    Kind::Hammer,
];

impl Tool {
    /// The seven dark matter tools, then the nine of red matter.
    pub fn all() -> impl Iterator<Item = Tool> {
        let dark = BOTH.into_iter().map(|kind| Tool { kind, red: false });
        let red = BOTH
            .into_iter()
            .chain([Kind::Katar, Kind::MorningStar])
            .map(|kind| Tool { kind, red: true });
        dark.chain(red)
    }

    /// The item's name in the `transmuta` namespace.
    pub fn name(self) -> &'static str {
        match (self.kind, self.red) {
            (Kind::Pick, false) => "dm_pick",
            (Kind::Axe, false) => "dm_axe",
            (Kind::Shovel, false) => "dm_shovel",
            (Kind::Sword, false) => "dm_sword",
            (Kind::Hoe, false) => "dm_hoe",
            (Kind::Shears, false) => "dm_shears",
            (Kind::Hammer, false) => "dm_hammer",
            (Kind::Pick, true) => "rm_pick",
            (Kind::Axe, true) => "rm_axe",
            (Kind::Shovel, true) => "rm_shovel",
            (Kind::Sword, true) => "rm_sword",
            (Kind::Hoe, true) => "rm_hoe",
            (Kind::Shears, true) => "rm_shears",
            (Kind::Hammer, true) => "rm_hammer",
            (Kind::Katar, _) => "rm_katar",
            (Kind::MorningStar, _) => "rm_morning_star",
        }
    }

    /// The tool for an item id such as `transmuta:dm_pick`.
    pub fn from_id(id: &str) -> Option<Tool> {
        let name = id.strip_prefix("transmuta:")?;
        Tool::all().find(|tool| tool.name() == name)
    }

    /// How many charge levels it has (`numCharges`).
    pub fn max_charge(self) -> u8 {
        match self.kind {
            Kind::Katar | Kind::MorningStar => 4,
            _ if self.red => 3,
            _ => 2,
        }
    }

    /// Its matter's mining speed (`EnumMatterType.efficiency`).
    fn speed(self) -> f32 {
        if self.red { 16.0 } else { 14.0 }
    }

    /// What each charge level adds to a speed (`EnumMatterType.chargeModifier`).
    fn charge_speed(self) -> f32 {
        if self.red { 14.0 } else { 12.0 }
    }

    /// What it always adds to a speed, on any block (`PEMorningStar.getDestroySpeed`).
    fn extra_speed(self) -> f32 {
        if self.kind == Kind::MorningStar {
            48.0
        } else {
            0.0
        }
    }

    /// Its speed on blocks no rule names.
    pub fn default_speed(self) -> f32 {
        1.0 + self.extra_speed()
    }

    /// Whether its charge adds to its attack damage (`applyChargeAttributes`).
    pub fn charge_hits(self) -> bool {
        matches!(
            self.kind,
            Kind::Sword | Kind::Hammer | Kind::Katar | Kind::MorningStar
        )
    }

    /// Whether it has the pickaxe's modes.
    pub fn digs_by_mode(self) -> bool {
        matches!(self.kind, Kind::Pick | Kind::MorningStar)
    }

    /// Whether the extra function key strikes all around.
    pub fn strikes_around(self) -> bool {
        matches!(self.kind, Kind::Sword | Kind::Katar)
    }

    /// Whether it can spare or strike peaceful mobs too (`KatarMode`).
    fn slays_by_mode(self) -> bool {
        self.red && self.strikes_around()
    }

    /// The mode after this one, for a tool that has modes.
    pub fn next_mode(self, mode: i32) -> Option<i32> {
        if self.digs_by_mode() {
            Some(PickMode::from_index(mode).next().index())
        } else {
            self.slays_by_mode().then(|| i32::from(mode == 0))
        }
    }

    /// The name of its mode, for a tool that has modes.
    pub fn mode_key(self, mode: i32) -> Option<String> {
        if self.digs_by_mode() {
            Some(PickMode::from_index(mode).lang_key())
        } else {
            self.slays_by_mode()
                .then(|| format!("mode.transmuta.katar.{}", if mode == 0 { 1 } else { 2 }))
        }
    }

    /// Whether its strike around also takes peaceful mobs, in this mode.
    pub fn slays_all(self, mode: i32) -> bool {
        self.slays_by_mode() && mode != 0
    }

    /// The block tag it mines and drops (its `DiggerItem` tag).
    fn mineable(self) -> &'static str {
        match self.kind {
            Kind::Pick => "#minecraft:mineable/pickaxe",
            Kind::Axe => "#minecraft:mineable/axe",
            Kind::Shovel => "#minecraft:mineable/shovel",
            Kind::Hoe => "#minecraft:mineable/hoe",
            Kind::Hammer => "#transmuta:mineable/hammer",
            Kind::Sword => "#transmuta:mineable/sword",
            Kind::Shears => "#transmuta:mineable/shears",
            Kind::Katar => "#transmuta:mineable/katar",
            Kind::MorningStar => "#transmuta:mineable/morning_star",
        }
    }
}

/// One rule of the `minecraft:tool` component.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub blocks: &'static str,
    pub speed: Option<f32>,
    pub correct_for_drops: Option<bool>,
}

fn rule(blocks: &'static str, speed: Option<f32>, drops: Option<bool>) -> Rule {
    Rule {
        blocks,
        speed,
        correct_for_drops: drops,
    }
}

/// The tool's rules at a charge: each speed it has gets the matter's charge speed more a level
/// (`ToolHelper.getDestroySpeed`), but the instant speed on matter blocks.
pub fn rules(tool: Tool, charge: u8) -> Vec<Rule> {
    let boost = tool.charge_speed() * f32::from(charge) + tool.extra_speed();
    let fast = |speed: f32| Some(speed + boost);
    let mines = rule(tool.mineable(), fast(tool.speed()), Some(true));
    let mut rules = Vec::new();
    if tool.kind != Kind::Shears {
        let wrong = if tool.red {
            "#transmuta:incorrect_for_red_matter_tool"
        } else {
            "#transmuta:incorrect_for_dark_matter_tool"
        };
        rules.push(rule(wrong, None, Some(false)));
    }
    if matches!(tool.kind, Kind::Pick | Kind::Hammer | Kind::MorningStar) {
        let matter = |blocks| rule(blocks, Some(MATTER_SPEED), Some(true));
        rules.push(matter("#transmuta:needs_dark_matter_tool"));
        if tool.red {
            rules.push(matter("#transmuta:needs_red_matter_tool"));
        }
    }
    rules.push(mines);
    match tool.kind {
        Kind::Sword | Kind::Katar => {
            rules.push(rule("#minecraft:sword_efficient", fast(1.5), None));
        }
        Kind::Shears => rules.extend([
            rule("#minecraft:leaves", fast(15.0), None),
            rule("#minecraft:wool", fast(5.0), None),
            rule("minecraft:vine", fast(2.0), None),
            rule("minecraft:glow_lichen", fast(2.0), None),
        ]),
        _ => {}
    }
    rules
}

/// The charge after a press of the charge key: one more, or one less when sneaking, if it
/// can move (`IItemCharge.changeCharge`).
pub fn next_charge(charge: u8, max: u8, down: bool) -> Option<u8> {
    if down {
        charge.checked_sub(1)
    } else {
        (charge < max).then_some(charge + 1)
    }
}

/// The bar under the tool: its width out of 13 and its colour, red when empty to green when
/// full (`IBarHelper`).
pub fn bar(charge: u8, max: u8) -> (i32, u32) {
    part_bar(f32::from(charge.min(max)) / f32::from(max))
}

/// The same bar for any part of the whole, from 0 to 1.
pub fn part_bar(part: f32) -> (i32, u32) {
    let width = (13.0 * part).round() as i32;
    (width, hsv_to_rgb(part / 3.0))
}

/// `Mth.hsvToRgb(hue, 1, 1)`.
fn hsv_to_rgb(hue: f32) -> u32 {
    let h = ((hue * 6.0) as i32).rem_euclid(6);
    let f = hue * 6.0 - (hue * 6.0).floor();
    let q = 1.0 - f;
    let (r, g, b) = match h {
        0 => (1.0, f, 0.0),
        1 => (q, 1.0, 0.0),
        2 => (0.0, 1.0, f),
        3 => (0.0, q, 1.0),
        4 => (f, 0.0, 1.0),
        _ => (1.0, 0.0, q),
    };
    let byte = |v: f32| (v * 255.0).clamp(0.0, 255.0) as u32;
    (byte(r) << 16) | (byte(g) << 8) | byte(b)
}

/// The dark matter pickaxe's modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PickMode {
    #[default]
    Standard,
    Tallshot,
    Wideshot,
    Longshot,
}

impl PickMode {
    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn from_index(index: i32) -> PickMode {
        match index.rem_euclid(4) {
            1 => PickMode::Tallshot,
            2 => PickMode::Wideshot,
            3 => PickMode::Longshot,
            _ => PickMode::Standard,
        }
    }

    pub fn next(self) -> PickMode {
        PickMode::from_index(self.index() + 1)
    }

    pub fn lang_key(self) -> String {
        format!("mode.transmuta.pick.{}", self.index() + 1)
    }
}

fn along(pos: [i32; 3], axis: usize, from: i32, to: i32) -> Vec<[i32; 3]> {
    (from..=to)
        .map(|d| {
            let mut at = pos;
            at[axis] += d;
            at
        })
        .collect()
}

/// The blocks a pickaxe mode breaks with the one at `pos`, `face` the face the player hit and
/// `facing_x` whether the player faces along x (`ToolHelper.getTargets`).
pub fn mode_targets(
    pos: [i32; 3],
    face: [i32; 3],
    facing_x: bool,
    mode: PickMode,
) -> Vec<[i32; 3]> {
    let face_axis = (0..3).find(|&a| face[a] != 0).unwrap_or(1);
    match mode {
        PickMode::Standard => vec![pos],
        PickMode::Tallshot => along(pos, 1, -1, 1),
        PickMode::Wideshot => {
            let axis = if face_axis == 1 {
                if facing_x { 0 } else { 2 }
            } else {
                face_axis
            };
            // Facing along x breaks a row along z, and the other way round.
            along(pos, if axis == 0 { 2 } else { 0 }, -1, 1)
        }
        PickMode::Longshot => {
            let into = -face[face_axis].signum();
            (0..=2)
                .map(|d| {
                    let mut at = pos;
                    at[face_axis] += into * d;
                    at
                })
                .collect()
        }
    }
}

/// The face of the block at `pos` a ray from `eye` along `look` enters first, as a normal.
pub fn entry_face(eye: [f64; 3], look: [f64; 3], pos: [i32; 3]) -> [i32; 3] {
    let mut best: Option<(f64, [i32; 3])> = None;
    for axis in 0..3 {
        if look[axis].abs() < 1e-9 {
            continue;
        }
        let (plane, normal) = if look[axis] > 0.0 {
            (f64::from(pos[axis]), -1)
        } else {
            (f64::from(pos[axis]) + 1.0, 1)
        };
        let t = (plane - eye[axis]) / look[axis];
        if t < 0.0 {
            continue;
        }
        let inside = (0..3).filter(|&o| o != axis).all(|o| {
            let at = eye[o] + look[o] * t;
            at >= f64::from(pos[o]) - 1e-6 && at <= f64::from(pos[o]) + 1.0 + 1e-6
        });
        if inside && best.is_none_or(|(bt, _)| t < bt) {
            let mut face = [0; 3];
            face[axis] = normal;
            best = Some((t, face));
        }
    }
    best.map(|(_, face)| face).unwrap_or_else(|| {
        let axis = (0..3)
            .max_by(|&a, &b| look[a].abs().total_cmp(&look[b].abs()))
            .unwrap_or(1);
        let mut face = [0; 3];
        face[axis] = if look[axis] > 0.0 { -1 } else { 1 };
        face
    })
}

/// An inclusive box of block positions.
pub type Area = ([i32; 3], [i32; 3]);

/// `WorldHelper.getBroadDeepBox`: `breadth` blocks around `pos` across the face hit, and
/// `depth` blocks into the block.
pub fn broad_deep_box(pos: [i32; 3], face: [i32; 3], breadth: i32, depth: i32) -> Area {
    let face_axis = (0..3).find(|&a| face[a] != 0).unwrap_or(1);
    let mut min = pos;
    let mut max = pos;
    for axis in 0..3 {
        if axis != face_axis {
            min[axis] -= breadth;
            max[axis] += breadth;
        }
    }
    let into = -face[face_axis].signum() * depth;
    if into < 0 {
        min[face_axis] += into;
    } else {
        max[face_axis] += into;
    }
    (min, max)
}

/// `WorldHelper.getFlatYBox`: `radius` blocks around `pos` on its own layer.
pub fn flat_box(pos: [i32; 3], radius: i32) -> Area {
    broad_deep_box(pos, [0, 1, 0], radius, 0)
}

/// The box `ToolHelper.clearTagAOE` searches around a player standing at `feet`: five blocks a
/// charge sideways and twice that up and down.
pub fn clear_box(feet: [f64; 3], charge: u8) -> Area {
    let side = 5 * i32::from(charge);
    let up = 2 * side;
    let base = feet.map(|v| v.floor() as i32);
    (
        [base[0] - side, base[1] - up, base[2] - side],
        [base[0] + side, base[1] + 1 + up, base[2] + side],
    )
}

/// Every position in an area, x fastest then z then y, as `BlockPos.betweenClosed`.
pub fn positions((min, max): Area) -> impl Iterator<Item = [i32; 3]> {
    (min[1]..=max[1]).flat_map(move |y| {
        (min[2]..=max[2]).flat_map(move |z| (min[0]..=max[0]).map(move |x| [x, y, z]))
    })
}

/// The 26 neighbours of a block a vein grows through (`WorldHelper.positionsAround(pos, 1)`).
pub fn around(pos: [i32; 3]) -> impl Iterator<Item = [i32; 3]> {
    positions((
        [pos[0] - 1, pos[1] - 1, pos[2] - 1],
        [pos[0] + 1, pos[1] + 1, pos[2] + 1],
    ))
    .filter(move |p| *p != pos)
}

/// What a hoe makes of a block, when the block above is free (`HoeItem.TILLABLES`).
pub fn tilled(block: &str) -> Option<&'static str> {
    match block {
        "minecraft:grass_block" | "minecraft:dirt_path" | "minecraft:dirt" => {
            Some("minecraft:farmland")
        }
        "minecraft:coarse_dirt" | "minecraft:rooted_dirt" => Some("minecraft:dirt"),
        _ => None,
    }
}

/// What a shovel makes of a block, when the block above is free (`ShovelItem.FLATTENABLES`).
pub fn flattened(block: &str) -> Option<&'static str> {
    match block {
        "minecraft:grass_block"
        | "minecraft:dirt"
        | "minecraft:podzol"
        | "minecraft:coarse_dirt"
        | "minecraft:mycelium"
        | "minecraft:rooted_dirt" => Some("minecraft:dirt_path"),
        _ => None,
    }
}

/// The stripped log for a log id, by vanilla's naming (`AxeItem.STRIPPABLES`).
pub fn stripped(block: &str) -> Option<String> {
    let (ns, name) = block.split_once(':')?;
    if name.starts_with("stripped_") {
        return None;
    }
    let strippable = ["_log", "_wood", "_stem", "_hyphae"]
        .iter()
        .any(|end| name.ends_with(end))
        || name == "bamboo_block";
    strippable.then(|| format!("{ns}:stripped_{name}"))
}

/// What an axe makes of a copper block, and whether it took wax off rather than scraped it.
/// Copper chests and golem statues hold data, so they are left to the game.
pub fn scraped(block: &str) -> Option<(String, bool)> {
    let holds = block.ends_with("copper_chest") || block.ends_with("copper_golem_statue");
    if holds {
        return None;
    }
    younger(block)
}

/// What a copper was before it was waxed, or else one age ago, and whether it was waxed since
/// (`AxeItem`'s wax-off and scrape tables, by vanilla's naming).
pub fn younger(id: &str) -> Option<(String, bool)> {
    let (ns, name) = id.split_once(':')?;
    if !(name.contains("copper") || name.ends_with("lightning_rod")) {
        return None;
    }
    if let Some(bare) = name.strip_prefix("waxed_") {
        return Some((format!("{ns}:{bare}"), true));
    }
    let before = if let Some(rest) = name.strip_prefix("oxidized_") {
        format!("weathered_{rest}")
    } else if let Some(rest) = name.strip_prefix("weathered_") {
        format!("exposed_{rest}")
    } else {
        match name.strip_prefix("exposed_")? {
            "copper" => "copper_block".to_string(),
            rest => rest.to_string(),
        }
    };
    Some((format!("{ns}:{before}"), false))
}

/// How far the shears reach around the player, sideways and up (`shearEntityAOE`).
pub fn shear_reach(charge: u8) -> [f64; 3] {
    let side = f64::from(1u32 << (2 + u32::from(charge)));
    [side, side / 2.0, side]
}

/// The mobs shears work on.
pub const SHEARABLE: [&str; 5] = [
    "minecraft:sheep",
    "minecraft:mooshroom",
    "minecraft:snow_golem",
    "minecraft:bogged",
    "minecraft:copper_golem",
];

/// A box grown on each side (`AABB.inflate`).
pub fn inflate([min, max]: [[f64; 3]; 2], by: [f64; 3]) -> [[f64; 3]; 2] {
    [
        std::array::from_fn(|a| min[a] - by[a]),
        std::array::from_fn(|a| max[a] + by[a]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_charge_goes_up_to_two_and_down_when_sneaking() {
        assert_eq!(next_charge(0, 2, false), Some(1));
        assert_eq!(next_charge(2, 2, false), None);
        assert_eq!(next_charge(2, 2, true), Some(1));
        assert_eq!(next_charge(0, 2, true), None);
    }

    #[test]
    fn the_charge_bar_goes_from_red_to_green() {
        assert_eq!(bar(0, 2), (0, 0xFF0000));
        assert_eq!(bar(1, 2), (7, 0xFFFF00));
        assert_eq!(bar(2, 2), (13, 0x00FF00));
    }

    #[test]
    fn each_charge_adds_twelve_to_the_speed() {
        let speed = |charge| {
            rules(
                Tool {
                    kind: Kind::Pick,
                    red: false,
                },
                charge,
            )
            .into_iter()
            .find(|r| r.blocks == "#minecraft:mineable/pickaxe")
            .and_then(|r| r.speed)
        };
        assert_eq!(speed(0), Some(14.0));
        assert_eq!(speed(2), Some(38.0));
    }

    #[test]
    fn the_pickaxe_modes_break_three_blocks() {
        let pos = [0, 64, 0];
        assert_eq!(
            mode_targets(pos, [0, 0, -1], false, PickMode::Tallshot),
            vec![[0, 63, 0], [0, 64, 0], [0, 65, 0]]
        );
        assert_eq!(
            mode_targets(pos, [0, 0, -1], false, PickMode::Wideshot),
            vec![[-1, 64, 0], [0, 64, 0], [1, 64, 0]]
        );
        assert_eq!(
            mode_targets(pos, [0, 1, 0], true, PickMode::Wideshot),
            vec![[0, 64, -1], [0, 64, 0], [0, 64, 1]]
        );
        assert_eq!(
            mode_targets(pos, [0, 0, -1], false, PickMode::Longshot),
            vec![[0, 64, 0], [0, 64, 1], [0, 64, 2]]
        );
        assert_eq!(PickMode::Longshot.next(), PickMode::Standard);
    }

    #[test]
    fn a_ray_enters_the_face_it_meets_first() {
        assert_eq!(
            entry_face([0.5, 65.6, -3.0], [0.0, -0.1, 1.0], [0, 64, 0]),
            [0, 0, -1]
        );
        assert_eq!(
            entry_face([0.5, 67.0, 0.2], [0.0, -1.0, 0.1], [0, 64, 0]),
            [0, 1, 0]
        );
    }

    #[test]
    fn the_hammer_digs_across_and_into_the_face() {
        let (min, max) = broad_deep_box([0, 64, 0], [0, 1, 0], 1, 2);
        assert_eq!((min, max), ([-1, 62, -1], [1, 64, 1]));
        assert_eq!(positions((min, max)).count(), 27);
        let (min, max) = broad_deep_box([0, 64, 0], [-1, 0, 0], 2, 4);
        assert_eq!((min, max), ([0, 62, -2], [4, 66, 2]));
        assert_eq!(around([0, 0, 0]).count(), 26);
    }

    #[test]
    fn logs_strip_and_dirt_tills() {
        assert_eq!(
            stripped("minecraft:oak_log").as_deref(),
            Some("minecraft:stripped_oak_log")
        );
        assert_eq!(stripped("minecraft:stripped_oak_log"), None);
        assert_eq!(tilled("minecraft:grass_block"), Some("minecraft:farmland"));
        assert_eq!(flattened("minecraft:podzol"), Some("minecraft:dirt_path"));
    }

    #[test]
    fn copper_goes_back_one_step() {
        let to = |id: &str| scraped(id);
        assert_eq!(
            to("minecraft:exposed_copper"),
            Some(("minecraft:copper_block".into(), false))
        );
        assert_eq!(
            to("minecraft:oxidized_cut_copper_stairs"),
            Some(("minecraft:weathered_cut_copper_stairs".into(), false))
        );
        assert_eq!(
            to("minecraft:waxed_copper_block"),
            Some(("minecraft:copper_block".into(), true))
        );
        assert_eq!(to("minecraft:copper_block"), None);
        assert_eq!(to("minecraft:waxed_exposed_copper_chest"), None);
    }

    #[test]
    fn the_shears_reach_doubles_with_the_charge() {
        assert_eq!(shear_reach(0), [4.0, 2.0, 4.0]);
        assert_eq!(shear_reach(2), [16.0, 8.0, 16.0]);
    }

    #[test]
    fn the_red_matter_tools_go_further() {
        let tool = |id: &str| Tool::from_id(id).unwrap();
        assert_eq!(Tool::all().count(), 16);
        for t in Tool::all() {
            assert_eq!(tool(&format!("transmuta:{}", t.name())), t);
        }
        assert_eq!(tool("transmuta:rm_axe").max_charge(), 3);
        assert_eq!(tool("transmuta:rm_katar").max_charge(), 4);
        let star = tool("transmuta:rm_morning_star");
        let last = rules(star, 4).pop().and_then(|r| r.speed);
        assert_eq!(last, Some(16.0 + 14.0 * 4.0 + 48.0));
        assert_eq!(star.default_speed(), 49.0);
    }

    #[test]
    fn the_red_sword_and_katar_switch_between_hostile_and_all() {
        for id in ["transmuta:rm_sword", "transmuta:rm_katar"] {
            let tool = Tool::from_id(id).unwrap();
            assert_eq!(tool.next_mode(0), Some(1));
            assert_eq!(tool.next_mode(1), Some(0));
            assert!(!tool.slays_all(0) && tool.slays_all(1));
        }
        let dark = Tool::from_id("transmuta:dm_sword").unwrap();
        assert_eq!(dark.next_mode(0), None);
        assert!(!dark.slays_all(1));
    }
}
