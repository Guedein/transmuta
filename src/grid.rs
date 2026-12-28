//! What Project Expansion's EMC storages and pipes share: which blocks hold EMC, the sides of a
//! block, the wrench, and how EMC goes from one block to another.

use std::collections::HashMap;

use super::*;
use crate::collector::{COLLECTORS, EXPANDED, EXPANDED_RELAYS, FLOWERS, LINKS, RELAYS};
use crate::storage::TIERS;

pub const PIPE: &str = "emc_pipe";
/// The names of the sides, in the order of `Direction::ALL`.
pub const NAMES: [&str; 6] = ["down", "up", "north", "south", "west", "east"];
/// The tags whose items are wrenches, from any mod.
const WRENCHES: [&str; 2] = ["c:tools/wrench", "c:wrenches"];

/// What a block does with EMC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// It holds some that a pipe may take, as a collector does.
    Source,
    /// It only takes some, as a condenser does.
    Taker,
    /// The storage at this place of `TIERS`.
    Storage(usize),
    Pipe,
}

/// How one side of a storage or of a pipe is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Input,
    Output,
    Off,
    None,
    Connected,
    Extracting,
    Cut,
}

impl Side {
    const ALL: [(Self, &'static str); 7] = [
        (Self::Input, "input"),
        (Self::Output, "output"),
        (Self::Off, "off"),
        (Self::None, "none"),
        (Self::Connected, "connected"),
        (Self::Extracting, "extracting"),
        (Self::Cut, "cut"),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL[self as usize].1
    }

    fn named(name: &str) -> Self {
        let found = Self::ALL.iter().find(|(_, own)| *own == name);
        found.map_or(Self::None, |(side, _)| *side)
    }

    /// A storage's side after a turn of the wrench, or the one before.
    fn turned(self, back: bool) -> Self {
        match (self, back) {
            (Self::Input, false) | (Self::Off, true) => Self::Output,
            (Self::Output, false) | (Self::Input, true) => Self::Off,
            _ => Self::Input,
        }
    }
}

static ROLES: OnceLock<HashMap<BlockKey, Role>> = OnceLock::new();
/// The sides of each state met so far.
static SIDES: Mutex<Option<HashMap<BlockState, [Side; 6]>>> = Mutex::new(None);

pub fn role(block: BlockKey) -> Option<Role> {
    ROLES.get()?.get(&block).copied()
}

pub fn role_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<(BlockState, Role)> {
    let state = level.block_state(host, pos)?;
    Some((state, role(state.block())?))
}

/// The sides of a storage or of a pipe.
pub fn sides(states: &dyn BlockMetadata, state: BlockState) -> [Side; 6] {
    let known = SIDES
        .lock()
        .ok()
        .and_then(|sides| sides.as_ref()?.get(&state).copied());
    if let Some(sides) = known {
        return sides;
    }
    let sides = NAMES.map(|name| {
        let value = state.property(states, name).ok().flatten();
        value.map_or(Side::None, Side::named)
    });
    if let Ok(mut all) = SIDES.lock() {
        all.get_or_insert_with(HashMap::new).insert(state, sides);
    }
    sides
}

// ---------------------------------------------------------------------------------------------
// The EMC.
// ---------------------------------------------------------------------------------------------

/// The EMC that can be taken out of the block at `pos` by its side `face`, and who holds it.
pub fn holds(
    host: &dyn Host,
    level: LevelRef,
    pos: [i32; 3],
    face: Direction,
) -> Option<(BlockEntityRef, u64)> {
    let (state, role) = role_at(host, level, pos)?;
    let open = match role {
        Role::Source => true,
        Role::Storage(_) => sides(&host.block_states(), state)[face as usize] == Side::Output,
        _ => false,
    };
    let entity = open.then(|| host.block_entity(level, pos)).flatten()?;
    Some((entity, read_emc(&entity.data(host)?)))
}

/// The machine `entity` holds `emc` from now on; false when that can't be written.
pub fn write(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    entity: BlockEntityRef,
    emc: u64,
) -> bool {
    let data: Compound = [("emc".into(), long(emc))].into();
    match entity.merge_data_quiet(host, data) {
        Ok(_) => {
            flow::of(flow::there(level, pos), |me| me.now_holds(emc));
            true
        }
        Err(error) => {
            log_later(
                ConsoleLevel::Warn,
                format!("a block kept its EMC: {error:?}"),
            );
            false
        }
    }
}

/// Sends up to `emc` from the machine at `from` in the block at `to`, by its side `face`: how much
/// went. A storage has it at once, so nothing is on its way when a chunk is put away.
pub fn send(
    host: &mut dyn ServerHost,
    level: LevelRef,
    from: Place,
    (to, face): ([i32; 3], Direction),
    emc: u64,
) -> u64 {
    let Some((state, role)) = role_at(&*host, level, to).filter(|_| emc > 0) else {
        return 0;
    };
    let there = flow::there(level, to);
    let Role::Storage(tier) = role else {
        return if role == Role::Pipe {
            0
        } else {
            flow::put(from, there, face, emc)
        };
    };
    if sides(&host.block_states(), state)[face as usize] != Side::Input {
        return 0;
    }
    let Some(entity) = host.block_entity(level, to) else {
        return 0;
    };
    let Some(data) = entity.data(&*host) else {
        return 0;
    };
    let before = read_emc(&data);
    let full = before.saturating_add(flow::of(there, |me| me.waiting()));
    let part = emc.min(TIERS[tier].most.saturating_sub(full));
    if part > 0 && write(host, level, to, entity, before + part) {
        part
    } else {
        0
    }
}

// ---------------------------------------------------------------------------------------------
// The clicks.
// ---------------------------------------------------------------------------------------------

/// The side each player clicked last: a pipe shows a screen for each.
static CLICKED: Mutex<Option<HashMap<u128, Direction>>> = Mutex::new(None);
/// The same in this player's own game.
static SEEN: Mutex<Option<Direction>> = Mutex::new(None);

pub fn clicked(player: u128, side: Direction) {
    if let Ok(mut all) = CLICKED.lock() {
        all.get_or_insert_with(HashMap::new).insert(player, side);
    }
}

/// The side this player's own game shows.
pub fn seen() -> Option<Direction> {
    SEEN.lock().ok().and_then(|side| *side)
}

/// The side whose screen opens: the server says for whom.
pub fn shown(host: &dyn Host) -> Option<Direction> {
    match host.acting_player() {
        Some(player) => CLICKED
            .lock()
            .ok()
            .and_then(|all| all.as_ref()?.get(&player.uuid()).copied()),
        None => seen(),
    }
}

pub fn face_of(hit: &BlockHit) -> Direction {
    let side = Direction::ALL.into_iter();
    side.clone()
        .find(|side| side.normal() == hit.face)
        .unwrap_or(Direction::Up)
}

fn is_wrench(host: &dyn Host, stack: &ItemStack) -> bool {
    WRENCHES.iter().any(|tag| {
        let tag = Identifier::parse(tag)
            .ok()
            .and_then(|id| host.tags().key(&id));
        tag.and_then(|tag| host.tags().is_in_tag(stack.item(), tag)) == Some(true)
    })
}

/// A click on a storage or a pipe, before the block answers it: the wrench works
/// here, so that it does when its player sneaks too. Some when the click ends here.
pub fn click(host: HostSide<'_>, event: &UseItemOnBlockEvent<'_>) -> Option<InteractionResult> {
    let click = event.click;
    match host {
        HostSide::Client(host) => {
            let level = host.local_player()?.level(&*host)?;
            let (state, role) = role_at(&*host, level, click.pos)?;
            match event.phase {
                UsePhase::ItemBeforeBlock => {
                    let turns = matches!(role, Role::Pipe | Role::Storage(_));
                    let wrench = turns && is_wrench(&*host, click.stack?);
                    wrench.then_some(InteractionResult::Success)
                }
                UsePhase::Block => {
                    let side = match role {
                        Role::Pipe => pipe::arm(click.pos, &click.hit),
                        _ => return None,
                    };
                    if role == Role::Pipe
                        && sides(&host.block_states(), state)[side as usize] != Side::Extracting
                    {
                        // Nothing opens: the block in hand is placed.
                        return Some(InteractionResult::Pass);
                    }
                    if let Ok(mut seen) = SEEN.lock() {
                        *seen = Some(side);
                    }
                    None
                }
                _ => None,
            }
        }
        HostSide::Server(host) => {
            if event.phase != UsePhase::ItemBeforeBlock {
                return None;
            }
            let player = host.player(click.player)?;
            let level = player.level(&*host)?;
            let (state, role) = role_at(&*host, level, click.pos)?;
            if !matches!(role, Role::Pipe | Role::Storage(_)) || !is_wrench(&*host, click.stack?) {
                return None;
            }
            let sneaks = player.entity().is_shift_key_down(&*host) == Some(true);
            let turned = if role == Role::Pipe {
                pipe::turn(host, level, click, state, sneaks)
            } else {
                turn(host, level, click, state, sneaks)
            };
            if turned == Some(true) {
                let middle = click.pos.map(|v| f64::from(v) + 0.5);
                let sound = "minecraft:entity.item_frame.rotate_item";
                let _ = level.play_sound(host, sound, middle, SoundSource::Blocks, 0.5, 1.0);
            }
            Some(InteractionResult::SuccessServer)
        }
    }
}

/// Changes the block and tells its neighbours; false when the game refuses.
pub fn set(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], state: BlockState) -> bool {
    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
    level.set_block(host, pos, state, flags) == Ok(true)
}

/// The wrench on a side of a storage: in, out, off.
fn turn(
    host: &mut dyn ServerHost,
    level: LevelRef,
    click: &BlockClick<'_>,
    state: BlockState,
    back: bool,
) -> Option<bool> {
    let side = face_of(&click.hit) as usize;
    let states = host.block_states();
    let next = sides(&states, state)[side].turned(back);
    let state = state.with(&states, NAMES[side], next.name()).ok()?;
    let done = set(host, level, click.pos, state);
    if done {
        let name = Text::translate(format!("{NS}.horizon.side.{}", NAMES[side]), vec![]);
        let key = format!("storage.side.{}", next.name());
        flower::say(host, click.player, "gray", &key, vec![name]);
    }
    Some(done)
}

pub fn register(registrar: &mut dyn Registrar) {
    let mut roles = HashMap::new();
    let mut add = |name: &str, role: Role| {
        roles.insert(registrar.block_key(&format!("{NS}:{name}")), role);
    };
    for tier in COLLECTORS.iter().chain(&EXPANDED) {
        add(tier.name, Role::Source);
    }
    for tier in &RELAYS {
        add(tier.name, Role::Source);
    }
    for tier in &EXPANDED_RELAYS {
        add(tier.name, Role::Source);
    }
    for tier in &FLOWERS {
        add(tier.name, Role::Source);
    }
    for tier in &LINKS {
        add(tier.name, Role::Taker);
    }
    for name in furnace::NAMES.into_iter().chain([
        "condenser_mk1",
        "condenser_mk2",
        "condenser_mk3",
        refinery::NAME,
    ]) {
        add(name, Role::Taker);
    }
    for (n, tier) in TIERS.iter().enumerate() {
        add(tier.name, Role::Storage(n));
    }
    add(PIPE, Role::Pipe);
    let _ = ROLES.set(roles);
}

pub fn forget_all() {
    if let Ok(mut sides) = SIDES.lock() {
        *sides = None;
    }
    if let Ok(mut clicked) = CLICKED.lock() {
        *clicked = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrench_goes_round_a_storage_side_both_ways() {
        let mut side = Side::Input;
        for next in [Side::Output, Side::Off, Side::Input] {
            assert_eq!(next.turned(true), side);
            side = side.turned(false);
            assert_eq!(side, next);
        }
        for (side, name) in Side::ALL {
            assert_eq!((side.name(), Side::named(name)), (name, side));
        }
        assert_eq!(Direction::ALL.map(|side| side as usize), [0, 1, 2, 3, 4, 5]);
    }
}
