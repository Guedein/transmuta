//! The sixteen Alchemical Bags: 104 slots each player has for each colour, whichever bag of that
//! colour they hold (`AlchemicalBag`, `AlchemicalBagAttachment`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::clicks::{self, Drag, Stack};
use super::repair;
use super::{
    ConsoleLevel, NS, SERVER_TICKS, facts, gem, held, lids, log_later, powers, pull, rings, vault,
};

/// `DyeColor`'s names, in its order.
pub const COLORS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];
pub const SLOTS: usize = clicks::BAG;

/// What a bag holds, by slot, each stack as the game saves an item. Horizon's own `ITEM_STACKS`
/// codec can't save one from a Wasm mod: it looks the item's name up without the game, and
/// refuses. The names are asked of the game before the contents are stored instead.
type Saved = Vec<Option<Compound>>;
type Contents = AttachmentType<Saved>;

fn encode(slots: &Saved) -> Result<Compound, AttachmentError> {
    let mut stacks = Vec::new();
    for (slot, stack) in slots.iter().enumerate() {
        if let Some(stack) = stack {
            let mut stack = stack.clone();
            let slot = i32::try_from(slot).map_err(|_| AttachmentError::Encode)?;
            stack.insert("Slot".into(), Tag::Int(slot));
            stacks.push(Tag::Compound(stack));
        }
    }
    Ok([("stacks".into(), Tag::List(stacks))].into())
}

fn decode(data: &Compound) -> Result<Saved, AttachmentError> {
    let mut slots = vec![None; SLOTS];
    let Some(Tag::List(stacks)) = data.get(&"stacks".into()) else {
        return Ok(slots);
    };
    for stack in stacks {
        let Tag::Compound(stack) = stack else {
            return Err(AttachmentError::Decode);
        };
        let mut stack = stack.clone();
        let Some(Tag::Int(slot)) = stack.remove(&"Slot".into()) else {
            return Err(AttachmentError::Decode);
        };
        let slot = usize::try_from(slot).ok().and_then(|n| slots.get_mut(n));
        *slot.ok_or(AttachmentError::Decode)? = Some(stack);
    }
    Ok(slots)
}

const fn contents(name: &'static str) -> Contents {
    AttachmentType {
        namespace: NS,
        name,
        default: Vec::new,
        codec: Some(AttachmentCodec { encode, decode }),
        copy_on_death: true,
        sync: false,
    }
}

/// What each colour holds, saved on the player.
static CONTENTS: [Contents; 16] = [
    contents("bag_white"),
    contents("bag_orange"),
    contents("bag_magenta"),
    contents("bag_light_blue"),
    contents("bag_yellow"),
    contents("bag_lime"),
    contents("bag_pink"),
    contents("bag_gray"),
    contents("bag_light_gray"),
    contents("bag_cyan"),
    contents("bag_purple"),
    contents("bag_blue"),
    contents("bag_brown"),
    contents("bag_green"),
    contents("bag_red"),
    contents("bag_black"),
];

fn menu_id() -> String {
    format!("{NS}:alchemical_bag")
}

/// A bag a player has open.
struct Open {
    window: i32,
    /// Whose bag it is.
    owner: u128,
    color: usize,
    /// The coloured chest it was opened with, rather than a bag in the hand.
    chest: Option<[i32; 3]>,
    /// The inventory number of the slot holding the bag: a hotbar slot, or 40 for the off hand.
    held: usize,
    drag: Drag,
    /// Its contents are still to be sent: the menu opens inside the player's own turn, when
    /// their inventory can't be read yet.
    fresh: bool,
}

static OPEN: Mutex<BTreeMap<u128, Open>> = Mutex::new(BTreeMap::new());

/// Active bands, active gems, talismans.
type Working = (usize, usize, usize);

/// How many active bands, active gems and talismans each player's bag of a colour holds, so that an unopened bag is read
/// once and not every tick. Everything that writes a bag's contents updates it.
static BANDS: Mutex<BTreeMap<(u128, usize), Working>> = Mutex::new(BTreeMap::new());
/// What a comparator reads of a bag, known with the bands.
static FULL: Mutex<BTreeMap<(u128, usize), i32>> = Mutex::new(BTreeMap::new());
/// A bag as it was at a tick, for the hoppers that ask for each slot in turn.
type Glance = (u128, usize, u32, Vec<Option<ItemStack>>);
static GLANCE: Mutex<Option<Glance>> = Mutex::new(None);

/// The bags' item keys, by colour.
static KEYS: OnceLock<Vec<ItemKey>> = OnceLock::new();

pub fn color_by_key(item: ItemKey) -> Option<usize> {
    KEYS.get()?.iter().position(|key| *key == item)
}

fn note_bands(host: &dyn Host, player: u128, color: usize, slots: &[Option<ItemStack>]) -> Working {
    let count = |active: fn(&ItemStack) -> bool| {
        slots.iter().flatten().filter(|stack| active(stack)).count()
    };
    let found = (
        count(rings::is_active_band),
        count(gem::is_active),
        count(repair::is_talisman),
    );
    if let Ok(mut all) = BANDS.lock() {
        all.insert((player, color), found);
    }
    if let Ok(mut all) = FULL.lock() {
        let parts = slots.iter().flatten().map(|stack| {
            let most = facts::of(host, stack.item()).stacks.max(1);
            f64::from(stack.count()) / f64::from(most)
        });
        let full = parts.sum::<f64>() / SLOTS as f64;
        let some = slots.iter().any(Option::is_some);
        all.insert(
            (player, color),
            (full * 14.0).floor() as i32 + i32::from(some),
        );
    }
    if let Ok(mut glance) = GLANCE.lock() {
        *glance = None;
    }
    found
}

/// The active Gems of Eternal Density and the Repair Talismans in the bag work in it.
pub fn condense(host: &mut dyn ServerHost, player: u128, color: usize) {
    let Some(mut slots) = read(host, player, color) else {
        return;
    };
    if !(gem::inside(&*host, &mut slots) | repair::inside(&*host, &mut slots)) {
        return;
    }
    match save(host, player, color, &slots) {
        Ok(()) => refresh(host, player, color),
        Err(why) => log_later(
            ConsoleLevel::Warn,
            format!("a gem in the {} bag could not work: {why}", COLORS[color]),
        ),
    }
}

/// How many active Black Hole Bands and Gems of Eternal Density, and Repair Talismans, the bag holds.
pub fn active(host: &mut dyn ServerHost, player: u128, color: usize) -> Working {
    let known = BANDS
        .lock()
        .ok()
        .and_then(|all| all.get(&(player, color)).copied());
    known.unwrap_or_else(|| {
        let slots = read(host, player, color).unwrap_or_default();
        note_bands(&*host, player, color, &slots)
    })
}

/// Puts a stack in the bag; what does not fit comes back.
pub fn take_in(
    host: &mut dyn ServerHost,
    player: u128,
    color: usize,
    stack: ItemStack,
) -> Result<Option<ItemStack>, String> {
    let slots = read(host, player, color).ok_or("its contents can't be read")?;
    let mut held: Vec<Option<Held>> = slots
        .into_iter()
        .map(|slot| slot.map(|stack| Held::of(&*host, stack)))
        .collect();
    let count = stack.count();
    let left = pull::insert(&mut held, Held::of(&*host, stack));
    if left.as_ref().is_none_or(|left| left.stack.count() < count) {
        let slots: Vec<_> = held.into_iter().map(|h| h.map(|h| h.stack)).collect();
        save(host, player, color, &slots)?;
    }
    Ok(left.map(|left| left.stack))
}

/// Shows the bag's contents again to each player who looks into it.
pub fn refresh(host: &mut dyn ServerHost, owner: u128, color: usize) {
    let seen = |(player, bag): (&u128, &Open)| {
        (bag.owner == owner && bag.color == color).then_some((*player, bag.window))
    };
    let windows: Vec<_> = OPEN
        .lock()
        .map(|open| open.iter().filter_map(seen).collect())
        .unwrap_or_default();
    if !windows.is_empty()
        && let Some(items) = read(host, owner, color)
    {
        for (player, window) in windows {
            show(host, player, window, items.clone());
        }
    }
}

/// What a comparator reads of a bag, once something read or wrote it.
pub fn fullness(owner: u128, color: usize) -> Option<i32> {
    FULL.lock().ok()?.get(&(owner, color)).copied()
}

/// What a slot of a bag holds, as it was read at this tick.
pub fn peek(
    host: &mut dyn ServerHost,
    owner: u128,
    color: usize,
    slot: usize,
) -> Option<ItemStack> {
    let now = SERVER_TICKS.load(Ordering::Relaxed);
    if let Ok(glance) = GLANCE.lock()
        && let Some((whose, which, when, slots)) = glance.as_ref()
        && (*whose, *which, *when) == (owner, color, now)
    {
        return slots.get(slot)?.clone();
    }
    let slots = read(host, owner, color)?;
    let found = slots.get(slot).cloned().flatten();
    if let Ok(mut glance) = GLANCE.lock() {
        *glance = Some((owner, color, now, slots));
    }
    found
}

/// Changes one slot of a bag, read again for it; how many items moved.
pub fn change_slot(
    host: &mut dyn ServerHost,
    owner: u128,
    color: usize,
    slot: usize,
    how: impl FnOnce(&dyn Host, &mut Option<ItemStack>) -> u32,
) -> u32 {
    if host.player(owner).is_none() {
        return 0;
    }
    let Some(mut slots) = read(host, owner, color) else {
        return 0;
    };
    let Some(at) = slots.get_mut(slot) else {
        return 0;
    };
    let moved = how(&*host, at);
    if moved == 0 || save(host, owner, color, &slots).is_err() {
        return 0;
    }
    changed_outside(owner, color);
    moved
}

/// A hopper's or a pipe's move may still be undone: what is known of the bag is read again.
fn changed_outside(owner: u128, color: usize) {
    if let Ok(mut stale) = STALE.lock() {
        stale.insert((owner, color));
    }
    if let Ok(mut bands) = BANDS.lock() {
        bands.remove(&(owner, color));
    }
    if let Ok(mut full) = FULL.lock() {
        full.remove(&(owner, color));
    }
}

/// Puts a stack in the bag from outside; how many items went in.
pub fn insert_outside(
    host: &mut dyn ServerHost,
    owner: u128,
    color: usize,
    stack: ItemStack,
) -> u32 {
    if host.player(owner).is_none() {
        return 0;
    }
    let count = stack.count();
    let left = match take_in(host, owner, color, stack) {
        Ok(left) => left.map_or(0, |left| left.count()),
        Err(_) => count,
    };
    if left < count {
        changed_outside(owner, color);
    }
    count - left
}

/// The bags a hopper changed, to be shown again at the next tick.
static STALE: Mutex<BTreeSet<(u128, usize)>> = Mutex::new(BTreeSet::new());

/// Opens the bag `color` of `owner` for `player`, out of the chest at `pos`.
pub fn open_chest(
    host: &mut dyn ServerHost,
    player: u128,
    owner: u128,
    color: usize,
    pos: [i32; 3],
) -> Option<InteractionResult> {
    let title = Text::translate(
        format!("block.{NS}.{}_advanced_alchemical_chest", COLORS[color]),
        vec![],
    );
    open_menu(host, player, title, |window| Open {
        window,
        owner,
        color,
        chest: Some(pos),
        held: held::NOTHING,
        drag: Drag::default(),
        fresh: true,
    })
}

fn open_menu(
    host: &mut dyn ServerHost,
    uuid: u128,
    title: Text,
    bag: impl FnOnce(i32) -> Open,
) -> Option<InteractionResult> {
    let player = host.player(uuid)?;
    let menu = host
        .menu_keys()
        .into_iter()
        .find(|key| key.id(&*host) == menu_id())?;
    // The window's number comes with the opening, and the slot has to be told before.
    let mut bag = bag(0);
    let told = held::message(bag.held);
    match player.open_mod_menu(host, menu, title, told, None, MenuReplace::CloseFirst) {
        Ok(window) => {
            bag.window = window?;
            if let Some(pos) = bag.chest {
                lids::watch(pos, true);
            }
            if let Ok(mut open) = OPEN.lock() {
                open.insert(uuid, bag);
            }
            Some(InteractionResult::SuccessServer)
        }
        Err(error) => {
            log_later(
                ConsoleLevel::Warn,
                format!("the bag did not open: {error:?}"),
            );
            Some(InteractionResult::Fail)
        }
    }
}

fn save(
    host: &mut dyn ServerHost,
    player: u128,
    color: usize,
    slots: &[Option<ItemStack>],
) -> Result<(), String> {
    let mut list = Saved::with_capacity(SLOTS);
    for stack in slots {
        list.push(match stack {
            Some(stack) => {
                let saved = stack.to_saved_nbt(&*host);
                Some(saved.ok_or("an item has no name to be saved under")?)
            }
            None => None,
        });
    }
    CONTENTS[color]
        .set(host, Holder::Player(player), list)
        .map_err(|error| format!("saving it: {error:?}"))?;
    note_bands(&*host, player, color, slots);
    Ok(())
}

fn color_of(host: &dyn Host, stack: &ItemStack) -> Option<usize> {
    let id = stack.item().id(host).to_string();
    let name = id.strip_prefix(NS)?.strip_prefix(':')?;
    let color = name.strip_suffix("_alchemical_bag")?;
    COLORS.iter().position(|c| *c == color)
}

struct Bag;

#[mod_api::horizon_part]
impl ItemPart for Bag {
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Consume);
        };
        let player = host.player(event.player)?;
        let color = color_of(&*host, event.stack)?;
        let held = powers::hand_slot(&*host, player, event.hand)? as usize;
        let title = Text::translate(
            format!("item.{NS}.{}_alchemical_bag", COLORS[color]),
            vec![],
        );
        let title = host.hover_name_text(event.stack).unwrap_or(title);
        open_menu(host, event.player, title, |window| Open {
            window,
            owner: event.player,
            color,
            chest: None,
            held,
            drag: Drag::default(),
            fresh: true,
        })
    }

    /// Sneaking, a bag gives its colour to a chest.
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let uuid = event.player;
        let sneaks = host.player(uuid)?.entity().is_shift_key_down(&*host);
        if sneaks != Some(true) {
            return None;
        }
        let color = color_of(&*host, event.stack)?;
        vault::recolor(host, uuid, event.pos, color)
    }
}

/// A stack with the most its item stacks to.
#[derive(Clone, PartialEq)]
pub struct Held {
    pub stack: ItemStack,
    max: u32,
}

impl Held {
    pub fn of(host: &dyn Host, stack: ItemStack) -> Self {
        let max = host.max_stack_size(stack.item()).unwrap_or(64).max(1);
        Self { stack, max }
    }

    /// The same for the server's machines, which ask again at each tick.
    pub fn known(host: &dyn Host, stack: ItemStack) -> Self {
        let max = facts::of(host, stack.item()).stacks.max(1);
        Self { stack, max }
    }
}

impl Stack for Held {
    fn count(&self) -> u32 {
        self.stack.count()
    }
    fn with(&self, count: u32) -> Self {
        let mut now = self.clone();
        let _ = now.stack.set_count(count);
        now
    }
    fn like(&self, other: &Self) -> bool {
        self.stack.same_item(&other.stack) && self.stack.same_components(&other.stack)
    }
    fn max(&self) -> u32 {
        self.max
    }
}

/// What the bag `color` of `player` holds. An unreadable save is an error, never an empty bag:
/// writing over it would lose what it kept.
pub fn read(
    host: &mut dyn ServerHost,
    player: u128,
    color: usize,
) -> Option<Vec<Option<ItemStack>>> {
    let list = match CONTENTS[color].get_existing(host, Holder::Player(player)) {
        Ok(list) => list.unwrap_or_default(),
        Err(error) => {
            log_later(
                ConsoleLevel::Warn,
                format!("the {} bag could not be read: {error:?}", COLORS[color]),
            );
            return None;
        }
    };
    let mut slots = Vec::with_capacity(SLOTS);
    for (slot, saved) in list.iter().enumerate() {
        let stack = saved
            .as_ref()
            .map(|saved| ItemStack::from_saved_nbt(&*host, saved));
        if stack == Some(None) {
            log_later(
                ConsoleLevel::Warn,
                format!(
                    "the {} bag: slot {slot} holds an unknown item",
                    COLORS[color]
                ),
            );
            return None;
        }
        slots.push(stack.flatten());
    }
    slots.resize(SLOTS, None);
    Some(slots)
}

/// Shows the bags opened since the last tick. Called each server tick.
pub fn show_opened(host: &mut dyn ServerHost) {
    let stale = STALE.lock().map(|mut stale| std::mem::take(&mut *stale));
    for (owner, color) in stale.unwrap_or_default() {
        refresh(host, owner, color);
    }
    let gone: Vec<_> = OPEN
        .lock()
        .map(|open| {
            let chests = open.iter().filter_map(|(player, bag)| {
                Some((*player, bag.window, bag.owner, bag.color, bag.chest?))
            });
            chests.collect()
        })
        .unwrap_or_default();
    for (player, window, owner, color, pos) in gone {
        if !reaches(&*host, player, owner, color, pos) {
            held::close(host, player, window);
        }
    }
    let fresh: Vec<_> = OPEN
        .lock()
        .map(|mut open| {
            open.iter_mut()
                .filter_map(|(player, bag)| {
                    std::mem::take(&mut bag.fresh)
                        .then_some((*player, bag.window, bag.owner, bag.color))
                })
                .collect()
        })
        .unwrap_or_default();
    for (player, window, owner, color) in fresh {
        match read(host, owner, color) {
            Some(items) => {
                let held = items.iter().flatten().count();
                log_later(
                    ConsoleLevel::Info,
                    format!("the {} bag opened with {held} stacks", COLORS[color]),
                );
                show(host, player, window, items);
            }
            None => held::close(host, player, window),
        }
    }
}

/// Whether `player` may still look into the bag of `owner` with the chest at `pos`.
fn reaches(host: &dyn ServerHost, player: u128, owner: u128, color: usize, pos: [i32; 3]) -> bool {
    let near = || {
        let player = host.player(player)?;
        let level = player.level(host)?;
        let from = player.entity().position(host)?;
        let away: f64 = (0..3)
            .map(|n| (from[n] - f64::from(pos[n]) - 0.5).powi(2))
            .sum();
        Some(away <= 64.0 && vault::chest_at(host, level, pos) == Some((color, owner)))
    };
    host.player(owner).is_some() && near() == Some(true)
}

fn show(host: &mut dyn ServerHost, player: u128, window: i32, items: Vec<Option<ItemStack>>) {
    if let Err(error) = host.menu_set_items(player, window, items) {
        log_later(
            ConsoleLevel::Warn,
            format!("the bag's contents were not shown: {error:?}"),
        );
    }
}

/// A click in an open bag; false when the window is not a bag's.
pub fn clicked(host: &mut dyn ServerHost, event: &MenuClickedEvent) -> bool {
    let Some((owner, color, chest, held, drag)) = OPEN.lock().ok().and_then(|open| {
        let bag = open.get(&event.uuid)?;
        (bag.window == event.window)
            .then(|| (bag.owner, bag.color, bag.chest, bag.held, bag.drag.clone()))
    }) else {
        return false;
    };
    let drag = match answer(host, event, (owner, color, chest), held, drag) {
        Ok(drag) => drag,
        Err(why) => {
            log_later(
                ConsoleLevel::Warn,
                format!("a click in the {} bag was refused: {why}", COLORS[color]),
            );
            // The player's game may have guessed something else.
            refresh(host, owner, color);
            Drag::default()
        }
    };
    if let Ok(mut open) = OPEN.lock()
        && let Some(bag) = open.get_mut(&event.uuid)
    {
        bag.drag = drag;
    }
    true
}

fn answer(
    host: &mut dyn ServerHost,
    event: &MenuClickedEvent,
    (owner, color, chest): (u128, usize, Option<[i32; 3]>),
    held: usize,
    drag: Drag,
) -> Result<Drag, String> {
    let player = host.player(event.uuid).ok_or("no player")?;
    let still = match chest {
        Some(pos) => reaches(&*host, event.uuid, owner, color, pos),
        None => {
            let bag = held::still(&*host, player, held);
            bag.and_then(|bag| color_of(&*host, &bag)) == Some(color)
        }
    };
    if !still {
        held::close(host, event.uuid, event.window);
        return Ok(Drag::default());
    }
    let slots = read(host, owner, color).ok_or("its contents can't be read")?;
    let click = (event.slot, event.button, event.mode);
    let (drag, _) = own_click(host, event, held, drag, slots, click, |host, slots| {
        save(host, owner, color, slots)
    })?;
    refresh(host, owner, color);
    Ok(drag)
}

type Slots = Vec<Option<ItemStack>>;

/// Answers a click of `event`'s player between the 104 slots `top`, their own and the cursor;
/// `keep` saves `top` when it changed. The item in slot `held` stays where it is.
pub fn own_click(
    host: &mut dyn ServerHost,
    event: &MenuClickedEvent,
    held: usize,
    drag: Drag,
    top: Slots,
    (slot, button, mode): (i32, i32, i32),
    keep: impl FnOnce(&mut dyn ServerHost, &[Option<ItemStack>]) -> Result<(), String>,
) -> Result<(Drag, Slots), String> {
    let player = host.player(event.uuid).ok_or("no player")?;
    let menu = host.menu(event.uuid, event.window).ok_or("no menu")?;
    let inventory: BTreeMap<usize, ItemStack> = player
        .inventory_slots(&*host)
        .ok_or("the inventory can't be read")?
        .into_iter()
        .map(|(slot, stack)| (slot as usize, stack))
        .collect();
    let mut slots = top;
    let own = (clicks::BAG..clicks::ALL).filter_map(clicks::inventory_slot);
    slots.extend(own.map(|n| inventory.get(&n).cloned()));
    let cursor = menu.cursor();
    let carried = cursor.stack(host);
    let wrap = |stack: Option<ItemStack>| stack.map(|stack| Held::of(&*host, stack));
    let before: Vec<Option<Held>> = slots.into_iter().map(wrap).collect();
    let carried = wrap(carried);
    let mut now = clicks::Menu {
        slots: before.clone(),
        cursor: carried.clone(),
        locked: match held {
            held::OFF_HAND => clicks::OFFHAND,
            n => clicks::hotbar_slot(n),
        },
        creative: player.has_infinite_materials(&*host) == Some(true),
        drag,
        thrown: Vec::new(),
    };
    now.click(slot, button, mode);

    // All of it is written, or nothing.
    host.transaction(|host, tx| {
        for at in clicks::BAG..clicks::ALL {
            if now.slots[at] != before[at]
                && let Some(slot) = clicks::inventory_slot(at)
            {
                let stack = now.slots[at].as_ref().map(|held| held.stack.clone());
                player
                    .set_inventory_slot(host, slot as u32, stack)
                    .map_err(|error| format!("inventory slot {slot}: {error:?}"))?;
            }
        }
        if now.cursor != carried {
            if let Some(old) = &carried {
                let item = ItemResource::of(&old.stack);
                if cursor.extract(host, tx, &item, old.count()) != old.count() {
                    return Err("the cursor kept its stack".to_string());
                }
            }
            if let Some(new) = &now.cursor {
                let item = ItemResource::of(&new.stack);
                if cursor.insert(host, tx, &item, new.count()) != new.count() {
                    return Err("the cursor took nothing".to_string());
                }
            }
        }
        if now.slots[..SLOTS] != before[..SLOTS] {
            let slots: Vec<_> = now.slots[..SLOTS]
                .iter()
                .map(|held| held.as_ref().map(|held| held.stack.clone()))
                .collect();
            keep(host, &slots)?;
        }
        for thrown in &now.thrown {
            if !matches!(
                player.drop_stack(host, thrown.stack.clone(), true),
                Ok(None)
            ) {
                return Err("nothing could be thrown".to_string());
            }
        }
        Ok(())
    })?;
    let items = now.slots[..SLOTS]
        .iter()
        .map(|held| held.as_ref().map(|held| held.stack.clone()))
        .collect();
    Ok((now.drag, items))
}

pub fn closed(event: &MenuClosedEvent) {
    if let Ok(mut open) = OPEN.lock()
        && open
            .get(&event.uuid)
            .is_some_and(|bag| bag.window == event.window)
        && let Some(bag) = open.remove(&event.uuid)
        && let Some(pos) = bag.chest
        && !open.values().any(|other| other.chest == Some(pos))
    {
        lids::watch(pos, false);
    }
}

pub fn forget_all() {
    if let Ok(mut open) = OPEN.lock() {
        open.clear();
    }
    if let Ok(mut bands) = BANDS.lock() {
        bands.clear();
    }
    if let Ok(mut full) = FULL.lock() {
        full.clear();
    }
    if let Ok(mut glance) = GLANCE.lock() {
        *glance = None;
    }
    if let Ok(mut stale) = STALE.lock() {
        stale.clear();
    }
}

struct BagMenu;

#[mod_api::horizon_part]
impl MenuPart for BagMenu {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        let bag = color_of(host, event.stack).is_some();
        held::rules(event, bag);
    }

    fn menu_slot_pickup(&self, _host: &dyn Host, event: &mut MenuSlotPickupEvent<'_>) {
        held::pickup(event);
    }

    fn menu_screen(
        &self,
        _host: &dyn ClientHost,
        _event: &mut MenuScreenEvent<'_>,
    ) -> Option<Screen> {
        Some(super::chest_screen())
    }

    fn menu_screen_draw(&self, _host: &dyn ClientHost, event: &mut MenuScreenDrawEvent<'_>) {
        super::draw_chest(event.draw, event.origin);
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let mut keys = Vec::new();
    for color in COLORS {
        let key = registrar.item_key(&format!("{NS}:{color}_alchemical_bag"));
        registrar.item_part(key, Bag);
        keys.push(key);
    }
    let _ = KEYS.set(keys);
    registrar.menu_part(&menu_id(), BagMenu);
}

#[cfg(test)]
mod tests {
    use super::super::fake::{Dice, play};
    use super::*;

    #[test]
    fn each_colour_has_its_own_contents() {
        for (color, contents) in COLORS.into_iter().zip(&CONTENTS) {
            assert_eq!(contents.name, format!("bag_{color}"));
        }
    }

    #[test]
    fn contents_are_saved_and_read_back() {
        let item = |id: &str, count| -> Compound {
            [
                ("id".into(), Tag::String(id.into())),
                ("count".into(), Tag::Int(count)),
            ]
            .into()
        };
        let mut slots: Saved = vec![None; SLOTS];
        slots[0] = Some(item("minecraft:stone", 64));
        slots[103] = Some(item("transmuta:red_matter", 3));
        assert_eq!(decode(&encode(&slots).unwrap()).unwrap(), slots);
        assert_eq!(decode(&Compound::default()).unwrap(), vec![None; SLOTS]);
    }

    #[test]
    fn no_click_in_a_bag_makes_or_loses_anything() {
        for (test, held) in [(0, 0), (1, 7), (2, held::OFF_HAND)] {
            play(0xBA6_0000 + test, |game| {
                let player = game.uuid;
                let bag = game.item("white_alchemical_bag");
                game.selected = held.min(8);
                let start = [
                    (3, game.stack("minecraft:cobblestone", 64)),
                    (9, game.stack("minecraft:cobblestone", 21)),
                    (14, game.stack("minecraft:ender_pearl", 13)),
                    (22, game.item("red_alchemical_bag")),
                    (30, game.item("white_alchemical_bag")),
                    (
                        31,
                        game.full("minecraft:shulker_box", &[game.item("minecraft:stone")]),
                    ),
                ];
                for (n, stack) in start {
                    game.put(n, Some(stack));
                }
                game.put(held, Some(bag.clone()));
                let mut inside = vec![None; SLOTS];
                inside[2] = Some(game.stack("minecraft:diamond", 40));
                save(game, player, 0, &inside).unwrap();
                let open = Open {
                    window: 1,
                    owner: player,
                    chest: None,
                    color: 0,
                    held,
                    drag: Drag::default(),
                    fresh: false,
                };
                OPEN.lock().unwrap().insert(player, open);
                let mut dice = Dice(7 + test as u32);
                let (mut moves, mut before) = (0, inside);
                for turn in 0..5_000 {
                    for event in dice.clicks(game, &[0, 1, 2, 3, 57, 103], SLOTS) {
                        game.tell(&event);
                        let what = (turn, event.slot, event.button, event.mode);
                        let inside = read(game, player, 0).unwrap();
                        let mut counts = game.counts();
                        for stack in inside.iter().flatten() {
                            let id = stack.item().id(&*game).to_string();
                            *counts.entry(id).or_default() += stack.count();
                        }
                        let all: Vec<_> = counts.iter().map(|(id, n)| (id.as_str(), *n)).collect();
                        assert_eq!(
                            all,
                            [
                                ("minecraft:cobblestone", 85),
                                ("minecraft:diamond", 40),
                                ("minecraft:ender_pearl", 13),
                                ("minecraft:shulker_box", 1),
                                ("transmuta:red_alchemical_bag", 1),
                                ("transmuta:white_alchemical_bag", 2),
                            ],
                            "{what:?}"
                        );
                        assert_eq!(game.slot(held), Some(&bag), "{what:?}");
                        moves += u32::from(inside != before);
                        before = inside;
                    }
                    if dice.below(20) == 0 {
                        game.pick_up();
                    }
                }
                assert!(moves > 500, "the clicks were too tame: {moves}");
            });
        }
    }

    #[test]
    fn a_refused_click_shows_the_bag_as_it_is() {
        play(0xBA6_0010, |game| {
            let player = game.uuid;
            game.put(0, Some(game.item("white_alchemical_bag")));
            game.put(9, Some(game.stack("minecraft:diamond", 5)));
            let mut inside = vec![None; SLOTS];
            inside[4] = Some(game.stack("minecraft:diamond", 2));
            save(game, player, 0, &inside).unwrap();
            let open = Open {
                window: 1,
                owner: player,
                chest: None,
                color: 0,
                held: 0,
                drag: Drag::default(),
                fresh: false,
            };
            OPEN.lock().unwrap().insert(player, open);
            game.writes = Some(0);
            let event = game.click(SLOTS as i32, 0, 1);
            game.tell(&event);
            assert_eq!(game.shown, inside);
            assert_eq!(game.slot(9), Some(&game.stack("minecraft:diamond", 5)));
            // Another item in the hand closes it.
            game.selected = 3;
            let event = game.click(4, 0, 0);
            game.tell(&event);
            assert!(game.window.is_none() && game.hand().is_none());
            assert!(!OPEN.lock().unwrap().contains_key(&player));
            assert_eq!(read(game, player, 0).unwrap(), inside);
        });
    }
}
