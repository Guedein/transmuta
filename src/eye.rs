//! The Mercurial Eye (`MercurialEye`): puts blocks in the world, or changes those there, for the
//! EMC of the Klein Star inside it.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::clicks::{self, Drag};
use super::rings;
use super::tools;
use super::{
    CHARGE_DATA, ConsoleLevel, NS, add_drop, bags, block_id, custom_int, drop_pile, held, klein,
    log_later, powers, server_values,
};

pub const CHARGES: u8 = 4;
const MODE: &str = "transmuta_eye_mode";
const STAR: &str = "transmuta_star";
const BLOCK: &str = "transmuta_eye_block";
/// The menu's two places: the star, and the block to make.
const PLACES: usize = 2;
/// How far ahead a block is made in the air.
const REACH: f64 = 2.0;
/// ProjectE's own sounds can't be shipped.
const WORKED: &str = "minecraft:block.enchantment_table.use";
const REFUSED: &str = "minecraft:block.beacon.deactivate";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Creation,
    Extension,
    Transmutation,
}

/// ProjectE's two classic modes and its pillar are left out, as the user asked.
const MODES: [Mode; 3] = [Mode::Creation, Mode::Extension, Mode::Transmutation];

struct Use {
    player: u128,
    hand: Hand,
    /// The block clicked and the way its face points; none for a click in the air.
    on: Option<([i32; 3], [i32; 3])>,
}

/// An eye a player has open.
struct Open {
    window: i32,
    held: usize,
    drag: Drag,
    fresh: bool,
}

pub(super) static ITEM: OnceLock<ItemKey> = OnceLock::new();
static USES: Mutex<Vec<Use>> = Mutex::new(Vec::new());
static OPEN: Mutex<BTreeMap<u128, Open>> = Mutex::new(BTreeMap::new());

pub fn is_eye(item: ItemKey) -> bool {
    ITEM.get() == Some(&item)
}

pub fn charge(stack: &ItemStack) -> u8 {
    u8::try_from(custom_int(stack, CHARGE_DATA))
        .unwrap_or(0)
        .min(CHARGES)
}

fn mode_index(stack: &ItemStack) -> usize {
    usize::try_from(custom_int(stack, MODE))
        .unwrap_or(0)
        .min(MODES.len() - 1)
}

pub fn mode_name(stack: &ItemStack) -> Text {
    let n = mode_index(stack) + 1;
    Text::translate(format!("mode.{NS}.mercurial_eye.{n}"), vec![])
}

/// Whether there is a Klein Star in an eye, even one the game can't read any more.
pub fn has_star(eye: &ItemStack) -> bool {
    is_eye(eye.item()) && rings::custom_data(eye).contains_key(&STAR.into())
}

/// The Klein Star in an eye.
pub fn star(host: &dyn Host, eye: &ItemStack) -> Option<ItemStack> {
    if !is_eye(eye.item()) {
        return None;
    }
    match rings::custom_data(eye).get(&STAR.into()) {
        Some(Tag::Compound(saved)) => ItemStack::from_saved_nbt(host, saved),
        _ => None,
    }
}

fn with_star(host: &dyn Host, eye: &ItemStack, star: Option<&ItemStack>) -> Option<ItemStack> {
    let mut data = rings::custom_data(eye);
    data.remove(&STAR.into());
    if let Some(star) = star {
        data.insert(STAR.into(), Tag::Compound(star.to_saved_nbt(host)?));
    }
    rings::with_data(eye, data)
}

/// The id of the item whose block the eye makes.
fn chosen(eye: &ItemStack) -> Option<String> {
    match rings::custom_data(eye).get(&BLOCK.into()) {
        Some(Tag::String(id)) => id.to_string().ok(),
        _ => None,
    }
}

fn with_chosen(eye: &ItemStack, id: Option<&str>) -> Option<ItemStack> {
    let mut data = rings::custom_data(eye);
    data.remove(&BLOCK.into());
    if let Some(id) = id {
        data.insert(BLOCK.into(), Tag::String(id.into()));
    }
    rings::with_data(eye, data)
}

// ---------------------------------------------------------------------------------------------
// Which blocks.
// ---------------------------------------------------------------------------------------------

/// The items that put down a block of another name.
const OTHER_NAMES: [(&str, &str); 11] = [
    ("minecraft:redstone", "minecraft:redstone_wire"),
    ("minecraft:string", "minecraft:tripwire"),
    ("minecraft:wheat_seeds", "minecraft:wheat"),
    ("minecraft:beetroot_seeds", "minecraft:beetroots"),
    ("minecraft:melon_seeds", "minecraft:melon_stem"),
    ("minecraft:pumpkin_seeds", "minecraft:pumpkin_stem"),
    ("minecraft:carrot", "minecraft:carrots"),
    ("minecraft:potato", "minecraft:potatoes"),
    ("minecraft:cocoa_beans", "minecraft:cocoa"),
    ("minecraft:sweet_berries", "minecraft:sweet_berry_bush"),
    ("minecraft:glow_berries", "minecraft:cave_vines"),
];

fn block_of(item: &str) -> &str {
    let other = OTHER_NAMES.iter().find(|(from, _)| *from == item);
    other.map_or(item, |(_, block)| block)
}

fn item_of(block: &str) -> &str {
    let other = OTHER_NAMES.iter().find(|(_, to)| *to == block);
    other.map_or(block, |(item, _)| item)
}

/// What a block is worth, as its item is; nothing for air, water and the like.
fn worth(values: &BTreeMap<String, u64>, block: &str) -> u64 {
    let value = |id: &str| values.get(id).copied();
    value(item_of(block))
        .or_else(|| value(&block.replacen("wall_", "", 1)))
        .unwrap_or(0)
}

/// Goes from block to block over a surface facing `out`, on from each one that `hit` changed,
/// until a square of `2 * charge + 1` is done or four times as many were tried.
fn spread(
    start: [i32; 3],
    out: [i32; 3],
    charge: u8,
    mut hit: impl FnMut([i32; 3]) -> bool,
) -> u32 {
    let side = 2 * u32::from(charge) + 1;
    let size = side * side;
    let mut next = VecDeque::from([start]);
    let mut seen = HashSet::from([start]);
    let mut hits = 0;
    for _ in 0..size * 4 {
        let Some(at) = next.pop_front() else {
            break;
        };
        if !hit(at) {
            continue;
        }
        hits += 1;
        if hits >= size {
            break;
        }
        for axis in [1, 2, 0].into_iter().filter(|axis| out[*axis] == 0) {
            for way in [-1, 1] {
                let mut beside = at;
                beside[axis] += way;
                if seen.insert(beside) {
                    next.push_back(beside);
                }
            }
        }
    }
    hits
}

fn plus(at: [i32; 3], step: [i32; 3]) -> [i32; 3] {
    std::array::from_fn(|i| at[i] + step[i])
}

/// The face that points `out`, under both of its names.
fn facing(out: [i32; 3]) -> (BlockFace, Direction) {
    match out {
        [0, -1, 0] => (BlockFace::Down, Direction::Down),
        [0, 0, -1] => (BlockFace::North, Direction::North),
        [0, 0, 1] => (BlockFace::South, Direction::South),
        [-1, 0, 0] => (BlockFace::West, Direction::West),
        [1, 0, 0] => (BlockFace::East, Direction::East),
        _ => (BlockFace::Up, Direction::Up),
    }
}

// ---------------------------------------------------------------------------------------------
// Placing them.
// ---------------------------------------------------------------------------------------------

/// One use of an eye.
struct Work {
    player: PlayerRef,
    level: LevelRef,
    eye: ItemStack,
    star: ItemStack,
    /// What is placed: the block, the item clicked with and what one costs.
    block: BlockKey,
    item: Option<ItemKey>,
    cost: u64,
    face: Direction,
    out: [i32; 3],
    source: PlacementSource,
    drops: Vec<ItemStack>,
    /// The star could not pay for a block.
    poor: bool,
}

impl Work {
    /// The state the block takes at `at`, clicked on its face.
    fn state(&self, host: &mut dyn ServerHost, at: [i32; 3]) -> Option<BlockState> {
        let [x, y, z] = at;
        let mut context = PlacementContext::new(BlockPos { x, y, z }, self.face, self.item);
        context.hit =
            std::array::from_fn(|i| f64::from(at[i]) + 0.5 + 0.5 * f64::from(self.out[i]));
        context.replace_clicked = true;
        context.set_source(self.source);
        self.level
            .state_for_placement(host, self.block, &context)
            .ok()
            .flatten()
    }

    /// Puts `fixed` at `at`, or the state the block takes there (`doBlockPlace`).
    fn place(
        &mut self,
        host: &mut dyn ServerHost,
        at: [i32; 3],
        fixed: Option<BlockState>,
    ) -> bool {
        let Some(old) = self.level.block_state(&*host, at) else {
            return false;
        };
        if host.block_states().has_block_entity(old) != Some(false) {
            return false;
        }
        let Some(new) = fixed.or_else(|| self.state(host, at)) else {
            return false;
        };
        if new == old {
            return false;
        }
        let was = block_id(&*host, old).map_or(0, |id| worth(&server_values(), &id));
        if klein::held(&self.star).unwrap_or(0) < self.cost.saturating_sub(was) {
            self.poor = true;
            return false;
        }
        if was == 0
            && host
                .block_states()
                .destroy_speed(old)
                .is_none_or(|speed| speed < 0.0)
        {
            return false;
        }
        // A block without a value is not lost: it drops.
        let mut fallen = Vec::new();
        if was == 0 && host.block_states().is_air(old) != Some(true) {
            let by = Some(self.player.entity());
            match self.level.block_drops(host, at, Some(&self.eye), by) {
                Ok(Some(drops)) => fallen = drops,
                _ => return false,
            }
        }
        if !powers::put(host, self.player, self.level, at, new) {
            return false;
        }
        for drop in fallen {
            add_drop(&*host, &mut self.drops, drop);
        }
        let paid = if was > self.cost {
            klein::charge(&self.star, was - self.cost)
        } else {
            klein::draw(&self.star, self.cost - was)
        };
        if let Some((star, _)) = paid {
            self.star = star;
        }
        true
    }

    fn free(&self, host: &dyn Host, at: [i32; 3], state: BlockState) -> bool {
        self.level.is_unobstructed(host, at, state) == Ok(true)
    }

    fn replaceable(&self, host: &dyn Host, at: [i32; 3]) -> bool {
        self.level
            .block_state(host, at)
            .is_some_and(|state| host.block_states().replaceable(state) == Some(true))
    }
}

fn say(host: &mut dyn ServerHost, player: PlayerRef, what: &str) {
    rings::sound_at(host, player, REFUSED, 1.0, 1.0);
    let line = Text::translate(format!("{NS}.horizon.eye.{what}"), vec![]);
    let _ = player.action_bar(host, line);
}

/// `MercurialEye.formBlocks`.
fn form(host: &mut dyn ServerHost, asked: &Use) -> Option<()> {
    let player = host.player(asked.player)?;
    let entity = player.entity();
    let slot = powers::hand_slot(&*host, player, asked.hand)?;
    let eye = powers::in_slot(&*host, player, slot).filter(|stack| is_eye(stack.item()))?;
    let mode = MODES[mode_index(&eye)];
    if entity.spectator(&*host) == Some(true) || asked.on.is_none() && mode != Mode::Creation {
        return None;
    }
    let Some(star) = star(&*host, &eye) else {
        say(host, player, "no_star");
        open(host, player, asked.hand);
        return None;
    };
    let level = player.level(&*host)?;
    let (start, face) = match asked.on {
        Some((at, face)) => (at, Some(face)),
        None => {
            let (from, look) = (entity.eye_position(&*host)?, entity.view_vector(&*host)?);
            let at = std::array::from_fn(|i| (from[i] + look[i] * REACH).floor() as i32);
            (at, None)
        }
    };
    let found = level.block_state(&*host, start)?;
    let values = server_values();
    let found_id = block_id(&*host, found)?;
    let target = chosen(&eye);
    let extends = mode == Mode::Extension;
    let (block, cost) = match &target {
        Some(item) => (block_of(item), values.get(item).copied().unwrap_or(0)),
        None if extends => (found_id.as_str(), worth(&values, &found_id)),
        None => {
            say(host, player, "no_block");
            open(host, player, asked.hand);
            return None;
        }
    };
    if cost == 0 {
        say(host, player, "no_value");
        return None;
    }
    let item = target.as_deref().unwrap_or(item_of(block));
    let item = super::item_key(&*host, item);
    let block = host.block_key(block)?;
    let [yaw, pitch] = entity.rotation(&*host)?;
    let sneaking = entity.is_shift_key_down(&*host) == Some(true);
    let charge = charge(&eye);
    let out = face.unwrap_or([0, 1, 0]);
    let (side, direction) = facing(out);
    let mut work = Work {
        player,
        level,
        eye: eye.clone(),
        star,
        block,
        item,
        cost,
        face: direction,
        out,
        source: PlacementSource::Player {
            yaw,
            pitch,
            sneaking,
        },
        drops: Vec::new(),
        poor: false,
    };
    let air = host.block_states().is_air(found) == Some(true);
    let hits = match mode {
        Mode::Creation => {
            let onto = !work.replaceable(&*host, start) || sneaking && !air;
            let at = if face.is_some() && onto {
                plus(start, out)
            } else {
                start
            };
            if at != start && !work.replaceable(&*host, at) {
                return None;
            }
            u32::from(work.place(host, at, None))
        }
        Mode::Extension | Mode::Transmutation => {
            if air {
                return None;
            }
            spread(start, out, charge, |at| {
                let before = plus(at, out);
                let open = level.block_state(&*host, at) == Some(found)
                    && level.block_face_sturdy(&*host, before, side, SupportType::Full)
                        == Some(false);
                if !open {
                    false
                } else if mode == Mode::Transmutation {
                    work.place(host, at, None)
                } else {
                    work.free(&*host, before, found) && work.place(host, before, None)
                }
            })
        }
    };
    if hits == 0 {
        if work.poor {
            say(host, player, "poor");
        }
        return None;
    }
    let paid = with_star(&*host, &eye, Some(&work.star))?;
    if let Err(error) = player.set_inventory_slot(host, slot, Some(paid)) {
        log_later(
            ConsoleLevel::Warn,
            format!("the Mercurial Eye was not paid: {error:?}"),
        );
    }
    let pitch = 2.0 / (f32::from(charge) / f32::from(CHARGES) + 2.0);
    rings::sound_at(host, player, WORKED, 0.8, pitch);
    let middle = start.map(|v| f64::from(v) + 0.5);
    drop_pile(host, level, middle, work.drops);
    Some(())
}

// ---------------------------------------------------------------------------------------------
// The item.
// ---------------------------------------------------------------------------------------------

struct Eye;

fn ask(player: u128, hand: Hand, on: Option<([i32; 3], [i32; 3])>) {
    if let Ok(mut uses) = USES.lock() {
        uses.push(Use { player, hand, on });
    }
}

#[mod_api::horizon_part]
impl ItemPart for Eye {
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        if MODES[mode_index(event.stack)] != Mode::Creation {
            return None;
        }
        let HostSide::Server(_) = host else {
            return Some(InteractionResult::Consume);
        };
        ask(event.player, event.hand, None);
        Some(InteractionResult::SuccessServer)
    }

    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        // Without this answer the player's game would then use the eye in the air as well.
        let HostSide::Server(_) = host else {
            return Some(InteractionResult::Consume);
        };
        ask(event.player, event.hand, Some((event.pos, event.face)));
        Some(InteractionResult::SuccessServer)
    }

    fn item_bar(&self, _host: &dyn ClientHost, event: &mut ItemBarEvent<'_>) {
        *event.bar = Some(tools::bar(charge(event.stack), CHARGES));
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let item = registrar.item_key(&format!("{NS}:mercurial_eye"));
    registrar.item_part(item, Eye);
    let _ = ITEM.set(item);
    registrar.menu_part(&menu_id(), EyeMenu);
}

pub fn forget_all() {
    if let Ok(mut uses) = USES.lock() {
        uses.clear();
    }
    if let Ok(mut open) = OPEN.lock() {
        open.clear();
    }
}

/// The mode key, for an eye in either hand.
pub fn mode_key(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    for hand in Hand::BOTH {
        let Some(slot) = powers::hand_slot(&*host, player, hand) else {
            continue;
        };
        let Some(eye) = powers::in_slot(&*host, player, slot).filter(|s| is_eye(s.item())) else {
            continue;
        };
        let next = (mode_index(&eye) + 1) % MODES.len();
        let mut data = rings::custom_data(&eye);
        data.remove(&MODE.into());
        if next > 0 {
            data.insert(MODE.into(), Tag::Int(next as i32));
        }
        let Some(new) = rings::with_data(&eye, data) else {
            continue;
        };
        let name = mode_name(&new);
        if player.set_inventory_slot(host, slot, Some(new)).is_ok() {
            let line = Text::translate(format!("mode.{NS}.switch"), vec![name]);
            let _ = player.action_bar(host, line);
            return true;
        }
    }
    false
}

/// Each server tick: the clicks, and the screens just opened.
pub fn tick(host: &mut dyn ServerHost) {
    let uses = USES
        .lock()
        .map(|mut uses| std::mem::take(&mut *uses))
        .unwrap_or_default();
    for asked in &uses {
        let _ = form(host, asked);
    }
    let fresh: Vec<_> = OPEN
        .lock()
        .map(|mut open| {
            open.iter_mut()
                .filter_map(|(player, eye)| {
                    std::mem::take(&mut eye.fresh).then_some((*player, eye.window, eye.held))
                })
                .collect()
        })
        .unwrap_or_default();
    for (uuid, window, held) in fresh {
        let eye = host
            .player(uuid)
            .and_then(|player| held_eye(&*host, player, held));
        match eye {
            Some(eye) => show(host, uuid, window, &eye),
            None => held::close(host, uuid, window),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The screen: the star, and the block to make.
// ---------------------------------------------------------------------------------------------

fn menu_id() -> String {
    format!("{NS}:mercurial_eye")
}

/// The special key: opens the eye in `hand`.
pub fn open(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> bool {
    let Some(slot) = powers::hand_slot(&*host, player, hand) else {
        return false;
    };
    let eye = powers::in_slot(&*host, player, slot).filter(|stack| is_eye(stack.item()));
    let menus = host.menu_keys();
    let menu = menus.into_iter().find(|key| key.id(&*host) == menu_id());
    let (Some(_), Some(menu)) = (eye, menu) else {
        return false;
    };
    let title = Text::translate(format!("item.{NS}.mercurial_eye"), vec![]);
    let told = held::message(slot as usize);
    match player.open_mod_menu(host, menu, title, told, None, MenuReplace::CloseFirst) {
        Ok(Some(window)) => {
            if let Ok(mut open) = OPEN.lock() {
                let eye = Open {
                    window,
                    held: slot as usize,
                    drag: Drag::default(),
                    fresh: true,
                };
                open.insert(player.uuid(), eye);
            }
            log_later(ConsoleLevel::Info, "the Mercurial Eye opened".into());
        }
        Ok(None) => log_later(
            ConsoleLevel::Warn,
            "the Mercurial Eye was not opened".into(),
        ),
        Err(error) => log_later(
            ConsoleLevel::Warn,
            format!("the Mercurial Eye did not open: {error:?}"),
        ),
    }
    true
}

/// The eye of an open screen, if the player still holds it there.
fn held_eye(host: &dyn Host, player: PlayerRef, held: usize) -> Option<ItemStack> {
    held::still(host, player, held).filter(|stack| is_eye(stack.item()))
}

fn show(host: &mut dyn ServerHost, player: u128, window: i32, eye: &ItemStack) {
    let block = chosen(eye)
        .and_then(|id| super::item_key(&*host, &id))
        .map(ItemStack::of);
    let items = vec![star(&*host, eye), block];
    if let Err(error) = host.menu_set_items(player, window, items) {
        log_later(
            ConsoleLevel::Warn,
            format!("the Mercurial Eye was not shown: {error:?}"),
        );
    }
}

/// The id of `stack` when its block can be made: it has a value and keeps nothing inside
/// (`SlotPredicates.MERCURIAL_TARGET`).
fn makeable(host: &mut dyn ServerHost, player: PlayerRef, stack: &ItemStack) -> Option<String> {
    let id = stack.item().id(&*host).to_string();
    server_values().get(&id).filter(|value| **value > 0)?;
    let block = host.block_key(block_of(&id))?;
    let level = player.level(&*host)?;
    let [x, y, z] = player.entity().position(&*host)?.map(|v| v.floor() as i32);
    let context = PlacementContext::new(BlockPos { x, y, z }, Direction::Up, Some(stack.item()));
    let state = level
        .state_for_placement(host, block, &context)
        .ok()
        .flatten()?;
    (host.block_states().has_block_entity(state) == Some(false)).then_some(id)
}

/// A click in an open eye; false when the window is not an eye's.
pub fn clicked(host: &mut dyn ServerHost, event: &MenuClickedEvent) -> bool {
    let Some((held, drag)) = OPEN.lock().ok().and_then(|open| {
        let eye = open.get(&event.uuid)?;
        (eye.window == event.window).then(|| (eye.held, eye.drag.clone()))
    }) else {
        return false;
    };
    let drag = answer(host, event, held, drag).unwrap_or_else(|why| {
        log_later(
            ConsoleLevel::Info,
            format!("a click in the Mercurial Eye was refused: {why}"),
        );
        Drag::default()
    });
    if let Ok(mut open) = OPEN.lock()
        && let Some(eye) = open.get_mut(&event.uuid)
    {
        eye.drag = drag;
    }
    let eye = host
        .player(event.uuid)
        .and_then(|player| held_eye(&*host, player, held));
    match eye {
        Some(eye) => show(host, event.uuid, event.window, &eye),
        None => held::close(host, event.uuid, event.window),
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
    let Some(eye) = held_eye(&*host, player, held) else {
        return Ok(Drag::default());
    };
    let place = usize::try_from(event.slot).ok();
    let choose = |host: &mut dyn ServerHost, id: Option<&str>| {
        let new = with_chosen(&eye, id).ok_or("the block can't be kept")?;
        player
            .set_inventory_slot(host, held as u32, Some(new))
            .map_err(|error| format!("{error:?}"))
    };
    // The block is only shown: a click takes it off, or shows the one carried.
    if place == Some(1) && event.mode != 5 {
        let id = if chosen(&eye).is_some() {
            None
        } else {
            let menu = host.menu(event.uuid, event.window).ok_or("no menu")?;
            let carried = menu.cursor().stack(host);
            carried.and_then(|stack| makeable(host, player, &stack))
        };
        choose(host, id.as_deref())?;
        return Ok(Drag::default());
    }
    let inside = star(&*host, &eye);
    if inside.is_none() && has_star(&eye) {
        return Err("its star can't be read".into());
    }
    if event.mode == 1
        && let Some(at) = place.filter(|at| *at >= PLACES)
    {
        let number = clicks::inventory_slot(at - PLACES + clicks::BAG);
        let stack = number.and_then(|n| powers::in_slot(&*host, player, n as u32));
        let Some(stack) = stack else {
            return Ok(Drag::default());
        };
        if chosen(&eye).is_none()
            && let Some(id) = makeable(host, player, &stack)
        {
            choose(host, Some(&id))?;
            return Ok(Drag::default());
        }
        if klein::held(&stack).is_none() || inside.is_some() {
            return Ok(Drag::default());
        }
    }
    // The rest is a click between the star, the player's own items and the cursor.
    let slot = match event.slot {
        0 => 0,
        1 => -2,
        slot if slot > 0 => slot + (clicks::BAG - PLACES) as i32,
        slot => slot,
    };
    let mut top = vec![None; clicks::BAG];
    top[0] = inside;
    let click = (slot, event.button, event.mode);
    let (drag, _) = bags::own_click(host, event, held, drag, top, click, |host, slots| {
        let star = slots[0].as_ref();
        if slots[1..].iter().any(Option::is_some)
            || star.is_some_and(|star| klein::held(star).is_none() || star.count() != 1)
        {
            return Err("only a Klein Star goes in it".into());
        }
        let new = with_star(&*host, &eye, star).ok_or("the star can't be kept")?;
        player
            .set_inventory_slot(host, held as u32, Some(new))
            .map_err(|error| format!("{error:?}"))
    })?;
    Ok(drag)
}

pub fn closed(event: &MenuClosedEvent) {
    if let Ok(mut open) = OPEN.lock()
        && open
            .get(&event.uuid)
            .is_some_and(|eye| eye.window == event.window)
    {
        open.remove(&event.uuid);
    }
}

struct EyeMenu;

#[mod_api::horizon_part]
impl MenuPart for EyeMenu {
    /// A star goes in the first place. The second only shows the block: no item goes in or out.
    fn menu_slot_rules(&self, _host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main {
            event.may_place = event.slot == 0 && klein::held(event.stack).is_some();
        }
        let eye = is_eye(event.stack.item());
        held::rules(event, eye);
    }

    fn menu_slot_pickup(&self, _host: &dyn Host, event: &mut MenuSlotPickupEvent<'_>) {
        if event.container == MenuContainer::Main && event.slot != 0 {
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
            height: 141.0,
            slots: vec![Some([50.0, 28.0]), Some([110.0, 28.0])],
            inventory_y: 58.0,
            inventory_x: 8.0,
            own_labels: true,
            ..Default::default()
        })
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut MenuScreenDrawEvent<'_>) {
        let [x, y] = event.origin;
        let draw = &mut *event.draw;
        for (what, middle) in [("star", 58.0), ("block", 118.0)] {
            let words = host
                .translate(&format!("{NS}.horizon.eye.{what}"))
                .unwrap_or_default();
            let left = x + middle - draw.text_width(&words) / 2.0;
            draw.text(&words, [left, y + 14.0], 0xFF40_4040, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::{Dice, play};
    use super::*;

    #[test]
    fn no_click_in_the_eye_makes_or_loses_a_star() {
        for (test, held) in [(0, 2), (1, held::OFF_HAND)] {
            play(0xE7E_0000 + test, |game| {
                let (player, value) = (game.uuid, |id: &str| server_values().get(id).copied());
                game.selected = held.min(8);
                let full = klein::charge(&game.item("klein_star_ein"), 40_000)
                    .unwrap()
                    .0;
                let eye = with_star(&*game, &game.item("mercurial_eye"), Some(&full)).unwrap();
                game.put(held, with_chosen(&eye, Some("minecraft:stone")));
                game.put(5, Some(game.item("klein_star_zwei")));
                game.put(9, Some(game.stack("minecraft:cobblestone", 33)));
                game.put(20, Some(game.item("mercurial_eye")));
                let open = Open {
                    window: 1,
                    held,
                    drag: Drag::default(),
                    fresh: false,
                };
                OPEN.lock().unwrap().insert(player, open);
                let all = |game: &super::super::fake::Game| {
                    let worth = |stack| super::super::one_value(game, &value, stack).unwrap();
                    game.all()
                        .map(|stack| worth(stack) * u64::from(stack.count()))
                        .sum::<u64>()
                };
                let (before, mut dice) = (all(game), Dice(3 + test as u32));
                let (mut out, mut other) = (0, 0);
                for turn in 0..4_000 {
                    for event in dice.clicks(game, &[0, 0, 0, 1], PLACES) {
                        game.tell(&event);
                        let what = (turn, event.slot, event.button, event.mode);
                        assert_eq!(all(game), before, "{what:?}");
                        let eye = game.slot(held).filter(|eye| is_eye(eye.item()));
                        let star = star(&*game, eye.unwrap_or_else(|| panic!("{what:?}")));
                        assert_eq!(game.shown[0], star);
                        out += u32::from(star.is_none());
                        other += u32::from(star.is_some_and(|star| star != full));
                    }
                    if dice.below(20) == 0 {
                        game.pick_up();
                    }
                }
                assert!(out > 50 && other > 50, "too tame: {out}, {other}");
            });
        }
    }

    #[test]
    fn a_star_the_game_cannot_read_stays_in_the_eye() {
        play(0xE7E_0010, |game| {
            let gone: Compound = [
                ("id".into(), Tag::String("gone:star".into())),
                ("count".into(), Tag::Int(1)),
            ]
            .into();
            let data: Compound = [(STAR.into(), Tag::Compound(gone))].into();
            let eye = rings::with_data(&game.item("mercurial_eye"), data).unwrap();
            assert!(star(&*game, &eye).is_none() && has_star(&eye));
            // Nor does it burn: its star would be lost.
            let value = |id: &str| server_values().get(id).copied();
            assert_eq!(super::super::one_value(&*game, &value, &eye), None);
            game.put(0, Some(eye.clone()));
            game.take_in_hand(Some(game.item("klein_star_ein")));
            let open = Open {
                window: 1,
                held: 0,
                drag: Drag::default(),
                fresh: false,
            };
            OPEN.lock().unwrap().insert(game.uuid, open);
            let event = game.click(0, 0, 0);
            game.tell(&event);
            assert_eq!(game.slot(0), Some(&eye));
            assert_eq!(game.hand(), Some(&game.item("klein_star_ein")));
        });
    }

    #[test]
    fn a_charge_changes_a_square_of_blocks() {
        for (charge, size) in [(0, 1), (1, 9), (4, 81)] {
            let mut done = Vec::new();
            let hits = spread([0, 0, 0], [0, 1, 0], charge, |at| {
                done.push(at);
                true
            });
            assert_eq!((hits, done.len()), (size, size as usize));
            assert!(done.iter().all(|at| at[1] == 0));
        }
        // Only on from the blocks that changed: a wall two blocks long stays two.
        let hits = spread([0, 0, 0], [0, 0, 1], 4, |at| {
            at[1] == 0 && (0..2).contains(&at[0])
        });
        assert_eq!(hits, 2);
    }

    #[test]
    fn a_block_is_worth_its_item() {
        let values = BTreeMap::from([
            ("minecraft:redstone".to_string(), 64),
            ("minecraft:torch".to_string(), 9),
        ]);
        assert_eq!(worth(&values, "minecraft:redstone_wire"), 64);
        assert_eq!(worth(&values, "minecraft:wall_torch"), 9);
        assert_eq!(worth(&values, "minecraft:water"), 0);
        assert_eq!(block_of("minecraft:stone"), "minecraft:stone");
    }
}
