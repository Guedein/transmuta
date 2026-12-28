//! The Dark and Red Matter Furnaces (`DMFurnaceBlockEntity`, `RMFurnaceBlockEntity`): they smelt
//! much faster, keep a store of what goes in and comes out, make more of ores, burn the EMC of a
//! Klein Star or of a relay as well as fuel, and draw from and fill the chests above and below.

use std::collections::HashSet;
use std::sync::{Mutex, RwLock};

use mod_api::*;

use super::bags::Held;
use super::clicks::Stack;
use super::flow::{self, Machine, Place};
use super::{
    ConsoleLevel, Did, NS, REMAINDERS, draw_picture, hurried, item_ids, item_key, klein, log_later,
    long, read_emc, slot, tag_members, ticked,
};

/// What tells the two furnaces apart.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kind {
    name: &'static str,
    /// The places for what goes in, and as many for what comes out.
    size: usize,
    /// Ticks for an item that takes a furnace ten seconds.
    ticks: u32,
    /// Fuel lasts this many times as many items.
    bonus: u32,
    /// The chance that an ore gives twice as much.
    doubles: f32,
}

const DARK: Kind = Kind {
    name: "dm_furnace",
    size: 9,
    ticks: 10,
    bonus: 3,
    doubles: 0.5,
};
const RED: Kind = Kind {
    name: "rm_furnace",
    size: 13,
    ticks: 3,
    bonus: 4,
    doubles: 1.0,
};

pub const NAMES: [&str; 2] = [DARK.name, RED.name];

/// The EMC a tick of burning takes, and what a furnace holds at most.
pub const COST: u64 = 2;
pub const ROOM: u64 = 64;
/// The ticks a furnace takes for an item, which burn times count in.
const STANDARD: u32 = 200;
/// The ticks a furnace looks lit after burning EMC: more than the ten one collector needs.
const GLOW: u32 = 20;
/// The slots: the fuel, what goes in (the first is smelted), what comes out (the last must have
/// room).
const FUEL: usize = 0;
const INPUT: usize = 1;

impl Kind {
    fn output(self) -> usize {
        INPUT + self.size
    }

    fn slots(self) -> usize {
        INPUT + 2 * self.size
    }

    fn burn_ticks(self, burn: u32) -> u32 {
        burn.saturating_mul(self.ticks) / STANDARD * self.bonus
    }

    fn cook_ticks(self, time: u32) -> u32 {
        time.saturating_mul(self.ticks).div_ceil(STANDARD).max(1)
    }
}

/// What a furnace may be given, worked out again when the data packs are read.
struct Known {
    smelts: HashSet<ItemKey>,
    burns: HashSet<ItemKey>,
    ores: HashSet<ItemKey>,
    raw: HashSet<ItemKey>,
}

static KNOWN: RwLock<Option<Known>> = RwLock::new(None);
/// The players who took from a furnace, to be paid its experience.
static TAKEN: Mutex<Vec<([i32; 3], u128)>> = Mutex::new(Vec::new());

/// Reads what can be smelted and burnt.
pub fn learn(host: &dyn Host) {
    let keys = |ids: Vec<String>| -> HashSet<ItemKey> {
        ids.iter().filter_map(|id| item_key(host, id)).collect()
    };
    let mut smelts = HashSet::new();
    for recipe in host.recipes_of_type("minecraft:smelting").iter() {
        for ingredient in &recipe.ingredients {
            smelts.extend(keys(item_ids(host, ingredient)));
        }
    }
    let burns = host
        .item_ids()
        .iter()
        .filter_map(|id| host.item_key(id))
        .filter(|item| host.item_burn_time(*item).is_some_and(|burn| burn > 0))
        .collect();
    let known = Known {
        smelts,
        burns,
        ores: keys(tag_members(host, "c:ores")),
        raw: keys(tag_members(host, "c:raw_materials")),
    };
    if let Ok(mut slot) = KNOWN.write() {
        *slot = Some(known);
    }
}

fn known(ask: impl Fn(&Known) -> bool) -> Option<bool> {
    KNOWN.read().ok()?.as_ref().map(ask)
}

fn is_fuel(stack: &ItemStack) -> Option<bool> {
    if klein::held(stack).is_some() {
        return Some(true);
    }
    if let Some(lit) = super::endless::lights(stack) {
        return Some(lit);
    }
    known(|known| known.burns.contains(&stack.item()))
}

/// Whether `stack` may be put in `slot`; none when nothing is known yet.
fn takes(kind: Kind, slot: usize, stack: &ItemStack) -> Option<bool> {
    if slot == FUEL {
        is_fuel(stack)
    } else if slot < kind.output() {
        known(|known| known.smelts.contains(&stack.item()))
    } else {
        Some(false)
    }
}

fn double_chance(kind: Kind, item: ItemKey) -> f32 {
    let of = |ask: fn(&Known) -> &HashSet<ItemKey>| known(|k| ask(k).contains(&item));
    if of(|known| &known.ores) == Some(true) {
        kind.doubles
    } else if of(|known| &known.raw) == Some(true) {
        kind.doubles * 2.0 / 3.0
    } else {
        0.0
    }
}

/// Puts `stack` with its like, then in the first empty places; what did not fit comes back
/// (`ItemHandlerHelper.insertItemStacked`).
fn stow<S: Stack>(slots: &mut [Option<S>], stack: S) -> Option<S> {
    let mut left = stack.count();
    for held in slots.iter_mut().flatten() {
        if held.like(&stack) {
            let moved = left.min(held.max().saturating_sub(held.count()));
            if moved > 0 {
                *held = held.with(held.count() + moved);
                left -= moved;
            }
        }
        if left == 0 {
            return None;
        }
    }
    for place in slots.iter_mut().filter(|place| place.is_none()) {
        let moved = left.min(stack.max());
        *place = Some(stack.with(moved));
        left -= moved;
        if left == 0 {
            return None;
        }
    }
    Some(stack.with(left))
}

/// Moves everything to the front, like with like (`ItemHelper.compactInventory`).
fn compact<S: Stack>(slots: &mut [Option<S>]) {
    let all: Vec<S> = slots.iter_mut().filter_map(Option::take).collect();
    for stack in all {
        stow(slots, stack);
    }
}

/// Whether `result` may be made: the last place of `out` is empty or has room for it.
fn has_room<S: Stack>(out: &[Option<S>], result: &S) -> bool {
    out.last().is_some_and(|last| match last {
        None => true,
        Some(last) => last.like(result) && last.count() + result.count() <= last.max(),
    })
}

fn number(nbt: &Compound, name: &str) -> u32 {
    match nbt.get(&name.into()) {
        Some(Tag::Int(n)) => u32::try_from(*n).unwrap_or(0),
        _ => 0,
    }
}

fn int(value: u32) -> Tag {
    Tag::Int(i32::try_from(value).unwrap_or(i32::MAX))
}

fn used(nbt: &Compound, name: &str) -> Compound {
    match nbt.get(&name.into()) {
        Some(Tag::Compound(used)) => used.clone(),
        _ => Compound::new(),
    }
}

/// The experience of `count` items at `each`: the part left over is a chance of one more.
fn experience(count: u32, each: f32, roll: f32) -> u32 {
    let all = count as f32 * each;
    all.floor() as u32 + u32::from(roll < all.fract())
}

/// Gives a player who took from the furnace its recipes and their experience.
fn pay(host: &mut dyn ServerHost, uuid: u128, nbt: &mut Compound) {
    let (counts, each) = (used(nbt, "recipes_used"), used(nbt, "recipes_experience"));
    let Some(player) = host.player(uuid).filter(|_| !counts.is_empty()) else {
        return;
    };
    let (Some(level), Some([x, y, z])) = (player.level(&*host), player.entity().position(&*host))
    else {
        return;
    };
    let mut ids = Vec::new();
    for id in counts.keys() {
        let Ok(id) = id.to_string() else {
            continue;
        };
        let each = f32::from_bits(number(&each, &id));
        let roll = level
            .with_random(host, |random| random.next_float())
            .unwrap_or(1.0);
        let amount = experience(number(&counts, &id), each, roll);
        if amount > 0 {
            level.award_experience(host, x, y, z, amount);
        }
        ids.push(id);
    }
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    player.award_recipes(host, &ids);
    nbt.remove(&"recipes_used".into());
    nbt.remove(&"recipes_experience".into());
}

fn count_recipe(nbt: &mut Compound, made: &RecipeMatch) {
    let id = made.recipe.to_string();
    let mut counts = used(nbt, "recipes_used");
    let count = number(&counts, &id).saturating_add(1);
    counts.insert(id.as_str().into(), int(count));
    nbt.insert("recipes_used".into(), Tag::Compound(counts));
    let mut each = used(nbt, "recipes_experience");
    each.insert(id.as_str().into(), int(made.experience.max(0.0).to_bits()));
    nbt.insert("recipes_experience".into(), Tag::Compound(each));
}

/// One tick's work (`DMFurnaceBlockEntity.tickServer`).
fn work(
    host: &mut dyn ServerHost,
    event: &mut BlockEntityTickEvent<'_>,
    place: Place,
    kind: Kind,
) -> Did {
    let pos = event.pos;
    // Its level is known after its first tick.
    let level = flow::of(place, |me| me.level);
    let Some(level) = level.filter(|_| event.entity.items.len() >= kind.slots()) else {
        return Did::Nothing;
    };
    let takers: Vec<u128> = TAKEN
        .lock()
        .map(|mut taken| {
            let mine = taken
                .iter()
                .filter(|(at, _)| *at == pos)
                .map(|(_, who)| *who);
            let mine = mine.collect();
            taken.retain(|(at, _)| *at != pos);
            mine
        })
        .unwrap_or_default();
    let old_nbt = event.entity.nbt.clone();
    let old_data = event.entity.data.clone();
    let before: Vec<Option<Held>> = event
        .entity
        .items
        .iter()
        .map(|stack| stack.clone().map(|stack| Held::known(&*host, stack)))
        .collect();
    let mut nbt = old_nbt.clone();
    for taker in takers {
        pay(host, taker, &mut nbt);
    }

    let mut slots = before.clone();
    let mut lit = number(&nbt, "burn_time").saturating_sub(1);
    let mut lit_for = number(&nbt, "burn_time_total");
    let mut cooked = number(&nbt, "cook_time");
    let mut emc = (read_emc(&nbt) + flow::of(place, Machine::take)).min(ROOM);
    compact(&mut slots[INPUT..kind.output()]);
    compact(&mut slots[kind.output()..kind.slots()]);

    // Another item than the last time starts from nothing.
    let smelting = slots[INPUT].as_ref().map(|held| held.stack.clone());
    let id = smelting
        .as_ref()
        .map_or(String::new(), |stack| stack.item().id(&*host).to_string());
    if used_name(&nbt) != id {
        cooked = 0;
        nbt.insert("cooking".into(), Tag::String(id.as_str().into()));
    }
    let made = smelting.as_ref().and_then(|stack| {
        let mut one = stack.clone();
        one.set_count(1).ok()?;
        let smelting = Identifier::parse("minecraft:smelting").ok()?;
        level
            .recipe_for(&*host, &smelting, &RecipeInput::Single(one))
            .ok()?
    });
    let result = made
        .as_ref()
        .map(|made| Held::known(&*host, made.output.clone()));
    let needed = kind.cook_ticks(made.as_ref().map_or(STANDARD, |made| made.processing_time));
    let able = result
        .as_ref()
        .is_some_and(|result| has_room(&slots[kind.output()..kind.slots()], result));

    if able
        && let Some((star, got)) = slots[FUEL]
            .as_ref()
            .filter(|fuel| klein::held(&fuel.stack).is_some_and(|emc| emc >= COST))
            .and_then(|fuel| klein::draw(&fuel.stack, COST))
    {
        emc += got;
        slots[FUEL] = Some(Held::known(&*host, star));
    }
    // ProjectE burns it with nothing to smelt as well, which makes the furnace blink.
    let powered = able && emc >= COST;
    if powered {
        emc -= COST;
        lit = 1;
    }
    if able {
        if lit == 0
            && let Some(fuel) = slots[FUEL].clone()
        {
            let burn = super::endless::burn(&*host, &fuel.stack)
                .or_else(|| host.item_burn_time(fuel.stack.item()))
                .unwrap_or(0);
            lit = kind.burn_ticks(u32::try_from(burn).unwrap_or(0));
            lit_for = lit;
            if lit > 0 {
                slots[FUEL] = if let Some(left) = super::endless::after_burning(&*host, &fuel.stack)
                {
                    Some(Held::known(&*host, left))
                } else if fuel.count() > 1 {
                    Some(fuel.with(fuel.count() - 1))
                } else {
                    let id = fuel.stack.item().id(&*host).to_string();
                    let left = REMAINDERS.iter().find(|(from, _)| *from == id);
                    left.and_then(|(_, left)| item_key(&*host, left))
                        .map(|item| Held::known(&*host, ItemStack::of(item)))
                };
            }
        }
        if lit > 0 {
            cooked += 1;
            if cooked >= needed
                && let (Some(made), Some(result), Some(input)) =
                    (&made, &result, slots[INPUT].clone())
            {
                cooked = 0;
                let chance = double_chance(kind, input.stack.item());
                let twice = chance > 0.0
                    && level.with_random(host, |random| random.next_float() < chance) == Some(true);
                let out = result.with(result.count() * if twice { 2 } else { 1 });
                stow(&mut slots[kind.output()..kind.slots()], out);
                // A wet sponge fills a bucket left with the fuel.
                if id == "minecraft:wet_sponge"
                    && slots[FUEL]
                        .as_ref()
                        .is_some_and(|fuel| fuel.stack.item().id(&*host) == "minecraft:bucket")
                    && let Some(water) = item_key(&*host, "minecraft:water_bucket")
                {
                    slots[FUEL] = Some(Held::known(&*host, ItemStack::of(water)));
                }
                slots[INPUT] = (input.count() > 1).then(|| input.with(input.count() - 1));
                count_recipe(&mut nbt, made);
            }
        }
    } else {
        cooked = 0;
    }

    let glow = glowing(number(&nbt, "glow"), powered, lit > 0, able);
    nbt.insert("glow".into(), int(glow));
    nbt.insert("burn_time".into(), int(lit));
    nbt.insert("burn_time_total".into(), int(lit_for));
    nbt.insert("cook_time".into(), int(cooked));
    nbt.insert("emc".into(), long(emc));
    // It takes no more a tick than it burns.
    flow::of(place, |me| me.holds(emc, ROOM.min(emc + COST)));
    let shown = if glow > 0 && able { cooked + 1 } else { cooked };
    let data = vec![
        flame(lit.max(glow.min(1)), lit_for.max(kind.ticks)),
        arrow(shown, needed),
    ];
    if slots == before && nbt == old_nbt && data == old_data {
        return Did::Nothing;
    }
    let fields = &mut *event.entity;
    fields.items = slots
        .into_iter()
        .map(|held| held.map(|held| held.stack))
        .collect();
    fields.nbt = nbt;
    fields.data = data;
    Did::Changed
}

fn used_name(nbt: &Compound) -> String {
    match nbt.get(&"cooking".into()) {
        Some(Tag::String(id)) => id.to_string().unwrap_or_default(),
        _ => String::new(),
    }
}

/// For how long a furnace still looks lit. A collector gives less than a tick of burning takes:
/// between two of them the furnace goes on looking lit as long as it has something to smelt.
fn glowing(before: u32, powered: bool, lit: bool, able: bool) -> u32 {
    if powered {
        GLOW
    } else if lit {
        before.max(1)
    } else if able {
        before.saturating_sub(1)
    } else {
        0
    }
}

/// How high the flame is drawn, of 14; 0 when nothing burns.
fn flame(lit: u32, of: u32) -> i32 {
    if lit == 0 {
        return 0;
    }
    let part = (lit as f32 / of as f32).min(1.0);
    (part * 11.0).ceil() as i32 + 1
}

const SCREEN_HEIGHT: f32 = 185.0;
/// Three tongues of flame on a bar, in a square of 14.
const FLAME: [[f32; 4]; 7] = [
    [1.0, 4.0, 2.0, 8.0],
    [2.0, 1.0, 1.0, 3.0],
    [6.0, 4.0, 2.0, 8.0],
    [7.0, 1.0, 1.0, 3.0],
    [11.0, 4.0, 2.0, 8.0],
    [12.0, 1.0, 1.0, 3.0],
    [0.0, 13.0, 14.0, 1.0],
];

/// The shaft and the head of the arrow, in 24 by 16.
pub fn arrow_shape() -> Vec<[f32; 4]> {
    let mut parts = vec![[1.0, 6.0, 14.0, 4.0]];
    for i in 0..8u8 {
        let i = f32::from(i);
        parts.push([15.0 + i, i, 1.0, 16.0 - 2.0 * i]);
    }
    parts
}

/// How far the arrow is drawn, of 24.
fn arrow(cooked: u32, of: u32) -> i32 {
    let part = (cooked as f32 / of as f32).min(1.0);
    (part * 24.0).ceil() as i32
}

// ---------------------------------------------------------------------------------------------
// After its tick: its light, and the chests above and below.
// ---------------------------------------------------------------------------------------------

pub type Items = Capability<dyn ResourceHandler<ItemResource>>;

/// The items of the block at `at`, unless it is a hopper, which goes at its own pace.
fn neighbour(
    host: &mut dyn ServerHost,
    level: LevelRef,
    at: [i32; 3],
    side: Direction,
) -> Option<Items> {
    let kind = host.block_entity(level, at)?.kind(&*host)?;
    if kind.id(&*host) == "minecraft:hopper" {
        return None;
    }
    level.capability(host, &ITEMS, at, Some(side))
}

/// Moves what it can of `from`'s place `index` to the places `into` of `to`.
fn carry(
    host: &mut dyn ServerHost,
    (from, index): (&Items, usize),
    (to, into): (&Items, std::ops::Range<usize>),
    what: &ItemResource,
) {
    let amount = from.amount(host, index);
    let _ = host.transaction(|host, tx| {
        let mut moved = 0;
        // With its like first, then in the empty places.
        for empty in [false, true] {
            for place in into.clone() {
                if moved < amount && to.resource(host, place).is_none() == empty {
                    moved += to.insert(host, tx, place, what, amount - moved);
                }
            }
        }
        if from.extract(host, tx, index, what, moved) == moved {
            Ok(())
        } else {
            Err(())
        }
    });
}

fn exchange(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], kind: Kind) {
    let [x, y, z] = pos;
    let above = neighbour(host, level, [x, y + 1, z], Direction::Down);
    let below = neighbour(host, level, [x, y - 1, z], Direction::Up);
    if above.is_none() && below.is_none() {
        return;
    }
    let Some(own) = level.capability(host, &ITEMS, pos, None) else {
        return;
    };
    if let Some(below) = below {
        let size = below.size(host);
        for index in kind.output()..kind.slots() {
            if let Some(what) = own.resource(host, index) {
                carry(host, (&own, index), (&below, 0..size), &what);
            }
        }
    }
    if let Some(above) = above {
        for index in 0..above.size(host) {
            let Some(what) = above.resource(host, index) else {
                continue;
            };
            let into = if is_fuel(what.as_stack()) == Some(true) {
                FUEL..INPUT
            } else if takes(kind, INPUT, what.as_stack()) == Some(true) {
                INPUT..kind.output()
            } else {
                continue;
            };
            carry(host, (&above, index), (&own, into), &what);
        }
    }
}

struct Furnace(Kind);

/// For the tests: the two furnaces, by name, with their number of slots.
#[cfg(test)]
pub fn parts() -> [(&'static str, impl BlockEntityPart, usize); 2] {
    [DARK, RED].map(|kind| (kind.name, Furnace(kind), kind.slots()))
}

#[mod_api::horizon_part]
impl BlockPart for Furnace {}

#[mod_api::horizon_part]
impl BlockEntityPart for Furnace {
    fn block_entity_ticks(&self, _host: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        hurried(host, event, |host, event, place| {
            work(host, event, place, self.0)
        });
    }

    fn block_entity_tick_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut BlockEntityTickPostEvent<'_>,
    ) {
        let entity = event.entity;
        let Some((level, place)) = ticked(&*host, entity) else {
            return;
        };
        let pos = place.1;
        flow::of(place, |me| me.level = Some(level));
        let lit = entity
            .data(&*host)
            .is_some_and(|nbt| number(&nbt, "glow") > 0);
        if let Some(now) = host.block_state_string(event.state) {
            let (is, was) = if lit {
                ("lit=true", "lit=false")
            } else {
                ("lit=false", "lit=true")
            };
            if now.contains(was)
                && let Some(state) = host.block_state_id(&now.replace(was, is))
            {
                let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
                if let Err(error) = level.set_block(host, pos, state, flags) {
                    log_later(
                        ConsoleLevel::Warn,
                        format!("a furnace did not change its light: {error:?}"),
                    );
                }
            }
        }
        exchange(host, level, pos, self.0);
    }

    /// Hoppers put in only what burns or smelts.
    fn can_place_item(&self, event: &mut CanPlaceItemEvent<'_>) -> Option<bool> {
        takes(self.0, event.slot as usize, event.stack)
    }

    fn screen(&self, _host: &dyn Host, _event: &mut ScreenEvent<'_>) -> Option<Screen> {
        let red = self.0 == RED;
        let columns = if red { 3 } else { 2 };
        let (fuel, left, out, store) = if red {
            (72.0, 18.0, 132.0, 154.0)
        } else {
            (57.0, 21.0, 117.0, 139.0)
        };
        let place = |x: f32, i: usize, j: usize| slot(x + i as f32 * 18.0, 17.0 + j as f32 * 18.0);
        let mut slots = vec![slot(fuel, 62.0), slot(fuel, 26.0)];
        for i in (0..columns).rev() {
            slots.extend((0..4).rev().map(|j| place(left, i, j)));
        }
        // What comes out is numbered from the far end to the big slot.
        let mut made = vec![slot(out, 44.0)];
        for i in 0..columns {
            made.extend((0..4).map(|j| place(store, i, j)));
        }
        slots.extend(made.into_iter().rev());
        Some(Screen {
            width: if red { 223.0 } else { 194.0 },
            height: SCREEN_HEIGHT,
            slots,
            inventory_y: 94.0,
            inventory_x: if red { 31.0 } else { 17.0 },
            own_labels: true,
            own_background: true,
            ..Default::default()
        })
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        let draw = &mut *event.draw;
        let (key, width, [title, fire, arrow], [empty, low, tip]) = if self.0 == RED {
            let colors = [0xFF60_2C2C, 0xFFFF_B020, 0xFFFF_5010];
            ("red", 223.0, [83.0, 73.0, 95.0], colors)
        } else {
            let colors = [0xFF4A_3A60, 0xFFFF_90E0, 0xFFE0_30C0];
            ("dark", 194.0, [65.0, 57.0, 81.0], colors)
        };
        draw_picture(draw, self.0.name, event.origin, [width, SCREEN_HEIGHT]);
        let words = host
            .translate(&format!("gui.{NS}.{key}_matter_furnace.shortname"))
            .unwrap_or_default();
        draw.text(&words, [ox + title, oy + 15.0], 0xFFF0_E4F0, false);
        let part = |i: usize, most: f32| {
            let shown = event.data.get(i).copied().unwrap_or(0) as f32;
            shown.clamp(0.0, most)
        };
        // The empty shapes, then over them as far as each has gone: up for the flame, to the
        // right for the arrow.
        let up = 14.0 - part(0, 14.0);
        for [x, y, w, h] in FLAME {
            let (x, bottom) = (ox + fire + x, y + h);
            draw.fill([x, oy + 45.0 + y, w, h], empty);
            let y = y.max(up);
            if y < bottom {
                draw.fill_gradient([x, oy + 45.0 + y, w, bottom - y], tip, low);
            }
        }
        let far = part(1, 24.0);
        for [x, y, w, h] in arrow_shape() {
            let at = [ox + arrow + x, oy + 43.0 + y];
            draw.fill([at[0], at[1], w, h], empty);
            let done = (far - x).min(w);
            if done > 0.0 {
                draw.fill([at[0], at[1], done, h], low);
            }
        }
    }
}

struct FurnaceMenu(Kind);

#[mod_api::horizon_part]
impl MenuPart for FurnaceMenu {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main || event.slot >= self.0.slots() {
            return;
        }
        if known(|_| true).is_none() {
            learn(host);
        }
        if takes(self.0, event.slot, event.stack) == Some(false) {
            event.may_place = false;
        }
    }

    /// A player takes what was made: the next tick pays them. Horizon does not tell
    /// `menu_slot_take` for the menu of a mod's block; this is asked as the click begins.
    fn menu_slot_pickup(&self, _host: &dyn Host, event: &mut MenuSlotPickupEvent<'_>) {
        let made = match event.container {
            MenuContainer::Main => event.slot >= self.0.output() && event.slot < self.0.slots(),
            MenuContainer::Result => true,
            _ => false,
        };
        if let (true, Some(pos), Some(player)) = (made, event.context.pos, event.context.player)
            && let Ok(mut taken) = TAKEN.lock()
            && !taken.contains(&(pos, player))
        {
            taken.push((pos, player));
        }
    }
}

pub fn forget_all() {
    if let Ok(mut taken) = TAKEN.lock() {
        taken.clear();
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    for kind in [DARK, RED] {
        let id = format!("{NS}:{}", kind.name);
        let block = registrar.block_key(&id);
        let given: Vec<usize> = (INPUT..kind.output()).collect();
        let made: Vec<usize> = (kind.output()..kind.slots()).collect();
        let sides: Vec<usize> = std::iter::once(FUEL).chain(made.clone()).collect();
        registrar.block_container(
            &block,
            ModContainer {
                slots: kind.slots(),
                // Down, up, and the four sides.
                faces: std::array::from_fn(|face| match face {
                    0 => made.clone(),
                    1 => given.clone(),
                    _ => sides.clone(),
                }),
                inputs: (FUEL..kind.output()).collect(),
                outputs: made,
                menu: Some(id.clone()),
            },
        );
        let entity = registrar
            .block_entity_type(kind.name)
            .blocks(&[kind.name])
            .build();
        if let Err(error) = registrar.block_entity_part(&entity, Furnace(kind)) {
            log_later(
                ConsoleLevel::Warn,
                format!("{} part refused: {error:?}", kind.name),
            );
        }
        registrar.menu_part(&id, FurnaceMenu(kind));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Pile(char, u32);

    impl Stack for Pile {
        fn count(&self) -> u32 {
            self.1
        }
        fn with(&self, count: u32) -> Self {
            Self(self.0, count)
        }
        fn like(&self, other: &Self) -> bool {
            self.0 == other.0
        }
        fn max(&self) -> u32 {
            64
        }
    }

    #[test]
    fn a_furnace_keeps_its_items_together() {
        let mut slots = [
            None,
            Some(Pile('a', 40)),
            Some(Pile('b', 1)),
            Some(Pile('a', 30)),
            None,
        ];
        compact(&mut slots);
        let expected = [
            Some(Pile('a', 64)),
            Some(Pile('b', 1)),
            Some(Pile('a', 6)),
            None,
            None,
        ];
        assert_eq!(slots, expected);
        let mut full = [Some(Pile('a', 60))];
        assert_eq!(stow(&mut full, Pile('a', 10)), Some(Pile('a', 6)));
    }

    #[test]
    fn a_furnace_stops_when_its_last_place_is_taken() {
        let one = Pile('a', 1);
        assert!(has_room(&[Some(Pile('b', 64)), None], &one));
        assert!(has_room(&[None, Some(Pile('a', 63))], &one));
        assert!(!has_room(&[None, Some(Pile('a', 64))], &one));
        assert!(!has_room(&[None, Some(Pile('b', 1))], &one));
    }

    #[test]
    fn matter_furnaces_are_fast_and_sparing() {
        // An item in half a second or three ticks, and coal for 24 or 32 of them.
        assert_eq!((DARK.cook_ticks(200), RED.cook_ticks(200)), (10, 3));
        assert_eq!(DARK.burn_ticks(1600) / DARK.cook_ticks(200), 24);
        assert_eq!(RED.burn_ticks(1600) / RED.cook_ticks(200), 32);
        assert_eq!(DARK.slots(), 19);
        assert_eq!(RED.slots(), 27);
    }

    #[test]
    fn the_experience_left_over_is_a_chance() {
        assert_eq!(experience(10, 0.7, 0.9), 7);
        assert_eq!(experience(1, 0.7, 0.5), 1);
        assert_eq!(experience(1, 0.7, 0.9), 0);
    }

    #[test]
    fn a_furnace_on_little_emc_does_not_blink() {
        // One collector MK1 gives a tick of burning every ten.
        let mut glow = 0;
        for tick in 0..100 {
            glow = glowing(glow, tick % 10 == 0, false, true);
            assert!(glow > 0);
        }
        // Nothing left to smelt: out at once, unless fuel still burns.
        assert_eq!(glowing(glow, false, false, false), 0);
        assert!(glowing(0, false, true, false) > 0);
        // No more EMC: out after a second.
        let mut left = GLOW;
        for _ in 0..GLOW {
            left = glowing(left, false, false, true);
        }
        assert_eq!(left, 0);
    }

    #[test]
    fn the_flame_and_the_arrow_fill_their_pictures() {
        assert_eq!((flame(0, 240), flame(1, 240), flame(240, 240)), (0, 2, 12));
        assert_eq!((arrow(0, 10), arrow(10, 10), arrow(12, 10)), (0, 24, 24));
    }
}
