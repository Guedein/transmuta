//! The Infinite Fuel and the Infinite Steak: never used up, they cost their owner EMC instead.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::rings::{custom_data, with_data};
use super::{
    CLIENT_KNOWLEDGE, ConsoleLevel, NS, emc_text, flower, knowledge_of, log_later, plain, table,
};

pub const FUEL: &str = "transmuta:infinite_fuel";
pub const STEAK: &str = "transmuta:infinite_steak";
const FUEL_COST: u64 = 128;
const STEAK_COST: u64 = 64;
/// As long as a piece of coal.
pub const BURN: i32 = 1600;
const BURNS: &str = "minecraft:cooking_fuel";
/// How many ticks go by between two looks at what the owners have.
const LOOK: u32 = 10;

static ITEM: OnceLock<ItemKey> = OnceLock::new();

/// What each owner of such an item has, and owes for what was used since the last payment. None
/// until their EMC was read.
static PURSES: Mutex<BTreeMap<u128, Purse>> = Mutex::new(BTreeMap::new());

#[derive(Clone, Copy, Default)]
struct Purse {
    has: Option<u128>,
    owes: u128,
}

impl Purse {
    /// Whether it can pay `cost` once what it owes is paid. Unknown counts as yes: the owner is
    /// there, and will be read within the tick.
    fn affords(self, cost: u64) -> bool {
        self.has
            .is_none_or(|has| has >= self.owes.saturating_add(cost.into()))
    }
}

fn purse<T>(player: u128, change: impl FnOnce(&mut Purse) -> T) -> Option<T> {
    let mut purses = PURSES.lock().ok()?;
    Some(change(purses.entry(player).or_default()))
}

/// Takes what is owed, and reads what the owners have left.
pub fn tick(host: &mut dyn ServerHost, ticks: u32) {
    let due: Vec<(u128, Purse)> = match PURSES.lock() {
        Ok(purses) => purses
            .iter()
            .map(|(player, purse)| (*player, *purse))
            .collect(),
        Err(_) => return,
    };
    for (player, was) in due {
        if host.player(player).is_none() {
            if let Ok(mut purses) = PURSES.lock() {
                purses.remove(&player);
            }
            continue;
        }
        if was.owes == 0 && was.has.is_some() && !ticks.is_multiple_of(LOOK) {
            continue;
        }
        let left = knowledge_of(host, player).and_then(|mut known| {
            if was.owes > 0 {
                known.emc = known.emc.saturating_sub(was.owes);
                table::save_knowledge(host, player, known.clone())?;
            }
            Ok(known.emc)
        });
        match left {
            Ok(left) => {
                purse(player, |purse| {
                    purse.has = Some(left);
                    purse.owes = purse.owes.saturating_sub(was.owes);
                });
            }
            Err(why) => log_later(ConsoleLevel::Warn, format!("an endless item waits: {why}")),
        }
    }
}

pub fn forget_all() {
    if let Ok(mut purses) = PURSES.lock() {
        purses.clear();
    }
}

fn is_lit(stack: &ItemStack) -> bool {
    stack
        .components()
        .is_some_and(|parts| parts.as_nbt().contains_key(&BURNS.into()))
}

/// The fuel, able to burn or not. The game reads the burn time on the stack, so an owner without
/// EMC has a fuel that no furnace takes.
fn lit(stack: &ItemStack, on: bool) -> Option<ItemStack> {
    let mut parts = stack
        .components()
        .map(|parts| parts.as_nbt().clone())
        .unwrap_or_default();
    parts.remove(&BURNS.into());
    if on {
        let burns: Compound = [
            ("burn_time".into(), Tag::Int(BURN)),
            ("speed_multiplier".into(), Tag::Float(1.0_f32.to_bits())),
        ]
        .into();
        parts.insert(BURNS.into(), Tag::Compound(burns));
    }
    let mut out = stack.clone();
    out.set_components(parts).ok()?;
    Some(out)
}

/// Whether the fuel burns; none for any other item.
pub fn lights(stack: &ItemStack) -> Option<bool> {
    (ITEM.get() == Some(&stack.item())).then(|| is_lit(stack))
}

fn is(host: &dyn Host, stack: &ItemStack, id: &str) -> bool {
    stack.item().id(host) == id
}

/// How long the stack burns in one of the mod's furnaces; none for any other item.
pub fn burn(host: &dyn Host, stack: &ItemStack) -> Option<i32> {
    is(host, stack, FUEL).then(|| if is_lit(stack) { BURN } else { 0 })
}

/// What stays of the fuel after it burnt once: itself, put out when its owner can't pay again.
pub fn after_burning(host: &dyn Host, stack: &ItemStack) -> Option<ItemStack> {
    if !is(host, stack, FUEL) {
        return None;
    }
    let owner = flower::owner(&custom_data(stack)).filter(|owner| host.player(*owner).is_some());
    let goes_on = owner.and_then(|owner| {
        purse(owner, |purse| {
            purse.owes = purse.owes.saturating_add(FUEL_COST.into());
            purse.affords(FUEL_COST)
        })
    });
    lit(stack, goes_on == Some(true))
}

struct Fuel;

#[mod_api::horizon_part]
impl ItemPart for Fuel {
    /// Whoever carries it owns it, and lights it as soon as they can pay.
    fn inventory_tick(&self, host: &mut dyn ServerHost, event: &mut InventoryTickEvent<'_>) {
        let Some(player) = host.acting_player() else {
            return;
        };
        let uuid = player.uuid();
        let able = purse(uuid, |purse| purse.has.map(|_| purse.affords(FUEL_COST))).flatten();
        let Some(able) = able else {
            return;
        };
        let mut data = custom_data(event.stack);
        let theirs = flower::owner(&data) == Some(uuid);
        if theirs && able == is_lit(event.stack) {
            return;
        }
        flower::sign(&*host, &mut data, uuid);
        let made = with_data(event.stack, data).and_then(|stack| lit(&stack, able));
        // The off hand has its own number there.
        let slot = u32::try_from(event.slot).unwrap_or(super::rings::OFF_HAND);
        if let Some(made) = made {
            let _ = player.set_inventory_slot(host, slot, Some(made));
        }
    }

    fn crafting_remainder(&self, host: &dyn Host, event: &mut CraftingRemainderEvent<'_>) {
        *event.remainder = after_burning(host, event.stack);
    }
}

struct Steak;

#[mod_api::horizon_part]
impl ItemPart for Steak {
    fn inventory_tick(&self, host: &mut dyn ServerHost, _event: &mut InventoryTickEvent<'_>) {
        if let Some(player) = host.acting_player() {
            purse(player.uuid(), |_| ());
        }
    }
}

/// `Some(false)` when `player` can't pay for a bite.
pub fn may_eat(host: &dyn Host, event: &CanEatWithPlayerEvent<'_>) -> Option<bool> {
    if !is(host, event.stack?, STEAK) || event.player.has_infinite_materials(host) == Some(true) {
        return None;
    }
    let player = event.player.uuid();
    let known = PURSES.lock().ok()?.get(&player).copied();
    let able = match known {
        Some(purse) => purse.affords(STEAK_COST),
        // On a player's own game, which has no purses.
        None => CLIENT_KNOWLEDGE
            .read()
            .ok()?
            .as_ref()
            .is_none_or(|known| known.emc >= STEAK_COST.into()),
    };
    (!able).then_some(false)
}

/// The steak stays whole after a bite.
pub fn eaten(host: HostSide<'_>, event: &mut LivingEntityUseItemFinishEvent<'_>) {
    let shared: &dyn Host = match &host {
        HostSide::Server(host) => &**host,
        HostSide::Client(host) => &**host,
    };
    if !is(shared, event.stack, STEAK) {
        return;
    }
    *event.result = Some(event.stack.clone());
    if let HostSide::Server(host) = host
        && let Some(player) = host.acting_player()
        && player.has_infinite_materials(&*host) != Some(true)
    {
        purse(player.uuid(), |purse| {
            purse.owes = purse.owes.saturating_add(STEAK_COST.into());
        });
    }
}

pub fn tooltip(id: &str, stack: &ItemStack, lines: &mut Vec<(Text, u32)>) {
    let (key, cost) = match id {
        FUEL => ("infinite_fuel", FUEL_COST),
        STEAK => ("infinite_steak", STEAK_COST),
        _ => return,
    };
    let mut say = |color: &str, key: &str, with: Vec<Text>| {
        let line = Text::translate(format!("tooltip.{NS}.{key}"), with);
        lines.push((plain(color, line), u32::MAX));
    };
    say("gray", key, vec![]);
    say("gray", "emc_each_use", vec![plain("green", emc_text(cost))]);
    if id == FUEL && !is_lit(stack) {
        say("red", "infinite_fuel.out", vec![]);
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let fuel = registrar.item_key(FUEL);
    registrar.item_part(fuel, Fuel);
    let _ = ITEM.set(fuel);
    let steak = registrar.item_key(STEAK);
    registrar.item_part(steak, Steak);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_purse_pays_only_what_it_has() {
        let purse = |has, owes| Purse { has, owes };
        assert!(purse(Some(128), 0).affords(128));
        assert!(!purse(Some(127), 0).affords(128));
        // What was burnt this tick counts.
        assert!(!purse(Some(255), 128).affords(128));
        assert!(purse(Some(256), 128).affords(128));
        assert!(purse(None, 0).affords(128));
    }

    #[test]
    fn the_fuel_burns_only_while_it_is_lit() {
        use super::super::fake::{alone, play};
        let _alone = alone();
        play(0x4E1D_0100, |game| {
            forget_all();
            let fuel = game.item("infinite_fuel");
            assert_eq!(burn(game, &fuel), Some(0));
            let on = lit(&fuel, true).unwrap();
            assert_eq!(burn(game, &on), Some(BURN));
            assert_eq!(burn(game, &game.item("tome")), None);
            // Nobody owns it: it goes out after what was burning.
            let after = after_burning(game, &on).unwrap();
            assert_eq!((burn(game, &after), after.count()), (Some(0), 1));
            // Its owner pays each time, until they can't.
            let uuid = 0x4E1D_0100;
            let mut data = custom_data(&on);
            let owner = format!("{uuid:032x}");
            data.insert("owner".into(), Tag::String(owner.as_str().into()));
            let mine = with_data(&on, data).unwrap();
            purse(uuid, |purse| purse.has = Some(300));
            let after = after_burning(game, &mine).unwrap();
            assert_eq!(burn(game, &after), Some(BURN));
            let after = after_burning(game, &after).unwrap();
            assert_eq!(burn(game, &after), Some(0));
            assert_eq!(purse(uuid, |purse| purse.owes), Some(256));
            forget_all();
        });
    }
}
