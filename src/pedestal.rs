//! The Dark Matter Pedestal (`Pedestal`, `DMPedestalBlockEntity`): it shows one item, and once
//! switched on it does what that item does for everything within four blocks (`IPedestalItem`).

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::nature::Cells;
use super::{ConsoleLevel, NS, log_later, plain, powers, pull, repair, rings, stones, watch};

pub const NAME: &str = "dm_pedestal";
/// How far it works, in blocks from its own (`DMPedestalBlockEntity.RANGE`).
const RANGE: f64 = 4.0;
/// Ticks between two rounds of flames while it works.
const FLAMES: u32 = 11;
/// ProjectE's own sounds can't be shipped.
const ON: &str = "minecraft:block.beacon.activate";
const OFF: &str = "minecraft:block.beacon.deactivate";
/// The player its arrows belong to (`PECore.FAKEPLAYER_GAMEPROFILE`).
const ARCHER: (u128, &str) = (0x590e_39c7_9fb6_471b_a4c2_c0e5_39b2_423d, "[Transmuta]");

/// What it keeps, in its saved data.
const ACTIVE: &str = "active";
const REST: &str = "activity_cooldown";
const POWERED: &str = "powered";
/// The item as players see it: their copy of the block has no slots.
const SHOWN: &str = "shown";
const SIGNAL: &str = "signal";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Power {
    Rain,
    Fair,
    Mend,
    Arrows,
    Gather,
    Feed,
    Heal,
    Live,
    Learn,
    Grow,
    Burn,
    Freeze,
    Strike,
    Hurry,
}

/// The items that work on it, with the ticks they rest between two times (`ServerConfig`'s
/// pedestal cooldowns), if they do, and the lines their tooltip has.
const POWERS: [(&str, Power, Option<u32>, usize); 15] = [
    ("evertide_amulet", Power::Rain, Some(20), 2),
    ("volcanite_amulet", Power::Fair, Some(20), 2),
    ("repair_talisman", Power::Mend, Some(20), 2),
    ("archangel_smite", Power::Arrows, Some(40), 2),
    ("black_hole_band", Power::Gather, None, 2),
    ("void_ring", Power::Gather, None, 2),
    ("body_stone", Power::Feed, Some(10), 2),
    ("soul_stone", Power::Heal, Some(10), 2),
    ("life_stone", Power::Live, Some(5), 2),
    ("mind_stone", Power::Learn, None, 1),
    ("harvest_goddess_band", Power::Grow, Some(10), 3),
    ("ignition_ring", Power::Burn, Some(40), 2),
    ("zero_ring", Power::Freeze, Some(40), 3),
    ("swiftwolf_rending_gale", Power::Strike, Some(70), 2),
    ("watch_of_flowing_time", Power::Hurry, None, 2),
];

/// The bonus ticks the watch gives around it, and what is left of the creatures' speed
/// (`timePedBonus`, `timePedMobSlowness`).
const BONUS: u32 = 18;
const SLOWED: f64 = 0.1;

static KINDS: OnceLock<[ItemKey; 15]> = OnceLock::new();
static BLOCK: OnceLock<BlockKey> = OnceLock::new();

struct Looks {
    witch: ParticleKey,
    smoke: ParticleKey,
    flame: ParticleKey,
    portal: ParticleKey,
}
static LOOKS: OnceLock<Looks> = OnceLock::new();

/// What a player asked of a pedestal, answered at the end of its next tick: in the click itself
/// the game still holds the player's own items.
struct Order {
    level: LevelRef,
    pos: [i32; 3],
    what: What,
}
#[derive(Clone, Copy)]
enum What {
    Drop,
    /// A right click, with a bare hand or not.
    Use {
        player: u128,
        hand: Hand,
        bare: bool,
    },
}
static ORDERS: Mutex<Vec<Order>> = Mutex::new(Vec::new());
/// The pedestals whose redstone may have changed.
static STIRRED: Mutex<BTreeSet<[i32; 3]>> = Mutex::new(BTreeSet::new());

/// What the tick of a pedestal leaves to its end, where its level is known.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct After {
    /// The players must be told what it shows.
    tell: bool,
    /// It has just switched itself off.
    stopped: bool,
    active: bool,
    work: Option<Power>,
}
static AFTER: Mutex<Option<([i32; 3], After)>> = Mutex::new(None);

fn power(item: ItemKey) -> Option<(Power, Option<u32>)> {
    let n = KINDS.get()?.iter().position(|key| *key == item)?;
    Some((POWERS[n].1, POWERS[n].2))
}

/// The comparator's signal (`Pedestal.getAnalogOutputSignal`).
fn signal(held: bool, works: bool, active: bool) -> i32 {
    match (held, works, active) {
        (false, ..) => 0,
        (true, false, _) => 5,
        (true, true, false) => 10,
        (true, true, true) => 15,
    }
}

/// One tick of the rest between two times: the rest then left, and whether it works now.
fn rested(rest: i32, every: u32) -> (i32, bool) {
    if rest <= 0 {
        (every as i32, true)
    } else {
        (rest - 1, false)
    }
}

/// Seconds, as Java writes a float: `2.0`, `0.25`.
fn seconds(ticks: u32) -> String {
    format!("{:?}", f64::from(ticks) / 20.0)
}

fn number(data: &Compound, name: &str) -> i32 {
    match data.get(&name.into()) {
        Some(Tag::Byte(value)) => i32::from(*value),
        Some(Tag::Int(value)) => *value,
        _ => 0,
    }
}

/// What the item on it does, for its tooltip.
/// `powers`: whether the items say what they do on it.
pub fn tooltip(id: &str, lines: &mut Vec<(Text, u32)>, powers: bool) {
    let Some(name) = id.strip_prefix(NS).and_then(|rest| rest.strip_prefix(':')) else {
        return;
    };
    if name == NAME {
        let key = |name: &str| Text::new(text::TextContent::Keybind(name.to_string()));
        let (take, hit) = (key("key.use"), key("key.attack"));
        for (n, words) in [(1, vec![take.clone(), hit]), (2, vec![take])] {
            let line = Text::translate(format!("pedestal.{NS}.tooltip.{n}"), words);
            lines.push((line, u32::MAX));
        }
        return;
    }
    let found = POWERS.iter().find(|(item, ..)| powers && *item == name);
    let Some((_, _, every, count)) = found else {
        return;
    };
    let title = Text::translate(format!("pedestal.{NS}.on_pedestal"), vec![]);
    lines.push((plain("dark_purple", title), u32::MAX));
    // The Void Ring's words are the band's.
    let name = if name == "void_ring" {
        "black_hole_band"
    } else {
        name
    };
    for n in 1..=*count {
        let mut words = Vec::new();
        if name == "watch_of_flowing_time" {
            words.push(Text::literal(match n {
                1 => BONUS.to_string(),
                _ => format!("{SLOWED:.3}"),
            }));
        } else if let Some(every) = every.filter(|_| n == *count) {
            let time = vec![Text::literal(seconds(every))];
            words.push(Text::translate(format!("misc.{NS}.seconds"), time));
        }
        let line = Text::translate(format!("pedestal.{NS}.{name}.{n}"), words);
        lines.push((plain("blue", line), u32::MAX));
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let block = registrar.block_key(&format!("{NS}:{NAME}"));
    registrar.block_container(
        &block,
        ModContainer {
            slots: 1,
            faces: std::array::from_fn(|_| vec![0]),
            inputs: vec![0],
            outputs: vec![0],
            menu: None,
        },
    );
    let kind = registrar.block_entity_type(NAME).blocks(&[NAME]).build();
    if let Err(error) = registrar.block_entity_part(&kind, Pedestal) {
        log_later(ConsoleLevel::Warn, format!("{NAME} refused: {error:?}"));
    }
    let _ = BLOCK.set(block);
    know(|name| registrar.item_key(&format!("{NS}:{name}")));
    let mut look = |name: &str| registrar.particle_key(&format!("minecraft:{name}"));
    let _ = LOOKS.set(Looks {
        witch: look("witch"),
        smoke: look("smoke"),
        flame: look("flame"),
        portal: look("portal"),
    });
}

/// Learns the keys of the items that work on it.
pub fn know(mut key: impl FnMut(&str) -> ItemKey) {
    let _ = KINDS.set(POWERS.map(|(name, ..)| key(name)));
}

pub fn forget_all() {
    if let Ok(mut orders) = ORDERS.lock() {
        orders.clear();
    }
    if let Ok(mut stirred) = STIRRED.lock() {
        stirred.clear();
    }
    if let Ok(mut after) = AFTER.lock() {
        *after = None;
    }
}

fn is_pedestal(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    let state = level.block_state(host, pos);
    state.is_some_and(|state| BLOCK.get() == Some(&state.block()))
}

fn order(level: LevelRef, pos: [i32; 3], what: What) {
    if let Ok(mut orders) = ORDERS.lock() {
        // Those of a pedestal that ticks no more would stay for ever.
        if orders.len() >= 64 {
            orders.remove(0);
        }
        orders.push(Order { level, pos, what });
    }
}

/// A player strikes a block: a pedestal lets go of its item (`Pedestal.attack`). In creative the
/// block breaks at once instead, and answers for itself.
pub fn struck(host: &dyn Host, player: PlayerRef, pos: [i32; 3]) {
    if player.is_creative(host) == Some(true) {
        return;
    }
    if let Some(level) = player.level(host).filter(|at| is_pedestal(host, *at, pos)) {
        order(level, pos, What::Drop);
    }
}

/// A click on a pedestal or a link, as the player's own game sees it before the server answers: it
/// takes it, and the block in hand is not placed.
pub fn foreseen(host: &dyn ClientHost, event: &UseItemOnBlockEvent<'_>) -> bool {
    event.phase == UsePhase::Block
        && host
            .local_player()
            .and_then(|player| player.level(host))
            .is_some_and(|level| {
                is_pedestal(host, level, event.click.pos)
                    || super::link::is_link(host, level, event.click.pos)
            })
}

/// The item leaves the pedestal; false when there was none.
fn drop_item(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    let Some(entity) = host.block_entity(level, pos) else {
        return false;
    };
    let Ok(Some(stack)) = entity.item_slot(&*host, 0) else {
        return false;
    };
    let taken = host.transaction(|host, tx| match entity.set_item_slot(host, tx, 0, None) {
        Ok(true) => Ok(()),
        other => Err(format!("{other:?}")),
    });
    if let Err(why) = taken {
        log_later(
            ConsoleLevel::Warn,
            format!("the pedestal kept its item: {why}"),
        );
        return false;
    }
    let _ = entity.set_changed(host);
    let [x, y, z] = pos.map(f64::from);
    let _ = level.spawn_item(host, x, y + 0.8, z, stack, 0);
    true
}

/// One of what the player holds goes on the empty pedestal.
fn put_on(
    host: &mut dyn ServerHost,
    entity: BlockEntityRef,
    player: PlayerRef,
    hand: Hand,
) -> Option<()> {
    let slot = powers::hand_slot(&*host, player, hand)?;
    let held = powers::in_slot(&*host, player, slot)?;
    let mut one = held.clone();
    one.set_count(1).ok()?;
    let rest = held.shrink(1);
    let done = host.transaction(|host, tx| {
        if entity.set_item_slot(host, tx, 0, Some(one)) != Ok(true) {
            return Err("the pedestal took nothing".to_string());
        }
        match player.set_inventory_slot(host, slot, rest) {
            Ok(()) => Ok(()),
            other => Err(format!("the hand kept its item: {other:?}")),
        }
    });
    match done {
        Ok(()) => {
            let _ = entity.set_changed(host);
        }
        Err(why) => log_later(ConsoleLevel::Warn, why),
    }
    Some(())
}

/// The sound and the puff of a pedestal that starts or stops (`setActive`).
fn show_switch(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], on: bool) {
    let middle = pos.map(|v| f64::from(v) + 0.5);
    let sound = if on { ON } else { OFF };
    let _ = level.play_sound(host, sound, middle, SoundSource::Blocks, 1.0, 1.0);
    let Some(looks) = LOOKS.get() else {
        return;
    };
    let count = 10 + powers::dice(host, level).below(35) as i32;
    let look = ParticleOptions::simple(if on { looks.witch } else { looks.smoke });
    let top = [middle[0], middle[1] + 0.5, middle[2]];
    level.send_particles(host, &look, None, top, [0.13; 3], 0.0, count);
}

/// Switches it on or off if what it holds works on it.
fn toggle(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], entity: BlockEntityRef) {
    let works =
        matches!(entity.item_slot(&*host, 0), Ok(Some(stack)) if power(stack.item()).is_some());
    if !works {
        return;
    }
    let on = entity
        .data(&*host)
        .is_some_and(|data| number(&data, ACTIVE) == 0);
    let data: Compound = [(ACTIVE.into(), Tag::Byte(i8::from(on)))].into();
    match entity.merge_data_quiet(host, data) {
        Ok(_) => show_switch(host, level, pos, on),
        Err(error) => log_later(
            ConsoleLevel::Warn,
            format!("the pedestal did not switch: {error:?}"),
        ),
    }
}

struct Pedestal;

#[mod_api::horizon_part]
impl BlockPart for Pedestal {
    fn use_item_on(
        &self,
        host: &mut dyn ServerHost,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let click = event.click;
        let level = host.player(click.player)?.level(&*host)?;
        let what = What::Use {
            player: click.player,
            hand: click.hand,
            bare: click.stack.is_none(),
        };
        order(level, click.pos, what);
        Some(InteractionResult::Success)
    }

    /// In creative, what it holds falls and the pedestal stays.
    fn on_destroyed_by_player(
        &self,
        host: &mut dyn ServerHost,
        event: &mut OnDestroyedByPlayerEvent<'_>,
    ) -> Option<bool> {
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        (player.is_creative(&*host) == Some(true) && drop_item(host, level, event.pos))
            .then_some(false)
    }

    fn neighbor_changed(&self, _level: &mut dyn LevelTicksHost, event: &mut NeighborChangedEvent) {
        if let Ok(mut stirred) = STIRRED.lock() {
            stirred.insert([event.pos.x, event.pos.y, event.pos.z]);
        }
    }

    fn has_analog_output(&self, _level: &dyn LevelHost, event: &mut HasAnalogOutputEvent) {
        event.output = true;
    }

    fn analog_output(&self, level: &dyn LevelHost, event: &mut AnalogOutputEvent) {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        event.output = level
            .block_entity_data_at(pos)
            .map_or(0, |data| number(&data, SIGNAL));
    }

    fn is_pathfindable(&self, _host: &dyn Host, event: &mut IsPathfindableEvent) {
        event.pathfindable = false;
    }
}

/// What a tick changes in the pedestal itself: its rest, its signal and what it shows. True when
/// something did.
fn count(host: &dyn Host, fields: &mut ModBlockEntityView<'_>) -> (After, bool) {
    let held = fields.items.first().cloned().flatten();
    // An empty one says so, or the players would keep the picture of what it held.
    let shown = held
        .as_ref()
        .and_then(|stack| stack.to_saved_nbt(host))
        .unwrap_or_default();
    let works = held.as_ref().and_then(|stack| power(stack.item()));
    let was = number(&fields.nbt, ACTIVE) != 0;
    let active = was && works.is_some();
    let rest = number(&fields.nbt, REST);
    let (mut left, mut work) = (rest, None);
    if active && let Some((power, every)) = works {
        let (then, now) = every.map_or((rest, true), |every| rested(rest, every));
        left = then;
        work = now.then_some(power);
    }
    let out = signal(held.is_some(), works.is_some(), active);
    let same = matches!(fields.nbt.get(&SHOWN.into()), Some(Tag::Compound(old)) if *old == shown);
    let after = After {
        tell: !same,
        stopped: was && !active,
        active,
        work,
    };
    let changed = !same || after.stopped || left != rest || out != number(&fields.nbt, SIGNAL);
    if changed {
        let nbt = &mut fields.nbt;
        nbt.insert(SHOWN.into(), Tag::Compound(shown));
        nbt.insert(ACTIVE.into(), Tag::Byte(i8::from(active)));
        nbt.insert(REST.into(), Tag::Int(left));
        nbt.insert(SIGNAL.into(), Tag::Int(out));
    }
    (after, changed)
}

#[mod_api::horizon_part]
impl BlockEntityPart for Pedestal {
    fn block_entity_ticks(&self, _host: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let (after, changed) = count(&*host, &mut event.entity);
        if !changed {
            *event.reply = BlockEntityTickReply::Unchanged;
        }
        if let Ok(mut slot) = AFTER.lock() {
            *slot = Some((event.pos, after));
        }
    }

    fn block_entity_tick_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut BlockEntityTickPostEvent<'_>,
    ) {
        let entity = event.entity;
        let (Some(level), Some(pos)) = (entity.level(&*host), entity.position(&*host)) else {
            return;
        };
        let after = AFTER.lock().ok().and_then(|mut slot| slot.take());
        if let Some((_, after)) = after.filter(|(at, _)| *at == pos) {
            if after.tell {
                host.block_entity_sync(pos);
            }
            if after.stopped {
                show_switch(host, level, pos, false);
            }
            if after.active
                && super::SERVER_TICKS
                    .load(Ordering::Relaxed)
                    .is_multiple_of(FLAMES)
            {
                burn(host, level, pos);
            }
            if let Some(power) = after.work {
                work(host, level, pos, entity, power);
            }
        }
        follow(host, level, pos, entity);
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        let shown = event.entity.nbt.get(&SHOWN.into()).cloned();
        let shown = shown.unwrap_or_else(|| Tag::Compound(Compound::default()));
        Some([(SHOWN.into(), shown)].into())
    }

    /// The item floats and turns over it (`PedestalRenderer`).
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some(Tag::Compound(saved)) = event.entity.nbt.get(&SHOWN.into()) else {
            return;
        };
        let Some(stack) = ItemStack::from_saved_nbt(host, saved) else {
            return;
        };
        let draw = &mut *event.draw;
        let (up, turn) = floating(draw.animation_time());
        draw.push();
        draw.translate([0.5, 0.7 + up, 0.5]);
        draw.scale([0.75; 3]);
        draw.rotate_about([0.0, 1.0, 0.0], turn, [0.0; 3]);
        let [x, y, z] = event.pos;
        let seed = x
            .wrapping_mul(31)
            .wrapping_add(z)
            .wrapping_mul(31)
            .wrapping_add(y);
        draw.item(&stack, ItemDisplayContext::Ground, None, seed);
        draw.pop();
    }
}

/// How high the item floats, in blocks, and how far it has turned, in degrees, at `time` in ticks.
fn floating(time: f64) -> (f32, f32) {
    let up = (time / 10.0).sin() * 0.1 + 0.1;
    let turn = (time / 20.0).to_degrees().rem_euclid(360.0);
    (up as f32, turn as f32)
}

/// What players and redstone asked of it since its last tick.
fn follow(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], entity: BlockEntityRef) {
    let mine: Vec<What> = ORDERS
        .lock()
        .map(|mut orders| {
            orders
                .extract_if(.., |order| order.pos == pos && order.level == level)
                .map(|order| order.what)
                .collect()
        })
        .unwrap_or_default();
    for what in mine {
        match what {
            What::Drop => {
                drop_item(host, level, pos);
            }
            What::Use { player, hand, bare } => {
                let empty = matches!(entity.item_slot(&*host, 0), Ok(None));
                if bare {
                    toggle(host, level, pos, entity);
                } else if empty && let Some(player) = host.player(player) {
                    put_on(host, entity, player, hand);
                }
            }
        }
    }
    if !STIRRED.lock().is_ok_and(|mut stirred| stirred.remove(&pos)) {
        return;
    }
    let now = level.has_neighbor_signal(&*host, pos);
    let was = entity
        .data(&*host)
        .is_some_and(|data| number(&data, POWERED) != 0);
    if now != was {
        // Redstone that comes on switches it; one that goes off does nothing.
        if now {
            toggle(host, level, pos, entity);
        }
        let data: Compound = [(POWERED.into(), Tag::Byte(i8::from(now)))].into();
        let _ = entity.merge_data_quiet(host, data);
    }
}

/// The flames around its foot (`spawnParticleTypes`).
fn burn(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    let Some(looks) = LOOKS.get() else {
        return;
    };
    let [x, y, z] = pos.map(f64::from);
    let flame = ParticleOptions::simple(looks.flame);
    for a in [0.2, 0.5, 0.8] {
        for b in [0.2, 0.5, 0.8] {
            if a != 0.5 || b != 0.5 {
                let at = [x + a, y + 0.3, z + b];
                level.send_particles(host, &flame, None, at, [0.0; 3], 0.0, 1);
            }
        }
    }
    let portal = ParticleOptions::simple(looks.portal);
    let mut dice = powers::dice(host, level);
    for _ in 0..3 {
        let mut side = || if dice.below(2) == 0 { -1.0 } else { 1.0 };
        let (dx, dz) = (side(), side());
        let at = [x + 0.5 + dx * 0.25, y + dice.part(), z + 0.5 + dz * 0.25];
        let drift = [
            dx * dice.part(),
            (dice.part() - 0.5) * 0.125,
            dz * dice.part(),
        ];
        // A count of zero is one particle moving along `drift`.
        level.send_particles(host, &portal, None, at, drift, 1.0, 0);
    }
}

// ---------------------------------------------------------------------------------------------
// What the items do (`IPedestalItem.updateInPedestal`).
// ---------------------------------------------------------------------------------------------

/// `DMPedestalBlockEntity.getEffectBounds`.
fn area(pos: [i32; 3]) -> [[f64; 3]; 2] {
    let low = pos.map(f64::from);
    [low.map(|v| v - RANGE), low.map(|v| v + 1.0 + RANGE)]
}

fn players(host: &dyn ServerHost, level: LevelRef, [min, max]: [[f64; 3]; 2]) -> Vec<PlayerRef> {
    let near = |player: &PlayerRef| {
        player.level(host) == Some(level)
            && player.is_spectator(host) == Some(false)
            && player
                .entity()
                .bounding_box(host)
                .is_some_and(|[low, high]| (0..3).all(|i| low[i] < max[i] && high[i] > min[i]))
    };
    let mut all = host.players().server_players();
    all.retain(near);
    all
}

fn mobs(host: &dyn ServerHost, level: LevelRef, [min, max]: [[f64; 3]; 2]) -> Vec<EntityRef> {
    let mut all = level.entities_in(host, min, max).unwrap_or_default();
    all.retain(|entity| host.mob(*entity).is_some());
    all
}

fn work(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    entity: BlockEntityRef,
    power: Power,
) {
    let area = area(pos);
    let middle = pos.map(|v| f64::from(v) + 0.5);
    match power {
        Power::Rain | Power::Fair => weather(host, level, power == Power::Rain),
        Power::Mend => {
            for player in players(&*host, level, area) {
                repair::mend(host, player);
            }
        }
        Power::Arrows => {
            if !mobs(&*host, level, area).is_empty() {
                volley(host, level, middle);
            }
        }
        Power::Gather => gather(host, level, pos, area),
        Power::Feed | Power::Heal | Power::Live => {
            for player in players(&*host, level, area) {
                nurse(host, player, power);
            }
        }
        Power::Learn => learn(host, level, middle, area, entity),
        Power::Grow => {
            let mut dice = powers::dice(host, level);
            powers::grow(host, None, level, Cells::of(area), true, &mut dice);
        }
        Power::Burn => {
            for mob in mobs(&*host, level, area) {
                let _ = mob.hurt(host, "minecraft:in_fire", 3.0, None, None);
                if mob.fire_ticks(&*host).is_some_and(|ticks| ticks < 160) {
                    mob.set_remaining_fire_ticks(host, 160);
                }
            }
        }
        Power::Freeze => {
            let mut dice = powers::dice(host, level);
            for at in Cells::of(area).iter() {
                powers::freeze(host, None, level, at, dice.below(512) == 0);
            }
            let [min, max] = area;
            for entity in level.entities_in(&*host, min, max).unwrap_or_default() {
                if entity.is_on_fire(&*host) == Some(true) && entity.spectator(&*host) != Some(true)
                {
                    entity.clear_fire(host);
                }
            }
        }
        Power::Strike => {
            for mob in mobs(&*host, level, area) {
                let tamed = host
                    .living(mob)
                    .is_some_and(|living| living.is_tamed(&*host) == Some(true));
                if !tamed && let Some(at) = mob.position(&*host) {
                    level.strike_lightning(host, at, false);
                }
            }
        }
        Power::Hurry => watch::around(host, level, pos, area, BONUS, SLOWED),
    }
}

/// Only the Overworld has a weather of its own to change.
fn weather(host: &mut dyn ServerHost, level: LevelRef, rain: bool) {
    if level.dimension_id() != "minecraft:overworld" {
        return;
    }
    if rain {
        let ticks = 20 * (300 + powers::dice(host, level).below(600) as i32);
        let thunder = level.is_thundering(&*host).unwrap_or(false);
        level.set_weather(host, 0, ticks, true, thunder);
    } else {
        level.set_weather(host, 0, 0, false, false);
    }
}

/// Half a leg of meat, or half a heart, for who lacks it.
fn nurse(host: &mut dyn ServerHost, player: PlayerRef, power: Power) {
    let hurt = |host: &dyn ServerHost| {
        host.living(player.entity()).filter(|living| {
            living
                .health(host)
                .zip(living.max_health(host))
                .is_some_and(|(health, most)| health < most)
        })
    };
    if power != Power::Feed
        && let Some(living) = hurt(&*host)
        && living.heal(host, 1.0)
    {
        rings::sound_at(host, player, stones::HEAL, 1.0, 1.0);
    }
    if power != Power::Heal && player.needs_food(&*host) == Some(true) && player.feed(host, 1, 1.0)
    {
        rings::sound_at(host, player, stones::HEAL, 1.0, 1.0);
        if power == Power::Live {
            player.entity().game_event(host, "minecraft:eat");
        }
    }
}

/// Three arrows go up, then each finds its creature.
fn volley(host: &mut dyn ServerHost, level: LevelRef, middle: [f64; 3]) {
    let by = host
        .fake_player(level, ARCHER.0, ARCHER.1)
        .map(|player| player.entity());
    let at = [middle[0], middle[1] + 2.0, middle[2]];
    let mut dice = powers::dice(host, level);
    for _ in 0..3 {
        if !powers::release(host, level, at, by) {
            log_later(
                ConsoleLevel::Warn,
                "the pedestal's arrow did not fly".into(),
            );
            return;
        }
        let pitch = 1.0 / (dice.part() as f32 * 0.4 + 1.2) + 0.5;
        let sound = "minecraft:entity.arrow.shoot";
        let _ = level.play_sound(host, sound, at, SoundSource::Neutral, 1.0, pitch);
    }
}

/// Items come to it, and go in the chests that touch it (`BlackHoleBand.updateInPedestal`).
fn gather(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], area: [[f64; 3]; 2]) {
    let middle = pos.map(|v| f64::from(v) + 0.5);
    for item in rings::items_in(&*host, level, area) {
        rings::pull_to(host, item, middle);
        let close = item
            .entity()
            .position(&*host)
            .is_some_and(|at| pull::distance_squared(at, middle) < 1.21);
        if !close {
            continue;
        }
        for side in Direction::ALL {
            let step = side.normal();
            let next = std::array::from_fn(|i| pos[i] + step[i]);
            // The side of the chest asked is ProjectE's own choice.
            let Some(chest) = level.capability(host, &mod_api::ITEMS, next, Some(side)) else {
                continue;
            };
            if store(host, &chest, item) {
                break;
            }
        }
    }
}

/// Puts what it can of an item on the ground in a chest; true when nothing is left.
fn store(host: &mut dyn ServerHost, chest: &super::furnace::Items, item: ItemEntityRef) -> bool {
    let Some(stack) = item.stack(&*host) else {
        return true;
    };
    let what = ItemResource::of(&stack);
    let count = stack.count();
    let size = chest.size(host);
    let left = host.transaction(|host, tx| {
        let mut left = count;
        // With its like first, then in the empty places.
        for empty in [false, true] {
            for place in 0..size {
                if left > 0 && chest.resource(host, place).is_none() == empty {
                    left -= chest.insert(host, tx, place, &what, left);
                }
            }
        }
        let gone = match stack.clone().shrink(count - left) {
            Some(rest) => left == count || item.set_stack(host, rest) == Ok(true),
            None => item.entity().discard(host),
        };
        // What stayed on the ground must not be in the chest as well.
        gone.then_some(left).ok_or(())
    });
    left == Ok(0)
}

/// Experience comes to it, and goes in the Mind Stone (`MindStone.updateInPedestal`).
fn learn(
    host: &mut dyn ServerHost,
    level: LevelRef,
    middle: [f64; 3],
    [min, max]: [[f64; 3]; 2],
    entity: BlockEntityRef,
) {
    for orb in host.experience_orbs(level.dimension_id(), min, max) {
        let Some(body) = host.entity(orb.id) else {
            continue;
        };
        if let Some(speed) = pull::pull(orb.position, middle) {
            body.push(host, speed);
        }
        if pull::distance_squared(orb.position, middle) >= 1.21 {
            continue;
        }
        let Ok(Some(stone)) = entity.item_slot(&*host, 0) else {
            return;
        };
        // An orb can be several in one, each worth `value`.
        let worth = i64::from(orb.value) * i64::from(orb.count);
        let old = i64::from(stones::kept(&stone).unwrap_or(0));
        let new = i32::try_from(old + worth)
            .ok()
            .filter(|_| worth > 0)
            .and_then(|new| stones::keeping(&stone, new));
        // A full stone leaves the orb where it is: nothing is lost.
        let Some(new) = new else {
            continue;
        };
        let done = host.transaction(|host, tx| {
            let kept = entity.set_item_slot(host, tx, 0, Some(new)) == Ok(true);
            (kept && body.discard(host)).then_some(()).ok_or(())
        });
        if done.is_ok() {
            let _ = entity.set_changed(host);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Game, play};

    /// A pedestal holding `item`, which was on or off.
    fn holding(item: Option<ItemStack>, active: bool) -> ModBlockEntity {
        let mut entity = ModBlockEntity::new(format!("{NS}:{NAME}"), Default::default());
        entity.nbt = [(ACTIVE.into(), Tag::Byte(i8::from(active)))].into();
        entity.items = vec![item];
        entity
    }

    fn tick(game: &Game, entity: &mut ModBlockEntity) -> (After, bool) {
        count(game, &mut ModBlockEntityView::new(entity))
    }

    #[test]
    fn it_tells_its_item_once_and_works_in_its_time() {
        play(0x7AB_0400, |game| {
            let mut entity = holding(Some(game.item("body_stone")), true);
            let (first, changed) = tick(game, &mut entity);
            assert!(changed && first.tell && first.active && !first.stopped);
            assert_eq!(first.work, Some(Power::Feed));
            assert_eq!(number(&entity.nbt, SIGNAL), 15);
            let worked = (0..22)
                .map(|_| tick(game, &mut entity).0)
                .inspect(|after| assert!(!after.tell))
                .filter(|after| after.work.is_some());
            assert_eq!(worked.count(), 2);
        });
    }

    #[test]
    fn it_stops_when_its_item_is_gone_or_does_nothing() {
        play(0x7AB_0401, |game| {
            for (item, out) in [(None, 0), (Some(game.item("minecraft:diamond")), 5)] {
                let mut entity = holding(item, true);
                let (after, changed) = tick(game, &mut entity);
                assert!(changed && after.stopped && !after.active);
                assert_eq!(after.work, None);
                assert_eq!(number(&entity.nbt, SIGNAL), out);
                // Nothing more to write or to tell after that.
                assert_eq!(tick(game, &mut entity), (After::default(), false));
            }
        });
    }

    #[test]
    fn it_waits_to_be_switched_on() {
        play(0x7AB_0402, |game| {
            let mut entity = holding(Some(game.item("void_ring")), false);
            let (after, _) = tick(game, &mut entity);
            assert!(after.tell && !after.active && after.work.is_none());
            assert_eq!(number(&entity.nbt, SIGNAL), 10);
            assert_eq!(tick(game, &mut entity), (After::default(), false));
        });
    }

    #[test]
    fn every_item_on_it_is_known() {
        play(0x7AB_0403, |game| {
            for (name, does, every, _) in POWERS {
                assert_eq!(power(game.item(name).item()), Some((does, every)), "{name}");
            }
            assert_eq!(power(game.item("minecraft:diamond").item()), None);
        });
    }

    #[test]
    fn the_signal_says_what_it_holds() {
        assert_eq!(signal(false, false, false), 0);
        assert_eq!(signal(true, false, false), 5);
        assert_eq!(signal(true, true, false), 10);
        assert_eq!(signal(true, true, true), 15);
    }

    #[test]
    fn an_item_works_then_rests() {
        // At once, then once every `every` ticks and the one it works in, as in ProjectE.
        let (mut rest, mut worked) = (0, Vec::new());
        for tick in 0..50 {
            let (then, now) = rested(rest, 20);
            rest = then;
            if now {
                worked.push(tick);
            }
        }
        assert_eq!(worked, [0, 21, 42]);
    }

    #[test]
    fn it_reaches_four_blocks_around() {
        let cells = Cells::of(area([10, 64, -3]));
        assert_eq!((cells.min, cells.max), ([6, 60, -7], [15, 69, 2]));
        assert_eq!(area([0; 3]), [[-4.0; 3], [5.0; 3]]);
    }

    #[test]
    fn seconds_are_written_as_java_does() {
        let all = [5, 10, 20, 40, 70].map(seconds);
        assert_eq!(all, ["0.25", "0.5", "1.0", "2.0", "3.5"]);
    }

    #[test]
    fn the_item_floats_without_a_jump() {
        assert_eq!(floating(0.0), (0.1, 0.0));
        for tick in 0..100_000 {
            let (up, turn) = floating(f64::from(tick));
            assert!((-0.001..=0.201).contains(&up) && (0.0..=360.0).contains(&turn));
            let (next, _) = floating(f64::from(tick) + 1.0);
            assert!((next - up).abs() < 0.011, "{tick}");
        }
    }

    #[test]
    fn every_item_on_it_says_what_it_does_in_both_languages() {
        for lang in ["en_us", "fr_fr"] {
            let path = format!("assets/{NS}/lang/{lang}.json");
            let words = std::fs::read_to_string(&path).unwrap();
            for (name, _, _, count) in POWERS {
                let name = name.replace("void_ring", "black_hole_band");
                for n in 1..=count {
                    let key = format!("\"pedestal.{NS}.{name}.{n}\"");
                    assert!(words.contains(&key), "{path} lacks {key}");
                }
            }
        }
    }
}
