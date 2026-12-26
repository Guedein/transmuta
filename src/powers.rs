//! The Ignition Ring, the Zero Ring, the Harvest Goddess Band and Archangel's Smite, in the game
//! (`Ignition`, `Zero`, `HarvestGoddess`, `ArchangelSmite`, `EntityFireProjectile`,
//! `EntityHomingArrow`).
//!
//! As in `rings`, a click is noted and the server's next tick does what was asked. Work on many
//! blocks is spread over ticks, as a mod's call must stay short.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::arcana;
use super::eye;
use super::nature::{self, Cells, Dice, Plant};
use super::rings::{self, Items, OFF_HAND, may_edit, sound_at};
use super::watch;
use super::{
    CHARGE_DATA, ConsoleLevel, block_id, custom_int, in_tag, log_later, server_values, tools,
};

/// ProjectE's own power sound can't be shipped: this one of the game's stands for it.
pub const POWER: &str = "minecraft:block.beacon.power_select";
/// What a click asks at once is done this many blocks a tick.
const FREEZE_STEP: usize = 600;
const FEED_STEP: usize = 64;
/// The most plants picked, and arrows looking for a target, in a tick.
const PICKS: usize = 64;
const SEARCHES: usize = 40;

#[derive(Clone, Copy, PartialEq)]
enum Ring {
    Fire,
    Ice,
    Harvest,
    Smite,
}

/// Swiftwolf's Rending Gale, among the rings that owe EMC.
pub const GALE: u8 = 4;
/// The Watch of Flowing Time, among them too.
pub const WATCH: u8 = 5;

enum Ask {
    /// The Ignition Ring or the band was used on a block.
    On {
        player: u128,
        hand: Hand,
        at: [i32; 3],
        face: [i32; 3],
    },
    Freeze {
        player: u128,
        hand: Hand,
    },
    /// The Ignition Ring or the band was used on nothing.
    Toggle {
        player: u128,
        hand: Hand,
    },
    Arrows {
        player: u128,
        hand: Hand,
        count: u32,
    },
}
static ASKED: Mutex<Vec<Ask>> = Mutex::new(Vec::new());

enum Job {
    Freeze {
        player: u128,
        level: LevelRef,
        cells: Cells,
        next: usize,
        changed: u32,
    },
    /// Fire in every empty block where it lasts.
    Blaze {
        player: u128,
        level: LevelRef,
        cells: Cells,
        next: usize,
    },
    /// Bone meal over a field: up to four are used, one for each plant helped.
    Feed {
        player: u128,
        level: LevelRef,
        cells: Cells,
        next: usize,
        paid: u32,
    },
}
static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());

/// What each player's rings spent and have not paid yet.
static OWED: Mutex<BTreeMap<(u128, u8), f64>> = Mutex::new(BTreeMap::new());

/// What each block state is to the band.
static PLANTS: Mutex<Option<HashMap<BlockState, Option<Plant>>>> = Mutex::new(None);

struct Arrow {
    entity: EntityRef,
    age: u32,
    target: Option<EntityRef>,
    wait: u32,
}
static ARROWS: Mutex<Vec<Arrow>> = Mutex::new(Vec::new());
static FLAME: OnceLock<ParticleKey> = OnceLock::new();

fn ask(what: Ask) {
    if let Ok(mut asked) = ASKED.lock() {
        asked.push(what);
    }
}

#[mod_api::horizon_part]
impl ItemPart for Ring {
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let (player, hand) = (event.player, event.hand);
        let what = match self {
            Self::Ice => Ask::Freeze { player, hand },
            Self::Smite => Ask::Arrows {
                player,
                hand,
                count: 1,
            },
            Self::Fire | Self::Harvest => Ask::Toggle { player, hand },
        };
        let HostSide::Server(_) = host else {
            return Some(InteractionResult::Consume);
        };
        ask(what);
        Some(InteractionResult::SuccessServer)
    }

    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        if !matches!(self, Self::Fire | Self::Harvest) {
            return None;
        }
        // Without this answer the player's game would then use the ring on nothing as well.
        let HostSide::Server(_) = host else {
            return Some(InteractionResult::Consume);
        };
        ask(Ask::On {
            player: event.player,
            hand: event.hand,
            at: event.pos,
            face: event.face,
        });
        Some(InteractionResult::SuccessServer)
    }

    fn on_left_click_entity(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut OnLeftClickEntityEvent<'_>,
    ) -> Flow {
        if *self == Self::Smite {
            hit(event.player);
        }
        Flow::Continue
    }

    fn item_bar(&self, _host: &dyn ClientHost, event: &mut ItemBarEvent<'_>) {
        if *self == Self::Ice {
            *event.bar = Some(tools::bar(charge(event.stack), nature::ZERO_CHARGES));
        }
    }

    /// Crafting gives the Zero Ring back as it was.
    fn crafting_remainder(&self, _host: &dyn Host, event: &mut CraftingRemainderEvent<'_>) {
        if *self != Self::Ice {
            return;
        }
        let mut same = event.stack.clone();
        if same.set_count(1).is_ok() {
            *event.remainder = Some(same);
        }
    }
}

pub fn register(registrar: &mut dyn Registrar, items: &Items) {
    registrar.item_part(items.fire, Ring::Fire);
    registrar.item_part(items.ice, Ring::Ice);
    registrar.item_part(items.harvest, Ring::Harvest);
    registrar.item_part(items.smite, Ring::Smite);
    let _ = FLAME.set(registrar.particle_key("minecraft:flame"));
}

/// The player struck with the main hand: Archangel's Smite, if there, shoots a volley.
pub fn hit(player: u128) {
    ask(Ask::Arrows {
        player,
        hand: Hand::Main,
        count: nature::VOLLEY,
    });
}

fn charge(stack: &ItemStack) -> u8 {
    u8::try_from(custom_int(stack, CHARGE_DATA))
        .unwrap_or(0)
        .min(nature::ZERO_CHARGES)
}

/// The charge key, for a Zero Ring, a watch or a Mercurial Eye in either hand.
pub fn charge_key(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    let (Some(items), Some(living)) = (Items::get(), host.living(player.entity())) else {
        return false;
    };
    let down = player.entity().is_shift_key_down(&*host).unwrap_or(false);
    for hand in Hand::BOTH {
        let Some(stack) = living.hand_item(&*host, hand).filter(|stack| {
            let item = stack.item();
            item == items.ice
                || watch::is_watch(item)
                || eye::is_eye(item)
                || super::nova::charges(item).is_some()
        }) else {
            continue;
        };
        let (old, most) = if stack.item() == items.ice {
            (charge(&stack), nature::ZERO_CHARGES)
        } else if let Some(most) = super::nova::charges(stack.item()) {
            (super::nova::charge(&stack), most)
        } else if eye::is_eye(stack.item()) {
            (eye::charge(&stack), eye::CHARGES)
        } else {
            (watch::charge(&stack), super::time::CHARGES)
        };
        let Some(new) = tools::next_charge(old, most, down) else {
            continue;
        };
        let mut data = rings::custom_data(&stack);
        data.remove(&CHARGE_DATA.into());
        if new > 0 {
            data.insert(CHARGE_DATA.into(), Tag::Int(i32::from(new)));
        }
        let Some(stack) = rings::with_data(&stack, data) else {
            continue;
        };
        if matches!(living.set_hand_item(host, hand, Some(stack)), Ok(true)) {
            super::charge_sound(host, player, old, most, down);
            return true;
        }
    }
    false
}

pub fn forget_all() {
    if let Ok(mut asked) = ASKED.lock() {
        asked.clear();
    }
    if let Ok(mut jobs) = JOBS.lock() {
        jobs.clear();
    }
    if let Ok(mut owed) = OWED.lock() {
        owed.clear();
    }
    if let Ok(mut plants) = PLANTS.lock() {
        *plants = None;
    }
    if let Ok(mut arrows) = ARROWS.lock() {
        arrows.clear();
    }
}

pub fn dice(host: &mut dyn ServerHost, level: LevelRef) -> Dice {
    let seed = level.with_random(host, |random| random.next_long());
    Dice(seed.unwrap_or(0).cast_unsigned())
}

fn text(host: &dyn Host, level: LevelRef, at: [i32; 3]) -> String {
    level
        .block_state(host, at)
        .and_then(|state| host.block_state_string(state))
        .unwrap_or_default()
}

fn air(host: &dyn Host, level: LevelRef, at: [i32; 3]) -> bool {
    level
        .block_state(host, at)
        .and_then(|state| host.block_states().is_air(state))
        == Some(true)
}

/// Puts a block where the player may; one that is nobody's may anywhere.
pub fn put(
    host: &mut dyn ServerHost,
    player: impl Into<Option<PlayerRef>>,
    level: LevelRef,
    at: [i32; 3],
    state: BlockState,
) -> bool {
    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
    allowed(&*host, player.into(), at)
        && matches!(level.set_block(host, at, state, flags), Ok(true))
}

fn allowed(host: &dyn Host, player: Option<PlayerRef>, at: [i32; 3]) -> bool {
    player.is_none_or(|player| may_edit(host, player, at))
}

pub fn hand_slot(host: &dyn Host, player: PlayerRef, hand: Hand) -> Option<u32> {
    match hand {
        Hand::Off => Some(OFF_HAND),
        _ => u32::try_from(player.selected_slot(host)?).ok(),
    }
}

pub fn in_slot(host: &dyn Host, player: PlayerRef, slot: u32) -> Option<ItemStack> {
    player
        .inventory_slots(host)?
        .into_iter()
        .find(|(n, _)| *n == slot)
        .map(|(_, stack)| stack)
}

// ---------------------------------------------------------------------------------------------
// What the rings cost.
// ---------------------------------------------------------------------------------------------

fn owed(player: PlayerRef, ring: u8) -> f64 {
    let key = (player.uuid(), ring);
    OWED.lock()
        .ok()
        .and_then(|owed| owed.get(&key).copied())
        .unwrap_or(0.0)
}

fn set_owed(player: PlayerRef, ring: u8, value: f64) {
    if let Ok(mut owed) = OWED.lock() {
        owed.insert((player.uuid(), ring), value);
    }
}

/// Takes from the ring what it already spent.
pub fn settle(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    slot: u32,
    stack: &ItemStack,
    ring: u8,
) {
    let due = owed(player, ring);
    let pay = (due as u64).min(rings::stored(stack));
    if pay > 0 && rings::fill(host, player, slot, 0, pay) {
        set_owed(player, ring, due - pay as f64);
    }
}

/// Spends `cost` EMC of the ring, burning at least `refill` of the player's fuel when it runs
/// dry. False when they can't pay.
#[allow(clippy::too_many_arguments)]
pub fn drain(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    slot: u32,
    stack: &ItemStack,
    ring: u8,
    cost: f64,
    refill: u64,
) -> bool {
    if player.is_creative(&*host) == Some(true) {
        return true;
    }
    let mut due = owed(player, ring);
    if (rings::stored(stack) as f64) < due + cost {
        let pay = due as u64;
        if !rings::fill(host, player, slot, pay + refill, pay) {
            settle(host, player, slot, stack, ring);
            return false;
        }
        due -= pay as f64;
    }
    let (left, now) = nature::owe(due, cost, 64.0);
    if now > 0 && !rings::fill(host, player, slot, now, now) {
        return false;
    }
    set_owed(player, ring, left);
    true
}

// ---------------------------------------------------------------------------------------------
// Each tick.
// ---------------------------------------------------------------------------------------------

/// What the rings a player carries do by themselves. All but Archangel's Smite only work from the
/// hotbar and the off hand.
pub fn carried(host: &mut dyn ServerHost, player: PlayerRef, inventory: &[(u32, ItemStack)]) {
    let Some(items) = Items::get() else {
        return;
    };
    let known = [
        (items.fire, Ring::Fire),
        (items.ice, Ring::Ice),
        (items.harvest, Ring::Harvest),
        (items.smite, Ring::Smite),
    ];
    let worn: Vec<(u32, &ItemStack, Ring)> = inventory
        .iter()
        .filter_map(|(slot, stack)| {
            let (_, ring) = known.iter().find(|(item, _)| *item == stack.item())?;
            let near = *slot < 9 || *slot == OFF_HAND;
            (near || *ring == Ring::Smite).then_some((*slot, stack, *ring))
        })
        .collect();
    if worn.is_empty() {
        return;
    }
    let (Some(level), Some(body)) = (player.level(&*host), player.entity().bounding_box(&*host))
    else {
        return;
    };
    let mut dice = dice(host, level);
    let reach = |by: [f64; 3]| Cells::of(tools::inflate(body, by));
    for (slot, stack, ring) in worn {
        let on = rings::is_on(stack);
        if !on {
            settle(host, player, slot, stack, ring as u8);
        }
        match ring {
            Ring::Fire | Ring::Harvest => {
                let pays = !on
                    || drain(
                        host,
                        player,
                        slot,
                        stack,
                        ring as u8,
                        nature::TICK_COST,
                        nature::REFILL,
                    );
                if !pays {
                    // Out of fuel: it turns itself off, with what is left in it.
                    let off = in_slot(&*host, player, slot).and_then(|now| rings::toggled(&now));
                    if off.is_some() {
                        let _ = player.set_inventory_slot(host, slot, off);
                        let id = stack.item().id(&*host).to_string();
                        rings::say(host, player, &id, "empty");
                        log_later(ConsoleLevel::Info, format!("{id} ran out of fuel"));
                    }
                } else if ring == Ring::Harvest {
                    grow(host, player, level, reach([5.0, 3.0, 5.0]), on, &mut dice);
                } else if on {
                    ignite(host, player, level, reach([8.0, 5.0, 8.0]), &mut dice);
                } else {
                    put_out(host, player, level, reach([1.0; 3]));
                }
            }
            Ring::Ice if on => {
                frost(host, player, level, reach([3.0; 3]), &mut dice);
            }
            Ring::Smite if on => {
                arrows(host, player, slot, stack, 1, 1.0, &mut dice);
            }
            _ => {}
        }
    }
}

pub fn tick(host: &mut dyn ServerHost) {
    let asked = ASKED
        .lock()
        .map(|mut asked| std::mem::take(&mut *asked))
        .unwrap_or_default();
    for what in asked {
        answer(host, what);
    }
    let jobs = JOBS
        .lock()
        .map(|mut jobs| std::mem::take(&mut *jobs))
        .unwrap_or_default();
    let mut left: Vec<Job> = Vec::new();
    for (n, job) in jobs.into_iter().enumerate() {
        // One at a time.
        if n > 0 {
            left.push(job);
        } else if let Some(job) = work(host, job) {
            left.push(job);
        }
    }
    if let Ok(mut jobs) = JOBS.lock() {
        jobs.splice(0..0, left);
    }
    fly(host);
}

fn answer(host: &mut dyn ServerHost, what: Ask) {
    let (uuid, hand) = match what {
        Ask::On { player, hand, .. }
        | Ask::Freeze { player, hand }
        | Ask::Toggle { player, hand }
        | Ask::Arrows { player, hand, .. } => (player, hand),
    };
    let (Some(items), Some(player)) = (Items::get(), host.player(uuid)) else {
        return;
    };
    let (Some(level), Some(slot)) = (player.level(&*host), hand_slot(&*host, player, hand)) else {
        return;
    };
    let Some(stack) = in_slot(&*host, player, slot) else {
        return;
    };
    let item = stack.item();
    match what {
        Ask::On { at, face, .. } if item == items.fire => {
            light(host, player, level, at, face);
        }
        Ask::On { at, .. } if item == items.harvest => {
            if player.entity().is_shift_key_down(&*host) == Some(true) {
                start(Job::Feed {
                    player: uuid,
                    level,
                    cells: Cells::flat(at, 15),
                    next: 0,
                    paid: 0,
                });
            } else {
                sow(host, player, level, at);
            }
        }
        Ask::Toggle { .. } if item == items.fire || item == items.harvest => {
            rings::toggle(host, player, hand);
        }
        Ask::Freeze { .. } if item == items.ice => {
            let by = 3.0 + f64::from(charge(&stack));
            if let Some(body) = player.entity().bounding_box(&*host) {
                sound_at(host, player, POWER, 1.0, 1.0);
                start(Job::Freeze {
                    player: uuid,
                    level,
                    cells: Cells::of(tools::inflate(body, [by; 3])),
                    next: 0,
                    changed: 0,
                });
            }
        }
        Ask::Arrows { count, .. } if item == items.smite => {
            let mut dice = dice(host, level);
            let spread = if count > 1 { 4.0 } else { 1.0 };
            arrows(host, player, slot, &stack, count, spread, &mut dice);
        }
        _ => {}
    }
}

fn start(job: Job) {
    if let Ok(mut jobs) = JOBS.lock()
        && jobs.len() < 16
    {
        jobs.push(job);
    }
}

/// Sets `cells` on fire over the next ticks.
pub fn blaze(player: PlayerRef, level: LevelRef, cells: Cells) {
    start(Job::Blaze {
        player: player.uuid(),
        level,
        cells,
        next: 0,
    });
}

/// One tick of a job; what is left of it.
fn work(host: &mut dyn ServerHost, job: Job) -> Option<Job> {
    match job {
        Job::Freeze {
            player: uuid,
            level,
            cells,
            next,
            mut changed,
        } => {
            let player = host.player(uuid)?;
            let mut dice = dice(host, level);
            for n in next..next + FREEZE_STEP {
                let Some(at) = cells.get(n) else {
                    log_later(
                        ConsoleLevel::Info,
                        format!("the Zero Ring froze {changed} blocks of {n}"),
                    );
                    return None;
                };
                changed += u32::from(freeze(host, player, level, at, dice.below(512) == 0));
            }
            Some(Job::Freeze {
                player: uuid,
                level,
                cells,
                changed,
                next: next + FREEZE_STEP,
            })
        }
        Job::Blaze {
            player: uuid,
            level,
            cells,
            next,
        } => {
            let player = host.player(uuid)?;
            for n in next..next + FREEZE_STEP {
                set_fire(host, player, level, cells.get(n)?);
            }
            Some(Job::Blaze {
                player: uuid,
                level,
                cells,
                next: next + FREEZE_STEP,
            })
        }
        Job::Feed {
            player: uuid,
            level,
            cells,
            next,
            mut paid,
        } => {
            let player = host.player(uuid)?;
            let (slot, meal) = player
                .inventory_slots(&*host)?
                .into_iter()
                .filter(|(slot, _)| *slot < 36)
                .find(|(_, stack)| {
                    stack.item().id(&*host) == "minecraft:bone_meal"
                        && stack.count() >= 4_u32.saturating_sub(paid).max(1)
                })
                // All four are used: the rest of the field needs none.
                .map(|(slot, stack)| (slot, Some(stack)))
                .or((paid >= 4).then_some((0, None)))?;
            let mut helped = 0;
            let mut over = false;
            for n in next..next + FEED_STEP {
                let Some(at) = cells.get(n) else {
                    over = true;
                    break;
                };
                if may_edit(&*host, player, at) && level.bone_meal(host, at) {
                    helped += 1;
                }
            }
            let pay = helped.min(4_u32.saturating_sub(paid));
            if pay > 0 && player.is_creative(&*host) != Some(true) {
                let rest = meal.and_then(|meal| meal.shrink(pay));
                let _ = player.set_inventory_slot(host, slot, rest);
            }
            paid += pay;
            (!over).then_some(Job::Feed {
                player: uuid,
                level,
                cells,
                next: next + FEED_STEP,
                paid,
            })
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Fire.
// ---------------------------------------------------------------------------------------------

/// Puts fire in the empty block `at` where it would last.
fn set_fire(host: &mut dyn ServerHost, player: PlayerRef, level: LevelRef, at: [i32; 3]) -> bool {
    let Some(fire) = host.block_state_id("minecraft:fire") else {
        return false;
    };
    air(&*host, level, at)
        && level.can_survive(&*host, at, fire) == Ok(true)
        && put(host, player, level, at, fire)
}

/// One empty block in 128 around the player catches fire (`WorldHelper.igniteNearby`).
pub fn ignite(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    cells: Cells,
    dice: &mut Dice,
) {
    for at in cells.iter() {
        if dice.below(128) == 0 {
            set_fire(host, player, level, at);
        }
    }
}

/// `WorldHelper.extinguishNearby`.
fn put_out(host: &mut dyn ServerHost, player: PlayerRef, level: LevelRef, cells: Cells) {
    let Some(fire) = host
        .block_state_id("minecraft:fire")
        .map(|state| state.block())
    else {
        return;
    };
    for at in cells.iter() {
        let burns = level
            .block_state(&*host, at)
            .is_some_and(|state| state.block() == fire);
        if burns && may_edit(&*host, player, at) {
            level.remove_block(host, at, false);
        }
    }
}

/// The ring used on a block: lights it if it is a campfire or a candle, sets TNT off, else puts
/// fire on the side clicked (`WorldHelper.igniteBlock`).
pub fn light(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    at: [i32; 3],
    face: [i32; 3],
) -> bool {
    let state = text(&*host, level, at);
    let done = if let Some(lit) = nature::lit(&state) {
        host.block_state_id(&lit)
            .is_some_and(|state| put(host, player, level, at, state))
    } else if state.starts_with("minecraft:tnt") {
        may_edit(&*host, player, at) && set_off(host, player, level, at)
    } else {
        let beside = std::array::from_fn(|i| at[i] + face[i]);
        set_fire(host, player, level, beside)
    };
    if done {
        sound_at(host, player, POWER, 1.0, 1.0);
    }
    done
}

fn set_off(host: &mut dyn ServerHost, player: PlayerRef, level: LevelRef, at: [i32; 3]) -> bool {
    let Some(dimension) = player.dimension(&*host) else {
        return false;
    };
    if !level.remove_block(host, at, false) {
        return false;
    }
    let [x, y, z] = [
        f64::from(at[0]) + 0.5,
        f64::from(at[1]),
        f64::from(at[2]) + 0.5,
    ];
    let line = format!(
        "execute in {dimension} run summon minecraft:tnt {x:.1} {y:.1} {z:.1} {{fuse:80s,Motion:[0.0d,0.2d,0.0d]}}"
    );
    if !host.commands().run_command(&line) {
        log_later(ConsoleLevel::Warn, "the TNT did not light".to_string());
        return false;
    }
    let middle = at.map(|v| f64::from(v) + 0.5);
    let sound = "minecraft:entity.tnt.primed";
    let _ = level.play_sound(host, sound, middle, SoundSource::Blocks, 1.0, 1.0);
    true
}

/// What the thrown fire does to a block: obsidian melts, sand turns to glass, anything else gets
/// fire around it (`EntityFireProjectile.onHitBlock`).
pub fn burn_block(host: &mut dyn ServerHost, player: PlayerRef, level: LevelRef, at: [i32; 3]) {
    let Some(state) = level.block_state(&*host, at) else {
        return;
    };
    let sand = "minecraft:sand";
    if block_id(&*host, state).as_deref() == Some("minecraft:obsidian") {
        if let Some(lava) = host.block_state_id("minecraft:lava") {
            put(host, player, level, at, lava);
        }
    } else if in_tag(&*host, state, sand) {
        let Some(glass) = host.block_state_id("minecraft:glass") else {
            return;
        };
        for near in Cells::around(at, 2).iter() {
            let is_sand = level
                .block_state(&*host, near)
                .is_some_and(|state| in_tag(&*host, state, sand));
            if is_sand {
                put(host, player, level, near, glass);
            }
        }
    } else {
        for near in Cells::around(at, 1).iter() {
            set_fire(host, player, level, near);
        }
    }
}

/// The thrown fire hits a creature, paid by an Ignition Ring still in the main inventory, or by a
/// Ring of Arcana when it threw it.
pub fn burn_entity(host: &mut dyn ServerHost, player: PlayerRef, id: u32, by_arcana: bool) {
    let ring = player.inventory_slots(&*host).and_then(|slots| {
        slots
            .into_iter()
            .filter(|(slot, _)| *slot < 36)
            .find(|(_, stack)| {
                if by_arcana {
                    arcana::is_arcana(stack.item())
                } else {
                    Items::get().is_some_and(|items| items.fire == stack.item())
                }
            })
    });
    if !ring.is_some_and(|(slot, _)| rings::spend(host, player, slot, 32)) {
        return;
    }
    if let Some(entity) = host.entity(id)
        && entity.hurt(host, "minecraft:in_fire", 5.0, None, None) == Some(true)
    {
        entity.set_remaining_fire_ticks(host, 100);
    }
}

// ---------------------------------------------------------------------------------------------
// Ice.
// ---------------------------------------------------------------------------------------------

/// One block in 128 around the player freezes.
pub fn frost(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    cells: Cells,
    dice: &mut Dice,
) {
    for at in cells.iter() {
        let roll = dice.below(512);
        if roll.is_multiple_of(128) {
            freeze(host, player, level, at, roll == 0);
        }
    }
}

/// Water turns to ice, and snow lies on what is flat (`WorldHelper.freezeInBoundingBox`). `more`
/// lets a layer fall on snow already there.
pub fn freeze(
    host: &mut dyn ServerHost,
    player: impl Into<Option<PlayerRef>>,
    level: LevelRef,
    at: [i32; 3],
    more: bool,
) -> bool {
    let Some(state) = level.block_state(&*host, at) else {
        return false;
    };
    if host.block_states().is_air(state) == Some(true) {
        return false;
    }
    let id = block_id(&*host, state).unwrap_or_default();
    if id == "minecraft:water" {
        return host
            .block_state_id("minecraft:ice")
            .is_some_and(|ice| put(host, player, level, at, ice));
    }
    // Lower than a full block, though things stand on them.
    let low = matches!(
        id.as_str(),
        "minecraft:snow" | "minecraft:soul_sand" | "minecraft:mud"
    );
    let flat = level.block_face_sturdy(&*host, at, BlockFace::Up, SupportType::Full) == Some(true)
        || in_tag(&*host, state, "minecraft:leaves");
    if low || !flat {
        return false;
    }
    let up = [at[0], at[1] + 1, at[2]];
    let new = if air(&*host, level, up) {
        Some("minecraft:snow".to_string())
    } else if more {
        nature::more_snow(&text(&*host, level, up))
    } else {
        None
    };
    new.and_then(|text| host.block_state_id(&text))
        .is_some_and(|snow| put(host, player, level, up, snow))
}

// ---------------------------------------------------------------------------------------------
// Plants.
// ---------------------------------------------------------------------------------------------

fn plant(host: &dyn Host, state: BlockState) -> Option<Plant> {
    let mut plants = PLANTS.lock().ok()?;
    *plants
        .get_or_insert_with(HashMap::new)
        .entry(state)
        .or_insert_with(|| {
            nature::plant(
                &host.block_state_string(state).unwrap_or_default(),
                host.block_states().is_bonemealable(state) == Some(true),
                in_tag(host, state, "minecraft:leaves"),
                in_tag(host, state, "minecraft:flowers"),
            )
        })
}

/// The plants around grow faster, and with `harvest` faster still, and the ripe ones are picked
/// (`WorldHelper.growNearbyRandomly`).
pub fn grow(
    host: &mut dyn ServerHost,
    player: impl Into<Option<PlayerRef>>,
    level: LevelRef,
    cells: Cells,
    harvest: bool,
    dice: &mut Dice,
) {
    let player = player.into();
    let (feeds, ticks) = if harvest { (16, 4) } else { (32, 8) };
    let mut watered = false;
    let mut picked = 0;
    for at in cells.iter() {
        let roll = dice.below(512);
        // Nothing is picked and no draw won: no need to look at the block.
        if !harvest && !roll.is_multiple_of(ticks) {
            continue;
        }
        let Some(state) = level.block_state(&*host, at) else {
            continue;
        };
        let when = match plant(&*host, state) {
            None => continue,
            Some(Plant::Water) => {
                if roll == 0 && !watered {
                    watered = level.bone_meal(host, at);
                }
                continue;
            }
            Some(Plant::Fed(when)) => {
                if !(harvest && is_ripe(&*host, level, at, when)) {
                    if roll.is_multiple_of(feeds) {
                        level.bone_meal(host, at);
                    }
                    continue;
                }
                when
            }
            Some(Plant::Wild { ticks: more, when }) => {
                if more && roll.is_multiple_of(ticks) {
                    for _ in 0..if harvest { 8 } else { 4 } {
                        level.block_random_tick(host, at);
                        let same = level
                            .block_state(&*host, at)
                            .is_some_and(|now| now.block() == state.block());
                        if !same {
                            break;
                        }
                    }
                }
                when
            }
        };
        if !harvest || picked >= PICKS {
            continue;
        }
        // It may have grown just now.
        let now = level.block_state(&*host, at);
        let same = now.is_some_and(|now| {
            now == state
                || matches!(plant(&*host, now), Some(Plant::Wild { when: then, .. }) if then == when)
        });
        if same && is_ripe(&*host, level, at, when) && allowed(&*host, player, at) {
            let by = player.map(PlayerRef::entity);
            let _ = level.destroy_block_with_entity(host, at, true, by, None, false);
            picked += 1;
        }
    }
}

fn is_ripe(host: &dyn Host, level: LevelRef, at: [i32; 3], when: nature::When) -> bool {
    nature::ripe(when, |up| {
        level
            .block_state(host, [at[0], at[1] + up, at[2]])
            .and_then(|state| block_id(host, state))
            .unwrap_or_default()
    })
}

/// The player's seeds go in the ground around the block used (`HarvestGoddess.plantSeeds`).
fn sow(host: &mut dyn ServerHost, player: PlayerRef, level: LevelRef, at: [i32; 3]) {
    let Some(inventory) = player.inventory_slots(&*host) else {
        return;
    };
    let tag = Identifier::parse("transmuta:plantable_seeds")
        .ok()
        .and_then(|id| host.tags().key(&id));
    let Some(tag) = tag else {
        return;
    };
    // Each stack of seeds: its slot, the stack, its plant, how many went in the ground.
    let mut seeds: Vec<(u32, ItemStack, BlockState, u32)> = inventory
        .into_iter()
        .filter(|(slot, stack)| {
            *slot < 36 && host.tags().is_in_tag(stack.item(), tag) == Some(true)
        })
        .filter_map(|(slot, stack)| {
            let state = host.block_state_default(host.item_block(stack.item())?)?;
            Some((slot, stack, state, 0))
        })
        .collect();
    for near in Cells::flat(at, 8).iter() {
        if seeds
            .iter()
            .all(|(_, stack, _, used)| *used >= stack.count())
        {
            break;
        }
        let up = [near[0], near[1] + 1, near[2]];
        let empty = !air(&*host, level, near)
            && (air(&*host, level, up)
                || level
                    .block_state(&*host, up)
                    .is_some_and(|state| host.block_states().replaceable(state) == Some(true))
                    && level
                        .fluid_state(&*host, up)
                        .is_none_or(|fluid| fluid.is_empty()));
        if !empty {
            continue;
        }
        for (_, stack, state, used) in &mut seeds {
            if *used < stack.count()
                && level.can_survive(&*host, up, *state) == Ok(true)
                && put(host, player, level, up, *state)
            {
                *used += 1;
                break;
            }
        }
    }
    let sown: u32 = seeds.iter().map(|(.., used)| used).sum();
    let line = if seeds.is_empty() {
        Text::translate("transmuta.horizon.ring.no_seeds", vec![])
    } else {
        let count = Text::literal(format!("{sown}"));
        Text::translate("transmuta.horizon.ring.sown", vec![count])
    };
    let _ = player.action_bar(host, line);
    log_later(
        ConsoleLevel::Info,
        format!(
            "the band had {} stacks of seeds and sowed {sown}",
            seeds.len()
        ),
    );
    if player.is_creative(&*host) == Some(true) {
        return;
    }
    for (slot, stack, _, used) in seeds {
        if used > 0 {
            let _ = player.set_inventory_slot(host, slot, stack.shrink(used));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Arrows.
// ---------------------------------------------------------------------------------------------

/// Shoots `count` arrows, each paid with an arrow's EMC (`ArchangelSmite.fireArrow`).
fn arrows(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    slot: u32,
    stack: &ItemStack,
    count: u32,
    spread: f64,
    dice: &mut Dice,
) {
    let price = server_values().get("minecraft:arrow").copied().unwrap_or(0);
    let mut paid = count;
    let all = price * u64::from(count);
    if !drain(
        host,
        player,
        slot,
        stack,
        Ring::Smite as u8,
        all as f64,
        all,
    ) {
        paid = 0;
        while count > 1 && paid < count {
            let Some(now) = in_slot(&*host, player, slot) else {
                break;
            };
            if !drain(
                host,
                player,
                slot,
                &now,
                Ring::Smite as u8,
                price as f64,
                price,
            ) {
                break;
            }
            paid += 1;
        }
    }
    for _ in 0..paid {
        shoot(host, player, spread, dice);
        let pitch = 1.0 / (dice.part() as f32 * 0.4 + 1.2);
        sound_at(host, player, "minecraft:entity.arrow.shoot", 1.0, pitch);
    }
}

fn ints(uuid: u128) -> String {
    let part = |n: u32| (uuid >> (96 - 32 * n)) as u32 as i32;
    format!("[I;{},{},{},{}]", part(0), part(1), part(2), part(3))
}

/// A real arrow, which `spawn_projectile_from_rotation` does not make.
fn shoot(host: &mut dyn ServerHost, player: PlayerRef, spread: f64, dice: &mut Dice) {
    let by = player.entity();
    let (Some(level), Some(eye), Some(look), Some(dimension)) = (
        player.level(&*host),
        by.eye_position(&*host),
        by.view_vector(&*host),
        player.dimension(&*host),
    ) else {
        return;
    };
    let mut moving = by.velocity(&*host).unwrap_or_default();
    if by.on_ground(&*host) != Some(false) {
        moving[1] = 0.0;
    }
    let [vx, vy, vz] = nature::shoot(look, spread, moving, dice);
    let [yaw, pitch] = nature::facing([vx, vy, vz]);
    let uuid = u128::from(dice.next()) << 64 | u128::from(dice.next());
    let [x, y, z] = [eye[0], eye[1] - 0.1, eye[2]];
    let line = format!(
        "execute in {dimension} run summon minecraft:arrow {x:.4} {y:.4} {z:.4} {{UUID:{},Owner:{},Motion:[{vx:.5}d,{vy:.5}d,{vz:.5}d],Rotation:[{yaw:.3}f,{pitch:.3}f],damage:2.0d,pickup:1b,HasBeenShot:1b}}",
        ints(uuid),
        ints(player.uuid()),
    );
    let made = host.commands().run_command(&line);
    let Some(entity) = level.entity_by_uuid(&*host, EntityUuid(uuid)) else {
        log_later(
            ConsoleLevel::Warn,
            format!("the arrow was not found (made: {made})"),
        );
        return;
    };
    if let Some(arrow) = host.projectile(entity) {
        arrow.set_owner(host, Some(by));
    }
    if let Ok(mut arrows) = ARROWS.lock() {
        arrows.push(Arrow {
            entity,
            age: 0,
            target: None,
            wait: 0,
        });
    }
}

/// An arrow straight up from `at`, which then finds its creature as the others do. It is `by`'s.
pub fn release(
    host: &mut dyn ServerHost,
    level: LevelRef,
    at: [f64; 3],
    by: Option<EntityRef>,
) -> bool {
    let up = [0.0_f64, 1.0, 0.0].map(|v| Tag::Double(v.to_bits()));
    let data: Compound = [
        ("Motion".into(), Tag::List(up.into())),
        (
            "Rotation".into(),
            Tag::List([0.0_f32, 90.0].map(|v| Tag::Float(v.to_bits())).into()),
        ),
        ("damage".into(), Tag::Double(2.0_f64.to_bits())),
        ("pickup".into(), Tag::Byte(1)),
        ("HasBeenShot".into(), Tag::Byte(1)),
    ]
    .into();
    let made = host.summon(level.dimension_id(), "minecraft:arrow", at, data);
    let Some(entity) = made.and_then(|id| host.entity(id)) else {
        return false;
    };
    if let Some(arrow) = host.projectile(entity) {
        arrow.set_owner(host, by);
    }
    if let Ok(mut arrows) = ARROWS.lock() {
        arrows.push(Arrow {
            entity,
            age: 0,
            target: None,
            wait: 0,
        });
    }
    true
}

/// One of the arrows is about to hit: a creature takes each of them in full, and one in a block
/// looks for nobody any more.
pub fn arrow_hit(host: &mut dyn ServerHost, event: &ProjectileImpactEvent<'_>) {
    let Ok(mut arrows) = ARROWS.lock() else {
        return;
    };
    let Some(n) = arrows
        .iter()
        .position(|arrow| arrow.entity.id() == event.projectile)
    else {
        return;
    };
    match event.entity {
        None => {
            arrows.swap_remove(n);
        }
        Some(id) => {
            drop(arrows);
            if let Some(victim) = host.entity(id) {
                victim.set_invulnerable_time(host, 0);
            }
        }
    }
}

/// The arrows turn to the nearest creature (`EntityHomingArrow.tick`).
fn fly(host: &mut dyn ServerHost) {
    let arrows = ARROWS
        .lock()
        .map(|mut arrows| std::mem::take(&mut *arrows))
        .unwrap_or_default();
    let mut searches = 0;
    let mut flying = Vec::with_capacity(arrows.len());
    for mut arrow in arrows {
        if arrow.entity.is_alive(&*host) != Some(true) {
            continue;
        }
        arrow.age += 1;
        if arrow.age > 3 {
            seek(host, &mut arrow, &mut searches);
        }
        flying.push(arrow);
    }
    if let Ok(mut arrows) = ARROWS.lock() {
        arrows.append(&mut flying);
    }
}

fn seek(host: &mut dyn ServerHost, arrow: &mut Arrow, searches: &mut usize) {
    let entity = arrow.entity;
    let (Some(level), Some(at), Some(motion)) = (
        entity.level(&*host),
        entity.position(&*host),
        entity.velocity(&*host),
    ) else {
        return;
    };
    let gone = |target: &EntityRef| target.is_alive(&*host) != Some(true);
    if arrow.target.as_ref().is_some_and(gone) {
        arrow.target = None;
    }
    arrow.wait = arrow.wait.saturating_sub(1);
    if arrow.target.is_none() && arrow.wait == 0 && *searches < SEARCHES {
        *searches += 1;
        arrow.wait = 6;
        let [min, max] = tools::inflate([at, at], [8.25; 3]);
        arrow.target = level
            .entities_in(&*host, min, max)
            .unwrap_or_default()
            .into_iter()
            .filter(|near| host.mob(*near).is_some() && near.is_alive(&*host) == Some(true))
            .filter_map(|near| {
                let far = super::pull::distance_squared(near.position(&*host)?, at);
                Some((far, near))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, near)| near);
    }
    let Some([low, high]) = arrow.target.and_then(|target| target.bounding_box(&*host)) else {
        return;
    };
    let to = std::array::from_fn(|i| (low[i] + high[i]) / 2.0 - at[i]);
    if let Some(flame) = FLAME.get() {
        let spot = std::array::from_fn(|i| at[i] + motion[i] * 0.25);
        let mut drift = motion.map(|v| v * -0.5);
        drift[1] += 0.2;
        let look = ParticleOptions::simple(*flame);
        // A count of zero is one particle moving along `drift`.
        level.send_particles(host, &look, None, spot, drift, 1.0, 0);
    }
    let _ = entity.set_velocity(host, nature::homing(motion, to));
}
