//! The Watch of Flowing Time in the game (`TimeWatch`): the time of day, and around the player
//! blocks that work faster and creatures that walk slower.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::flow::{self, Place};
use super::nature::{self, Cells};
use super::powers::{self, WATCH};
use super::rings::{self, OFF_HAND};
use super::time::{self, Flow as Course};
use super::{CHARGE_DATA, NS, custom_int, settings, tools};

/// The way the time of day goes, kept on the watch.
const COURSE: &str = "transmuta_time";
/// How many blocks around the player are looked at in a tick; all are within four.
const LOOKS: usize = 1500;
/// The most ticks given in a tick to blocks that change by themselves.
const AGINGS: usize = 4096;

static ITEM: OnceLock<ItemKey> = OnceLock::new();
static CLICKS: Mutex<Vec<(u128, Hand)>> = Mutex::new(Vec::new());
/// The ticks the mod's own machines gain at their next one.
static BONUS: Mutex<Option<Bonus>> = Mutex::new(None);
/// Those a pedestal gives them: it works among them, too late for this tick.
static NEXT: Mutex<Option<Bonus>> = Mutex::new(None);
type Bonus = HashMap<Place, u32>;
/// Whether each kind of block changes by itself.
static AGES: Mutex<Option<HashMap<BlockState, bool>>> = Mutex::new(None);
static FIELDS: Mutex<BTreeMap<u128, Field>> = Mutex::new(BTreeMap::new());
/// The players whose watch found no fuel.
static EMPTY: Mutex<BTreeSet<u128>> = Mutex::new(BTreeSet::new());

/// The blocks around a player that change by themselves.
#[derive(Default)]
struct Field {
    level: Option<LevelRef>,
    next: usize,
    found: BTreeSet<[i32; 3]>,
    turn: usize,
}

struct Watch;

#[mod_api::horizon_part]
impl ItemPart for Watch {
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(_) = host else {
            return Some(InteractionResult::Consume);
        };
        if let Ok(mut clicks) = CLICKS.lock() {
            clicks.push((event.player, event.hand));
        }
        Some(InteractionResult::SuccessServer)
    }

    fn item_bar(&self, _host: &dyn ClientHost, event: &mut ItemBarEvent<'_>) {
        *event.bar = Some(tools::bar(charge(event.stack), time::CHARGES));
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let item = registrar.item_key(&format!("{NS}:watch_of_flowing_time"));
    registrar.item_part(item, Watch);
    let _ = ITEM.set(item);
}

pub fn is_watch(item: ItemKey) -> bool {
    ITEM.get() == Some(&item)
}

pub fn charge(stack: &ItemStack) -> u8 {
    u8::try_from(custom_int(stack, CHARGE_DATA))
        .unwrap_or(0)
        .min(time::CHARGES)
}

pub fn course(stack: &ItemStack) -> Course {
    Course::of(custom_int(stack, COURSE))
}

pub fn forget_all() {
    if let Ok(mut clicks) = CLICKS.lock() {
        clicks.clear();
    }
    for bonus in [&BONUS, &NEXT] {
        if let Ok(mut bonus) = bonus.lock() {
            *bonus = None;
        }
    }
    if let Ok(mut ages) = AGES.lock() {
        *ages = None;
    }
    if let Ok(mut fields) = FIELDS.lock() {
        fields.clear();
    }
    if let Ok(mut empty) = EMPTY.lock() {
        empty.clear();
    }
}

/// The ticks the machine at `place` gains now.
pub fn bonus(place: Place) -> u32 {
    BONUS
        .lock()
        .ok()
        .and_then(|bonus| bonus.as_ref()?.get(&place).copied())
        .unwrap_or(0)
}

/// The right clicks: each changes the way time goes. Before `carried`, each tick.
pub fn tick(host: &mut dyn ServerHost) {
    let next = NEXT.lock().ok().and_then(|mut next| next.take());
    if let Ok(mut bonus) = BONUS.lock() {
        *bonus = next;
    }
    let clicks = CLICKS
        .lock()
        .map(|mut clicks| std::mem::take(&mut *clicks))
        .unwrap_or_default();
    for (player, hand) in clicks {
        let Some(player) = host.player(player) else {
            continue;
        };
        let Some(slot) = powers::hand_slot(&*host, player, hand) else {
            continue;
        };
        let Some(stack) =
            powers::in_slot(&*host, player, slot).filter(|stack| is_watch(stack.item()))
        else {
            continue;
        };
        if !settings::on(&*host, settings::TIME_WATCH) {
            let text = Text::translate(format!("time_watch.{NS}.disabled"), vec![]);
            let _ = player.action_bar(host, text);
            continue;
        }
        let next = course(&stack).next();
        let mut data = rings::custom_data(&stack);
        data.remove(&COURSE.into());
        if next != Course::Off {
            data.insert(COURSE.into(), Tag::Int(next.index()));
        }
        let Some(new) = rings::with_data(&stack, data) else {
            continue;
        };
        if player.set_inventory_slot(host, slot, Some(new)).is_ok() {
            say(host, player, next.name());
        }
    }
}

fn say(host: &mut dyn ServerHost, player: PlayerRef, what: &str) {
    rings::say(host, player, &format!("{NS}:watch_of_flowing_time"), what);
}

/// What the watches in the hotbar and the off hand do each tick.
pub fn carried(host: &mut dyn ServerHost, player: PlayerRef, inventory: &[(u32, ItemStack)]) {
    let slots: Vec<u32> = inventory
        .iter()
        .filter(|(slot, stack)| (*slot < 9 || *slot == OFF_HAND) && is_watch(stack.item()))
        .map(|(slot, _)| *slot)
        .collect();
    if slots.is_empty() || !settings::on(&*host, settings::TIME_WATCH) {
        return;
    }
    let (Some(level), Some(body)) = (player.level(&*host), player.entity().bounding_box(&*host))
    else {
        return;
    };
    let near = tools::inflate(body, [time::REACH; 3]);
    for slot in slots {
        let Some(stack) = powers::in_slot(&*host, player, slot) else {
            continue;
        };
        let charge = charge(&stack);
        turn(host, level, course(&stack), charge);
        if !rings::is_on(&stack) {
            powers::settle(host, player, slot, &stack, WATCH);
            continue;
        }
        let (ticks, slowed, cost) = time::power(charge);
        // As in ProjectE it stays on without fuel, and does nothing.
        let fed = powers::drain(host, player, slot, &stack, WATCH, cost, nature::REFILL);
        let news = EMPTY.lock().is_ok_and(|mut empty| {
            if fed {
                empty.remove(&player.uuid());
                false
            } else {
                empty.insert(player.uuid())
            }
        });
        if news {
            say(host, player, "starved");
        }
        if !fed {
            continue;
        }
        hurry_machines(host, level, near, ticks, &BONUS);
        hurry_blocks(host, player.uuid(), level, near, ticks);
        slow(host, level, near, slowed);
    }
}

/// What a watch on the pedestal at `pos` does each tick.
pub fn around(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    near: [[f64; 3]; 2],
    ticks: u32,
    slowed: f64,
) {
    if !settings::on(&*host, settings::TIME_WATCH) {
        return;
    }
    hurry_machines(host, level, near, ticks, &NEXT);
    // A number no player has: theirs all say which version they are.
    let place = pos
        .iter()
        .fold(0_u128, |all, v| all << 32 | u128::from(v.cast_unsigned()));
    hurry_blocks(host, place, level, near, ticks);
    slow(host, level, near, slowed);
}

/// Moves the time of day, unless the world's rules hold it.
fn turn(host: &mut dyn ServerHost, level: LevelRef, course: Course, charge: u8) {
    if course == Course::Off {
        return;
    }
    let runs = matches!(
        level.game_rule(&*host, "advance_time"),
        Ok(Some(GameRuleValue::Bool(true)))
    );
    // The Nether has no time of its own.
    if runs && let Some(now) = level.clock_time(&*host) {
        level.set_clock_time(host, course.moved(now, charge));
    }
}

fn add(gains: &Mutex<Option<Bonus>>, place: Place, ticks: u32) {
    if let Ok(mut bonus) = gains.lock() {
        let bonus = bonus.get_or_insert_with(HashMap::new);
        *bonus.entry(place).or_insert(0) += ticks;
    }
}

/// For the tests: a watch gives the machine at `place` so many ticks more.
#[cfg(test)]
pub fn hurry(place: Place, ticks: u32) {
    add(&BONUS, place, ticks);
}

fn hurry_machines(
    host: &mut dyn ServerHost,
    level: LevelRef,
    near: [[f64; 3]; 2],
    ticks: u32,
    gains: &Mutex<Option<Bonus>>,
) {
    let cells = Cells::of(near);
    let end = cells.max.map(|v| v + 1);
    for found in level
        .block_entities(&*host, cells.min, end)
        .unwrap_or_default()
    {
        if found.id.starts_with(NS) {
            add(gains, flow::there(level, found.pos), ticks);
            continue;
        }
        if !time::hurried(&found.id) || level.should_tick_blocks_at(&*host, found.pos) != Some(true)
        {
            continue;
        }
        let Some(entity) = host.block_entity(level, found.pos) else {
            continue;
        };
        let lit = level
            .block_state(&*host, found.pos)
            .and_then(|state| host.block_state_string(state))
            .is_some_and(|state| state.contains("lit=true"));
        let more = entity
            .data(&*host)
            .and_then(|data| time::advance(&found.id, lit, &data, ticks));
        if let Some(more) = more {
            let _ = entity.merge_data_quiet(host, more);
        }
    }
}

fn ages(host: &dyn Host, state: BlockState) -> bool {
    AGES.lock().is_ok_and(|mut ages| {
        *ages
            .get_or_insert_with(HashMap::new)
            .entry(state)
            .or_insert_with(|| {
                host.block_state_string(state)
                    .is_some_and(|state| time::ages(&state))
            })
    })
}

/// Grass, ice, copper and the like (`speedUpRandomTicks`).
fn hurry_blocks(
    host: &mut dyn ServerHost,
    owner: u128,
    level: LevelRef,
    near: [[f64; 3]; 2],
    ticks: u32,
) {
    let mut field = FIELDS
        .lock()
        .ok()
        .and_then(|mut fields| fields.remove(&owner))
        .unwrap_or_default();
    if field.level != Some(level) {
        field = Field {
            level: Some(level),
            ..Field::default()
        };
    }
    let cells = Cells::of(near);
    field
        .found
        .retain(|at| (0..3).all(|i| (cells.min[i]..=cells.max[i]).contains(&at[i])));
    for _ in 0..LOOKS {
        let Some(at) = cells.get(field.next) else {
            field.next = 0;
            break;
        };
        field.next += 1;
        let aging = level
            .block_state(&*host, at)
            .is_some_and(|state| ages(&*host, state));
        if aging {
            field.found.insert(at);
        } else {
            field.found.remove(&at);
        }
    }
    let all: Vec<[i32; 3]> = field.found.iter().copied().collect();
    let most = (AGINGS / ticks.max(1) as usize).min(all.len());
    for n in 0..most {
        let at = all[(field.turn + n) % all.len()];
        for _ in 0..ticks {
            level.block_random_tick(host, at);
        }
    }
    field.turn = if all.is_empty() {
        0
    } else {
        (field.turn + most) % all.len()
    };
    if let Ok(mut fields) = FIELDS.lock() {
        fields.insert(owner, field);
    }
}

fn slow(host: &mut dyn ServerHost, level: LevelRef, [min, max]: [[f64; 3]; 2], left: f64) {
    for entity in level.entities_in(&*host, min, max).unwrap_or_default() {
        if host.mob(entity).is_none() {
            continue;
        }
        if let Some([x, y, z]) = entity.velocity(&*host)
            && (x != 0.0 || z != 0.0)
        {
            entity.set_velocity(host, [x * left, y, z * left]);
        }
    }
}
