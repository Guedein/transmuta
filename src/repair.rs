//! The Repair Talisman (`RepairTalisman`): once a second it gives one point of durability back to
//! every damaged item its owner carries, or that shares its chest or bag.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use mod_api::*;

use super::{ConsoleLevel, NS, log_later};

/// Ticks between two repairs.
const REST: u32 = 20;

static ITEM: OnceLock<ItemKey> = OnceLock::new();
static TICKS: AtomicU32 = AtomicU32::new(0);

pub fn is_talisman(stack: &ItemStack) -> bool {
    ITEM.get() == Some(&stack.item())
}

pub fn register(registrar: &mut dyn Registrar) {
    let _ = ITEM.set(registrar.item_key(&format!("{NS}:repair_talisman")));
}

pub fn tick() {
    TICKS.fetch_add(1, Ordering::Relaxed);
}

/// Whether the talismans work this tick. They share one clock rather than the game's item cooldown,
/// which would draw its veil over the talisman without end.
pub fn due() -> bool {
    TICKS.load(Ordering::Relaxed).is_multiple_of(REST)
}

/// The item with `points` of durability back; none when it needs none.
fn repaired(host: &dyn Host, stack: &ItemStack, points: u32) -> Option<ItemStack> {
    if points == 0 || stack.damage() == 0 || host.max_damage(stack.item()).unwrap_or(0) == 0 {
        return None;
    }
    let mut stack = stack.clone();
    stack.set_damage(stack.damage().saturating_sub(points));
    Some(stack)
}

/// The talismans among `slots` mend the others. True when something changed.
pub fn inside(host: &dyn Host, slots: &mut [Option<ItemStack>]) -> bool {
    if !due() {
        return false;
    }
    let talismans = slots.iter().flatten().filter(|s| is_talisman(s)).count() as u32;
    let mut changed = false;
    for slot in slots {
        if let Some(better) = slot
            .as_ref()
            .and_then(|stack| repaired(host, stack, talismans))
        {
            *slot = Some(better);
            changed = true;
        }
    }
    changed
}

/// A talisman anywhere on the player mends all they carry and wear; two mend no faster.
pub fn carried(host: &mut dyn ServerHost, player: PlayerRef, inventory: &[(u32, ItemStack)]) {
    if !due() || !inventory.iter().any(|(_, stack)| is_talisman(stack)) {
        return;
    }
    mend(host, player);
}

/// One point of durability back for all the player carries and wears.
pub fn mend(host: &mut dyn ServerHost, player: PlayerRef) {
    // As they are now: another item may have worked since.
    for (slot, stack) in player.inventory_slots(&*host).unwrap_or_default() {
        if let Some(better) = repaired(&*host, &stack, 1)
            && let Err(error) = player.set_inventory_slot(host, slot, Some(better))
        {
            log_later(
                ConsoleLevel::Warn,
                format!("the talisman could not mend slot {slot}: {error:?}"),
            );
        }
    }
}
