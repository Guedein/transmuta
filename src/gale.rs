//! Swiftwolf's Rending Gale in the game (`SWRG`, `EntitySWRGProjectile`, and the flight part of
//! `InternalAbilities`): flight, the shield that pushes creatures and shots away, and the
//! lightning it throws. The shot itself flies in `rings`.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::arcana;
use super::nature;
use super::powers::{self, GALE};
use super::rings::{self, OFF_HAND};
use super::{ConsoleLevel, NS, log_later, tools};

/// The EMC burnt at once when the ring is empty.
const REFILL: u64 = 64;
const LIGHTNING_COST: u64 = 768;
const GUST_COST: u64 = 64;
/// How far the shield reaches around the player's body.
pub const SHIELD: f64 = 5.0;

static ITEM: OnceLock<ItemKey> = OnceLock::new();
static CLICKS: Mutex<Vec<(u128, Hand)>> = Mutex::new(Vec::new());

/// Whether each player's flight came from the ring. The game saves flight with the player, so one
/// not seen yet may have it from an earlier session.
static LIFTED: Mutex<BTreeMap<u128, bool>> = Mutex::new(BTreeMap::new());

struct Gale;

#[mod_api::horizon_part]
impl ItemPart for Gale {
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
    let item = registrar.item_key(&format!("{NS}:swiftwolf_rending_gale"));
    registrar.item_part(item, Gale);
    let _ = ITEM.set(item);
}

pub fn is_gale(item: ItemKey) -> bool {
    ITEM.get() == Some(&item)
}

pub fn forget_all() {
    if let Ok(mut clicks) = CLICKS.lock() {
        clicks.clear();
    }
    if let Ok(mut lifted) = LIFTED.lock() {
        lifted.clear();
    }
}

/// Gives the ring in `slot` another mode, with the sound of a part that starts or stops.
fn change(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    slot: u32,
    (flight, shield): (bool, bool),
) -> bool {
    let Some(stack) = powers::in_slot(&*host, player, slot).filter(|stack| is_gale(stack.item()))
    else {
        return false;
    };
    let old = rings::gale_mode(&stack);
    if old == (flight, shield) {
        return true;
    }
    let Some(new) = rings::with_gale_mode(&stack, flight, shield) else {
        return false;
    };
    if player.set_inventory_slot(host, slot, Some(new)).is_err() {
        return false;
    }
    let starts = (flight && !old.0) || (shield && !old.1);
    let sound = if starts {
        "minecraft:block.beacon.activate"
    } else {
        "minecraft:block.beacon.deactivate"
    };
    rings::sound_at(host, player, sound, 0.8, 1.0);
    true
}

/// The right clicks: each turns the shield on or off.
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
        let Some((flight, shield)) = powers::in_slot(&*host, player, slot)
            .filter(|stack| is_gale(stack.item()))
            .map(|stack| rings::gale_mode(&stack))
        else {
            continue;
        };
        if change(host, player, slot, (flight, !shield)) {
            let what = if shield { "shield_off" } else { "shield_on" };
            rings::say(host, player, &format!("{NS}:swiftwolf_rending_gale"), what);
        }
    }
}

/// What the rings in the hotbar and the off hand do each tick.
pub fn carried(host: &mut dyn ServerHost, player: PlayerRef, inventory: &[(u32, ItemStack)]) {
    let Some(abilities) = player.abilities(&*host) else {
        return;
    };
    if player.is_spectator(&*host) == Some(true) {
        return;
    }
    let slots: Vec<u32> = inventory
        .iter()
        .filter(|(slot, stack)| (*slot < 9 || *slot == OFF_HAND) && is_gale(stack.item()))
        .map(|(slot, _)| *slot)
        .collect();
    // The Ring of Arcana lifts too, for nothing.
    let mut lifts = inventory
        .iter()
        .any(|(slot, stack)| (*slot < 9 || *slot == OFF_HAND) && arcana::is_arcana(stack.item()));
    for slot in slots {
        lifts |= work(host, player, slot, abilities.flying);
    }
    lift(host, player, lifts);
}

/// One ring's tick; false when it has no EMC and finds no fuel.
fn work(host: &mut dyn ServerHost, player: PlayerRef, slot: u32, flying: bool) -> bool {
    let creative = player.is_creative(&*host) == Some(true);
    let Some(stack) = powers::in_slot(&*host, player, slot) else {
        return false;
    };
    let mode = rings::gale_mode(&stack);
    let fed = creative || rings::stored(&stack) > 0 || rings::fill(host, player, slot, REFILL, 0);
    if !fed {
        run_dry(host, player, slot, mode);
        return false;
    }
    let shield = mode.1;
    if mode.0 != flying {
        change(host, player, slot, (flying, shield));
    }
    if shield {
        repel(host, player, SHIELD);
    }
    let parts = f64::from(u8::from(shield) + u8::from(flying));
    if parts > 0.0 {
        let Some(stack) = powers::in_slot(&*host, player, slot) else {
            return false;
        };
        let cost = parts * nature::TICK_COST;
        if !powers::drain(host, player, slot, &stack, GALE, cost, REFILL) {
            run_dry(host, player, slot, (flying, shield));
            return false;
        }
    }
    true
}

fn run_dry(host: &mut dyn ServerHost, player: PlayerRef, slot: u32, mode: (bool, bool)) {
    if mode != (false, false) && change(host, player, slot, (false, false)) {
        rings::say(
            host,
            player,
            &format!("{NS}:swiftwolf_rending_gale"),
            "empty",
        );
    }
}

/// Lets the player fly, or takes back the flight the ring gave.
fn lift(host: &mut dyn ServerHost, player: PlayerRef, lifts: bool) {
    let uuid = player.uuid();
    let had = LIFTED
        .lock()
        .map_or(true, |lifted| lifted.get(&uuid).copied().unwrap_or(true));
    let Some(mut abilities) = player.abilities(&*host) else {
        return;
    };
    // Creative players fly by themselves.
    let own = player.is_creative(&*host) == Some(true);
    if !own && lifts != abilities.may_fly && (lifts || had) {
        abilities.may_fly = lifts;
        abilities.flying &= lifts;
        let done = player.set_abilities(host, abilities);
        log_later(
            ConsoleLevel::Info,
            format!("the Rending Gale set flight to {lifts}: {done}"),
        );
        if !done {
            return;
        }
    }
    if let Ok(mut lifted) = LIFTED.lock() {
        lifted.insert(uuid, lifts);
    }
}

/// Pushes away creatures, and shots the player did not make (`WorldHelper.repelEntitiesSWRG`).
pub fn repel(host: &mut dyn ServerHost, player: PlayerRef, reach: f64) {
    let me = player.entity();
    let (Some(level), Some(body), Some(feet)) = (
        player.level(&*host),
        me.bounding_box(&*host),
        me.position(&*host),
    ) else {
        return;
    };
    let [min, max] = tools::inflate(body, [reach; 3]);
    for entity in level.entities_in(&*host, min, max).unwrap_or_default() {
        if let Some(shot) = host.projectile(entity) {
            if shot.owner(&*host) == Some(me) || entity.on_ground(&*host) == Some(true) {
                continue;
            }
        } else if host.mob(entity).is_none() {
            continue;
        }
        if let Some(at) = entity.position(&*host) {
            entity.push(host, nature::away(feet, at));
        }
    }
}

/// The first ring of the main inventory pays `cost`: a Ring of Arcana if it threw the shot.
fn pay(host: &mut dyn ServerHost, player: PlayerRef, cost: u64, by_arcana: bool) -> bool {
    let pays = |item: ItemKey| {
        if by_arcana {
            arcana::is_arcana(item)
        } else {
            is_gale(item)
        }
    };
    let slot = player.inventory_slots(&*host).and_then(|slots| {
        slots
            .into_iter()
            .find(|(slot, stack)| *slot < 36 && pays(stack.item()))
            .map(|(slot, _)| slot)
    });
    slot.is_some_and(|slot| rings::spend(host, player, slot, cost))
}

/// The shot met a block: lightning, and three more in a thunderstorm.
pub fn strike(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    at: [i32; 3],
    by_arcana: bool,
) {
    if !pay(host, player, LIGHTNING_COST, by_arcana) {
        return;
    }
    let middle = at.map(|v| f64::from(v) + 0.5);
    level.strike_lightning(host, middle, false);
    if level.is_thundering(&*host) != Some(true) {
        return;
    }
    for _ in 0..3 {
        let near = level
            .with_random(host, |random| middle.map(|v| v + random.next_gaussian()))
            .unwrap_or(middle);
        level.strike_lightning(host, near, false);
    }
}

/// The shot met a creature: a light blow, and it is thrown far away.
pub fn gust(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    id: u32,
    velocity: [f64; 3],
    by_arcana: bool,
) {
    let Some(entity) = host.entity(id) else {
        return;
    };
    let Some(living) = host.living(entity) else {
        return;
    };
    if !pay(host, player, GUST_COST, by_arcana) {
        return;
    }
    let by = player.entity();
    let _ = entity.hurt(host, "minecraft:player_attack", 1.0, Some(by), Some(by));
    let holds = living
        .attribute_value(&*host, "minecraft:knockback_resistance")
        .unwrap_or(0.0);
    let old = entity.velocity(&*host).unwrap_or_default();
    entity.set_velocity(host, nature::blown(old, velocity, holds));
}

/// The shot left the world by the top: rain turns to a thunderstorm.
pub fn storm(host: &mut dyn ServerHost, level: LevelRef) {
    if level.is_raining(&*host) != Some(true) {
        return;
    }
    let draw = level
        .with_random(host, |random| random.next_float())
        .unwrap_or(0.5);
    // As long as the game's own thunder.
    let ticks = 3_600 + (draw * 12_000.0) as i32;
    let done = level.set_weather(host, 0, ticks, true, true);
    log_later(
        ConsoleLevel::Info,
        format!("a shot left the sky: thunder {done}"),
    );
}
