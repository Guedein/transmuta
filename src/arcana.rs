//! The Ring of Arcana in the game (`Arcana`): the Zero Ring, the Ignition Ring, the Harvest
//! Goddess Band and Swiftwolf's Rending Gale in one, which works without fuel. Only its shots
//! that hit are paid for.

use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::nature::Cells;
use super::powers::{self, POWER};
use super::rings::{self, OFF_HAND};
use super::{NS, custom_int, gale, tools};

const MODE: &str = "transmuta_mode";
/// The first flag tells the picture that the ring is on, the next ones its power.
const LOOK: &str = "minecraft:custom_model_data";

static ITEM: OnceLock<ItemKey> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Zero,
    Ignition,
    Harvest,
    Gale,
}

impl Mode {
    const ALL: [Self; 4] = [Self::Zero, Self::Ignition, Self::Harvest, Self::Gale];

    fn of(n: i32) -> Self {
        usize::try_from(n)
            .ok()
            .and_then(|n| Self::ALL.get(n).copied())
            .unwrap_or(Self::Zero)
    }

    fn next(self) -> Self {
        Self::of(self as i32 + 1)
    }

    /// What tells the picture: on, then each power but the first.
    fn flags(self, on: bool) -> Vec<bool> {
        let powers = Self::ALL.into_iter().skip(1).map(|mode| mode == self);
        std::iter::once(on).chain(powers).collect()
    }
}

struct Use {
    player: u128,
    hand: Hand,
    /// The block used and its side, to set on fire.
    on: Option<([i32; 3], [i32; 3])>,
}
static USES: Mutex<Vec<Use>> = Mutex::new(Vec::new());

fn ask(what: Use) {
    if let Ok(mut uses) = USES.lock() {
        uses.push(what);
    }
}

pub fn is_arcana(item: ItemKey) -> bool {
    ITEM.get() == Some(&item)
}

pub fn mode(stack: &ItemStack) -> Mode {
    Mode::of(custom_int(stack, MODE))
}

/// The name of the ring's power.
pub fn mode_name(stack: &ItemStack) -> Text {
    let n = mode(stack) as i32 + 1;
    Text::translate(format!("mode.{NS}.arcana.{n}"), vec![])
}

fn with(stack: &ItemStack, on: bool, mode: Mode) -> Option<ItemStack> {
    let mut data = rings::custom_data(stack);
    data.remove(&MODE.into());
    data.remove(&rings::ACTIVE.into());
    if mode != Mode::Zero {
        data.insert(MODE.into(), Tag::Int(mode as i32));
    }
    if on {
        data.insert(rings::ACTIVE.into(), Tag::Byte(1));
    }
    let mut out = rings::with_data(stack, data)?;
    let mut parts = out
        .components()
        .map(|c| c.as_nbt().clone())
        .unwrap_or_default();
    parts.remove(&LOOK.into());
    let flags = mode.flags(on);
    if flags.contains(&true) {
        let flags = flags.into_iter().map(|on| Tag::Byte(i8::from(on)));
        let look: Compound = [("flags".into(), Tag::List(flags.collect()))].into();
        parts.insert(LOOK.into(), Tag::Compound(look));
    }
    out.set_components(parts).ok()?;
    Some(out)
}

struct Arcana;

#[mod_api::horizon_part]
impl ItemPart for Arcana {
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(_) = host else {
            return Some(InteractionResult::Consume);
        };
        ask(Use {
            player: event.player,
            hand: event.hand,
            on: None,
        });
        Some(InteractionResult::SuccessServer)
    }

    /// Only the power of ignition does something to a block.
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        if mode(event.stack) != Mode::Ignition {
            return None;
        }
        let HostSide::Server(_) = host else {
            return Some(InteractionResult::Consume);
        };
        ask(Use {
            player: event.player,
            hand: event.hand,
            on: Some((event.pos, event.face)),
        });
        Some(InteractionResult::SuccessServer)
    }

    /// Crafting gives the ring back as it was.
    fn crafting_remainder(&self, _host: &dyn Host, event: &mut CraftingRemainderEvent<'_>) {
        let mut same = event.stack.clone();
        if same.set_count(1).is_ok() {
            *event.remainder = Some(same);
        }
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let item = registrar.item_key(&format!("{NS}:arcana_ring"));
    registrar.item_part(item, Arcana);
    let _ = ITEM.set(item);
}

pub fn forget_all() {
    if let Ok(mut uses) = USES.lock() {
        uses.clear();
    }
}

fn held(host: &dyn Host, player: PlayerRef, hand: Hand) -> Option<ItemStack> {
    host.living(player.entity())?
        .hand_item(host, hand)
        .filter(|stack| is_arcana(stack.item()))
}

fn hold(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand, stack: ItemStack) -> bool {
    host.living(player.entity())
        .is_some_and(|living| matches!(living.set_hand_item(host, hand, Some(stack)), Ok(true)))
}

/// The right clicks: fire on a block, or the ring turned on or off.
pub fn tick(host: &mut dyn ServerHost) {
    let uses = USES
        .lock()
        .map(|mut uses| std::mem::take(&mut *uses))
        .unwrap_or_default();
    for asked in uses {
        let Some(player) = host.player(asked.player) else {
            continue;
        };
        let Some(stack) = held(&*host, player, asked.hand) else {
            continue;
        };
        if let Some((at, face)) = asked.on
            && let Some(level) = player.level(&*host)
            && powers::light(host, player, level, at, face)
        {
            continue;
        }
        let on = !rings::is_on(&stack);
        let Some(new) = with(&stack, on, mode(&stack)) else {
            continue;
        };
        if hold(host, player, asked.hand, new) {
            let what = if on { "on" } else { "off" };
            rings::say(host, player, &format!("{NS}:arcana_ring"), what);
        }
    }
}

/// The mode key: the ring in either hand takes its next power.
pub fn mode_key(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    for hand in Hand::BOTH {
        let Some(stack) = held(&*host, player, hand) else {
            continue;
        };
        let Some(new) = with(&stack, rings::is_on(&stack), mode(&stack).next()) else {
            continue;
        };
        let name = mode_name(&new);
        if hold(host, player, hand, new) {
            let line = Text::translate(format!("mode.{NS}.switch"), vec![name]);
            let _ = player.action_bar(host, line);
            return true;
        }
    }
    false
}

/// The special key: with the power of ignition, a wide row of fire around the player, across the
/// way they look. True for any power, as the key is the ring's.
pub fn blaze(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> bool {
    let entity = player.entity();
    let Some(stack) = held(&*host, player, hand) else {
        return false;
    };
    if mode(&stack) == Mode::Ignition
        && entity.spectator(&*host) != Some(true)
        && let Some(level) = player.level(&*host)
        && let Some(body) = entity.bounding_box(&*host)
    {
        let by = row(entity.direction(&*host).unwrap_or("north"));
        powers::blaze(player, level, Cells::of(tools::inflate(body, by)));
        rings::sound_at(host, player, POWER, 1.0, 1.0);
    }
    true
}

fn row(facing: &str) -> [f64; 3] {
    match facing {
        "west" | "east" => [3.0, 5.0, 30.0],
        _ => [30.0, 5.0, 3.0],
    }
}

/// What the active rings in the hotbar and the off hand do each tick.
pub fn carried(host: &mut dyn ServerHost, player: PlayerRef, inventory: &[(u32, ItemStack)]) {
    let active: Vec<Mode> = inventory
        .iter()
        .filter(|(slot, stack)| {
            (*slot < 9 || *slot == OFF_HAND) && is_arcana(stack.item()) && rings::is_on(stack)
        })
        .map(|(_, stack)| mode(stack))
        .collect();
    if active.is_empty() {
        return;
    }
    let (Some(level), Some(body)) = (player.level(&*host), player.entity().bounding_box(&*host))
    else {
        return;
    };
    let mut dice = powers::dice(host, level);
    let reach = |by: [f64; 3]| Cells::of(tools::inflate(body, by));
    for mode in active {
        match mode {
            Mode::Zero => powers::frost(host, player, level, reach([5.0; 3]), &mut dice),
            Mode::Ignition => {
                powers::ignite(host, player, level, reach([8.0, 5.0, 8.0]), &mut dice);
            }
            Mode::Harvest => {
                powers::grow(host, player, level, reach([5.0, 3.0, 5.0]), true, &mut dice);
            }
            Mode::Gale => gale::repel(host, player, gale::SHIELD),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_powers_follow_each_other() {
        let mut mode = Mode::Zero;
        for next in [Mode::Ignition, Mode::Harvest, Mode::Gale, Mode::Zero] {
            mode = mode.next();
            assert_eq!(mode, next);
        }
        assert_eq!((Mode::of(-1), Mode::of(9)), (Mode::Zero, Mode::Zero));
    }

    #[test]
    fn the_picture_knows_the_power() {
        assert_eq!(Mode::Zero.flags(true), [true, false, false, false]);
        assert_eq!(Mode::Harvest.flags(true), [true, false, true, false]);
        assert!(!Mode::Zero.flags(false).contains(&true));
    }

    #[test]
    fn the_row_of_fire_lies_across() {
        assert_eq!(row("north"), [30.0, 5.0, 3.0]);
        assert_eq!(row("east"), [3.0, 5.0, 30.0]);
    }
}
