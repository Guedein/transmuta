//! The Black Hole Band and the Evertide and Volcanite Amulets, in the game (`BlackHoleBand`,
//! `EvertideAmulet`, `VolcaniteAmulet`, `EntityWaterProjectile`, `EntityLavaProjectile`), and
//! what every ring shares: on and off, the EMC it holds, the shots. The other rings' own powers
//! are in `powers`.
//!
//! A click is only noted: the player's inventory can't be written during their own turn, so the
//! server's next tick does what was asked.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::arcana::{self, Mode};
use super::bags::{self, Held};
use super::clicks::Stack;
use super::flow::{self, Place};
use super::gale;
use super::gem;
use super::klein;
use super::pull::{self, LAVA_COST};
use super::stones;
use super::trail;
use super::watch;
use super::{ConsoleLevel, FUELS, NS, block_id, log_later, ticked, unit_value};
use super::{eye, repair, settings};

pub const ACTIVE: &str = "transmuta_active";
/// Whether the Rending Gale's wearer flies; its shield is `ACTIVE`.
const FLYING: &str = "transmuta_flying";
const STORED: &str = "transmuta_emc";
const DATA: &str = "minecraft:custom_data";
/// Its first flag tells the picture of a ring that also keeps EMC or a charge that it is on.
const LOOK: &str = "minecraft:custom_model_data";
pub const OFF_HAND: u32 = 40;
/// The most sounds one shot makes in a tick; ProjectE plays one for each block it changes.
const SHOT_SOUNDS: usize = 4;
/// ProjectE's own transmutation sound can't be shipped.
const TRANSMUTE: &str = "minecraft:block.amethyst_block.chime";

pub struct Items {
    band: ItemKey,
    water: ItemKey,
    lava: ItemKey,
    pub fire: ItemKey,
    pub ice: ItemKey,
    pub harvest: ItemKey,
    pub smite: ItemKey,
    stone: ItemKey,
}

impl Items {
    pub fn get() -> Option<&'static Self> {
        ITEMS.get()
    }

    /// The items the mode key turns on and off (`PEToggleItem`).
    fn toggles(&self, item: ItemKey) -> bool {
        [self.band, self.fire, self.ice, self.harvest, self.smite].contains(&item)
            || watch::is_watch(item)
            || stones::is_stone(item)
    }
}
static ITEMS: OnceLock<Items> = OnceLock::new();

enum Use {
    /// The band was used: drink the fluid looked at, or turn on or off.
    Band { player: u128, hand: Hand },
    Pour {
        player: u128,
        hand: Hand,
        lava: bool,
        at: [i32; 3],
        face: [i32; 3],
    },
}
static USES: Mutex<Vec<Use>> = Mutex::new(Vec::new());

/// What an item throws with the projectile key.
#[derive(Clone, Copy, PartialEq)]
enum Orb {
    Water,
    Lava,
    Fire,
    Gale,
    /// The Philosopher's Stone's, that changes creatures.
    Change,
}

impl Orb {
    const ALL: [Self; 5] = [
        Self::Water,
        Self::Lava,
        Self::Fire,
        Self::Gale,
        Self::Change,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Water => "water",
            Self::Lava => "lava",
            Self::Fire => "fire",
            Self::Gale => "swrg",
            Self::Change => "randomizer",
        }
    }

    fn thrown_by(items: &Items, item: ItemKey) -> Option<Self> {
        Self::ALL.into_iter().find(|orb| match orb {
            Self::Water => item == items.water,
            Self::Lava => item == items.lava,
            Self::Fire => item == items.fire,
            Self::Gale => gale::is_gale(item),
            Self::Change => item == items.stone,
        })
    }
}

enum Hit {
    Block { at: [i32; 3], face: [i32; 3] },
    Entity(u32),
}

/// A shot in flight.
struct Shot {
    entity: EntityRef,
    player: u128,
    orb: Orb,
    /// Thrown by a Ring of Arcana, which then pays for it.
    by_arcana: bool,
    age: u32,
    last: Option<[i32; 3]>,
    velocity: [f64; 3],
    hit: Option<Hit>,
}
static SHOTS: Mutex<Vec<Shot>> = Mutex::new(Vec::new());

/// The players an item keeps from fire, by entity id.
static FIREPROOF: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

/// The chests holding an active band, with the items close enough to go in.
static CHESTS: Mutex<Option<HashMap<Place, Vec<EntityRef>>>> = Mutex::new(None);

pub fn custom_data(stack: &ItemStack) -> Compound {
    match stack
        .components()
        .and_then(|c| c.as_nbt().get(&DATA.into()).cloned())
    {
        Some(Tag::Compound(data)) => data,
        _ => Compound::new(),
    }
}

/// The stack with other custom data; none at all when `data` is empty, which is also how the
/// band's picture knows it is off.
pub fn with_data(stack: &ItemStack, data: Compound) -> Option<ItemStack> {
    let mut patch = stack
        .components()
        .map(|c| c.as_nbt().clone())
        .unwrap_or_default();
    patch.remove(&DATA.into());
    if !data.is_empty() {
        patch.insert(DATA.into(), Tag::Compound(data));
    }
    let mut out = stack.clone();
    out.set_components(patch).ok()?;
    Some(out)
}

pub fn is_on(stack: &ItemStack) -> bool {
    matches!(
        custom_data(stack).get(&ACTIVE.into()),
        Some(Tag::Byte(1) | Tag::Int(1))
    )
}

/// An active Black Hole Band, or a Void Ring, which pulls the same.
pub fn is_active_band(stack: &ItemStack) -> bool {
    let band = ITEMS.get().is_some_and(|items| items.band == stack.item());
    (band || gem::is_void(stack.item())) && is_on(stack)
}

pub fn toggled(stack: &ItemStack) -> Option<ItemStack> {
    let mut data = custom_data(stack);
    let on = data.remove(&ACTIVE.into()).is_none();
    if on {
        data.insert(ACTIVE.into(), Tag::Byte(1));
    }
    let mut out = with_data(stack, data)?;
    if ITEMS.get().is_none_or(|items| items.band != stack.item()) {
        let mut parts = out
            .components()
            .map(|c| c.as_nbt().clone())
            .unwrap_or_default();
        parts.remove(&LOOK.into());
        if on {
            let mut look = Compound::new();
            look.insert("flags".into(), Tag::List(vec![Tag::Byte(1)]));
            parts.insert(LOOK.into(), Tag::Compound(look));
        }
        out.set_components(parts).ok()?;
    }
    Some(out)
}

/// Whether the Rending Gale's flight and its shield are on.
pub fn gale_mode(stack: &ItemStack) -> (bool, bool) {
    let flight = custom_data(stack).contains_key(&FLYING.into());
    (flight, is_on(stack))
}

pub fn with_gale_mode(stack: &ItemStack, flight: bool, shield: bool) -> Option<ItemStack> {
    let mut data = custom_data(stack);
    for (name, on) in [(FLYING, flight), (ACTIVE, shield)] {
        data.remove(&name.into());
        if on {
            data.insert(name.into(), Tag::Byte(1));
        }
    }
    let mut out = with_data(stack, data)?;
    let mut parts = out
        .components()
        .map(|c| c.as_nbt().clone())
        .unwrap_or_default();
    parts.remove(&LOOK.into());
    if flight || shield {
        let flags = [flight, shield].map(|on| Tag::Byte(i8::from(on)));
        let mut look = Compound::new();
        look.insert("flags".into(), Tag::List(flags.to_vec()));
        parts.insert(LOOK.into(), Tag::Compound(look));
    }
    out.set_components(parts).ok()?;
    Some(out)
}

pub fn stored(stack: &ItemStack) -> u64 {
    match custom_data(stack).get(&STORED.into()) {
        Some(Tag::Long(n)) => u64::try_from(*n).unwrap_or(0),
        _ => 0,
    }
}

pub fn with_stored(stack: &ItemStack, emc: u64) -> Option<ItemStack> {
    let mut data = custom_data(stack);
    data.remove(&STORED.into());
    if emc > 0 {
        let emc = i64::try_from(emc).unwrap_or(i64::MAX);
        data.insert(STORED.into(), Tag::Long(emc));
    }
    with_data(stack, data)
}

/// Says above the hotbar what became of the ring `id`: `on`, `off` or `empty`.
pub fn say(host: &mut dyn ServerHost, player: PlayerRef, id: &str, what: &str) {
    let name = Text::translate(format!("item.{}", id.replace(':', ".")), vec![]);
    let line = Text::translate(format!("{NS}.horizon.ring.{what}"), vec![name]);
    let _ = player.action_bar(host, line);
}

pub fn sound_at(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    sound: &str,
    volume: f32,
    pitch: f32,
) {
    if let (Some(level), Some(at)) = (player.level(&*host), player.entity().position(&*host)) {
        let _ = level.play_sound(host, sound, at, SoundSource::Players, volume, pitch);
    }
}

/// `2.6 + (random - random) * 0.8`, the pitch of a fire put out.
fn hiss(host: &mut dyn ServerHost, level: LevelRef) -> f32 {
    let spread = level.with_random(host, |random| random.next_float() - random.next_float());
    2.6 + spread.unwrap_or(0.0) * 0.8
}

pub fn may_edit(host: &dyn Host, player: PlayerRef, at: [i32; 3]) -> bool {
    player.may_build(host) == Some(true) && player.may_interact(host, at) == Some(true)
}

// ---------------------------------------------------------------------------------------------
// The items.
// ---------------------------------------------------------------------------------------------

struct Band;

#[mod_api::horizon_part]
impl ItemPart for Band {
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(_) = host else {
            return Some(InteractionResult::Consume);
        };
        if let Ok(mut uses) = USES.lock() {
            uses.push(Use::Band {
                player: event.player,
                hand: event.hand,
            });
        }
        Some(InteractionResult::SuccessServer)
    }
}

/// The Evertide Amulet, or the Volcanite one when `lava`.
struct Amulet {
    lava: bool,
}

#[mod_api::horizon_part]
impl ItemPart for Amulet {
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(_) = host else {
            return None;
        };
        if let Ok(mut uses) = USES.lock() {
            uses.push(Use::Pour {
                player: event.player,
                hand: event.hand,
                lava: self.lava,
                at: event.pos,
                face: event.face,
            });
        }
        Some(InteractionResult::SuccessServer)
    }

    /// Crafting gives the amulet back as it was, its EMC too.
    fn crafting_remainder(&self, _host: &dyn Host, event: &mut CraftingRemainderEvent<'_>) {
        let mut same = event.stack.clone();
        if same.set_count(1).is_ok() {
            *event.remainder = Some(same);
        }
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let mut key = |name: &str| registrar.item_key(&format!("{NS}:{name}"));
    let items = Items {
        band: key("black_hole_band"),
        water: key("evertide_amulet"),
        lava: key("volcanite_amulet"),
        fire: key("ignition_ring"),
        ice: key("zero_ring"),
        harvest: key("harvest_goddess_band"),
        smite: key("archangel_smite"),
        stone: key("philosophers_stone"),
    };
    registrar.item_part(items.band, Band);
    registrar.item_part(items.water, Amulet { lava: false });
    registrar.item_part(items.lava, Amulet { lava: true });
    super::powers::register(registrar, &items);
    gale::register(registrar);
    gem::register(registrar);
    arcana::register(registrar);
    stones::register(registrar);
    eye::register(registrar);
    repair::register(registrar);
    watch::register(registrar);
    let _ = ITEMS.set(items);
}

/// Turns the ring in `hand` on or off (`PEToggleItem.changeMode`).
pub fn toggle(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> bool {
    let Some(living) = host.living(player.entity()) else {
        return false;
    };
    let Some(stack) = living.hand_item(&*host, hand) else {
        return false;
    };
    if ITEMS.get().is_none_or(|items| !items.toggles(stack.item())) {
        return false;
    }
    let Some(new) = toggled(&stack) else {
        return false;
    };
    let on = is_on(&new);
    let done = living.set_hand_item(host, hand, Some(new));
    let id = stack.item().id(&*host).to_string();
    log_later(
        ConsoleLevel::Info,
        format!("{id} turned {}: {done:?}", if on { "on" } else { "off" }),
    );
    if !matches!(done, Ok(true)) {
        return false;
    }
    say(host, player, &id, if on { "on" } else { "off" });
    let sound = if on {
        "minecraft:block.beacon.activate"
    } else {
        "minecraft:block.beacon.deactivate"
    };
    sound_at(host, player, sound, 1.0, 1.0);
    true
}

/// The mode key: true when a ring in either hand took it.
pub fn mode_key(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    Hand::BOTH
        .into_iter()
        .any(|hand| toggle(host, player, hand))
}

/// The projectile key: throws water, lava or fire from what is in either hand.
pub fn fire_key(host: &mut dyn ServerHost, player: PlayerRef) {
    let Some(items) = ITEMS.get() else {
        return;
    };
    let Some(living) = host.living(player.entity()) else {
        return;
    };
    for hand in Hand::BOTH {
        let Some(stack) = living.hand_item(&*host, hand) else {
            continue;
        };
        if arcana::is_arcana(stack.item()) {
            if throw_arcana(host, player, living, arcana::mode(&stack)) {
                let _ = living.swing(host, hand, true);
                return;
            }
            continue;
        }
        if super::nova::shoots(stack.item()) {
            if super::nova::shoot(host, player, hand) {
                let _ = living.swing(host, hand, true);
            }
            return;
        }
        let Some(orb) = Orb::thrown_by(items, stack.item()) else {
            continue;
        };
        let boils = player
            .level(&*host)
            .is_some_and(|level| boils(&*host, level));
        if orb == Orb::Water && boils && !settings::on(&*host, settings::OP_EVERTIDE) {
            continue;
        }
        if throw(host, player, living, orb, false) {
            match orb {
                Orb::Water => sound_at(host, player, "minecraft:entity.player.splash", 1.0, 1.0),
                Orb::Lava => {
                    sound_at(
                        host,
                        player,
                        "minecraft:block.amethyst_block.chime",
                        1.0,
                        1.0,
                    );
                }
                Orb::Fire => {}
                Orb::Gale => sound_at(host, player, "minecraft:entity.breeze.shoot", 0.6, 1.0),
                Orb::Change => sound_at(host, player, TRANSMUTE, 1.0, 1.0),
            }
            let _ = living.swing(host, hand, true);
        }
        return;
    }
}

fn throw(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    living: LivingRef,
    orb: Orb,
    by_arcana: bool,
) -> bool {
    let name = orb.name();
    let item = super::item_key(&*host, &format!("{NS}:{name}_orb"));
    let kind = Identifier::parse(&format!("{NS}:{name}_projectile"));
    let (Some(item), Ok(kind)) = (item, kind) else {
        return false;
    };
    let item = ItemStack::of(item);
    let Some(shot) = host.spawn_projectile_from_rotation(
        living,
        &kind,
        &item,
        0.0,
        pull::SHOT_SPEED as f32,
        1.0,
    ) else {
        log_later(
            ConsoleLevel::Warn,
            format!("the {name} projectile was not thrown"),
        );
        return false;
    };
    let entity = shot.entity();
    entity.set_no_gravity(host, true);
    let velocity = entity.velocity(&*host).unwrap_or_default();
    if let Some(from) = entity.position(&*host) {
        let climbs = matches!(orb, Orb::Water | Orb::Lava)
            .then(|| pull::climb(velocity))
            .flatten();
        let steady = orb == Orb::Gale || climbs.is_some();
        trail::announce(host, entity, from, climbs.unwrap_or(velocity), steady);
    }
    if let Ok(mut shots) = SHOTS.lock() {
        shots.push(Shot {
            entity,
            player: player.uuid(),
            orb,
            by_arcana,
            age: 0,
            last: None,
            velocity,
            hit: None,
        });
    }
    true
}

/// What the Ring of Arcana throws: a snowball, fire or wind, and nothing with the harvest
/// (`Arcana.shootProjectile`).
fn throw_arcana(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    living: LivingRef,
    mode: Mode,
) -> bool {
    let (thrown, sound) = match mode {
        Mode::Zero => {
            let id = "minecraft:snowball";
            let (Some(item), Ok(kind)) = (super::item_key(&*host, id), Identifier::parse(id))
            else {
                return false;
            };
            let speed = pull::SHOT_SPEED as f32;
            let item = ItemStack::of(item);
            let ball = host.spawn_projectile_from_rotation(living, &kind, &item, 0.0, speed, 1.0);
            (ball.is_some(), Some("minecraft:entity.snowball.throw"))
        }
        Mode::Ignition => (
            throw(host, player, living, Orb::Fire, true),
            Some(super::powers::POWER),
        ),
        Mode::Harvest => (false, None),
        Mode::Gale => (throw(host, player, living, Orb::Gale, true), None),
    };
    if let Some(sound) = sound.filter(|_| thrown) {
        let draw = player
            .level(&*host)
            .and_then(|level| level.with_random(host, |random| random.next_float()));
        let pitch = 0.4 / (draw.unwrap_or(0.5) * 0.4 + 0.8);
        sound_at(host, player, sound, 0.5, pitch);
    }
    thrown
}

/// A shot met something. The game's own impact is refused, and the next tick does ProjectE's.
pub fn impact(host: &mut dyn ServerHost, event: &ProjectileImpactEvent<'_>) -> Flow {
    if event.kind == "minecraft:arrow" {
        super::powers::arrow_hit(host, event);
        return Flow::Continue;
    }
    if !matches!(
        event.kind,
        "transmuta:water_projectile"
            | "transmuta:lava_projectile"
            | "transmuta:fire_projectile"
            | "transmuta:swrg_projectile"
            | "transmuta:randomizer_projectile"
    ) {
        return Flow::Continue;
    }
    if let Ok(mut shots) = SHOTS.lock()
        && let Some(shot) = shots
            .iter_mut()
            .find(|shot| shot.entity.id() == event.projectile)
    {
        if shot.hit.is_none() {
            shot.hit = Some(match event.entity {
                Some(entity) => Hit::Entity(entity),
                None => Hit::Block {
                    at: event.block,
                    face: event.face,
                },
            });
        }
        return Flow::Cancel;
    }
    // A shot left from an earlier session: it only breaks.
    Flow::Continue
}

/// Whether fire can't hurt the entity (`IFireProtector`, for a carried
/// Volcanite Amulet, Ignition Ring or Ring of Arcana).
pub fn fireproof(entity: u32) -> bool {
    FIREPROOF.lock().is_ok_and(|set| set.contains(&entity))
}

pub fn forget_all() {
    if let Ok(mut uses) = USES.lock() {
        uses.clear();
    }
    if let Ok(mut shots) = SHOTS.lock() {
        shots.clear();
    }
    if let Ok(mut set) = FIREPROOF.lock() {
        set.clear();
    }
    if let Ok(mut chests) = CHESTS.lock() {
        *chests = None;
    }
    super::powers::forget_all();
    gale::forget_all();
    gem::forget_all();
    arcana::forget_all();
    stones::forget_all();
    eye::forget_all();
    super::furnace::forget_all();
    super::nova::forget_all();
    super::pedestal::forget_all();
    super::lids::forget_all();
    super::gem_armor::forget_all();
    watch::forget_all();
}

// ---------------------------------------------------------------------------------------------
// Each tick.
// ---------------------------------------------------------------------------------------------

pub fn tick(host: &mut dyn ServerHost) {
    let uses = USES
        .lock()
        .map(|mut uses| std::mem::take(&mut *uses))
        .unwrap_or_default();
    for asked in uses {
        match asked {
            Use::Band { player, hand } => {
                if let Some(player) = host.player(player)
                    && !drink(host, player, hand)
                {
                    toggle(host, player, hand);
                }
            }
            Use::Pour {
                player,
                hand,
                lava,
                at,
                face,
            } => {
                if let Some(player) = host.player(player) {
                    pour_from_hand(host, player, hand, lava, at, face);
                }
            }
        }
    }
    gale::tick(host);
    gem::tick(host);
    arcana::tick(host);
    stones::tick(host);
    eye::tick(host);
    repair::tick();
    super::nova::tick(host);
    watch::tick(host);
    let mut fireproof = BTreeSet::new();
    for player in host.players().server_players() {
        carried(host, player, &mut fireproof);
    }
    if let Ok(mut set) = FIREPROOF.lock() {
        *set = fireproof;
    }
    fly(host);
    super::powers::tick(host);
}

/// The items lying in a box.
pub fn items_in(
    host: &dyn ServerHost,
    level: LevelRef,
    [min, max]: [[f64; 3]; 2],
) -> Vec<ItemEntityRef> {
    level
        .entities_in(host, min, max)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entity| host.item_entity(entity))
        .collect()
}

pub fn pull_to(host: &mut dyn ServerHost, item: ItemEntityRef, to: [f64; 3]) {
    let entity = item.entity();
    if let Some(speed) = entity
        .position(&*host)
        .and_then(|from| pull::pull(from, to))
    {
        entity.push(host, speed);
    }
}

/// What the bands and amulets a player carries do by themselves.
fn carried(host: &mut dyn ServerHost, player: PlayerRef, fireproof: &mut BTreeSet<u32>) {
    let entity = player.entity();
    let (Some(items), Some(inventory)) = (ITEMS.get(), player.inventory_slots(&*host)) else {
        return;
    };
    if inventory.iter().any(|(slot, stack)| {
        (*slot < 9 || *slot == OFF_HAND)
            && ([items.lava, items.fire].contains(&stack.item()) || arcana::is_arcana(stack.item()))
    }) {
        fireproof.insert(entity.id());
        if entity.is_on_fire(&*host) == Some(true) {
            entity.clear_fire(host);
        }
    }
    if entity.spectator(&*host) != Some(true) && super::gem_armor::worn(host, player) {
        fireproof.insert(entity.id());
        if entity.is_on_fire(&*host) == Some(true) {
            entity.clear_fire(host);
        }
    }
    if entity.spectator(&*host) != Some(true) {
        super::powers::carried(host, player, &inventory);
        arcana::carried(host, player, &inventory);
        stones::carried(host, player, &inventory);
        repair::carried(host, player, &inventory);
    }
    gale::carried(host, player, &inventory);
    gem::carried(host, player, &inventory);
    if entity.spectator(&*host) != Some(true) {
        watch::carried(host, player, &inventory);
    }
    let bands = inventory
        .iter()
        .filter(|(_, stack)| is_active_band(stack))
        .count();
    // Each colour of bag carried, whether it pulls, and the first of the main slots that does.
    let mut colors = BTreeMap::new();
    let mut taker = None;
    for (slot, stack) in &inventory {
        let Some(color) = bags::color_by_key(stack.item()) else {
            continue;
        };
        let active = *colors.entry(color).or_insert_with(|| {
            let (bands, gems, talismans) = bags::active(host, player.uuid(), color);
            if gems > 0 || talismans > 0 && repair::due() {
                bags::condense(host, player.uuid(), color);
            }
            bands
        });
        if active > 0 && *slot < 36 && taker.is_none() {
            taker = Some(color);
        }
    }
    let bag_bands: usize = colors.values().sum();
    if (bands == 0 && bag_bands == 0) || entity.spectator(&*host) == Some(true) {
        return;
    }
    let (Some(level), Some(body), Some(feet)) = (
        player.level(&*host),
        entity.bounding_box(&*host),
        entity.position(&*host),
    ) else {
        return;
    };
    let hold = |host: &dyn Host, stack: ItemStack| Held::of(host, stack);
    if bands > 0 {
        let mut main: Vec<Option<Held>> = vec![None; 36];
        for (slot, stack) in inventory {
            if let Some(place) = main.get_mut(slot as usize) {
                *place = Some(hold(&*host, stack));
            }
        }
        for item in items_in(&*host, level, super::tools::inflate(body, [7.0; 3])) {
            let Some(stack) = item.stack(&*host) else {
                continue;
            };
            if pull::fits(&main, &hold(&*host, stack)) {
                for _ in 0..bands {
                    pull_to(host, item, feet);
                }
            }
        }
    }
    if bag_bands > 0 {
        for item in items_in(&*host, level, super::tools::inflate(body, [5.0; 3])) {
            for _ in 0..bag_bands {
                pull_to(host, item, feet);
            }
        }
    }
    if let Some(color) = taker {
        for item in items_in(&*host, level, super::tools::inflate(body, [4.0; 3])) {
            pick_up(host, player, level, body, item, color);
        }
    }
}

/// Puts an item the player is about to pick up in their bag instead (`PlayerEvents.pickupItem`).
fn pick_up(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    body: [[f64; 3]; 2],
    item: ItemEntityRef,
    color: usize,
) {
    let entity = item.entity();
    let (Some(shape), Some(stack)) = (entity.bounding_box(&*host), item.stack(&*host)) else {
        return;
    };
    let velocity = entity.velocity(&*host).unwrap_or_default();
    let waits = item.pickup_delay(&*host).is_none_or(|delay| delay > 0);
    let other = item
        .target(&*host)
        .is_some_and(|target| target != player.uuid());
    if waits || other || !pull::touches(body, shape, velocity) {
        return;
    }
    let count = stack.count();
    let id = stack.item().id(&*host).to_string();
    let taken = host.transaction(|host, _| {
        let left = bags::take_in(host, player.uuid(), color, stack)?;
        let kept = left.as_ref().map_or(0, ItemStack::count);
        if kept == count {
            return Ok(0);
        }
        let done = match left {
            Some(left) => item.set_stack(host, left) == Ok(true),
            None => entity.discard(host),
        };
        if done {
            Ok(count - kept)
        } else {
            Err("the item on the ground did not change".to_string())
        }
    });
    match taken {
        Ok(0) => {}
        Ok(n) => {
            let n = i32::try_from(n).unwrap_or(i32::MAX);
            player.award_stat(host, StatType::PickedUp, &id, n);
            let spread = level
                .with_random(host, |random| random.next_float() - random.next_float())
                .unwrap_or(0.0);
            let pitch = (spread * 0.7 + 1.0) * 2.0;
            sound_at(host, player, "minecraft:entity.item.pickup", 0.2, pitch);
            bags::refresh(host, player.uuid(), color);
        }
        Err(why) => log_later(
            ConsoleLevel::Warn,
            format!("a bag did not pick up {id}: {why}"),
        ),
    }
}

// ---------------------------------------------------------------------------------------------
// Fluids.
// ---------------------------------------------------------------------------------------------

/// The band takes away the fluid source the player looks at (`BlackHoleBand.tryPickupFluid`).
fn drink(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> bool {
    let entity = player.entity();
    let Some(living) = host.living(entity) else {
        return false;
    };
    let held = living.hand_item(&*host, hand);
    if held.is_none_or(|stack| ITEMS.get().is_none_or(|items| items.band != stack.item())) {
        return false;
    }
    let (Some(level), Some(eye), Some(look)) = (
        player.level(&*host),
        entity.eye_position(&*host),
        entity.view_vector(&*host),
    ) else {
        return false;
    };
    let reach = living
        .attribute_value(&*host, "minecraft:block_interaction_range")
        .unwrap_or(4.5);
    let end = std::array::from_fn(|i| eye[i] + look[i] * reach);
    let Some(hit) = level.clip(&*host, eye, end, ClipBlock::Outline, ClipFluid::SourceOnly) else {
        return false;
    };
    if hit.miss || hit.world_border || !may_edit(&*host, player, hit.block) {
        return false;
    }
    let snow = level
        .block_state(&*host, hit.block)
        .and_then(|state| block_id(&*host, state))
        .is_some_and(|id| id == "minecraft:powder_snow");
    if snow {
        let gone = level.remove_block(host, hit.block, false);
        if gone {
            sound_at(
                host,
                player,
                "minecraft:item.bucket.fill_powder_snow",
                1.0,
                1.0,
            );
        }
        return gone;
    }
    drain(host, player, level, hit.block)
}

fn drain(host: &mut dyn ServerHost, player: PlayerRef, level: LevelRef, at: [i32; 3]) -> bool {
    host.transaction(|host, tx| {
        level
            .pickup_fluid(host, at, Some(player), tx)
            .map(|_| ())
            .ok_or(())
    })
    .is_ok()
}

fn pour_from_hand(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    hand: Hand,
    lava: bool,
    at: [i32; 3],
    face: [i32; 3],
) {
    let slot = match hand {
        Hand::Off => Some(OFF_HAND),
        _ => player
            .selected_slot(&*host)
            .and_then(|slot| u32::try_from(slot).ok()),
    };
    let (Some(items), Some(slot), Some(level)) = (ITEMS.get(), slot, player.level(&*host)) else {
        return;
    };
    let amulet = if lava { items.lava } else { items.water };
    let holds = player.inventory_slots(&*host).is_some_and(|slots| {
        slots
            .iter()
            .any(|(n, stack)| *n == slot && stack.item() == amulet)
    });
    if !holds || !may_edit(&*host, player, at) || (lava && !spend(host, player, slot, LAVA_COST)) {
        return;
    }
    let block = level
        .block_state(&*host, at)
        .and_then(|state| block_id(&*host, state))
        .unwrap_or_default();
    if let Some(full) = pull::filled_cauldron(&block, lava) {
        if let Some(state) = full.and_then(|text| host.block_state_id(text)) {
            let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
            let _ = level.set_block(host, at, state, flags);
        }
        return;
    }
    pour(host, player, level, at, face, lava);
    if lava {
        sound_at(
            host,
            player,
            "minecraft:block.amethyst_block.chime",
            1.0,
            1.0,
        );
    }
}

/// Whether water turns to steam there.
fn boils(host: &dyn Host, level: LevelRef) -> bool {
    level
        .dimension_type(host)
        .is_some_and(|kind| kind.water_evaporates)
}

/// Puts a fluid source in the block at `at` if it holds water, else beside it
/// (`WorldHelper.placeFluid`). The game itself turns water to steam in the Nether.
fn pour(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    at: [i32; 3],
    face: [i32; 3],
    lava: bool,
) {
    let inside = !lava
        && level
            .block_state(&*host, at)
            .and_then(|state| host.block_state_string(state))
            .is_some_and(|state| pull::takes_water(&state));
    let to = if inside {
        at
    } else {
        std::array::from_fn(|i| at[i] + face[i])
    };
    let name = if lava {
        "minecraft:lava"
    } else {
        "minecraft:water"
    };
    let Some(fluid) = host.fluid_key(name) else {
        return;
    };
    if !may_edit(&*host, player, to) {
        return;
    }
    // The game would let no water stay: with the setting the amulet's own does.
    if !lava && boils(&*host, level) && settings::on(&*host, settings::OP_EVERTIDE) {
        let free = level
            .block_state(&*host, to)
            .is_some_and(|state| host.block_states().is_air(state) == Some(true));
        if let Some(water) = host.block_state_id("minecraft:water").filter(|_| free) {
            let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
            let _ = level.set_block(host, to, water, flags);
        }
        return;
    }
    let _ = host.transaction(|host, tx| {
        level
            .place_fluid(host, to, fluid, Some(player), false, tx)
            .then_some(())
            .ok_or(())
    });
}

/// Takes `cost` EMC from the item in `slot`, burning the player's fuel when it holds too little
/// (`ItemPE.consumeFuel`). False, with nothing taken, when they can't pay.
pub fn spend(host: &mut dyn ServerHost, player: PlayerRef, slot: u32, cost: u64) -> bool {
    fill(host, player, slot, cost, cost)
}

/// Burns `need` EMC of the player's stars or fuel (`EMCHelper.consumePlayerFuel`): what a fuel
/// gives too much is lost, so the costly ones are left alone.
pub fn burn_fuel(host: &mut dyn ServerHost, player: PlayerRef, need: u64) -> bool {
    pay(host, player, None, need, need)
}

/// Burns fuel until the item in `slot` holds `need` EMC, then takes `cost` of it.
pub fn fill(host: &mut dyn ServerHost, player: PlayerRef, slot: u32, need: u64, cost: u64) -> bool {
    pay(host, player, Some(slot), need, cost)
}

fn pay(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    slot: Option<u32>,
    need: u64,
    cost: u64,
) -> bool {
    if player.is_creative(&*host) == Some(true) {
        return true;
    }
    let Some(inventory) = player.inventory_slots(&*host) else {
        return false;
    };
    let item = slot.and_then(|slot| inventory.iter().find(|(n, _)| *n == slot));
    if slot.is_some() && item.is_none() {
        return false;
    }
    let mut held = item.map_or(0, |(_, stack)| stored(stack));
    let mut burnt = Vec::new();
    // The first Klein Star with enough pays all of it, before any fuel.
    let star = (held < need)
        .then(|| {
            inventory.iter().find_map(|(n, stack)| {
                let (left, got) = klein::draw(stack, need - held)?;
                (got == need - held).then_some((*n, left))
            })
        })
        .flatten();
    if star.is_some() {
        held = need;
    } else if held < need {
        let fuels: Vec<(u32, u32, u64)> = inventory
            .iter()
            .filter(|(_, stack)| FUELS.contains(&stack.item().id(&*host).to_string().as_str()))
            .filter_map(|(n, stack)| Some((*n, stack.count(), unit_value(&*host, stack)?)))
            .filter(|(_, _, value)| slot.is_some() || *value <= pull::TREASURE)
            .collect();
        let Some((taken, got)) = pull::burn(need - held, &fuels) else {
            return false;
        };
        held = held.saturating_add(got);
        burnt = taken;
    }
    if cost == 0 && burnt.is_empty() && star.is_none() {
        return true;
    }
    let mut paid = None;
    if let Some((slot, stack)) = item {
        let Some(new) = with_stored(stack, held.saturating_sub(cost)) else {
            return false;
        };
        paid = Some((*slot, new));
    }
    let done = host.transaction(|host, _| {
        if let Some((n, left)) = star {
            player.set_inventory_slot(host, n, Some(left))?;
        }
        for (n, count) in burnt {
            let fuel = inventory.iter().find(|(slot, _)| *slot == n);
            let left = fuel.and_then(|(_, stack)| stack.clone().shrink(count));
            player.set_inventory_slot(host, n, left)?;
        }
        match paid {
            Some((slot, paid)) => player.set_inventory_slot(host, slot, Some(paid)),
            None => Ok(()),
        }
    });
    if let Err(error) = &done {
        log_later(
            ConsoleLevel::Warn,
            format!("the ring's fuel was not paid: {error:?}"),
        );
    }
    done.is_ok()
}

// ---------------------------------------------------------------------------------------------
// The shots.
// ---------------------------------------------------------------------------------------------

fn fly(host: &mut dyn ServerHost) {
    let shots = SHOTS
        .lock()
        .map(|mut shots| std::mem::take(&mut *shots))
        .unwrap_or_default();
    let mut flying = Vec::with_capacity(shots.len());
    for mut shot in shots {
        if shot.entity.is_alive(&*host) != Some(true) {
            continue;
        }
        if step(host, &mut shot) {
            flying.push(shot);
        } else {
            shot.entity.discard(host);
        }
    }
    if let Ok(mut shots) = SHOTS.lock() {
        shots.append(&mut flying);
    }
}

/// One tick of a shot; false when it ends.
fn step(host: &mut dyn ServerHost, shot: &mut Shot) -> bool {
    let (Some(level), Some(at)) = (shot.entity.level(&*host), shot.entity.position(&*host)) else {
        return false;
    };
    let player = host.player(shot.player);
    if let Some(hit) = shot.hit.take() {
        land(host, shot, player, level, hit);
        return false;
    }
    shot.velocity = shot.entity.velocity(&*host).unwrap_or(shot.velocity);
    let steady = match shot.orb {
        Orb::Fire | Orb::Change => None,
        // What the air or the water took is given back: it never slows down.
        Orb::Gale => {
            let drag = if shot.entity.is_in_water(&*host) == Some(true) {
                0.8
            } else {
                0.99
            };
            Some(shot.velocity.map(|v| v / drag))
        }
        Orb::Water | Orb::Lava => pull::climb(shot.velocity),
    };
    if let Some(velocity) = steady {
        shot.velocity = velocity;
        let _ = shot.entity.set_velocity(host, velocity);
    }
    shot.age += 1;
    let block = at.map(|v| v.floor() as i32);
    // Before the look at what is loaded: nothing is, above the top of the world.
    let (bottom, height) = level
        .dimension_type(&*host)
        .map_or((-64, 384), |kind| (kind.min_y, kind.height));
    match pull::flight(shot.age, at[1], bottom, height) {
        pull::Flight::Over => return false,
        pull::Flight::Sky => {
            match shot.orb {
                Orb::Fire | Orb::Change => {}
                Orb::Gale => gale::storm(host, level),
                Orb::Water | Orb::Lava => change_weather(host, level, shot.orb == Orb::Water),
            }
            return false;
        }
        pull::Flight::On => {}
    }
    if !level.is_loaded(&*host, block) {
        return false;
    }
    if matches!(shot.orb, Orb::Fire | Orb::Gale | Orb::Change) {
        return true;
    }
    let is_lava = shot.orb == Orb::Lava;
    let fluid = |host: &dyn ServerHost, name: &str| host.fluid_key(name);
    let water = [
        fluid(host, "minecraft:water"),
        fluid(host, "minecraft:flowing_water"),
    ];
    let lava = [
        fluid(host, "minecraft:lava"),
        fluid(host, "minecraft:flowing_lava"),
    ];
    let (own, other) = if is_lava {
        (lava, water)
    } else {
        (water, lava)
    };
    let holds = |host: &dyn Host, at: [i32; 3], kind: [Option<FluidKey>; 2]| {
        level
            .fluid_state(host, at)
            .filter(|state| !state.is_empty() && kind.contains(&Some(state.fluid)))
    };
    if holds(&*host, block, own).is_some() {
        return false;
    }
    if let Some(player) = player {
        let mut sounds = 0;
        for near in pull::reached(block, shot.last) {
            let Some(state) = holds(&*host, near, other) else {
                continue;
            };
            let changed = if is_lava {
                may_edit(&*host, player, near) && dry(host, player, level, near, state.source)
            } else {
                may_edit(&*host, player, near) && harden(host, level, near, state.source)
            };
            if changed && sounds < SHOT_SOUNDS {
                sounds += 1;
                let sound = if is_lava {
                    "minecraft:block.fire.extinguish"
                } else {
                    "minecraft:entity.generic.burn"
                };
                let pitch = hiss(host, level);
                let middle = near.map(|v| f64::from(v) + 0.5);
                let _ = level.play_sound(host, sound, middle, SoundSource::Blocks, 0.5, pitch);
            }
        }
        shot.last = Some(block);
    }
    true
}

/// Lava near a water shot turns to obsidian, or cobblestone where it flows.
fn harden(host: &mut dyn ServerHost, level: LevelRef, at: [i32; 3], source: bool) -> bool {
    let name = if source {
        "minecraft:obsidian"
    } else {
        "minecraft:cobblestone"
    };
    let is_lava = level
        .block_state(&*host, at)
        .and_then(|state| block_id(&*host, state))
        .is_some_and(|id| id == "minecraft:lava");
    let Some(state) = host.block_state_id(name).filter(|_| is_lava) else {
        return false;
    };
    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
    matches!(level.set_block(host, at, state, flags), Ok(true))
}

/// Water near a lava shot goes: a source, or what a block holds. Flowing water only hisses.
fn dry(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    at: [i32; 3],
    source: bool,
) -> bool {
    let id = level
        .block_state(&*host, at)
        .and_then(|state| block_id(&*host, state))
        .unwrap_or_default();
    match id.as_str() {
        "minecraft:water" if !source => true,
        "minecraft:water" | "minecraft:bubble_column" => {
            let Some(air) = host.block_state_id("minecraft:air") else {
                return false;
            };
            let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
            matches!(level.set_block(host, at, air, flags), Ok(true))
        }
        _ => drain(host, player, level, at),
    }
}

/// A water shot above the sky brings rain, a lava one ends it. The time is the game's own draw
/// for rain or fair weather.
fn change_weather(host: &mut dyn ServerHost, level: LevelRef, rain: bool) {
    let draw = level
        .with_random(host, |random| random.next_float())
        .unwrap_or(0.5);
    let thunder = level.is_thundering(&*host).unwrap_or(false);
    let done = if rain {
        let ticks = 12_000 + (draw * 12_000.0) as i32;
        level.set_weather(host, 0, ticks, true, thunder)
    } else {
        let ticks = 12_000 + (draw * 168_000.0) as i32;
        level.set_weather(host, ticks, 0, false, false)
    };
    log_later(
        if done {
            ConsoleLevel::Info
        } else {
            ConsoleLevel::Warn
        },
        format!("a shot left the sky: rain {rain}, weather changed {done}"),
    );
}

fn land(
    host: &mut dyn ServerHost,
    shot: &Shot,
    player: Option<PlayerRef>,
    level: LevelRef,
    hit: Hit,
) {
    if shot.orb == Orb::Fire {
        if let Some(player) = player {
            match hit {
                Hit::Block { at, .. } => super::powers::burn_block(host, player, level, at),
                Hit::Entity(id) => super::powers::burn_entity(host, player, id, shot.by_arcana),
            }
        }
        return;
    }
    if shot.orb == Orb::Change {
        if let Some(at) = shot.entity.position(&*host) {
            super::randomizer::sparks(host, level, at);
        }
        if let (Some(player), Hit::Entity(id)) = (player, hit) {
            super::randomizer::change(host, player, level, id);
        }
        return;
    }
    if shot.orb == Orb::Gale {
        if let Some(player) = player {
            match hit {
                Hit::Block { at, .. } => gale::strike(host, player, level, at, shot.by_arcana),
                Hit::Entity(id) => gale::gust(host, player, id, shot.velocity, shot.by_arcana),
            }
        }
        return;
    }
    let lava = shot.orb == Orb::Lava;
    if lava {
        // The lava is paid for where it lands, by an amulet still in the main inventory.
        let Some(player) = player else {
            return;
        };
        let amulet = player.inventory_slots(&*host).and_then(|slots| {
            slots
                .into_iter()
                .filter(|(slot, _)| *slot < 36)
                .find(|(_, stack)| ITEMS.get().is_some_and(|items| items.lava == stack.item()))
        });
        if !amulet.is_some_and(|(slot, _)| spend(host, player, slot, LAVA_COST)) {
            return;
        }
    }
    match hit {
        Hit::Block { at, face } => {
            if let Some(player) = player {
                pour(host, player, level, at, face, lava);
            }
        }
        Hit::Entity(id) => {
            let Some(entity) = host.entity(id) else {
                return;
            };
            if lava {
                if entity.hurt(host, "minecraft:in_fire", 5.0, None, None) == Some(true) {
                    entity.set_remaining_fire_ticks(host, 100);
                }
            } else {
                entity.clear_fire(host);
                entity.push(host, shot.velocity.map(|v| v * 2.0));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The band in an alchemical chest.
// ---------------------------------------------------------------------------------------------

/// The chest's own tick: its gem works in it, and it takes in the items its band brought. True when it changed.
pub fn chest_tick(
    host: &mut dyn ServerHost,
    pos: [i32; 3],
    slots: &mut [Option<ItemStack>],
) -> bool {
    let place = flow::here(pos);
    // Both work, whether or not the first did something.
    let condensed = gem::inside(&*host, slots) | repair::inside(&*host, slots);
    let active = slots.iter().flatten().any(is_active_band);
    let near = {
        let Ok(mut chests) = CHESTS.lock() else {
            return condensed;
        };
        if active {
            let near = chests.get_or_insert_with(HashMap::new).entry(place);
            std::mem::take(near.or_default())
        } else {
            if let Some(chests) = chests.as_mut() {
                chests.remove(&place);
            }
            return condensed;
        }
    };
    let mut changed = condensed;
    let mut seen = HashSet::new();
    for entity in near {
        let Some(item) = host.item_entity(entity).filter(|_| seen.insert(entity)) else {
            continue;
        };
        let Some(stack) = item.stack(&*host) else {
            continue;
        };
        let count = stack.count();
        let mut held: Vec<Option<Held>> = slots
            .iter()
            .map(|slot| slot.clone().map(|stack| Held::of(&*host, stack)))
            .collect();
        let left = pull::insert(&mut held, Held::of(&*host, stack));
        let gone = match left {
            Some(left) if left.count() == count => false,
            Some(left) => item.set_stack(host, left.stack) == Ok(true),
            None => entity.discard(host),
        };
        if gone {
            for (slot, held) in slots.iter_mut().zip(held) {
                *slot = held.map(|held| held.stack);
            }
            changed = true;
        }
    }
    changed
}

/// After the chest's tick, where its level is known: pulls the items around it.
pub fn chest_pull(host: &mut dyn ServerHost, entity: BlockEntityRef) {
    let active = |place: Option<Place>| {
        CHESTS.lock().is_ok_and(|chests| {
            chests.as_ref().is_some_and(|chests| match place {
                Some(place) => chests.contains_key(&place),
                None => !chests.is_empty(),
            })
        })
    };
    // Most often no chest has one: the game is not asked for the place of this one.
    if !active(None) {
        return;
    }
    let Some((level, place)) = ticked(&*host, entity).filter(|(_, place)| active(Some(*place)))
    else {
        return;
    };
    let pos = place.1;
    let middle = pos.map(|v| f64::from(v) + 0.5);
    let area = [middle.map(|v| v - 5.5), middle.map(|v| v + 5.5)];
    let mut near = Vec::new();
    for item in items_in(&*host, level, area) {
        pull_to(host, item, middle);
        let close = item
            .entity()
            .position(&*host)
            .is_some_and(|at| pull::distance_squared(at, middle) < 1.21);
        if close {
            near.push(item.entity());
        }
    }
    if let Ok(mut chests) = CHESTS.lock()
        && let Some(waiting) = chests.as_mut().and_then(|chests| chests.get_mut(&place))
    {
        *waiting = near;
    }
}
