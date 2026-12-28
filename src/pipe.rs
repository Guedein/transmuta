//! Project Expansion's EMC pipes: they take EMC out of the blocks a wrench chose and hand it to
//! the others of their network. An upgrade in a side that takes makes it faster, and sets when it
//! works and who is served first.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::AtomicU64;

use super::*;
use crate::grid::{NAMES, PIPE, Role, Side, sides};

/// The upgrades, and what a side moves in a tick with each; the first is a side without any.
const RATES: [u64; 6] = [16, 1024, 65_536, 4_194_304, 268_435_456, flow::SAVED];
pub const UPGRADES: [&str; 5] = [
    "basic_pipe_upgrade",
    "improved_pipe_upgrade",
    "advanced_pipe_upgrade",
    "ultimate_pipe_upgrade",
    "infinity_pipe_upgrade",
];
/// The upgrades from which each setting can be changed.
const UNLOCKS: [usize; 2] = [1, 2];
/// What an upgrade remembers: when its side works, and who is served first.
const SETTINGS: [&str; 2] = ["transmuta_redstone", "transmuta_order"];
const REDSTONE: [&str; 4] = [
    "ignored",
    "off_when_powered",
    "on_when_powered",
    "always_off",
];
/// The first is what a side does unless it is set.
const ORDERS: [&str; 4] = ["round_robin", "random", "nearest", "furthest"];
/// How many ticks a network is remembered, at most.
const REMEMBERED: u32 = 20;

static ITEMS: OnceLock<[ItemKey; UPGRADES.len()]> = OnceLock::new();
/// Counts the changes of any pipe.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// A block a network gives to, and the side it goes in by.
type End = ([i32; 3], Direction);
struct Network {
    changes: u64,
    tick: u32,
    ends: Arc<Vec<End>>,
}
#[derive(Default)]
struct Memory {
    networks: HashMap<Place, Network>,
    /// Where each side starts its next round.
    rounds: HashMap<(Place, usize), usize>,
}
static MEMORY: LazyLock<Mutex<Memory>> = LazyLock::new(Default::default);

fn memory<T>(what: impl FnOnce(&mut Memory) -> T) -> T {
    what(&mut MEMORY.lock().unwrap_or_else(PoisonError::into_inner))
}

/// How a side of a pipe is set: its upgrade, by its place in `RATES`, and its settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Set {
    upgrade: usize,
    settings: [usize; 2],
}

impl Set {
    fn of(stack: Option<&ItemStack>) -> Self {
        let Some((stack, upgrade)) = stack.and_then(|stack| Some((stack, upgrade(stack)?))) else {
            return Self::default();
        };
        let settings =
            SETTINGS.map(|name| usize::try_from(custom_int(stack, name)).unwrap_or(0) % 4);
        Self { upgrade, settings }
    }

    /// What applies: a setting the upgrade does not unlock counts for nothing.
    fn applied(self, which: usize) -> usize {
        if self.unlocks(which) {
            self.settings[which]
        } else {
            0
        }
    }

    fn unlocks(self, which: usize) -> bool {
        self.upgrade >= UNLOCKS[which]
    }

    fn works(self, powered: bool) -> bool {
        match self.applied(0) {
            0 => true,
            1 => !powered,
            2 => powered,
            _ => false,
        }
    }

    /// As one number for its screen, and back.
    fn packed(self) -> i32 {
        (self.upgrade | self.settings[0] << 3 | self.settings[1] << 5) as i32
    }

    fn unpacked(number: i32) -> Self {
        let number = usize::try_from(number).unwrap_or(0);
        Self {
            upgrade: (number & 7).min(RATES.len() - 1),
            settings: [number >> 3 & 3, number >> 5 & 3],
        }
    }
}

/// The upgrade `stack` is, by its place in `RATES`.
fn upgrade(stack: &ItemStack) -> Option<usize> {
    let place = ITEMS.get()?.iter().position(|item| *item == stack.item())?;
    Some(place + 1)
}

/// The arm of the pipe at `pos` that was clicked, or the face of its middle.
pub fn arm(pos: [i32; 3], hit: &BlockHit) -> Direction {
    const LOW: f64 = 5.0 / 16.0 - 0.001;
    let at: [f64; 3] = std::array::from_fn(|axis| hit.point[axis] - f64::from(pos[axis]) - 0.5);
    let beyond = Direction::ALL.into_iter().find(|side| {
        let step = side.normal();
        let along: f64 = (0..3).map(|axis| at[axis] * f64::from(step[axis])).sum();
        along > 0.5 - LOW
    });
    beyond.unwrap_or_else(|| grid::face_of(hit))
}

/// How the side `side` of a pipe is joined to `other`, the block there. A wrench alone cuts a side
/// or makes it take, which it does as long as there is something to take from.
fn joined(states: &dyn BlockMetadata, now: Side, side: Direction, other: BlockState) -> Side {
    let face = side.opposite() as usize;
    match (now, grid::role(other.block())) {
        (Side::Cut, _) => Side::Cut,
        (_, None) => Side::None,
        (_, Some(Role::Pipe)) if sides(states, other)[face] == Side::Cut => Side::None,
        (_, Some(Role::Pipe)) => Side::Connected,
        (_, Some(Role::Storage(_))) if sides(states, other)[face] == Side::Off => Side::None,
        (Side::Extracting, _) => Side::Extracting,
        _ => Side::Connected,
    }
}

/// The wrench on a side: it takes or no longer does; sneaking, the side is cut or joined again.
pub fn turn(
    host: &mut dyn ServerHost,
    level: LevelRef,
    click: &BlockClick<'_>,
    state: BlockState,
    sneaks: bool,
) -> Option<bool> {
    let side = arm(click.pos, &click.hit);
    let states = host.block_states();
    let now = sides(&states, state)[side as usize];
    let other = level.block_state(&*host, flow::beside(click.pos, side))?;
    let pipe = grid::role(other.block()) == Some(Role::Pipe);
    let next = match now {
        Side::Cut => joined(&states, Side::None, side, other),
        _ if sneaks => Side::Cut,
        Side::Connected if !pipe => Side::Extracting,
        Side::Extracting => Side::Connected,
        _ => return Some(false),
    };
    let state = state
        .with(&states, NAMES[side as usize], next.name())
        .ok()?;
    Some(grid::set(host, level, click.pos, state))
}

/// The ends of the network of the pipe at `from`, the nearest first.
fn ends(host: &dyn Host, level: LevelRef, from: [i32; 3]) -> Vec<End> {
    let states = host.block_states();
    let mut found = Vec::new();
    let mut seen = HashSet::from([from]);
    let mut queue = VecDeque::from([from]);
    while let Some(pos) = queue.pop_front() {
        let Some((state, Role::Pipe)) = grid::role_at(host, level, pos) else {
            continue;
        };
        for side in Direction::ALL {
            let joined = sides(&states, state)[side as usize];
            let next = flow::beside(pos, side);
            if !matches!(joined, Side::Connected | Side::Extracting) || !level.is_loaded(host, next)
            {
                continue;
            }
            match grid::role_at(host, level, next) {
                Some((_, Role::Pipe)) => {
                    if seen.insert(next) {
                        queue.push_back(next);
                    }
                }
                // A block counts once.
                Some(_) if joined == Side::Connected => {
                    let end = (next, side.opposite());
                    if !found.iter().any(|known: &End| known.0 == next) {
                        found.push(end);
                    }
                }
                _ => {}
            }
        }
    }
    found
}

fn known_ends(host: &dyn Host, level: LevelRef, place: Place) -> Arc<Vec<End>> {
    let changes = CHANGES.load(Ordering::Relaxed);
    let tick = SERVER_TICKS.load(Ordering::Relaxed);
    let known = memory(|memory| {
        let network = memory.networks.get(&place)?;
        let fresh = network.changes == changes && tick.wrapping_sub(network.tick) < REMEMBERED;
        fresh.then(|| network.ends.clone())
    });
    known.unwrap_or_else(|| {
        let ends = Arc::new(ends(host, level, place.1));
        memory(|memory| {
            // Those of pipes long gone.
            if memory.networks.len() >= 4096 {
                memory.networks.clear();
                memory.rounds.clear();
            }
            let network = Network {
                changes,
                tick,
                ends: ends.clone(),
            };
            memory.networks.insert(place, network);
        });
        ends
    })
}

/// Hands `emc` to `count` ends, of which `send` gives one some and says how much it took: how much
/// went. Unless in turn, each takes all it can, one after the other.
fn share(
    emc: u64,
    count: usize,
    turn: Option<usize>,
    mut send: impl FnMut(usize, u64) -> u64,
) -> u64 {
    let mut left = emc;
    let start = turn.unwrap_or(0);
    // An even part each, then what some could not take to whoever still has room.
    let even = (emc / (count as u64).max(1)).max(1);
    for part in turn.map(|_| even).into_iter().chain([u64::MAX]) {
        for n in 0..count {
            if left == 0 {
                return emc;
            }
            left -= send((start + n) % count, part.min(left));
        }
    }
    emc - left
}

struct Pipe;

impl Pipe {
    /// One side takes from the block beside it and gives to the network.
    fn draw(host: &mut dyn ServerHost, level: LevelRef, place: Place, side: Direction, set: Set) {
        let source = flow::beside(place.1, side);
        let Some((entity, held)) = grid::holds(&*host, level, source, side.opposite()) else {
            return;
        };
        let ticks = u64::from(watch::bonus(place)) + 1;
        let most = held.min(RATES[set.upgrade].saturating_mul(ticks));
        if most == 0 {
            return;
        }
        let ends = known_ends(&*host, level, place);
        let mut ends: Vec<End> = ends.iter().filter(|end| end.0 != source).copied().collect();
        if ends.is_empty() {
            return;
        }
        let mut turn = None;
        match ORDERS[set.applied(1)] {
            "round_robin" => {
                let round = memory(|memory| {
                    let round = memory.rounds.entry((place, side as usize)).or_default();
                    *round = round.wrapping_add(1);
                    *round
                });
                turn = Some(round % ends.len());
            }
            "random" => {
                let _ = level.with_random(host, |random| {
                    for n in (1..ends.len()).rev() {
                        let other = (random.next_float() * (n + 1) as f32) as usize;
                        ends.swap(n, other.min(n));
                    }
                });
            }
            "furthest" => ends.reverse(),
            _ => {}
        }
        let sent = share(most, ends.len(), turn, |n, emc| {
            grid::send(host, level, place, ends[n], emc)
        });
        if sent > 0 {
            grid::write(host, level, source, entity, held - sent);
        }
    }
}

#[mod_api::horizon_part]
impl BlockPart for Pipe {
    fn state_for_placement(
        &self,
        level: &dyn LevelHost,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let states = level.block_states();
        let pos = event.context.pos;
        let pos = [pos.x, pos.y, pos.z];
        let mut state = event.state;
        for side in Direction::ALL {
            let other = level.block_state(flow::beside(pos, side));
            let joined = other.map_or(Side::None, |other| joined(&states, Side::None, side, other));
            state = state
                .with(&states, NAMES[side as usize], joined.name())
                .ok()?;
        }
        Some(Some(state))
    }

    fn update_shape(
        &self,
        level: &mut dyn LevelTicksHost,
        event: &mut UpdateShapeEvent,
    ) -> Option<BlockState> {
        let states = level.block_states();
        let side = event.direction;
        let now = sides(&states, event.state)[side as usize];
        let next = joined(&states, now, side, event.neighbour);
        if next == now {
            return None;
        }
        event
            .state
            .with(&states, NAMES[side as usize], next.name())
            .ok()
    }

    fn on_block_state_change(&self, _level: LevelSide, _event: &mut OnBlockStateChangeEvent) {
        CHANGES.fetch_add(1, Ordering::Relaxed);
    }

    /// Only a side that takes has a screen.
    fn use_without_item(
        &self,
        host: &mut dyn ServerHost,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let side = arm(event.click.pos, &event.click.hit);
        if sides(&host.block_states(), event.state)[side as usize] != Side::Extracting {
            return Some(InteractionResult::Pass);
        }
        grid::clicked(event.click.player, side);
        None
    }

    fn is_pathfindable(&self, _host: &dyn Host, event: &mut IsPathfindableEvent) {
        event.pathfindable = false;
    }
}

const BUTTONS: [[f32; 4]; 2] = [[8.0, 30.0, 160.0, 16.0], [8.0, 50.0, 160.0, 16.0]];

#[mod_api::horizon_part]
impl BlockEntityPart for Pipe {
    fn block_entity_ticks(&self, _host: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// Its screen follows its upgrades.
    fn block_entity_tick(&self, _host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let entity = &mut event.entity;
        let sets = entity
            .items
            .iter()
            .map(|stack| Set::of(stack.as_ref()).packed());
        let data: Vec<i32> = sets.collect();
        *event.reply = if data == entity.data {
            BlockEntityTickReply::Unchanged
        } else {
            entity.data = data;
            BlockEntityTickReply::Changed
        };
    }

    fn block_entity_tick_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut BlockEntityTickPostEvent<'_>,
    ) {
        let sides = sides(&host.block_states(), event.state);
        if !sides.contains(&Side::Extracting) {
            return;
        }
        let Some((level, place)) = ticked(&*host, event.entity) else {
            return;
        };
        flow::starts(place);
        let powered = level.has_neighbor_signal(&*host, place.1);
        for side in Direction::ALL {
            if sides[side as usize] != Side::Extracting {
                continue;
            }
            let upgrade = event.entity.item_slot(&*host, side as u32).ok().flatten();
            let set = Set::of(upgrade.as_ref());
            if set.works(powered) {
                Self::draw(host, level, place, side, set);
            }
        }
    }

    /// The two buttons of each side: the next setting, kept on its upgrade.
    fn menu_button(&self, _host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let Ok(id) = usize::try_from(event.context.id) else {
            return;
        };
        let (side, which) = (id / 2, id % 2);
        let Some(Some(stack)) = event.entity.items.get_mut(side) else {
            return;
        };
        let set = Set::of(Some(stack));
        if !set.unlocks(which) {
            return;
        }
        let mut data = rings::custom_data(stack);
        let next = (set.settings[which] + 1) % 4;
        data.remove(&SETTINGS[which].into());
        if next > 0 {
            data.insert(SETTINGS[which].into(), Tag::Int(next as i32));
        }
        if let Some(changed) = rings::with_data(stack, data) {
            *stack = changed;
        }
    }

    /// Of its six slots the screen shows the one of the side that was clicked.
    fn screen(&self, host: &dyn Host, _event: &mut ScreenEvent<'_>) -> Option<Screen> {
        let shown = grid::shown(host).map(|side| side as usize);
        let slots = (0..NAMES.len()).map(|side| (Some(side) == shown).then_some([152.0, 8.0]));
        Some(Screen {
            width: 176.0,
            height: 166.0,
            slots: slots.collect(),
            inventory_y: 84.0,
            inventory_x: 8.0,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, host: &dyn ClientHost, event: &mut ScreenClickEvent<'_>) -> Option<i32> {
        let side = grid::seen()? as usize;
        let which = BUTTONS
            .iter()
            .position(|button| inside(event.at, *button))?;
        table::click_sound(host);
        i32::try_from(side * 2 + which).ok()
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        const DARK: u32 = 0xFF40_4040;
        let Some(side) = grid::seen().map(|side| side as usize) else {
            return;
        };
        let set = Set::unpacked(event.data.get(side).copied().unwrap_or(0));
        let [left, top] = event.origin;
        let draw = &mut *event.draw;
        let words = |key: &str| {
            let key = format!("{NS}.horizon.{key}");
            host.translate(&key).unwrap_or_default()
        };
        let title = host
            .translate(&format!("block.{NS}.{PIPE}"))
            .unwrap_or_default();
        let title = format!("{title} ({})", words(&format!("side.{}", NAMES[side])));
        draw.text(&title, [left + 8.0, top + 6.0], DARK, false);
        let rate = match RATES[set.upgrade] {
            flow::SAVED => "INFINITY".to_string(),
            rate => table::emc_words(host, rate),
        };
        let rate = words("pipe.rate").replace("%1$s", &rate);
        draw.text(&rate, [left + 8.0, top + 18.0], DARK, false);
        for (which, [x, y, w, h]) in BUTTONS.into_iter().enumerate() {
            let (key, all) = [("redstone", REDSTONE), ("order", ORDERS)][which];
            let unlocked = set.unlocks(which);
            let text = if unlocked {
                let now = words(&format!("pipe.{key}.{}", all[set.settings[which]]));
                words(&format!("pipe.{key}")).replace("%1$s", &now)
            } else {
                words(&format!("pipe.{key}.locked"))
            };
            let [x, y] = [left + x, top + y];
            let (light, color) = if unlocked {
                (0xFF6C_6C78, 0xFFFF_FFFF)
            } else {
                (0xFF3A_3A40, 0xFFA0_A0A0)
            };
            draw.fill([x, y, w, h], 0xFF1C_1C22);
            draw.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], light);
            draw.fill([x + 2.0, y + 2.0, w - 3.0, h - 3.0], 0xFF4A_4A54);
            draw.text(&text, [x + 6.0, y + 4.0], color, true);
        }
    }
}

struct PipeMenu;

#[mod_api::horizon_part]
impl MenuPart for PipeMenu {
    fn menu_slot_rules(&self, _host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main && event.slot < NAMES.len() {
            event.max_stack = 1;
            if upgrade(event.stack).is_none() {
                event.may_place = false;
            }
        }
    }
}

/// What the tooltip says of a pipe, an upgrade or the wrench.
pub fn tooltip(id: &str, stack: &ItemStack, lines: &mut Vec<(Text, u32)>) {
    let mut say = |key: &str, value: Option<Text>| {
        let words = value.map(|value| plain("green", value));
        let line = Text::translate(
            format!("tooltip.{NS}.{key}"),
            words.into_iter().collect::<Vec<_>>(),
        );
        lines.push((plain("gray", line), u32::MAX));
    };
    let name = id.strip_prefix(NS).and_then(|rest| rest.strip_prefix(':'));
    if name == Some(PIPE) {
        say("pipe", None);
        say("pipe.settings", None);
    } else if name == Some("wrench") {
        say("wrench", None);
    }
    let set = Set::of(Some(stack));
    if set.upgrade == 0 {
        return;
    }
    let rate = match RATES[set.upgrade] {
        flow::SAVED => Text::literal("INFINITY"),
        rate => emc_text(rate),
    };
    say("upgrade.rate", Some(rate));
    let both = set.unlocks(1);
    say(
        if both {
            "upgrade.both"
        } else {
            "upgrade.redstone"
        },
        None,
    );
    if set.settings != [0; 2] {
        say("upgrade.set", None);
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let _ = ITEMS.set(UPGRADES.map(|name| registrar.item_key(&format!("{NS}:{name}"))));
    let id = format!("{NS}:{PIPE}");
    let block = registrar.block_key(&id);
    registrar.menu_part(&id, PipeMenu);
    // Its slots are for the players alone.
    registrar.block_container(
        &block,
        ModContainer {
            slots: NAMES.len(),
            faces: std::array::from_fn(|_| Vec::new()),
            inputs: Vec::new(),
            outputs: Vec::new(),
            menu: Some(id),
        },
    );
    let kind = registrar.block_entity_type(PIPE).blocks(&[PIPE]).build();
    if let Err(error) = registrar.block_entity_part(&kind, Pipe) {
        log_later(
            ConsoleLevel::Warn,
            format!("{PIPE} part refused: {error:?}"),
        );
    }
}

pub fn forget_all() {
    memory(|memory| *memory = Memory::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hand_out(emc: u64, rooms: &[u64], turn: Option<usize>) -> (u64, Vec<u64>) {
        let mut got = vec![0; rooms.len()];
        let sent = share(emc, rooms.len(), turn, |n, part| {
            let part = part.min(rooms[n] - got[n]);
            got[n] += part;
            part
        });
        (sent, got)
    }

    #[test]
    fn a_side_shares_what_it_takes() {
        // One after the other, all each can.
        assert_eq!(hand_out(10, &[4, 100, 5], None), (10, vec![4, 6, 0]));
        assert_eq!(hand_out(10, &[4, 3], None), (7, vec![4, 3]));
        // In turn: the same to each, then the rest to who has room.
        assert_eq!(hand_out(12, &[2, 100, 100], Some(1)), (12, vec![2, 6, 4]));
        // Too little for all: the start goes round.
        assert_eq!(hand_out(2, &[9, 9, 9], Some(2)), (2, vec![1, 0, 1]));
        assert_eq!(hand_out(5, &[0, 0], Some(1)), (0, vec![0, 0]));
    }

    #[test]
    fn the_arm_under_the_cross_is_the_one_clicked() {
        let hit = |point, face| BlockHit::new(point, face, false);
        // The top of the arm that goes east, of a pipe west of the middle of the world.
        let east = hit([-9.1, 64.62, 5.5], [0, 1, 0]);
        assert_eq!(arm([-10, 64, 5], &east), Direction::East);
        let below = hit([-9.5, 64.1, 5.4], [0, 0, -1]);
        assert_eq!(arm([-10, 64, 5], &below), Direction::Down);
        // The middle has no arm there: its face counts.
        let north = hit([-9.5, 64.5, 5.0 + 5.0 / 16.0], [0, 0, -1]);
        assert_eq!(arm([-10, 64, 5], &north), Direction::North);
    }

    #[test]
    fn an_upgrade_unlocks_the_settings() {
        for upgrade in 0..RATES.len() {
            for number in 0..16 {
                let set = Set {
                    upgrade,
                    settings: [number % 4, number / 4],
                };
                assert_eq!(Set::unpacked(set.packed()), set);
                let redstone = if upgrade == 0 { 0 } else { number % 4 };
                assert_eq!(set.applied(0), redstone);
                assert_eq!(set.applied(1), if upgrade < 2 { 0 } else { number / 4 });
                let works = [[true, true], [true, false], [false, true], [false, false]];
                assert_eq!([set.works(false), set.works(true)], works[redstone]);
            }
        }
    }
}
