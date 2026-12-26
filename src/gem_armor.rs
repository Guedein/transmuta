//! What the Gem Armour does beside its protection (`GemHelmet`, `GemChest`, `GemLegs`,
//! `GemFeet`), and walking on water and lava, which the amulets give too (`InternalAbilities`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::{
    ConsoleLevel, NS, gale, log_later, nova, plain, rings, rules, settings, stones, tools,
};

/// The key names in the helmet's and the boots' data.
const NIGHT: &str = "night_vision";
const STEP: &str = "step_assist";
const NIGHT_TICKS: i32 = 220;
/// How far the helmet's lightning reaches, and the power of the chestplate's blast.
const ZAP: f64 = 120.0;
const BLAST: f32 = 9.0;
/// The box the leggings push in, and the one a fall hurts in, around the player.
const PUSH: f64 = 3.5;
const CRUSH: f64 = 2.0;
/// Off hand, in the player's inventory.
const OFF_HAND: u32 = 40;

struct Items {
    helmet: ItemKey,
    chest: ItemKey,
    legs: ItemKey,
    boots: ItemKey,
    evertide: ItemKey,
    volcanite: ItemKey,
    night: EffectKey,
}
static ITEMS: OnceLock<Items> = OnceLock::new();
/// The players whose helmet and chestplate are ready to strike (`GEM_ARMOR_STATE`).
static READY: Mutex<BTreeSet<u128>> = Mutex::new(BTreeSet::new());
/// How high each sneaking player with the leggings was a tick ago.
static HEIGHTS: Mutex<BTreeMap<u128, f64>> = Mutex::new(BTreeMap::new());
/// The keys the player at this computer holds.
static INPUT: Mutex<Input> = Mutex::new(Input {
    forward: 0.0,
    jump: false,
    sneak: false,
});
/// Ticks since that player last jumped.
static JUMPED: Mutex<u32> = Mutex::new(u32::MAX);

pub fn register(registrar: &mut dyn Registrar) {
    let mut key = |name: &str| registrar.item_key(&format!("{NS}:{name}"));
    let (helmet, chest, legs, boots) = (
        key("gem_helmet"),
        key("gem_chestplate"),
        key("gem_leggings"),
        key("gem_boots"),
    );
    let (evertide, volcanite) = (key("evertide_amulet"), key("volcanite_amulet"));
    let _ = ITEMS.set(Items {
        helmet,
        chest,
        legs,
        boots,
        evertide,
        volcanite,
        night: registrar.effect_key("minecraft:night_vision"),
    });
}

pub fn forget_all() {
    if let Ok(mut ready) = READY.lock() {
        ready.clear();
    }
    if let Ok(mut heights) = HEIGHTS.lock() {
        heights.clear();
    }
}

fn wears(host: &dyn Host, player: PlayerRef, slot: EquipmentSlot, item: ItemKey) -> bool {
    host.living(player.entity())
        .and_then(|living| living.equipment(host, slot))
        .is_some_and(|stack| stack.item() == item)
}

/// Whether the player has `item` in the hotbar or the off hand.
fn carries(host: &dyn Host, player: PlayerRef, item: ItemKey) -> bool {
    player.inventory_slots(host).is_some_and(|slots| {
        slots
            .iter()
            .any(|(slot, stack)| (*slot < 9 || *slot == OFF_HAND) && stack.item() == item)
    })
}

fn has(stack: &ItemStack, what: &str) -> bool {
    matches!(rings::custom_data(stack).get(&what.into()), Some(Tag::Byte(on)) if *on != 0)
}

// ---------------------------------------------------------------------------------------------
// The server.
// ---------------------------------------------------------------------------------------------

/// What the worn pieces do each tick; true when fire can't hurt the player.
pub fn worn(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    let Some(items) = ITEMS.get() else {
        return false;
    };
    let entity = player.entity();
    let Some(living) = host.living(entity) else {
        return false;
    };
    let worn = |slot| living.equipment(&*host, slot);
    let helmet = worn(EquipmentSlot::Head).filter(|stack| stack.item() == items.helmet);
    let chest = worn(EquipmentSlot::Chest).is_some_and(|stack| stack.item() == items.chest);
    let legs = worn(EquipmentSlot::Legs).is_some_and(|stack| stack.item() == items.legs);
    let boots = worn(EquipmentSlot::Feet).filter(|stack| stack.item() == items.boots);

    if let Some(helmet) = &helmet {
        let hurt = living
            .health(&*host)
            .zip(living.max_health(&*host))
            .is_some_and(|(health, most)| health < most);
        if hurt && stones::may_heal(host, player) {
            living.heal(host, 2.0);
        }
        if has(helmet, NIGHT) {
            let effect = ActiveEffect::new(items.night, NIGHT_TICKS, 0, true, false, false);
            living.add_effect(host, &effect);
        } else if living.effect(&*host, items.night).is_some() {
            living.remove_effect(host, items.night);
        }
    }
    if chest {
        let hungry = player
            .food(&*host)
            .is_some_and(|food| food.level < 20 || food.saturation < food.level as f32);
        if hungry && stones::may_feed(host, player) && player.feed(host, 2, 10.0) {
            entity.game_event(host, "minecraft:eat");
        }
    }
    if boots.is_some() {
        entity.reset_fall_distance(host);
    }
    let step = boots.is_some_and(|stack| has(&stack, STEP));
    boost(host, living, "step_height", "gem_step_assist", 0.4, step);
    drop_on(host, player, legs);
    fluids(host, player, living, items, helmet.is_some(), chest);
    chest
}

/// Adds to an attribute while `on`, and takes it back after.
fn boost(
    host: &mut dyn ServerHost,
    living: LivingRef,
    attribute: &str,
    name: &str,
    amount: f64,
    on: bool,
) {
    let attribute = format!("minecraft:{attribute}");
    let Ok(id) = Identifier::parse(&format!("{NS}:{name}")) else {
        return;
    };
    let had = living
        .attribute_modifiers(&*host, &attribute)
        .is_some_and(|all| all.iter().any(|modifier| modifier.id == id));
    if on && !had {
        let modifier = AttributeModifier::new(id, amount, AttributeOperation::AddValue);
        living.add_attribute_modifier(host, &attribute, modifier, ModifierLifetime::Transient);
    } else if had && !on {
        living.remove_attribute_modifier(host, &attribute, &id);
    }
}

/// How hard a fall of `fall` blocks in a tick hits those below, if it does.
fn crush(fall: f64) -> Option<f32> {
    // More than any fall in a tick is a teleport.
    (fall > 0.08 && fall < 16.0).then_some((fall * 6.0) as f32)
}

/// The leggings of a sneaking player push all away, and hurt what they fall on.
fn drop_on(host: &mut dyn ServerHost, player: PlayerRef, legs: bool) {
    let me = player.entity();
    let sneaks = legs && me.is_shift_key_down(&*host) == Some(true);
    let Some(at) = me.position(&*host) else {
        return;
    };
    let Ok(mut heights) = HEIGHTS.lock() else {
        return;
    };
    let before = if sneaks {
        heights.insert(player.uuid(), at[1])
    } else {
        heights.remove(&player.uuid());
        None
    };
    drop(heights);
    if !sneaks {
        return;
    }
    gale::repel(host, player, PUSH);
    let fall = before.map_or(0.0, |before| before - at[1]);
    let (Some(damage), Some(level), Some(body)) =
        (crush(fall), player.level(&*host), me.bounding_box(&*host))
    else {
        return;
    };
    let [mut min, mut max] = tools::inflate(body, [CRUSH; 3]);
    min[1] -= fall;
    max[1] -= fall;
    for entity in level.entities_in(&*host, min, max).unwrap_or_default() {
        if entity != me
            && host.living(entity).is_some()
            && entity.is_alive(&*host) == Some(true)
            && entity.spectator(&*host) != Some(true)
        {
            let _ = entity.hurt(host, "minecraft:player_attack", damage, Some(me), Some(me));
        }
    }
}

/// On which fluid the player at `feet` stands: water, lava.
fn footing(host: &dyn Host, level: LevelRef, feet: [f64; 3]) -> (bool, bool) {
    let block = feet.map(|v| v.floor() as i32);
    let below = [block[0], (feet[1] - 1.0e-5).floor() as i32, block[2]];
    let open = level
        .block_state(host, block)
        .is_some_and(|state| host.block_states().is_air(state) == Some(true));
    let Some(fluid) = level
        .fluid_state(host, below)
        .filter(|state| open && !state.is_empty())
    else {
        return (false, false);
    };
    let is = |names: [&str; 2]| {
        names
            .iter()
            .any(|name| host.fluid_key(name) == Some(fluid.fluid))
    };
    (
        is(["minecraft:water", "minecraft:flowing_water"]),
        is(["minecraft:lava", "minecraft:flowing_lava"]),
    )
}

fn fluids(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    living: LivingRef,
    items: &Items,
    helmet: bool,
    chest: bool,
) {
    let me = player.entity();
    let evertide = carries(&*host, player, items.evertide);
    let volcanite = carries(&*host, player, items.volcanite);
    let (mut water, mut lava) = (false, false);
    if (evertide || volcanite || helmet || chest)
        && let (Some(level), Some(feet)) = (player.level(&*host), me.position(&*host))
    {
        (water, lava) = footing(&*host, level, feet);
        water &= evertide || helmet;
        lava &= volcanite || chest;
        if water || lava {
            if me.is_shift_key_down(&*host) != Some(true) {
                me.reset_fall_distance(host);
            }
        } else if (evertide || helmet)
            && me.is_in_water(&*host) == Some(true)
            && let Some(most) = me.max_air_supply(&*host)
            && me.air_supply(&*host).is_some_and(|air| air < most)
        {
            me.set_air_supply(host, most);
        }
    }
    let speed = "movement_speed";
    boost(
        host,
        living,
        speed,
        "water_speed_boost",
        0.15,
        water && evertide,
    );
    boost(
        host,
        living,
        speed,
        "lava_speed_boost",
        0.15,
        lava && volcanite,
    );
}

/// The helmet's and the boots' own keys. False when the piece is not worn.
pub fn toggle(host: &mut dyn ServerHost, player: PlayerRef, head: bool) -> bool {
    let (Some(items), Some(living)) = (ITEMS.get(), host.living(player.entity())) else {
        return false;
    };
    let (slot, item, what) = if head {
        (EquipmentSlot::Head, items.helmet, NIGHT)
    } else {
        (EquipmentSlot::Feet, items.boots, STEP)
    };
    let Some(stack) = living
        .equipment(&*host, slot)
        .filter(|stack| stack.item() == item)
    else {
        return false;
    };
    let on = !has(&stack, what);
    let mut data = rings::custom_data(&stack);
    data.insert(what.into(), Tag::Byte(i8::from(on)));
    if !on {
        data.remove(&what.into());
    }
    let done =
        rings::with_data(&stack, data).map(|new| living.set_equipment(host, slot, Some(new)));
    if !matches!(done, Some(Ok(_))) {
        log_later(ConsoleLevel::Warn, format!("{what} not changed: {done:?}"));
        return false;
    }
    let _ = player.action_bar(host, state(what, on));
    true
}

fn state(what: &str, on: bool) -> Text {
    let (color, word) = if on {
        ("green", "enabled")
    } else {
        ("red", "disabled")
    };
    let word = plain(color, Text::translate(format!("gem.{NS}.{word}"), vec![]));
    Text::translate(format!("gem.{NS}.{what}"), vec![word])
}

/// The keys ask for an empty hand (`isSafe`).
fn empty_handed(host: &dyn Host, player: PlayerRef) -> bool {
    settings::on(host, settings::UNSAFE_KEYS)
        || host
            .living(player.entity())
            .is_some_and(|living| living.hand_item(host, Hand::Main).is_none())
}

fn is_ready(player: PlayerRef) -> bool {
    READY
        .lock()
        .is_ok_and(|ready| ready.contains(&player.uuid()))
}

/// The charge key, with an empty hand and any piece on: gets the armour ready to strike, or not.
pub fn ready(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    let Some(items) = ITEMS.get().filter(|_| empty_handed(&*host, player)) else {
        return false;
    };
    let any = [
        (EquipmentSlot::Head, items.helmet),
        (EquipmentSlot::Chest, items.chest),
        (EquipmentSlot::Legs, items.legs),
        (EquipmentSlot::Feet, items.boots),
    ]
    .into_iter()
    .any(|(slot, item)| wears(&*host, player, slot, item));
    if !any {
        return false;
    }
    let Ok(mut ready) = READY.lock() else {
        return false;
    };
    let on = ready.insert(player.uuid());
    if !on {
        ready.remove(&player.uuid());
    }
    drop(ready);
    let word = if on { "activate" } else { "deactivate" };
    let _ = player.action_bar(host, Text::translate(format!("gem.{NS}.{word}"), vec![]));
    true
}

/// Whether the armour may strike; if the setting is off the player is told where it is.
fn allowed(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    let on = settings::on(&*host, settings::OFFENSIVE);
    if !on {
        let text = Text::translate(format!("{NS}.horizon.gem.offensive_off"), vec![]);
        let _ = player.action_bar(host, text);
    }
    on
}

/// The projectile key: the helmet calls lightning where the player looks.
pub fn zap(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    let Some(items) = ITEMS.get() else {
        return false;
    };
    if !is_ready(player)
        || !empty_handed(&*host, player)
        || !wears(&*host, player, EquipmentSlot::Head, items.helmet)
    {
        return false;
    }
    if !allowed(host, player) {
        return true;
    }
    let hit = player.entity().pick(&*host, ZAP).filter(|hit| !hit.miss);
    if let (Some(hit), Some(level)) = (hit, player.level(&*host)) {
        let at = hit.block.map(|v| f64::from(v) + 0.5);
        level.strike_lightning(host, at, false);
    }
    true
}

/// The extra function key: the chestplate blows up around the player, who feels nothing.
pub fn explode(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    let Some(items) = ITEMS.get() else {
        return false;
    };
    if !is_ready(player)
        || !empty_handed(&*host, player)
        || !wears(&*host, player, EquipmentSlot::Chest, items.chest)
    {
        return false;
    }
    if allowed(host, player)
        && let (Some(level), Some(at)) = (player.level(&*host), player.entity().position(&*host))
    {
        nova::blow(host, level, at, BLAST, player.uuid());
    }
    true
}

// ---------------------------------------------------------------------------------------------
// The player's own game: it alone moves them.
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
struct Input {
    forward: f32,
    jump: bool,
    sneak: bool,
}

pub fn input(event: &MovementInputEvent) {
    if let Ok(mut input) = INPUT.lock() {
        *input = Input {
            forward: event.forward,
            jump: event.jump,
            sneak: event.sneak,
        };
    }
}

/// How the player stands this tick.
#[derive(Clone, Copy, Debug, Default)]
struct Stance {
    boots: bool,
    legs: bool,
    /// On a fluid that holds them.
    floats: bool,
    grounded: bool,
    flying: bool,
    jumped: bool,
}

/// The speed the armour gives, in blocks a tick (`GemFeet`, `GemLegs`, `InternalAbilities`).
fn moved(mut speed: [f64; 3], stance: Stance, input: Input) -> [f64; 3] {
    if stance.boots {
        if !stance.flying && input.jump {
            speed[1] += 0.1;
        }
        if !stance.grounded {
            if speed[1] <= 0.0 {
                speed[1] *= 0.9;
            }
            let fast = speed.iter().map(|v| v * v).sum::<f64>() >= 3.0;
            let by = if stance.flying {
                1.0
            } else if input.forward < 0.0 {
                0.9
            } else if input.forward > 0.0 && !fast {
                1.1
            } else {
                1.0
            };
            speed[0] *= by;
            speed[2] *= by;
        }
    }
    if stance.legs && input.sneak && !stance.grounded && speed[1] > -8.0 && !stance.jumped {
        speed[1] -= 0.32;
    }
    if stance.floats && !input.sneak {
        speed[1] = 0.0;
    }
    speed
}

/// Before the player at this computer moves.
pub fn client_tick(host: &mut dyn ClientHost, player: PlayerRef) {
    if host.local_player() != Some(player) {
        return;
    }
    let (Some(items), Ok(input)) = (ITEMS.get(), INPUT.lock().map(|input| *input)) else {
        return;
    };
    let me = player.entity();
    let (Some(speed), Some(feet), Some(abilities)) = (
        me.velocity(&*host),
        me.position(&*host),
        player.abilities(&*host),
    ) else {
        return;
    };
    if me.spectator(&*host) == Some(true) || me.vehicle(&*host).is_some() {
        return;
    }
    let grounded = me.on_ground(&*host) == Some(true);
    let jumped = JUMPED.lock().is_ok_and(|mut since| {
        *since = if grounded && input.jump {
            0
        } else {
            since.saturating_add(1)
        };
        *since < 5
    });
    let on = |slot, item| wears(&*host, player, slot, item);
    let (water, lava) = player
        .level(&*host)
        .map_or((false, false), |level| footing(&*host, level, feet));
    let floats = water
        && (on(EquipmentSlot::Head, items.helmet) || carries(&*host, player, items.evertide))
        || lava
            && (on(EquipmentSlot::Chest, items.chest) || carries(&*host, player, items.volcanite));
    // A jump off the water is a jump: what goes up is left alone.
    let floats = floats && speed[1] <= 0.0 && !abilities.flying;
    let stance = Stance {
        boots: on(EquipmentSlot::Feet, items.boots),
        legs: on(EquipmentSlot::Legs, items.legs),
        floats,
        grounded,
        flying: abilities.flying,
        jumped,
    };
    let new = moved(speed, stance, input);
    if new != speed {
        host.set_local_player_velocity(new);
    }
    if floats && !input.sneak {
        host.set_local_player_on_ground(true);
    }
}

/// The boots double the speed: without this the view would widen by half (`PlayerRender`).
pub fn view(host: &dyn ClientHost, event: &mut ComputeFovModifierEvent<'_>) {
    let boots = ITEMS
        .get()
        .zip(host.local_player())
        .is_some_and(|(items, player)| wears(host, player, EquipmentSlot::Feet, items.boots));
    if boots {
        let (speed, walk) = (event.player.movement_speed, event.player.walking_speed);
        event.modifier = narrowed(event.base, speed, f64::from(walk), event.player.flying)
            + (event.modifier - event.base);
    }
}

/// The view's factor without the half the boots add, as far as the player lets speed change it.
fn narrowed(base: f32, speed: f64, walk: f64, flying: bool) -> f32 {
    if walk <= 0.0 {
        return base;
    }
    let raw = (speed / walk + 1.0) / 2.0 * if flying { 1.1 } else { 1.0 };
    if (raw - 1.0).abs() < 1.0e-3 {
        return base;
    }
    let scale = ((f64::from(base) - 1.0) / (raw - 1.0)).clamp(0.0, 1.0);
    base - 0.5 * scale as f32
}

pub fn tooltip(host: &dyn ClientHost, stack: &ItemStack, lines: &mut Vec<(Text, u32)>) {
    let Some(items) = ITEMS.get() else {
        return;
    };
    let item = stack.item();
    let key = |name: &str, usual: &str| {
        host.mod_key(NS, name)
            .map(|(key, _)| Text::literal(rules::key_label(&key)))
            .unwrap_or_else(|| Text::literal(usual))
    };
    let mut add = |line: Text| lines.push((line, u32::MAX));
    let mut say = |what: &str, words: Vec<Text>| {
        add(Text::translate(format!("{NS}.horizon.gem.{what}"), words));
    };
    let piece = if item == items.helmet {
        say("helmet", vec![]);
        say(
            "helmet.zap",
            vec![key("charge", "V"), key("fire_projectile", "R")],
        );
        Some((
            NIGHT,
            Text::literal(format!("Shift + {}", key_name(host, "helmet_toggle"))),
        ))
    } else if item == items.chest {
        say("chest", vec![]);
        say(
            "chest.blast",
            vec![key("charge", "V"), key("extra_function", "C")],
        );
        None
    } else if item == items.legs {
        say("legs", vec![]);
        None
    } else if item == items.boots {
        say("boots", vec![]);
        Some((STEP, key("boots_toggle", "X")))
    } else {
        None
    };
    if let Some((what, key)) = piece {
        add(Text::translate(
            format!("gem.{NS}.{what}.prompt"),
            vec![key],
        ));
        add(state(what, has(stack, what)));
    }
}

fn key_name(host: &dyn ClientHost, name: &str) -> String {
    host.mod_key(NS, name)
        .map_or_else(|| "X".into(), |(key, _)| rules::key_label(&key))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AIR: Stance = Stance {
        boots: true,
        legs: true,
        floats: false,
        grounded: false,
        flying: false,
        jumped: false,
    };

    fn near(a: [f64; 3], b: [f64; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1.0e-6)
    }

    #[test]
    fn the_boots_lift_and_glide() {
        let up = Input {
            jump: true,
            ..Input::default()
        };
        assert!(near(moved([0.0; 3], AIR, up), [0.0, 0.1, 0.0]));
        assert!(near(
            moved([0.0, -1.0, 0.0], AIR, Input::default()),
            [0.0, -0.9, 0.0]
        ));
        let run = Input {
            forward: 1.0,
            ..Input::default()
        };
        assert!(near(moved([0.5, 0.2, 0.0], AIR, run), [0.55, 0.2, 0.0]));
        // Fast enough: no more.
        assert!(near(moved([1.8, 0.0, 0.0], AIR, run), [1.8, 0.0, 0.0]));
        let back = Input {
            forward: -1.0,
            ..Input::default()
        };
        assert!(near(moved([0.5, 0.2, 0.0], AIR, back), [0.45, 0.2, 0.0]));
        // Flying is left as it is, but for the fall.
        let flying = Stance {
            flying: true,
            ..AIR
        };
        assert!(near(moved([0.5, 0.2, 0.0], flying, run), [0.5, 0.2, 0.0]));
    }

    #[test]
    fn the_leggings_drop_a_sneaking_player() {
        let sneak = Input {
            sneak: true,
            ..Input::default()
        };
        let legs = Stance {
            boots: false,
            ..AIR
        };
        assert!(near(
            moved([0.0, -1.0, 0.0], legs, sneak),
            [0.0, -1.32, 0.0]
        ));
        assert!(near(moved([0.0, -8.0, 0.0], legs, sneak), [0.0, -8.0, 0.0]));
        for still in [
            Stance {
                jumped: true,
                ..legs
            },
            Stance {
                grounded: true,
                ..legs
            },
        ] {
            assert!(near(moved([0.0, 0.3, 0.0], still, sneak), [0.0, 0.3, 0.0]));
        }
        assert_eq!(
            (crush(0.05), crush(2.0), crush(80.0)),
            (None, Some(12.0), None)
        );
    }

    #[test]
    fn a_fluid_holds_who_does_not_sneak() {
        let stance = Stance {
            floats: true,
            ..Stance::default()
        };
        let sneak = Input {
            sneak: true,
            ..Input::default()
        };
        let fall = [0.1, -0.08, 0.0];
        assert!(near(moved(fall, stance, Input::default()), [0.1, 0.0, 0.0]));
        assert!(near(moved(fall, stance, sneak), fall));
    }

    #[test]
    fn the_boots_leave_the_view_as_it_was() {
        // The boots alone: twice the speed, half more view.
        assert!((narrowed(1.5, 0.2, 0.1, false) - 1.0).abs() < 1.0e-6);
        // The player lets speed change half of it, or nothing.
        assert!((narrowed(1.25, 0.2, 0.1, false) - 1.0).abs() < 1.0e-6);
        assert!((narrowed(1.0, 0.2, 0.1, false) - 1.0).abs() < 1.0e-6);
    }
}
