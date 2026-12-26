//! The Gem of Eternal Density in the game (`GemEternalDensity`, `EternalDensityContainer`): it
//! turns what is worth little around it into iron, gold, diamonds or matter. The Void Ring
//! (`VoidRing`) is one that also pulls items as a Black Hole Band, and teleports.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::bags::{self, Held};
use super::clicks::{self, Drag, Stack};
use super::density::{self, Diet};
use super::rings;
use super::{ConsoleLevel, NS, custom_int, held, item_key, log_later, server_values, unit_value};

/// What the gem makes (`GemMode`).
const TARGETS: [&str; 5] = [
    "minecraft:iron_ingot",
    "minecraft:gold_ingot",
    "minecraft:diamond",
    "transmuta:dark_matter",
    "transmuta:red_matter",
];
const TARGET: &str = "transmuta_target";
/// Set when the listed items are the only ones eaten.
const ONLY: &str = "transmuta_only";
const LIST: &str = "transmuta_list";
/// What was eaten since something was last made, given back when the gem is turned off: each
/// kind once, with how many.
const EATEN: &str = "transmuta_eaten";
const LISTED: usize = 9;
/// The button that changes what the list means, on the screen.
const BUTTON: [f32; 4] = [62.0, 4.0, 52.0, 18.0];
const BUTTON_ID: i32 = 1;

/// The Void Ring's reach on a block, and in the air.
const REACH: [f64; 2] = [64.0, 32.0];
/// Ticks between two of its teleports.
const REST: i32 = 10;

pub(super) static ITEM: OnceLock<ItemKey> = OnceLock::new();
pub(super) static VOID: OnceLock<ItemKey> = OnceLock::new();
/// The players who turn their gem on or off, and with which hand.
static TOGGLES: Mutex<Vec<(u128, Hand)>> = Mutex::new(Vec::new());

/// A gem a player has open.
struct Open {
    window: i32,
    /// The inventory number of the gem's slot: a hotbar slot, or 40 for the off hand.
    held: usize,
    drag: Drag,
    fresh: bool,
}
static OPEN: Mutex<BTreeMap<u128, Open>> = Mutex::new(BTreeMap::new());

/// The gem, or the Void Ring, which does all the gem does.
pub fn is_gem(item: ItemKey) -> bool {
    ITEM.get() == Some(&item) || is_void(item)
}

pub fn is_void(item: ItemKey) -> bool {
    VOID.get() == Some(&item)
}

pub fn is_active(stack: &ItemStack) -> bool {
    is_gem(stack.item()) && rings::is_on(stack)
}

fn target_index(stack: &ItemStack) -> usize {
    usize::try_from(custom_int(stack, TARGET))
        .ok()
        .filter(|n| *n < TARGETS.len())
        .unwrap_or(0)
}

/// The name of what the gem makes.
pub fn target_name(stack: &ItemStack) -> Text {
    let id = TARGETS[target_index(stack)].replace(':', ".");
    Text::translate(format!("item.{id}"), vec![])
}

fn only_listed(stack: &ItemStack) -> bool {
    rings::custom_data(stack).contains_key(&ONLY.into())
}

fn list(host: &dyn Host, stack: &ItemStack) -> Vec<ItemStack> {
    let Some(Tag::List(list)) = rings::custom_data(stack).remove(&LIST.into()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|saved| match saved {
            Tag::Compound(saved) => ItemStack::from_saved_nbt(host, saved),
            _ => None,
        })
        .take(LISTED)
        .collect()
}

fn with_list(host: &dyn Host, stack: &ItemStack, list: &[ItemStack]) -> Option<ItemStack> {
    let mut data = rings::custom_data(stack);
    data.remove(&LIST.into());
    if !list.is_empty() {
        let saved: Option<Vec<Tag>> = list
            .iter()
            .map(|stack| stack.to_saved_nbt(host).map(Tag::Compound))
            .collect();
        data.insert(LIST.into(), Tag::List(saved?));
    }
    rings::with_data(stack, data)
}

fn same(a: &ItemStack, b: &ItemStack) -> bool {
    a.same_item(b) && a.same_components(b)
}

/// Adds `count` of an item to what was eaten.
fn remember(eaten: &mut Vec<Tag>, one: Compound, count: u32) {
    let count = i64::from(count);
    for kind in eaten.iter_mut() {
        if let Tag::Compound(kind) = kind
            && kind.get(&"item".into()) == Some(&Tag::Compound(one.clone()))
        {
            let had = match kind.get(&"n".into()) {
                Some(Tag::Long(n)) => *n,
                _ => 0,
            };
            kind.insert("n".into(), Tag::Long(had.saturating_add(count)));
            return;
        }
    }
    let kind: Compound = [
        ("item".into(), Tag::Compound(one)),
        ("n".into(), Tag::Long(count)),
    ]
    .into();
    eaten.push(Tag::Compound(kind));
}

/// One tick of an active gem over `slots`, itself in slot `own` if it is among them: the gem as
/// it is after, none when nothing happened.
fn condense(
    host: &dyn Host,
    gem: &ItemStack,
    slots: &mut [Option<ItemStack>],
    own: Option<usize>,
) -> Option<ItemStack> {
    let values = server_values();
    let id = TARGETS[target_index(gem)];
    let worth = *values.get(id)?;
    let target = Held::of(host, ItemStack::of(item_key(host, id)?));
    let list = list(host, gem);
    let mut held: Vec<Option<Held>> = slots
        .iter()
        .map(|slot| slot.clone().map(|stack| Held::of(host, stack)))
        .collect();
    let before = rings::stored(gem);
    let mut stored = before;
    let diet = Diet {
        own,
        only_listed: only_listed(gem),
        listed: &|held: &Held| list.iter().any(|stack| same(stack, &held.stack)),
        value: &|held: &Held| unit_value(host, &values, &held.stack).unwrap_or(0),
    };
    let meal = density::condense(&mut held, &diet, &target, worth, &mut stored);
    if meal.eaten.is_none() && !meal.made {
        return None;
    }
    let mut data = rings::custom_data(gem);
    let mut eaten = match data.remove(&EATEN.into()) {
        Some(Tag::List(eaten)) if !meal.made => eaten,
        _ => Vec::new(),
    };
    if let Some(bite) = meal.eaten.filter(|_| !meal.made) {
        let one = bite.with(1).stack.to_saved_nbt(host)?;
        remember(&mut eaten, one, bite.count());
    }
    if !eaten.is_empty() {
        data.insert(EATEN.into(), Tag::List(eaten));
    }
    let gem = rings::with_stored(&rings::with_data(gem, data)?, stored)?;
    for (slot, held) in slots.iter_mut().zip(held) {
        *slot = held.map(|held| held.stack);
    }
    Some(gem)
}

/// The active gems among `slots` work in them. True when something changed.
pub fn inside(host: &dyn Host, slots: &mut [Option<ItemStack>]) -> bool {
    let mut changed = false;
    for at in 0..slots.len() {
        let Some(gem) = slots[at].clone().filter(is_active) else {
            continue;
        };
        if let Some(gem) = condense(host, &gem, slots, Some(at)) {
            slots[at] = Some(gem);
            changed = true;
        }
    }
    changed
}

/// The active gems a player carries work in the 36 main slots.
pub fn carried(host: &mut dyn ServerHost, player: PlayerRef, inventory: &[(u32, ItemStack)]) {
    let active: Vec<u32> = inventory
        .iter()
        .filter(|(_, stack)| is_active(stack))
        .map(|(slot, _)| *slot)
        .collect();
    for number in active {
        let Some(now) = player.inventory_slots(&*host) else {
            return;
        };
        let Some(gem) = now
            .iter()
            .find(|(slot, stack)| *slot == number && is_active(stack))
            .map(|(_, stack)| stack.clone())
        else {
            continue;
        };
        let mut main: Vec<Option<ItemStack>> = vec![None; 36];
        for (slot, stack) in now {
            if let Some(place) = main.get_mut(slot as usize) {
                *place = Some(stack);
            }
        }
        let before = main.clone();
        let own = usize::try_from(number).ok().filter(|n| *n < main.len());
        let Some(gem) = condense(&*host, &gem, &mut main, own) else {
            continue;
        };
        let done = host.transaction(|host, _| {
            for (at, stack) in main.into_iter().enumerate() {
                if Some(at) != own && stack != before[at] {
                    player.set_inventory_slot(host, at as u32, stack)?;
                }
            }
            player.set_inventory_slot(host, number, Some(gem))
        });
        if let Err(error) = done {
            log_later(
                ConsoleLevel::Warn,
                format!("the gem could not work: {error:?}"),
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The item.
// ---------------------------------------------------------------------------------------------

fn menu_id() -> String {
    format!("{NS}:gem_of_eternal_density")
}

struct Gem;

#[mod_api::horizon_part]
impl ItemPart for Gem {
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Consume);
        };
        let player = host.player(event.player)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            if let Ok(mut toggles) = TOGGLES.lock() {
                toggles.push((event.player, event.hand));
            }
            return Some(InteractionResult::SuccessServer);
        }
        let held = super::powers::hand_slot(&*host, player, event.hand)? as usize;
        let id = event.stack.item().id(&*host).to_string();
        let title = Text::translate(format!("item.{}", id.replace(':', ".")), vec![]);
        let menu = host
            .menu_keys()
            .into_iter()
            .find(|key| key.id(&*host) == menu_id())?;
        let told = held::message(held);
        match player.open_mod_menu(host, menu, title, told, None, MenuReplace::CloseFirst) {
            Ok(window) => {
                let window = window?;
                if let Ok(mut open) = OPEN.lock() {
                    let gem = Open {
                        window,
                        held,
                        drag: Drag::default(),
                        fresh: true,
                    };
                    open.insert(event.player, gem);
                }
                Some(InteractionResult::SuccessServer)
            }
            Err(error) => {
                log_later(
                    ConsoleLevel::Warn,
                    format!("the gem did not open: {error:?}"),
                );
                Some(InteractionResult::Fail)
            }
        }
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let item = registrar.item_key(&format!("{NS}:gem_of_eternal_density"));
    registrar.item_part(item, Gem);
    let _ = ITEM.set(item);
    let void = registrar.item_key(&format!("{NS}:void_ring"));
    registrar.item_part(void, Gem);
    let _ = VOID.set(void);
    registrar.menu_part(&menu_id(), GemMenu);
}

pub fn forget_all() {
    if let Ok(mut toggles) = TOGGLES.lock() {
        toggles.clear();
    }
    if let Ok(mut open) = OPEN.lock() {
        open.clear();
    }
}

/// The mode key: the gem in either hand makes something else.
pub fn mode_key(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    let Some(living) = host.living(player.entity()) else {
        return false;
    };
    for hand in Hand::BOTH {
        let Some(stack) = living
            .hand_item(&*host, hand)
            .filter(|stack| is_gem(stack.item()))
        else {
            continue;
        };
        let next = (target_index(&stack) + 1) % TARGETS.len();
        let mut data = rings::custom_data(&stack);
        data.remove(&TARGET.into());
        if next > 0 {
            data.insert(TARGET.into(), Tag::Int(next as i32));
        }
        let Some(new) = rings::with_data(&stack, data) else {
            continue;
        };
        let name = target_name(&new);
        if matches!(living.set_hand_item(host, hand, Some(new)), Ok(true)) {
            let line = Text::translate(format!("{NS}.horizon.gem.switch"), vec![name]);
            let _ = player.action_bar(host, line);
            return true;
        }
    }
    false
}

/// Where the Void Ring may take a player, the best place first: in front of or on the face of the
/// block they look at (`hit`: the block, the way its face points, how far it is), then nearer and
/// nearer to them. With no block, from the end of its reach. Each is where the feet go.
fn landings(
    hit: Option<([i32; 3], [i32; 3], f64)>,
    eye: [f64; 3],
    look: [f64; 3],
) -> Vec<[f64; 3]> {
    let feet = |[x, y, z]: [f64; 3]| [x + 0.5, y, z + 0.5];
    let mut places = Vec::new();
    let mut far = REACH[1];
    if let Some((block, face, distance)) = hit {
        far = distance;
        let [x, y, z] = std::array::from_fn(|i| f64::from(block[i] + face[i]));
        // Lower under a ceiling, higher where the ground is higher than its block.
        places.extend([0.0, -1.0, 1.0].map(|up| feet([x, y + up, z])));
    }
    for step in 0..=(far * 2.0) as u32 {
        let at = far - f64::from(step) / 2.0;
        let [x, y, z] = std::array::from_fn(|i| (eye[i] + look[i] * at).floor());
        places.extend([0.0, -1.0].map(|up| feet([x, y + up, z])));
    }
    places
}

/// The way a face points.
fn outwards(face: BlockFace) -> [i32; 3] {
    match face {
        BlockFace::Down => [0, -1, 0],
        BlockFace::North => [0, 0, -1],
        BlockFace::South => [0, 0, 1],
        BlockFace::West => [-1, 0, 0],
        BlockFace::East => [1, 0, 0],
        _ => [0, 1, 0],
    }
}

/// The space a standing player takes with their feet at `at`.
fn standing([x, y, z]: [f64; 3]) -> [f64; 6] {
    [x - 0.3, y, z - 0.3, x + 0.3, y + 1.8, z + 0.3]
}

/// The special key: the Void Ring in `hand` teleports the player (`VoidRing.doExtraFunction`).
pub fn teleport(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> bool {
    let entity = player.entity();
    let Some(living) = host.living(entity) else {
        return false;
    };
    let held = living.hand_item(&*host, hand);
    let group = format!("{NS}:void_ring");
    if held.is_none_or(|stack| !is_void(stack.item()))
        || entity.spectator(&*host) == Some(true)
        || player.has_item_cooldown(&*host, &group) != Some(false)
    {
        return false;
    }
    let (Some(level), Some(eye), Some(look)) = (
        player.level(&*host),
        entity.eye_position(&*host),
        entity.view_vector(&*host),
    ) else {
        return false;
    };
    let end = std::array::from_fn(|i| eye[i] + look[i] * REACH[0]);
    let Some(hit) = level.clip(&*host, eye, end, ClipBlock::Outline, ClipFluid::None) else {
        return false;
    };
    let hit = (!hit.miss).then(|| {
        let distance = super::pull::distance_squared(hit.location, eye).sqrt();
        (hit.block, outwards(hit.face), distance)
    });
    let free = |at: &[f64; 3]| level.has_collisions(&*host, standing(*at)) == Some(false);
    let Some(at) = landings(hit, eye, look).into_iter().find(free) else {
        return false;
    };
    if entity.is_passenger(&*host) == Some(true) {
        entity.stop_riding(host);
    }
    entity.reset_fall_distance(host);
    if !entity.teleport_to(host, at, None) {
        return false;
    }
    rings::sound_at(host, player, "minecraft:entity.enderman.teleport", 1.0, 1.0);
    player.set_item_cooldown(host, &group, REST);
    true
}

/// The gems turned on or off, and the screens just opened. Each server tick.
pub fn tick(host: &mut dyn ServerHost) {
    let toggles = TOGGLES
        .lock()
        .map(|mut toggles| std::mem::take(&mut *toggles))
        .unwrap_or_default();
    for (player, hand) in toggles {
        if let Some(player) = host.player(player) {
            toggle(host, player, hand);
        }
    }
    let fresh: Vec<_> = OPEN
        .lock()
        .map(|mut open| {
            open.iter_mut()
                .filter_map(|(player, gem)| {
                    std::mem::take(&mut gem.fresh).then_some((*player, gem.window, gem.held))
                })
                .collect()
        })
        .unwrap_or_default();
    for (uuid, window, held) in fresh {
        match host
            .player(uuid)
            .and_then(|player| open_gem(&*host, player, held))
        {
            Some(gem) => show(host, uuid, window, &gem),
            None => held::close(host, uuid, window),
        }
    }
}

/// Turned off, it gives back what it ate and made nothing of.
fn toggle(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) {
    let Some(living) = host.living(player.entity()) else {
        return;
    };
    let Some(stack) = living
        .hand_item(&*host, hand)
        .filter(|stack| is_gem(stack.item()))
    else {
        return;
    };
    let off = rings::is_on(&stack);
    let id = stack.item().id(&*host).to_string();
    let mut data = rings::custom_data(&stack);
    let eaten = match data.get(&EATEN.into()) {
        Some(Tag::List(eaten)) if off => eaten.clone(),
        _ => Vec::new(),
    };
    let mut back = Vec::new();
    for kind in &eaten {
        let Tag::Compound(kind) = kind else {
            return;
        };
        let (Some(Tag::Compound(item)), Some(Tag::Long(count))) =
            (kind.get(&"item".into()), kind.get(&"n".into()))
        else {
            return;
        };
        let Some(one) = ItemStack::from_saved_nbt(&*host, item) else {
            log_later(
                ConsoleLevel::Warn,
                "the gem holds an unknown item and stays on".into(),
            );
            return;
        };
        let one = Held::of(&*host, one);
        let mut left = u64::try_from(*count).unwrap_or(0);
        while left > 0 {
            let count = left.min(u64::from(one.max()));
            back.push(one.with(count as u32).stack);
            left -= count;
        }
    }
    data.remove(&EATEN.into());
    let new = rings::with_data(&stack, data)
        .and_then(|new| {
            if back.is_empty() {
                Some(new)
            } else {
                rings::with_stored(&new, 0)
            }
        })
        .and_then(|new| rings::toggled(&new));
    let (Some(new), Some(level), Some([x, y, z])) =
        (new, player.level(&*host), player.entity().position(&*host))
    else {
        return;
    };
    let done = host.transaction(|host, _| {
        if !matches!(living.set_hand_item(host, hand, Some(new)), Ok(true)) {
            return Err("the gem did not change".to_string());
        }
        for stack in back {
            if !matches!(level.spawn_item(host, x, y, z, stack, 0), Ok(Some(_))) {
                return Err("an item could not be given back".to_string());
            }
        }
        Ok(())
    });
    match done {
        Ok(()) => rings::say(host, player, &id, if off { "off" } else { "on" }),
        Err(why) => log_later(ConsoleLevel::Warn, format!("the gem: {why}")),
    }
}

// ---------------------------------------------------------------------------------------------
// The screen: the list, and what it means.
// ---------------------------------------------------------------------------------------------

/// The gem of an open screen, if the player still holds it there.
fn open_gem(host: &dyn Host, player: PlayerRef, held: usize) -> Option<ItemStack> {
    held::still(host, player, held).filter(|stack| is_gem(stack.item()))
}

fn show(host: &mut dyn ServerHost, player: u128, window: i32, gem: &ItemStack) {
    let mut items: Vec<Option<ItemStack>> = list(&*host, gem).into_iter().map(Some).collect();
    items.resize(LISTED, None);
    if let Err(error) = host.menu_set_items(player, window, items) {
        log_later(
            ConsoleLevel::Warn,
            format!("the gem's list was not shown: {error:?}"),
        );
    }
}

/// The list after a click on place `at` with `carried` on the cursor, or a shift click on
/// `carried` (no place): each item is there once, and only items with a value.
fn listed_after<T: Clone>(
    list: &[T],
    at: Option<usize>,
    carried: Option<T>,
    same: impl Fn(&T, &T) -> bool,
) -> Vec<T> {
    let mut list = list.to_vec();
    if let Some(at) = at.filter(|at| *at < list.len()) {
        list.remove(at);
    } else if let Some(one) = carried
        && list.len() < LISTED
        && !list.iter().any(|old| same(old, &one))
    {
        list.push(one);
    }
    list
}

/// A click in an open gem; false when the window is not a gem's.
pub fn clicked(host: &mut dyn ServerHost, event: &MenuClickedEvent) -> bool {
    let Some((held, drag)) = OPEN.lock().ok().and_then(|open| {
        let gem = open.get(&event.uuid)?;
        (gem.window == event.window).then(|| (gem.held, gem.drag.clone()))
    }) else {
        return false;
    };
    let drag = match answer(host, event, held, drag) {
        Ok(drag) => drag,
        Err(why) => {
            log_later(
                ConsoleLevel::Warn,
                format!("a click in the gem was refused: {why}"),
            );
            // The player's game may have guessed something else.
            if let Some(player) = host.player(event.uuid)
                && let Some(gem) = open_gem(&*host, player, held)
            {
                show(host, event.uuid, event.window, &gem);
            }
            Drag::default()
        }
    };
    if let Ok(mut open) = OPEN.lock()
        && let Some(gem) = open.get_mut(&event.uuid)
    {
        gem.drag = drag;
    }
    true
}

fn answer(
    host: &mut dyn ServerHost,
    event: &MenuClickedEvent,
    held: usize,
    drag: Drag,
) -> Result<Drag, String> {
    let player = host.player(event.uuid).ok_or("no player")?;
    let Some(gem) = open_gem(&*host, player, held) else {
        held::close(host, event.uuid, event.window);
        return Ok(Drag::default());
    };
    let place = usize::try_from(event.slot).ok();
    let on_list = place.is_some_and(|at| at < LISTED);
    let shift = event.mode == 1 && !on_list;
    // A double click ends with a click of its own, which would take off the next item too.
    if on_list && !matches!(event.mode, 0 | 1 | 5) {
        show(host, event.uuid, event.window, &gem);
        return Ok(Drag::default());
    }
    if event.mode != 5 && (on_list || shift) {
        let chosen = if shift {
            // The player's own slots follow the list's as they follow a bag's.
            let number = place.and_then(|at| clicks::inventory_slot(at - LISTED + clicks::BAG));
            number.and_then(|n| super::powers::in_slot(&*host, player, n as u32))
        } else {
            let menu = host.menu(event.uuid, event.window).ok_or("no menu")?;
            menu.cursor().stack(host)
        };
        let values = server_values();
        let chosen = chosen
            .filter(|stack| unit_value(&*host, &values, stack).is_some())
            .map(|stack| Held::of(&*host, stack).with(1).stack);
        let old = list(&*host, &gem);
        let new = listed_after(&old, place.filter(|_| on_list), chosen, same);
        let gem = with_list(&*host, &gem, &new).ok_or("the list can't be kept")?;
        player
            .set_inventory_slot(host, held as u32, Some(gem.clone()))
            .map_err(|error| format!("{error:?}"))?;
        show(host, event.uuid, event.window, &gem);
        return Ok(Drag::default());
    }
    // The rest is a click among the player's own items, as beside a bag. The list takes no drag.
    let slot = match event.slot {
        slot if on_list => -1 - slot,
        slot if slot >= 0 => slot + (clicks::BAG - LISTED) as i32,
        slot => slot,
    };
    let nothing = vec![None; clicks::BAG];
    let click = (slot, event.button, event.mode);
    let (drag, _) = bags::own_click(host, event, held, drag, nothing, click, |_, _| {
        Err("the list is no place for items".into())
    })?;
    show(host, event.uuid, event.window, &gem);
    Ok(drag)
}

pub fn closed(event: &MenuClosedEvent) {
    if let Ok(mut open) = OPEN.lock()
        && open
            .get(&event.uuid)
            .is_some_and(|gem| gem.window == event.window)
    {
        open.remove(&event.uuid);
    }
}

struct GemMenu;

#[mod_api::horizon_part]
impl MenuPart for GemMenu {
    /// The list only shows items: none goes in or out.
    fn menu_slot_rules(&self, _host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main {
            event.may_place = false;
        }
        let gem = is_gem(event.stack.item());
        held::rules(event, gem);
    }

    fn menu_slot_pickup(&self, _host: &dyn Host, event: &mut MenuSlotPickupEvent<'_>) {
        if event.container == MenuContainer::Main {
            event.may_pickup = false;
        }
        held::pickup(event);
    }

    fn menu_screen(
        &self,
        _host: &dyn ClientHost,
        _event: &mut MenuScreenEvent<'_>,
    ) -> Option<Screen> {
        Some(Screen {
            width: 176.0,
            height: 176.0,
            slots: (0..LISTED)
                .map(|i| Some([62.0 + (i % 3) as f32 * 18.0, 26.0 + (i / 3) as f32 * 18.0]))
                .collect(),
            inventory_y: 93.0,
            inventory_x: 8.0,
            own_labels: true,
            ..Default::default()
        })
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut MenuScreenDrawEvent<'_>) {
        let only = host
            .local_player()
            .and_then(|player| host.living(player.entity()))
            .and_then(|living| {
                Hand::BOTH
                    .into_iter()
                    .filter_map(|hand| living.hand_item(host, hand))
                    .find(|stack| is_gem(stack.item()))
            })
            .is_some_and(|gem| only_listed(&gem));
        let [x, y, w, h] = BUTTON;
        let (x, y) = (event.origin[0] + x, event.origin[1] + y);
        let draw = &mut *event.draw;
        draw.fill([x, y, w, h], 0xFF00_0000);
        draw.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], 0xFFAA_AAAA);
        draw.fill([x + 2.0, y + 2.0, w - 3.0, h - 3.0], 0xFF55_5555);
        draw.fill([x + 2.0, y + 2.0, w - 4.0, h - 4.0], 0xFF6F_6F6F);
        let what = if only { "only" } else { "all" };
        let words = host
            .translate(&format!("{NS}.horizon.gem.{what}"))
            .unwrap_or_default();
        let left = x + (w - draw.text_width(&words)) / 2.0;
        draw.text(&words, [left, y + 5.0], 0xFFFF_FFFF, true);
    }

    fn menu_screen_click(
        &self,
        _host: &dyn ClientHost,
        event: &mut MenuScreenClickEvent<'_>,
    ) -> Option<i32> {
        super::inside(event.at, BUTTON).then_some(BUTTON_ID)
    }

    fn menu_screen_tooltip(&self, host: &dyn ClientHost, event: &mut MenuScreenTooltipEvent<'_>) {
        if super::inside(event.at, BUTTON) {
            for what in ["all", "only"] {
                event
                    .lines
                    .extend(host.translate(&format!("{NS}.horizon.gem.{what}.help")));
            }
        }
    }

    fn menu_button_click(&self, host: &mut dyn ServerHost, event: &mut MenuButtonClickEvent<'_>) {
        let uuid = event.context.player;
        let held = OPEN
            .lock()
            .ok()
            .and_then(|open| open.get(&uuid).map(|gem| gem.held));
        let (Some(held), Some(player), BUTTON_ID) = (held, host.player(uuid), event.context.id)
        else {
            return;
        };
        let Some(gem) = open_gem(&*host, player, held) else {
            return;
        };
        let mut data = rings::custom_data(&gem);
        if data.remove(&ONLY.into()).is_none() {
            data.insert(ONLY.into(), Tag::Byte(1));
        }
        let done = rings::with_data(&gem, data)
            .map(|gem| player.set_inventory_slot(host, held as u32, Some(gem)));
        if !matches!(done, Some(Ok(_))) {
            log_later(
                ConsoleLevel::Warn,
                format!("the gem's list did not change: {done:?}"),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::{Dice, play};
    use super::*;

    #[test]
    fn the_gems_list_only_shows_items() {
        play(0x6E3_0000, |game| {
            game.selected = 4;
            game.put(4, Some(game.item("gem_of_eternal_density")));
            let start = [
                (0, game.stack("minecraft:cobblestone", 64)),
                (9, game.stack("minecraft:diamond", 5)),
                (10, game.stack("minecraft:bedrock", 3)),
                (15, game.stack("minecraft:ender_pearl", 9)),
                (30, game.item("void_ring")),
            ];
            for (n, stack) in start {
                game.put(n, Some(stack));
            }
            let open = Open {
                window: 1,
                held: 4,
                drag: Drag::default(),
                fresh: false,
            };
            OPEN.lock().unwrap().insert(game.uuid, open);
            let (before, mut dice, mut most) = (game.counts(), Dice(11), 0);
            for turn in 0..4_000 {
                for event in dice.clicks(game, &[0, 1, 2, 3, 8], LISTED) {
                    game.tell(&event);
                    let what = (turn, event.slot, event.button, event.mode);
                    assert_eq!(game.counts(), before, "{what:?}");
                    let gem = game.slot(4).filter(|gem| is_gem(gem.item()));
                    let list = list(&*game, gem.unwrap_or_else(|| panic!("{what:?}")));
                    // Each item once, and none without a value.
                    for (n, one) in list.iter().enumerate() {
                        assert!(one.count() == 1 && !list[..n].iter().any(|old| same(old, one)));
                        assert!(*one != game.item("minecraft:bedrock"), "{what:?}");
                    }
                    most = most.max(list.len());
                }
                if dice.below(20) == 0 {
                    game.pick_up();
                }
            }
            assert!(most >= 3, "the clicks were too tame: {most}");
        });
    }

    #[test]
    fn the_void_ring_goes_where_the_player_looks() {
        let (eye, look) = ([0.5, 65.62, 0.5], [0.0, 0.0, -1.0]);
        let first = |hit| landings(hit, eye, look)[0];
        // On the ground, in front of a wall, ahead in the air.
        assert_eq!(
            first(Some(([3, 64, -40], [0, 1, 0], 40.0))),
            [3.5, 65.0, -39.5]
        );
        assert_eq!(
            first(Some(([0, 65, -40], [0, 0, 1], 39.5))),
            [0.5, 65.0, -38.5]
        );
        assert_eq!(first(None), [0.5, 65.0, -31.5]);
        // Under a ceiling the feet go lower; the last resort is where they stand.
        let under = landings(Some(([0, 70, 0], [0, -1, 0], 4.0)), eye, [0.0, 1.0, 0.0]);
        assert_eq!(under[1], [0.5, 68.0, 0.5]);
        assert_eq!(under.last(), Some(&[0.5, 64.0, 0.5]));
    }

    #[test]
    fn the_list_holds_each_item_once() {
        let same = |a: &char, b: &char| a == b;
        let list = listed_after(&['a'], Some(4), Some('b'), same);
        assert_eq!(list, ['a', 'b']);
        assert_eq!(listed_after(&list, Some(5), Some('a'), same), ['a', 'b']);
        // A click on an item takes it off, whatever is carried.
        assert_eq!(listed_after(&list, Some(0), Some('c'), same), ['b']);
        assert_eq!(listed_after(&list, None, Some('c'), same).len(), 3);
        let full: Vec<char> = "abcdefghi".chars().collect();
        assert_eq!(listed_after(&full, None, Some('z'), same), full);
    }

    #[test]
    fn what_was_eaten_is_counted_by_kind() {
        let item = |id: &str| -> Compound { [("id".into(), Tag::String(id.into()))].into() };
        let mut eaten = Vec::new();
        remember(&mut eaten, item("a"), 32);
        remember(&mut eaten, item("b"), 1);
        remember(&mut eaten, item("a"), 40);
        assert_eq!(eaten.len(), 2);
        let Tag::Compound(first) = &eaten[0] else {
            panic!()
        };
        assert_eq!(first.get(&"n".into()), Some(&Tag::Long(72)));
    }
}
