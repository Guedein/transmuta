//! The Body, Soul, Life and Mind Stones in the game (`BodyStone`, `SoulStone`, `LifeStone`,
//! `MindStone`): they feed, heal, do both, or keep the player's experience.

use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::rings::{self, OFF_HAND};
use super::{ConsoleLevel, NS, custom_int, log_later, powers};

const XP: &str = "transmuta_xp";
/// The experience that goes in or out at once.
const TRANSFER: i32 = 50;
/// The EMC of one meal, or of one heart.
const COST: u64 = 64;
/// Ticks between two meals, and between two hearts.
const REST: i32 = 20;
/// ProjectE's own healing sound can't be shipped.
pub const HEAL: &str = "minecraft:block.amethyst_block.chime";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stone {
    Body,
    Soul,
    Mind,
    Life,
}

impl Stone {
    const ALL: [Self; 4] = [Self::Body, Self::Soul, Self::Mind, Self::Life];

    fn id(self) -> String {
        let name = match self {
            Self::Body => "body",
            Self::Soul => "soul",
            Self::Mind => "mind",
            Self::Life => "life",
        };
        format!("{NS}:{name}_stone")
    }
}

static ITEMS: OnceLock<[ItemKey; 4]> = OnceLock::new();
static CLICKS: Mutex<Vec<(u128, Hand)>> = Mutex::new(Vec::new());

fn stone(item: ItemKey) -> Option<Stone> {
    let n = ITEMS.get()?.iter().position(|key| *key == item)?;
    Some(Stone::ALL[n])
}

pub fn is_stone(item: ItemKey) -> bool {
    stone(item).is_some()
}

/// The experience a Mind Stone keeps; none for anything else.
pub fn kept(stack: &ItemStack) -> Option<i32> {
    (stone(stack.item()) == Some(Stone::Mind)).then(|| custom_int(stack, XP).max(0))
}

/// The stone with `points` of experience in it.
pub fn keeping(stack: &ItemStack, points: i32) -> Option<ItemStack> {
    let mut data = rings::custom_data(stack);
    data.remove(&XP.into());
    if points > 0 {
        data.insert(XP.into(), Tag::Int(points));
    }
    rings::with_data(stack, data)
}

#[mod_api::horizon_part]
impl ItemPart for Stone {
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
}

pub fn register(registrar: &mut dyn Registrar) {
    let items = Stone::ALL.map(|stone| registrar.item_key(&stone.id()));
    for (item, stone) in items.into_iter().zip(Stone::ALL) {
        registrar.item_part(item, stone);
    }
    let _ = ITEMS.set(items);
}

pub fn forget_all() {
    if let Ok(mut clicks) = CLICKS.lock() {
        clicks.clear();
    }
}

/// The right clicks: a Mind Stone that is off gives experience back, the others turn on or off.
pub fn tick(host: &mut dyn ServerHost) {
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
        let Some(stack) = powers::in_slot(&*host, player, slot) else {
            continue;
        };
        match stone(stack.item()) {
            Some(Stone::Mind) if !rings::is_on(&stack) => {
                let back = custom_int(&stack, XP).clamp(0, TRANSFER);
                shift(host, player, slot, &stack, -back);
            }
            Some(Stone::Mind) | None => {}
            Some(_) => {
                rings::toggle(host, player, hand);
            }
        }
    }
}

/// What the stones in the hotbar and the off hand do each tick.
pub fn carried(host: &mut dyn ServerHost, player: PlayerRef, inventory: &[(u32, ItemStack)]) {
    let active: Vec<(u32, Stone)> = inventory
        .iter()
        .filter(|(slot, stack)| (*slot < 9 || *slot == OFF_HAND) && rings::is_on(stack))
        .filter_map(|(slot, stack)| Some((*slot, stone(stack.item())?)))
        .collect();
    for (slot, stone) in active {
        // It may have been used as fuel, or changed, by the one before.
        let Some(stack) = powers::in_slot(&*host, player, slot) else {
            continue;
        };
        if stone == Stone::Mind {
            let most = total(&*host, player)
                .unwrap_or(0)
                .clamp(0, i64::from(TRANSFER));
            shift(host, player, slot, &stack, most as i32);
            continue;
        }
        let needs = if stone == Stone::Life { 2 * COST } else { COST };
        if !rings::fill(host, player, slot, needs, 0) {
            if let Some(off) = rings::toggled(&stack)
                && player.set_inventory_slot(host, slot, Some(off)).is_ok()
            {
                rings::say(host, player, &stone.id(), "empty");
            }
            continue;
        }
        if stone != Stone::Soul
            && player.needs_food(&*host) == Some(true)
            && rested(host, player, Stone::Body)
            && player.feed(host, 2, 10.0)
        {
            player.entity().game_event(host, "minecraft:eat");
            pay(host, player, slot);
        }
        let Some(living) = host.living(player.entity()) else {
            continue;
        };
        let hurt = living
            .health(&*host)
            .zip(living.max_health(&*host))
            .is_some_and(|(health, most)| health < most);
        if stone != Stone::Body
            && hurt
            && rested(host, player, Stone::Soul)
            && living.heal(host, 2.0)
        {
            pay(host, player, slot);
        }
    }
}

fn pay(host: &mut dyn ServerHost, player: PlayerRef, slot: u32) {
    rings::fill(host, player, slot, COST, COST);
    rings::sound_at(host, player, HEAL, 1.0, 1.0);
}

/// Whether the Gem Armour may feed the player or heal them: it waits as the stones do.
pub fn may_feed(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    rested(host, player, Stone::Body)
}

pub fn may_heal(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    rested(host, player, Stone::Soul)
}

/// Whether the player's last meal (`Body`) or heart (`Soul`) is old enough; if so the next wait
/// starts. A Life Stone shares the waits of the two others.
fn rested(host: &mut dyn ServerHost, player: PlayerRef, stone: Stone) -> bool {
    let group = stone.id();
    player.has_item_cooldown(&*host, &group) == Some(false)
        && player.set_item_cooldown(host, &group, REST)
}

// ---------------------------------------------------------------------------------------------
// Experience.
// ---------------------------------------------------------------------------------------------

/// All the experience it takes to be at `level`.
fn reached(level: i64) -> i64 {
    match level {
        ..=16 => level * level + 6 * level,
        17..=31 => (5 * level * level - 81 * level + 720) / 2,
        _ => (9 * level * level - 325 * level + 4440) / 2,
    }
}

/// The level `points` of experience give, and what is left of them.
fn split(points: i64) -> (i64, i64) {
    let mut level = 0;
    while reached(level + 1) <= points {
        level += 1;
    }
    (level, points - reached(level))
}

fn total(host: &dyn Host, player: PlayerRef) -> Option<i64> {
    let now = player.experience(host)?;
    let level = i64::from(now.level);
    let part = f64::from(now.progress) * (reached(level + 1) - reached(level)) as f64;
    Some(reached(level) + part.round() as i64)
}

/// Moves `amount` of experience from the player to the stone, or back when it is negative.
fn shift(host: &mut dyn ServerHost, player: PlayerRef, slot: u32, stack: &ItemStack, amount: i32) {
    let Some(had) = total(&*host, player).filter(|_| amount != 0) else {
        return;
    };
    // A full stone takes no more: nothing is lost.
    let old = custom_int(stack, XP).max(0);
    let amount = amount.min(i32::MAX - old);
    let kept = old + amount;
    let (level, points) = split(had - i64::from(amount));
    let Some(new) = keeping(stack, kept) else {
        return;
    };
    let done = host.transaction(|host, _| {
        player
            .set_inventory_slot(host, slot, Some(new))
            .map_err(|error| format!("{error:?}"))?;
        let set = player.set_experience_levels(host, level as i32)
            && player.set_experience_points(host, points as i32);
        set.then_some(())
            .ok_or_else(|| "the experience did not change".to_string())
    });
    if let Err(why) = done {
        log_later(ConsoleLevel::Warn, format!("the Mind Stone: {why}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_cost_what_they_do_in_the_game() {
        let next = |level: i64| match level {
            30.. => 112 + (level - 30) * 9,
            15.. => 37 + (level - 15) * 5,
            _ => 7 + level * 2,
        };
        for level in 0..200 {
            assert_eq!(reached(level + 1) - reached(level), next(level), "{level}");
        }
    }

    #[test]
    fn experience_splits_in_levels_without_a_loss() {
        assert_eq!((split(0), split(6), split(7)), ((0, 0), (0, 6), (1, 0)));
        assert_eq!(split(1395), (30, 0));
        for points in (0..100_000).step_by(37) {
            let (level, left) = split(points);
            assert_eq!(reached(level) + left, points);
            assert!(left < reached(level + 1) - reached(level));
        }
    }
}
