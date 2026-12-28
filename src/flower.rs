//! Project Expansion's power flowers and compact sun, and the EMC on its way to the players: the
//! flowers and the links give it here, and each player gets theirs once a second.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::collector::{ExpandedFlower, FLOWERS};

pub const SUN: &str = "compact_sun";
/// How much more a flower on a compact sun makes, or a collector under one. In Project Expansion
/// it is what the sun costs against the last flower, 33 times as much, rounded up to a ten.
pub const SUN_BONUS: u64 = 40;
/// The most EMC a flower holds: all that a block entity can save.
const MOST: u64 = i64::MAX as u64;

const OWNER: &str = "owner";
const OWNER_NAME: &str = "owner_name";
const MODE: &str = "mode";

static SUN_BLOCK: OnceLock<BlockKey> = OnceLock::new();

// ---------------------------------------------------------------------------------------------
// The EMC on its way.
// ---------------------------------------------------------------------------------------------

static DUE: Mutex<BTreeMap<u128, u128>> = Mutex::new(BTreeMap::new());
static UNPAID: AtomicBool = AtomicBool::new(false);

/// Sends `emc` to `owner`; false, and nothing sent, when they are not here.
pub fn deposit(host: &dyn Host, owner: u128, emc: u64) -> bool {
    if host.player(owner).is_none() {
        return false;
    }
    owe(owner, emc.into())
}

fn owe(owner: u128, emc: u128) -> bool {
    let Ok(mut due) = DUE.lock() else {
        return false;
    };
    if emc > 0 {
        let all = due.entry(owner).or_default();
        *all = all.saturating_add(emc);
    }
    true
}

/// Gives the players what they are owed. What can't be given waits.
pub fn pay(host: &mut dyn ServerHost) {
    let due = DUE.lock().map(|mut due| std::mem::take(&mut *due));
    for (player, emc) in due.unwrap_or_default() {
        if host.player(player).is_none() {
            owe(player, emc);
            continue;
        }
        ensure_restored(host, player, "flowers");
        let paid = knowledge_of(host, player).and_then(|mut known| {
            known.emc = known.emc.saturating_add(emc);
            table::save_knowledge(host, player, known)
        });
        if let Err(why) = paid {
            owe(player, emc);
            if !UNPAID.swap(true, Ordering::Relaxed) {
                log_later(ConsoleLevel::Warn, format!("the flowers' EMC waits: {why}"));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Whose block it is.
// ---------------------------------------------------------------------------------------------

/// The owner of a flower or of a link, from its saved data.
pub fn owner(data: &Compound) -> Option<u128> {
    u128::from_str_radix(&text(data, OWNER)?, 16).ok()
}

fn text(data: &Compound, name: &str) -> Option<String> {
    match data.get(&name.into()) {
        Some(Tag::String(text)) => text.to_string().ok(),
        _ => None,
    }
}

/// The block belongs to `player` from now on.
/// The owner's name, as it was when they became it.
pub fn owner_name(data: &Compound) -> String {
    text(data, OWNER_NAME).unwrap_or_default()
}

/// Writes in `data` that it is `player`'s.
pub fn sign(host: &dyn Host, data: &mut Compound, player: u128) {
    let name = host
        .player(player)
        .and_then(|player| player.profile(host))
        .map(|profile| profile.name)
        .unwrap_or_default();
    let owner = format!("{player:032x}");
    data.insert(OWNER.into(), Tag::String(owner.as_str().into()));
    data.insert(OWNER_NAME.into(), Tag::String(name.as_str().into()));
}

/// Nobody owns what `data` is of any more.
pub fn unsign(data: &mut Compound) {
    data.remove(&OWNER.into());
    data.remove(&OWNER_NAME.into());
}

pub fn claim(host: &mut dyn ServerHost, entity: BlockEntityRef, player: u128) {
    let mut data = Compound::new();
    sign(&*host, &mut data, player);
    if let Err(error) = entity.merge_data_quiet(host, data) {
        log_later(
            ConsoleLevel::Warn,
            format!("a block has no owner: {error:?}"),
        );
    }
}

/// The block just placed belongs to the player who did.
pub fn placed(host: &mut dyn ServerHost, event: &SetPlacedByEvent<'_>) {
    let player = event.placer.and_then(|placer| placer.uuid(host));
    if let Some(player) = player.filter(|player| host.player(*player).is_some())
        && let Some(entity) = host.block_entity(event.level, event.pos)
    {
        claim(host, entity, player);
    }
}

/// Whether the block is `player`'s, who is told whose it is otherwise. One that nobody placed is
/// theirs from now on.
pub fn is_theirs(host: &mut dyn ServerHost, entity: BlockEntityRef, player: u128) -> bool {
    let data = entity.data(&*host).unwrap_or_default();
    match owner(&data) {
        Some(owner) if owner == player => true,
        Some(_) => {
            let name = Text::literal(text(&data, OWNER_NAME).unwrap_or_default());
            say(host, player, "red", "not_owner", vec![name]);
            false
        }
        None => {
            claim(host, entity, player);
            true
        }
    }
}

/// Says a line of the flowers and the links over the hotbar.
pub fn say(host: &mut dyn ServerHost, player: u128, color: &str, key: &str, with: Vec<Text>) {
    if let Some(player) = host.player(player) {
        let line = Text::translate(format!("{NS}.horizon.{key}"), with);
        let _ = player.action_bar(host, plain(color, line));
    }
}

// ---------------------------------------------------------------------------------------------
// The flower.
// ---------------------------------------------------------------------------------------------

/// Where a flower's EMC goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Player,
    Storage,
    Eject,
}

impl Mode {
    const ALL: [Self; 3] = [Self::Player, Self::Storage, Self::Eject];

    fn number(self) -> i8 {
        self as i8
    }

    fn of(data: &Compound) -> Self {
        let number = match data.get(&MODE.into()) {
            Some(Tag::Byte(n)) => i32::from(*n),
            _ => 0,
        };
        Self::numbered(number)
    }

    fn numbered(number: i32) -> Self {
        let mode = usize::try_from(number).ok().and_then(|n| Self::ALL.get(n));
        *mode.unwrap_or(&Self::Player)
    }

    fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }

    fn key(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Storage => "storage",
            Self::Eject => "eject",
        }
    }
}

/// A power flower: it makes EMC night and day, and once a second gives it to its owner wherever
/// they are, keeps it, or pushes it into the blocks beside it.
pub struct Flower(pub &'static ExpandedFlower);

/// Whether the block at `pos` is a compact sun.
pub fn is_sun(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    let state = level.block_state(host, pos);
    state.is_some_and(|state| SUN_BLOCK.get() == Some(&state.block()))
}

#[mod_api::horizon_part]
impl BlockPart for Flower {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        placed(host, event);
    }

    /// Its screen opens to its owner alone.
    fn use_without_item(
        &self,
        host: &mut dyn ServerHost,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let player = event.click.player;
        let level = host.player(player)?.level(&*host)?;
        let entity = host.block_entity(level, event.click.pos)?;
        (!is_theirs(host, entity, player)).then_some(InteractionResult::SuccessServer)
    }
}

impl Flower {
    fn rate(&self, sun: bool) -> u64 {
        self.0.rate * if sun { SUN_BONUS } else { 1 }
    }

    fn work(&self, host: &dyn Host, event: &mut BlockEntityTickEvent<'_>, place: Place) -> Did {
        let nbt = &event.entity.nbt;
        let (mode, before) = (Mode::of(nbt), read_emc(nbt));
        let (due, sun) = flow::of(place, |me| (me.second(), me.sun));
        let mut emc = before;
        if due {
            emc = emc.saturating_add(self.rate(sun)).min(MOST);
            match mode {
                Mode::Player => {
                    if owner(nbt).is_some_and(|owner| deposit(host, owner, emc)) {
                        emc = 0;
                    }
                }
                Mode::Eject => flow::pour(place, &mut emc),
                Mode::Storage => {}
            }
        }
        let mut data = vec![i32::from(mode.number())];
        push_parts(&mut data, emc);
        data.push(i32::from(sun));
        if emc == before && data == event.entity.data {
            return Did::Unseen;
        }
        let fields = &mut *event.entity;
        fields.nbt.insert("emc".into(), long(emc));
        fields.data = data;
        Did::Changed
    }
}

const MODE_BUTTON: [f32; 4] = [8.0, 48.0, 160.0, 16.0];

#[mod_api::horizon_part]
impl BlockEntityPart for Flower {
    fn block_entity_ticks(&self, _host: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        hurried(host, event, |host, event, place| {
            self.work(&*host, event, place)
        });
    }

    fn block_entity_tick_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut BlockEntityTickPostEvent<'_>,
    ) {
        if let Some((level, place)) = ticked(&*host, event.entity) {
            let [x, y, z] = place.1;
            let sun = is_sun(&*host, level, [x, y - 1, z]);
            flow::of(place, |me| me.sun = sun);
        }
    }

    /// The button: the next mode.
    fn menu_button(&self, _host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let nbt = &mut event.entity.nbt;
        if event.context.id == 0 && owner(nbt) == Some(event.context.player) {
            let next = Mode::of(nbt).next();
            nbt.insert(MODE.into(), Tag::Byte(next.number()));
        }
    }

    fn screen(&self, _host: &dyn Host, _event: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen {
            width: 176.0,
            height: 180.0,
            // A menu has a slot at least. This one is not shown, and takes nothing.
            slots: vec![None],
            inventory_y: 98.0,
            inventory_x: 8.0,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_click(&self, host: &dyn ClientHost, event: &mut ScreenClickEvent<'_>) -> Option<i32> {
        let hit = inside(event.at, MODE_BUTTON);
        if hit {
            table::click_sound(host);
        }
        hit.then_some(0)
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        const DARK: u32 = 0xFF40_4040;
        let [left, top] = event.origin;
        let draw = &mut *event.draw;
        let words = |key: &str| {
            let key = format!("{NS}.horizon.flower.{key}");
            host.translate(&key).unwrap_or_default()
        };
        let number = |key: &str, emc: u64| words(key).replace("%1$s", &table::emc_words(host, emc));
        let mode = Mode::numbered(event.data.first().copied().unwrap_or(0));
        let sun = event.data.get(5).copied().unwrap_or(0) != 0;
        let title = host.translate(&format!("block.{NS}.{}", self.0.name));
        let mut line = |text: &str, y: f32| draw.text(text, [left + 8.0, top + y], DARK, false);
        line(&title.unwrap_or_default(), 8.0);
        line(&number("stored", data_emc(event.data)), 22.0);
        line(&number("rate", self.rate(sun)), 34.0);
        line(&words(&format!("{}.how", mode.key())), 69.0);
        if sun {
            line(&number("sun", SUN_BONUS), 81.0);
        }
        let [x, y, w, h] = MODE_BUTTON;
        let [x, y] = [left + x, top + y];
        draw.fill([x, y, w, h], 0xFF1C_1C22);
        draw.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], 0xFF6C_6C78);
        draw.fill([x + 2.0, y + 2.0, w - 3.0, h - 3.0], 0xFF4A_4A54);
        let text = words("mode").replace("%1$s", &words(mode.key()));
        draw.text(&text, [x + 6.0, y + 4.0], 0xFFFF_FFFF, true);
    }
}

/// Its menu's one slot takes nothing.
struct FlowerMenu;

#[mod_api::horizon_part]
impl MenuPart for FlowerMenu {
    fn menu_slot_rules(&self, _host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main {
            event.may_place = false;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The sun.
// ---------------------------------------------------------------------------------------------

const WALK_ON_SUN: &str = "transmuta:walk_on_sun";
const PROTECTS: &str = "transmuta:sun_exposure_protection";
/// The entities that walk on a sun, burnt at the next tick of the server.
static BURNT: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

/// Something steps on a block.
pub fn stepped(event: &BlockStepOnEvent<'_>) {
    if event.kind == "minecraft:player"
        && SUN_BLOCK.get() == Some(&event.state.block())
        && let Ok(id) = u32::try_from(event.entity)
        && let Ok(mut burnt) = BURNT.lock()
    {
        burnt.insert(id);
    }
}

fn protects(host: &dyn Host, item: ItemKey) -> bool {
    let tag = Identifier::parse(PROTECTS)
        .ok()
        .and_then(|id| host.tags().key(&id));
    tag.and_then(|tag| host.tags().is_in_tag(item, tag)) == Some(true)
}

/// The sun takes six tenths of the life of who walks on it without matter boots.
fn burn(host: &mut dyn ServerHost) {
    let burnt = BURNT.lock().map(|mut burnt| std::mem::take(&mut *burnt));
    let burnt = burnt.unwrap_or_default();
    if burnt.is_empty() {
        return;
    }
    for player in host.players().server_players() {
        let entity = player.entity();
        if !burnt.contains(&entity.id())
            || player.is_creative(&*host) == Some(true)
            || player.is_spectator(&*host) == Some(true)
        {
            continue;
        }
        let Some(living) = host.living(entity) else {
            continue;
        };
        let boots = living.equipment(&*host, EquipmentSlot::Feet);
        if boots.is_some_and(|boots| protects(&*host, boots.item())) {
            continue;
        }
        let life = living.max_health(&*host).unwrap_or(20.0);
        let _ = entity.hurt(host, WALK_ON_SUN, life * 0.6, None, None);
    }
}

/// Once a tick of the server.
pub fn tick(host: &mut dyn ServerHost) {
    burn(host);
    if SERVER_TICKS.load(Ordering::Relaxed).is_multiple_of(20) {
        pay(host);
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let _ = SUN_BLOCK.set(registrar.block_key(&format!("{NS}:{SUN}")));
    for tier in &FLOWERS {
        registrar.menu_part(&format!("{NS}:{}", tier.name), FlowerMenu);
        let none = Vec::new;
        register_machine(registrar, tier.name, vec![0], none(), none(), Flower(tier));
    }
}

pub fn forget_all() {
    if let Ok(mut due) = DUE.lock() {
        due.clear();
    }
    if let Ok(mut burnt) = BURNT.lock() {
        burnt.clear();
    }
    UNPAID.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_button_goes_through_the_three_modes() {
        let mut mode = Mode::of(&Compound::new());
        let mut seen = Vec::new();
        for _ in 0..4 {
            seen.push(mode.key());
            assert_eq!(Mode::numbered(mode.number().into()), mode);
            mode = mode.next();
        }
        assert_eq!(seen, ["player", "storage", "eject", "player"]);
        assert_eq!(Mode::numbered(9), Mode::Player);
    }
}
