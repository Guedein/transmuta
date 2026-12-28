//! ProjectE for Horizon, step 1: EMC values in item tooltips, and the transmutation table
//! (learn an item by giving it, then make it again for EMC).
//!
//! The rules live in plain Rust (`conversions`, `mapper`, `rules`) and are tested without the
//! game; this file only connects them to Horizon's hooks.

mod arcana;
mod armor;
mod bags;
mod bench;
mod books;
mod clicks;
mod collection;
pub mod collector;
mod commands;
pub mod condenser;
pub mod conversions;
mod covalence;
pub mod density;
mod display;
mod endless;
mod expansion;
mod eye;
mod facts;
#[cfg(test)]
mod fake;
mod flow;
mod flower;
mod furnace;
mod gale;
mod gem;
mod gem_armor;
mod grid;
mod held;
mod interface;
mod klein;
mod lids;
mod link;
mod lock;
#[cfg(test)]
mod machine_tests;
mod machines;
pub mod mapper;
mod nature;
mod nova;
mod outline;
mod pedestal;
mod pipe;
mod powers;
mod pull;
mod randomizer;
mod refinery;
mod repair;
mod rings;
pub mod rules;
mod settings;
mod sharing;
mod stones;
mod storage;
mod table;
pub mod time;
pub mod tools;
mod torch;
mod trail;
mod upgrader;
mod vault;
mod watch;
pub mod world;

use conversions::{ConversionFile, TAG, parse_file};
use facts::Target;
use flow::Place;
use mod_api::*;
use rules::Knowledge;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError, RwLock};

/// The mod's namespace, which is also ProjectE's: its data files and lang keys use it.
const NS: &str = "transmuta";

// ---------------------------------------------------------------------------------------------
// EMC values: computed on the server, sent to each client for the tooltip.
// ---------------------------------------------------------------------------------------------

/// The custom conversion files of the current data packs, as the last reload read them.
static FILES: RwLock<Option<Arc<Vec<ConversionFile>>>> = RwLock::new(None);
/// The values the server computed (item id to EMC). Empty until the first world opens.
static SERVER_VALUES: RwLock<Option<Arc<BTreeMap<String, u64>>>> = RwLock::new(None);
/// The values the server sent this client.
static CLIENT_VALUES: RwLock<Option<Arc<HashMap<String, u64>>>> = RwLock::new(None);
/// Values being received, before the last part arrives.
static CLIENT_INCOMING: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());
/// The token to send values with.
static SEND_VALUES: OnceLock<ToClient<EmcValues>> = OnceLock::new();

/// Values per message, so that one message stays far under the game's packet limit.
const VALUES_PER_MESSAGE: usize = 2048;
/// The most values a client accepts in all: a bound against a broken or hostile server.
const MAX_CLIENT_VALUES: usize = 262_144;

#[derive(PayloadCodec, Clone)]
struct EmcEntry {
    id: String,
    value: i64,
}

/// One part of the server's values. `first` starts a new list, `last` makes it current.
#[derive(PayloadCodec)]
struct EmcValues {
    first: bool,
    last: bool,
    entries: Vec<EmcEntry>,
}

/// The recipe types whose recipes give values. ProjectE maps crafting, cooking, stonecutting
/// and smithing recipes.
const RECIPE_TYPES: [&str; 7] = [
    "minecraft:crafting",
    "minecraft:smelting",
    "minecraft:blasting",
    "minecraft:smoking",
    "minecraft:campfire_cooking",
    "minecraft:stonecutting",
    "minecraft:smithing",
];

/// Items a crafting grid gives back after use (vanilla's crafting remainders).
const REMAINDERS: [(&str, &str); 10] = [
    ("transmuta:zero_ring", "transmuta:zero_ring"),
    ("transmuta:evertide_amulet", "transmuta:evertide_amulet"),
    ("transmuta:volcanite_amulet", "transmuta:volcanite_amulet"),
    (
        "transmuta:philosophers_stone",
        "transmuta:philosophers_stone",
    ),
    ("minecraft:milk_bucket", "minecraft:bucket"),
    ("minecraft:water_bucket", "minecraft:bucket"),
    ("minecraft:lava_bucket", "minecraft:bucket"),
    ("minecraft:powder_snow_bucket", "minecraft:bucket"),
    ("minecraft:honey_bottle", "minecraft:glass_bottle"),
    ("minecraft:dragon_breath", "minecraft:glass_bottle"),
];

/// The rings whose tooltip says how they are used, with its number of lines. ProjectE leaves it to
/// its pedestal and its wiki.
const RING_HELP: [(&str, u32); 23] = [
    ("ignition_ring", 3),
    ("zero_ring", 2),
    ("harvest_goddess_band", 3),
    ("archangel_smite", 2),
    ("swiftwolf_rending_gale", 4),
    ("watch_of_flowing_time", 4),
    ("gem_of_eternal_density", 4),
    ("void_ring", 5),
    ("arcana_ring", 5),
    ("body_stone", 2),
    ("soul_stone", 2),
    ("mind_stone", 3),
    ("life_stone", 2),
    ("repair_talisman", 2),
    ("mercurial_eye", 4),
    ("nova_catalyst", 2),
    ("nova_cataclysm", 2),
    ("destruction_catalyst", 2),
    ("hyperkinetic_lens", 2),
    ("catalytic_lens", 3),
    ("divining_rod_1", 2),
    ("divining_rod_2", 2),
    ("divining_rod_3", 2),
];

fn server_values() -> Arc<BTreeMap<String, u64>> {
    SERVER_VALUES
        .read()
        .ok()
        .and_then(|values| values.clone())
        .unwrap_or_default()
}

/// The value a client shows: what its server sent, or, in a single-player game whose server
/// runs in the same mod, the server's own table.
/// Every value this player's game knows.
fn client_values() -> Arc<HashMap<String, u64>> {
    if let Some(values) = CLIENT_VALUES.read().ok().and_then(|v| v.clone()) {
        return values;
    }
    let values = server_values();
    Arc::new(values.iter().map(|(id, v)| (id.clone(), *v)).collect())
}

fn client_value(id: &str) -> Option<u64> {
    if let Some(values) = CLIENT_VALUES.read().ok().and_then(|v| v.clone()) {
        return values.get(id).copied();
    }
    server_values().get(id).copied()
}

/// Lines for the server console, kept until a hook with a host can write them.
static PENDING_LOG: Mutex<Vec<(ConsoleLevel, String)>> = Mutex::new(Vec::new());

fn log_later(level: ConsoleLevel, line: String) {
    if let Ok(mut pending) = PENDING_LOG.lock()
        && pending.len() < 256
    {
        pending.push((level, line));
    }
}

/// Only `server_tick` calls this: messages are refused in other phases.
fn write_log(host: &dyn ServerHost, level: ConsoleLevel, line: &str) {
    let _ = host.messages().console_log(NS, level, line);
}

fn flush_log(host: &dyn ServerHost) {
    let lines = PENDING_LOG
        .lock()
        .map(|mut pending| std::mem::take(&mut *pending))
        .unwrap_or_default();
    for (level, line) in lines {
        write_log(host, level, &line);
    }
}

/// Reads `data/<namespace>/custom_conversions/*.json` on every data load.
struct ConversionsListener;

impl ServerReloadListener for ConversionsListener {
    fn prepare(
        &self,
        context: &ServerReloadContext,
    ) -> Result<Box<dyn ReloadApply>, ReloadResourceError> {
        let mut files = Vec::new();
        for id in context.list() {
            let Some(bytes) = context.read(id) else {
                continue;
            };
            let parsed = std::str::from_utf8(bytes)
                .map_err(|e| e.to_string())
                .and_then(parse_file);
            match parsed {
                Ok(file) => {
                    if file.skipped > 0 {
                        log_later(
                            ConsoleLevel::Info,
                            format!(
                                "{id}: {} entries not supported yet were left out",
                                file.skipped
                            ),
                        );
                    }
                    files.push(file);
                }
                Err(error) => log_later(ConsoleLevel::Warn, format!("{id} was skipped: {error}")),
            }
        }
        Ok(<dyn ReloadApply>::new(move || {
            if let Ok(mut slot) = FILES.write() {
                *slot = Some(Arc::new(files));
            }
        }))
    }
}

/// Each player's stone settings this session: how far it reaches and the shape of the area.
static STONE: Mutex<BTreeMap<u128, (u8, world::Mode)>> = Mutex::new(BTreeMap::new());

/// A stone key the player pressed: one of the `KEY_*` values.
#[derive(PayloadCodec)]
struct StoneKey {
    key: u8,
}

const KEY_CHARGE: u8 = 0;
const KEY_MODE: u8 = 1;
const KEY_EXTRA: u8 = 2;
const KEY_FIRE: u8 = 3;
const KEY_HELMET: u8 = 5;
const KEY_BOOTS: u8 = 6;
/// Not a key: the player hit the air with Archangel's Smite, which only their game knows.
const HIT_AIR: u8 = 4;
/// The stone keys: their id in Controls, the label's lang key, the default key.
const STONE_KEYS: [(u8, &str, &str, &str); 6] = [
    (
        KEY_FIRE,
        "fire_projectile",
        "key.transmuta.fire_projectile",
        "key.keyboard.r",
    ),
    (
        KEY_CHARGE,
        "charge",
        "key.transmuta.charge",
        "key.keyboard.v",
    ),
    (KEY_MODE, "mode", "key.transmuta.mode", "key.keyboard.b"),
    (
        KEY_EXTRA,
        "extra_function",
        "key.transmuta.extra_function",
        "key.keyboard.c",
    ),
    // This one with Shift.
    (
        KEY_HELMET,
        "helmet_toggle",
        "key.transmuta.helmet_toggle",
        "key.keyboard.x",
    ),
    (
        KEY_BOOTS,
        "boots_toggle",
        "key.transmuta.boots_toggle",
        "key.keyboard.x",
    ),
];

/// Opens a crafting grid where the player stands, open while they keep the stone.
fn open_portable_crafting(host: &mut dyn ServerHost, player: PlayerRef) {
    let crafting = host
        .menu_keys()
        .into_iter()
        .find(|key| key.id(&*host) == "minecraft:crafting");
    let stone = item_key(&*host, &format!("{NS}:philosophers_stone"));
    let (Some(crafting), Some(stone)) = (crafting, stone) else {
        return;
    };
    if let Err(error) = player.open_station(host, crafting, Vec::new(), vec![stone]) {
        log_later(
            ConsoleLevel::Warn,
            format!("the portable crafting grid did not open: {error:?}"),
        );
    }
}

static SEND_KEY: OnceLock<ToServer<StoneKey>> = OnceLock::new();

fn stone_settings(player: u128) -> (u8, world::Mode) {
    STONE
        .lock()
        .ok()
        .and_then(|map| map.get(&player).copied())
        .unwrap_or_default()
}

/// Whether the player holds the Philosopher's Stone in either hand.
fn holds_stone(host: &dyn Host, player: PlayerRef) -> bool {
    let stone = format!("{NS}:philosophers_stone");
    let Some(living) = host.living(player.entity()) else {
        return false;
    };
    Hand::BOTH.into_iter().any(|hand| {
        living
            .hand_item(host, hand)
            .is_some_and(|stack| stack.item().id(host) == stone)
    })
}

/// On the server: a stone key arrived. Changes the setting and says it in the action bar.
fn receive_key(key: StoneKey, context: &mut dyn IPayloadContext) -> Result<(), String> {
    let player = context.player().map_err(|e| format!("{e:?}"))?;
    let host = context.server_host().map_err(|e| format!("{e:?}"))?;
    if player.is_spectator(&*host) == Some(true) {
        return Ok(());
    }
    if [KEY_HELMET, KEY_BOOTS].contains(&key.key) {
        gem_armor::toggle(host, player, key.key == KEY_HELMET);
        return Ok(());
    }
    if key.key == KEY_FIRE {
        if !gem_armor::zap(host, player) {
            rings::fire_key(host, player);
        }
        return Ok(());
    }
    if key.key == HIT_AIR {
        powers::hit(player.uuid());
        return Ok(());
    }
    let took = if key.key == KEY_EXTRA {
        // The main hand's item comes first.
        let ring = |host: &mut dyn ServerHost, hand| {
            gem::teleport(host, player, hand)
                || arcana::blaze(host, player, hand)
                || eye::open(host, player, hand)
        };
        gem_armor::explode(host, player)
            || ring(host, Hand::Main)
            || sword_area_attack(host, player)
            || !holds_stone(&*host, player) && ring(host, Hand::Off)
            || collection::toggle(host, player)
    } else {
        tool_key(host, player, key.key)
            || key.key == KEY_MODE
                && (rings::mode_key(host, player)
                    || gem::mode_key(host, player)
                    || eye::mode_key(host, player)
                    || nova::mode_key(host, player)
                    || arcana::mode_key(host, player))
            || key.key == KEY_CHARGE
                && (gem_armor::ready(host, player) || powers::charge_key(host, player))
    };
    if took {
        return Ok(());
    }
    if !holds_stone(&*host, player) {
        return Ok(());
    }
    if key.key == KEY_EXTRA {
        open_portable_crafting(host, player);
        return Ok(());
    }
    let uuid = player.uuid();
    let (mut charge, mut mode) = stone_settings(uuid);
    if key.key == KEY_MODE {
        mode = mode.next();
    } else {
        charge = world::next_charge(charge);
    }
    if let Ok(mut map) = STONE.lock() {
        map.insert(uuid, (charge, mode));
    }
    let size = 2 * u32::from(charge) + 1;
    let line = Text::translate(
        "transmuta.horizon.stone",
        vec![
            Text::translate(mode.lang_key(), vec![]),
            Text::literal(format!("{size}")),
        ],
    );
    let _ = player.action_bar(host, line);
    send_stone(host, player);
    Ok(())
}

/// One world transmutation rule as the server sends it: block state strings.
#[derive(PayloadCodec, Clone)]
struct RuleEntry {
    origin: String,
    result: String,
    alt: String,
}

/// Part of the server's world transmutation rules, for the client's preview.
#[derive(PayloadCodec)]
struct WorldRules {
    first: bool,
    last: bool,
    entries: Vec<RuleEntry>,
}

/// The player's stone settings, sent to their client after each change.
#[derive(PayloadCodec)]
struct StoneState {
    charge: u8,
    mode: u8,
}

/// The alchemical chest's slots, as ProjectE's (8 rows of 13).
const CHEST_SLOTS: usize = 104;
/// An Energy Condenser and its screen.
struct CondenserKind {
    name: &'static str,
    /// The slots things go in, and as many for the copies if `split`: else they share them.
    slots: usize,
    columns: usize,
    split: bool,
    /// The stacks it may turn into EMC in a tick; the MK1 counts items.
    stacks: u32,
    width: f32,
    /// Its bar: the frame, then from top to bottom.
    colors: collector::Colors,
}

/// ProjectE's two, and Project Expansion's MK3, which here is a larger and faster MK2.
static CONDENSERS: [CondenserKind; 3] = [
    CondenserKind {
        name: "condenser_mk1",
        slots: 91,
        columns: 13,
        split: false,
        stacks: 1,
        width: SCREEN_SIZE,
        colors: [0xFF00_D6F0, 0xFF30_E8FF, 0xFF18_C070],
    },
    CondenserKind {
        name: "condenser_mk2",
        slots: 42,
        columns: 6,
        split: true,
        stacks: 1,
        width: SCREEN_SIZE,
        colors: [0xFFFF_6000, 0xFFFF_A020, 0xFFE0_2A10],
    },
    CondenserKind {
        name: "condenser_mk3",
        slots: 70,
        columns: 10,
        split: true,
        stacks: 5,
        width: 400.0,
        colors: [0xFFD0_50F0, 0xFFFF_90FF, 0xFFA0_20C0],
    },
];

impl CondenserKind {
    fn all_slots(&self) -> usize {
        self.slots * if self.split { 2 } else { 1 }
    }

    /// Where its slots are on its screen: a column stays empty between what goes in and what
    /// comes out.
    fn places(&self) -> Vec<Option<[f32; 2]>> {
        (0..self.all_slots())
            .map(|i| {
                let (half, i) = (i / self.slots, i % self.slots);
                let column = half * (self.columns + 1) + i % self.columns;
                let row = i / self.columns;
                slot(12.0 + column as f32 * 18.0, 32.0 + row as f32 * 18.0)
            })
            .collect()
    }
}

/// The condenser's menu data: the target (its place among the items with EMC, plus one) and its
/// EMC in four 15-bit parts, as data slots are 16-bit on the wire.
const CONDENSER_DATA: usize = 5;
/// Slots per row on both screens.
const COLUMNS: usize = 13;
/// The condenser screen's target box and EMC bar, from the screen's top left.
const TARGET_BOX: [f32; 4] = [11.0, 10.0, 18.0, 18.0];
const BAR: [f32; 4] = [34.0, 13.0, 104.0, 12.0];
/// The chest's and the condensers' screens are pictures of this size, with their slots in them.
const SCREEN_SIZE: f32 = 256.0;
/// The items of the mod's blocks that must drop when a player breaks them, by block id.
static BLOCK_ITEMS: OnceLock<Vec<(String, ItemKey)>> = OnceLock::new();

const RULES_PER_MESSAGE: usize = 64;
/// The most rules a client keeps.
const MAX_CLIENT_RULES: usize = 16_384;
/// How many faces or edges of the preview are drawn at once: a frame with too little room left
/// refuses them all.
const PREVIEW_BATCH: usize = 512;

static SEND_RULES: OnceLock<ToClient<WorldRules>> = OnceLock::new();
static SEND_STONE: OnceLock<ToClient<StoneState>> = OnceLock::new();
static CLIENT_RULES: RwLock<Option<Arc<Vec<world::Transmutation>>>> = RwLock::new(None);
static CLIENT_RULES_INCOMING: Mutex<Vec<world::Transmutation>> = Mutex::new(Vec::new());
static CLIENT_STONE: Mutex<(u8, world::Mode)> = Mutex::new((0, world::Mode::Cube));

/// What the stone would do now, as the client sees it: the blocks that would change, their
/// outline, and the item of the block the clicked one would become (for the icon in the corner).
struct Preview {
    blocks: Vec<[i32; 3]>,
    outline: outline::Outline,
    result: Option<ItemKey>,
}
static PREVIEW: Mutex<Option<Preview>> = Mutex::new(None);

fn spec_string(spec: &world::BlockSpec) -> String {
    world::join_state(&spec.name, &spec.properties)
}

fn send_rules(host: &mut dyn ServerHost, player: Option<PlayerRef>) {
    let Some(token) = SEND_RULES.get() else {
        return;
    };
    let rules = WORLD_RULES
        .read()
        .ok()
        .and_then(|r| r.clone())
        .unwrap_or_default();
    let entries: Vec<RuleEntry> = rules
        .iter()
        .map(|rule| RuleEntry {
            origin: spec_string(&rule.origin),
            result: spec_string(&rule.result),
            alt: spec_string(&rule.alt_result),
        })
        .collect();
    let mut messages: Vec<WorldRules> = entries
        .chunks(RULES_PER_MESSAGE)
        .map(|chunk| WorldRules {
            first: false,
            last: false,
            entries: chunk.to_vec(),
        })
        .collect();
    if messages.is_empty() {
        messages.push(WorldRules {
            first: false,
            last: false,
            entries: Vec::new(),
        });
    }
    messages[0].first = true;
    if let Some(last) = messages.last_mut() {
        last.last = true;
    }
    for message in messages {
        let sent = match player {
            Some(player) => token.send(host, player, &message).map(drop),
            None => token.send_to_all(host, &message).map(drop),
        };
        if let Err(error) = sent {
            log_later(
                ConsoleLevel::Warn,
                format!("could not send the world transmutations: {error:?}"),
            );
            return;
        }
    }
}

fn receive_rules(message: WorldRules) -> Result<(), String> {
    let mut incoming = CLIENT_RULES_INCOMING.lock().map_err(|e| e.to_string())?;
    if message.first {
        incoming.clear();
    }
    for entry in message.entries {
        if incoming.len() >= MAX_CLIENT_RULES {
            break;
        }
        incoming.push(world::Transmutation {
            origin: world::split_state(&entry.origin),
            result: world::split_state(&entry.result),
            alt_result: world::split_state(&entry.alt),
        });
    }
    if message.last {
        let rules = std::mem::take(&mut *incoming);
        if let Ok(mut slot) = CLIENT_RULES.write() {
            *slot = Some(Arc::new(rules));
        }
    }
    Ok(())
}

fn send_stone(host: &mut dyn ServerHost, player: PlayerRef) {
    let Some(token) = SEND_STONE.get() else {
        return;
    };
    let (charge, mode) = stone_settings(player.uuid());
    let _ = token.send(
        host,
        player,
        &StoneState {
            charge,
            mode: mode.index(),
        },
    );
}

fn receive_stone(message: StoneState) -> Result<(), String> {
    let mut stone = CLIENT_STONE.lock().map_err(|e| e.to_string())?;
    *stone = (
        message.charge.min(world::MAX_CHARGE),
        world::Mode::from_index(message.mode),
    );
    Ok(())
}

/// What the stone in `player`'s hand does to the block at `pos`, used on its side `face`: each
/// block that changes, that one first, and its new state.
fn stone_plan(
    host: &dyn Host,
    player: PlayerRef,
    rules: &[world::Transmutation],
    (charge, mode): (u8, world::Mode),
    pos: [i32; 3],
    face: [i32; 3],
) -> Vec<([i32; 3], BlockState)> {
    let Some(level) = player.level(host) else {
        return Vec::new();
    };
    world::plan(
        rules,
        pos,
        face,
        mode,
        charge,
        player.entity().is_shift_key_down(host).unwrap_or(false),
        |at| level.block_state(host, at),
        |state| host.block_state_string(state),
        |name| host.block_state_id(name),
    )
}

/// On the client, each tick: works out what the stone in the player's hand would change.
fn update_preview(host: &dyn ClientHost) {
    let change = (|| {
        let player = host.local_player()?;
        if !holds_stone(host, player) {
            return None;
        }
        let Some(CrosshairTarget::Block { pos, hit, .. }) = host.crosshair_target() else {
            return None;
        };
        let rules = CLIENT_RULES.read().ok()?.clone()?;
        let settings = *CLIENT_STONE.lock().ok()?;
        let pos = [pos.x, pos.y, pos.z];
        let plan = stone_plan(host, player, &rules, settings, pos, hit.face);
        let result = host.block_item(plan.first()?.1.block());
        let blocks: Vec<[i32; 3]> = plan.iter().map(|(at, _)| *at).collect();
        Some((blocks, result))
    })();
    let Ok(mut slot) = PREVIEW.lock() else {
        return;
    };
    match (change, slot.as_mut()) {
        (None, _) => *slot = None,
        (Some((blocks, result)), Some(shown)) if shown.blocks == blocks => shown.result = result,
        (Some((blocks, result)), _) => {
            *slot = Some(Preview {
                outline: outline::around(&blocks),
                blocks,
                result,
            });
        }
    }
}

/// How strong the preview's faces are: always as much, or in waves (`getPulseProportion`).
fn face_color(pulse: Option<f64>) -> u32 {
    let alpha = pulse.map_or(0.25, |at| (0.5 * at.sin() + 0.5) * 0.6);
    ((alpha * 255.0) as u32) << 24 | 0x00FF_FFFF
}

/// The preview: a pale face on every side that can be seen, and white edges.
fn draw_preview(draw: &mut dyn WorldDrawContext, pulse: Option<f64>) {
    let Ok(slot) = PREVIEW.lock() else {
        return;
    };
    let Some(outline) = slot.as_ref().map(|preview| &preview.outline) else {
        return;
    };
    let depth = WorldDepth::Tested;
    let color = face_color(pulse);
    for faces in outline.faces.chunks(PREVIEW_BATCH) {
        let quad = |corners: &[outline::Point; 4]| WorldQuad::new(*corners, color, depth);
        if draw
            .quads(&faces.iter().map(quad).collect::<Vec<_>>())
            .is_err()
        {
            break;
        }
    }
    for edges in outline.edges.chunks(PREVIEW_BATCH) {
        let line =
            |[from, to]: &[outline::Point; 2]| WorldLine::new(*from, *to, 0xC0FF_FFFF, 1.0, depth);
        if draw
            .lines(&edges.iter().map(line).collect::<Vec<_>>())
            .is_err()
        {
            break;
        }
    }
}

/// The world transmutation rules of the current data packs, as the last reload read them.
static WORLD_RULES: RwLock<Option<Arc<Vec<world::Transmutation>>>> = RwLock::new(None);

/// Reads `data/<namespace>/world_transmutations/*.json` on every data load.
struct WorldTransmutationsListener;

impl ServerReloadListener for WorldTransmutationsListener {
    fn prepare(
        &self,
        context: &ServerReloadContext,
    ) -> Result<Box<dyn ReloadApply>, ReloadResourceError> {
        let mut rules = Vec::new();
        for id in context.list() {
            let Some(bytes) = context.read(id) else {
                continue;
            };
            let parsed = std::str::from_utf8(bytes)
                .map_err(|e| e.to_string())
                .and_then(world::parse_file);
            match parsed {
                Ok((file, skipped)) => {
                    if skipped > 0 {
                        log_later(
                            ConsoleLevel::Info,
                            format!("{id}: {skipped} broken entries were left out"),
                        );
                    }
                    rules.extend(file);
                }
                Err(error) => log_later(ConsoleLevel::Warn, format!("{id} was skipped: {error}")),
            }
        }
        log_later(
            ConsoleLevel::Info,
            format!("{} world transmutations loaded", rules.len()),
        );
        Ok(<dyn ReloadApply>::new(move || {
            if let Ok(mut slot) = WORLD_RULES.write() {
                *slot = Some(Arc::new(rules));
            }
        }))
    }
}

/// The ids of the items in item tag `tag` (no `#`), as the world's tags have them now.
fn tag_members(host: &dyn Host, tag: &str) -> Vec<String> {
    let Ok(Some(ingredient)) = host.recipe_ingredient(&format!("\"#{tag}\"")) else {
        return Vec::new();
    };
    item_ids(host, &ingredient)
}

fn item_ids(host: &dyn Host, ingredient: &Ingredient) -> Vec<String> {
    match ingredient.item_keys(host) {
        Ok(keys) => keys.iter().map(|key| key.id(host).to_string()).collect(),
        Err(_) => Vec::new(),
    }
}

fn recipe_of(host: &dyn Host, recipe: &Recipe) -> Option<mapper::Recipe> {
    let slots = |ingredients: &[&Ingredient]| -> Option<Vec<Vec<String>>> {
        ingredients
            .iter()
            .map(|ingredient| {
                let ids = item_ids(host, ingredient);
                (!ids.is_empty()).then_some(ids)
            })
            .collect()
    };
    match &recipe.rule {
        None => {
            let result = recipe.results.first()?;
            let ingredients: Vec<&Ingredient> = recipe.ingredients.iter().collect();
            Some(mapper::Recipe {
                output: result.item().id(host).to_string(),
                count: result.count() as u64,
                slots: slots(&ingredients)?,
            })
        }
        Some(RecipeRule::Stonecutting { input, result }) => Some(mapper::Recipe {
            output: result.item().id(host).to_string(),
            count: result.count() as u64,
            slots: slots(&[input])?,
        }),
        Some(RecipeRule::SmithingTransform {
            template,
            base,
            addition,
            result,
        }) => {
            let mut parts = vec![base];
            parts.extend(template.iter());
            parts.extend(addition.iter());
            Some(mapper::Recipe {
                output: result.item.clone()?,
                count: result.count.max(1) as u64,
                slots: slots(&parts)?,
            })
        }
        // A coloured box or bundle is worth the plain one and its dye (`ShulkerRecoloringMapper`).
        Some(RecipeRule::Transmute {
            input,
            material,
            min,
            add_count: false,
            result,
            ..
        }) => {
            let mut parts = vec![input];
            parts.resize(1 + (*min).max(1), material);
            Some(mapper::Recipe {
                output: result.item.clone()?,
                count: result.count.max(1) as u64,
                slots: slots(&parts)?,
            })
        }
        // Trims, banner copies, map cloning and the other special recipes make what their
        // inputs already are: they give no value of their own.
        Some(_) => None,
    }
}

/// `tag_members`, asked of the game only once for each tag.
fn known_members(
    host: &dyn Host,
    tag: &str,
    seen: &mut HashMap<String, Vec<String>>,
) -> Vec<String> {
    if let Some(list) = seen.get(tag) {
        return list.clone();
    }
    let list = tag_members(host, tag);
    seen.insert(tag.to_string(), list.clone());
    list
}

/// The recipe of another mod's machine, or None when some of it is unclear or not in the game.
fn machine_of(
    host: &dyn Host,
    file: &serde_json::Value,
    items: &BTreeSet<String>,
    seen: &mut HashMap<String, Vec<String>>,
) -> Option<mapper::MachineRecipe> {
    let kind = file.get("type")?.as_str()?;
    if !kind.contains(':') || kind.starts_with("minecraft:") {
        return None;
    }
    let machine = machines::read(file)?;
    let mut slots = Vec::new();
    for (input, amount) in machine.inputs {
        let mut slot = match input {
            machines::Input::Fluid(id) => vec![format!("{}{id}", conversions::FLUID)],
            machines::Input::Json(json) => item_ids(host, &host.recipe_ingredient(&json).ok()??),
            machines::Input::Any(names) => {
                let mut all = Vec::new();
                for name in names {
                    match name.strip_prefix(TAG) {
                        Some(tag) => all.extend(known_members(host, tag, seen)),
                        None => all.extend(items.contains(&name).then_some(name)),
                    }
                }
                all
            }
        };
        slot.sort();
        slot.dedup();
        if slot.is_empty() {
            return None;
        }
        slots.push((slot, amount));
    }
    let mut outputs = Vec::new();
    for (place, output) in machine.outputs.into_iter().enumerate() {
        let node = if output.fluid {
            Some(format!("{}{}", conversions::FLUID, output.id))
        } else if let Some(tag) = output.id.strip_prefix(TAG) {
            // A tag of several items doesn't say which one comes out.
            match known_members(host, tag, seen).as_slice() {
                [only] => Some(only.clone()),
                _ => None,
            }
        } else {
            items.contains(&output.id).then_some(output.id)
        };
        match node {
            Some(node) => outputs.push((node, output.count, output.chance)),
            None if place == 0 => return None,
            None => {}
        }
    }
    Some(mapper::MachineRecipe { slots, outputs })
}

/// Works the values out again from the current files, recipes and tags.
fn recompute(host: &dyn ServerHost) -> Arc<BTreeMap<String, u64>> {
    let files = FILES
        .read()
        .ok()
        .and_then(|files| files.clone())
        .unwrap_or_default();

    let custom = commands::custom();
    let mut tags: HashMap<String, Vec<String>> = custom
        .keys()
        .filter_map(|id| id.strip_prefix(TAG))
        .map(|tag| (tag.to_string(), tag_members(host, tag)))
        .collect();
    for file in files.iter() {
        let nodes = file
            .before
            .iter()
            .chain(&file.after)
            .map(|(node, _)| node)
            .chain(file.conversions.iter().flat_map(conversion_nodes))
            .chain(
                file.value_conversions
                    .iter()
                    .flat_map(|pegged| conversion_nodes(&pegged.conversion)),
            );
        for node in nodes {
            if let Some(tag) = node.strip_prefix(TAG)
                && !tags.contains_key(tag)
            {
                tags.insert(tag.to_string(), tag_members(host, tag));
            }
        }
    }

    furnace::learn(host);
    refinery::learn(host);
    let items: BTreeSet<String> = host.item_ids().iter().map(|id| id.to_string()).collect();
    let mut seen = tags.clone();
    let mut recipes = Vec::new();
    let mut machines = Vec::new();
    let kinds = host.recipe_types();
    let others = kinds
        .iter()
        .map(String::as_str)
        .filter(|kind| !kind.starts_with("minecraft:"));
    for kind in RECIPE_TYPES.into_iter().chain(others) {
        for recipe in host.recipes_of_type(kind).iter() {
            let known = if RECIPE_TYPES.contains(&kind) {
                recipe_of(host, recipe).filter(|recipe| !recipe.slots.is_empty())
            } else {
                None
            };
            if let Some(recipe) = known {
                recipes.push(recipe);
            } else if let Some(machine) = machine_of(host, &recipe.json, &items, &mut seen) {
                machines.push(machine);
            }
        }
    }
    recipes.extend(mapper::copper(&items));
    let mut members = |tag: &str| known_members(host, tag, &mut seen);
    let worthless = ["c:ores", "c:raw_materials"]
        .into_iter()
        .flat_map(&mut members)
        .collect();
    let ceiling_tags = files
        .iter()
        .flat_map(|file| &file.other_mods)
        .filter_map(|(node, _)| node.strip_prefix(TAG))
        .map(|tag| (tag.to_string(), members(tag)))
        .collect();
    let remainders = REMAINDERS
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();

    let values = mapper::compute(&mapper::Inputs {
        files: &files,
        recipes: &recipes,
        tags: &tags,
        remainders: &remainders,
        custom: &custom,
        machines: &machines,
        worthless: &worthless,
        items: &items,
        ceiling_tags: &ceiling_tags,
    });
    log_later(
        ConsoleLevel::Info,
        format!(
            "{} items have an EMC value ({} conversion files, {} recipes, {} of other mods' machines)",
            values.len(),
            files.len(),
            recipes.len(),
            machines.len()
        ),
    );
    Arc::new(values)
}

fn conversion_nodes(conversion: &conversions::Conversion) -> impl Iterator<Item = &String> {
    std::iter::once(&conversion.output).chain(conversion.ingredients.iter().map(|(node, _)| node))
}

fn value_messages(values: &BTreeMap<String, u64>) -> Vec<EmcValues> {
    let entries: Vec<EmcEntry> = values
        .iter()
        .map(|(id, value)| EmcEntry {
            id: id.clone(),
            value: i64::try_from(*value).unwrap_or(i64::MAX),
        })
        .collect();
    let mut messages: Vec<EmcValues> = entries
        .chunks(VALUES_PER_MESSAGE)
        .map(|chunk| EmcValues {
            first: false,
            last: false,
            entries: chunk.to_vec(),
        })
        .collect();
    if messages.is_empty() {
        messages.push(EmcValues {
            first: false,
            last: false,
            entries: Vec::new(),
        });
    }
    messages[0].first = true;
    if let Some(last) = messages.last_mut() {
        last.last = true;
    }
    messages
}

fn send_values(host: &mut dyn ServerHost, player: Option<PlayerRef>) {
    let Some(token) = SEND_VALUES.get() else {
        return;
    };
    for message in value_messages(&server_values()) {
        let sent = match player {
            Some(player) => token.send(host, player, &message).map(drop),
            None => token.send_to_all(host, &message).map(drop),
        };
        if let Err(error) = sent {
            log_later(
                ConsoleLevel::Warn,
                format!("could not send EMC values: {error:?}"),
            );
            return;
        }
    }
}

fn receive_values(message: EmcValues) -> Result<(), String> {
    let mut incoming = CLIENT_INCOMING.lock().map_err(|e| e.to_string())?;
    if message.first {
        incoming.clear();
    }
    for entry in message.entries {
        if incoming.len() >= MAX_CLIENT_VALUES {
            break;
        }
        if let Ok(value) = u64::try_from(entry.value)
            && value > 0
        {
            incoming.push((entry.id, value));
        }
    }
    if message.last {
        let table: HashMap<String, u64> = incoming.drain(..).collect();
        if let Ok(mut slot) = CLIENT_VALUES.write() {
            *slot = Some(Arc::new(table));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// What each player knows, saved on the player and sent to their own client.
// ---------------------------------------------------------------------------------------------

static KNOWLEDGE: AttachmentType<Knowledge> = AttachmentType {
    namespace: NS,
    name: "knowledge",
    default: Knowledge::default,
    codec: Some(AttachmentCodec {
        encode: encode_knowledge,
        decode: decode_knowledge,
    }),
    copy_on_death: true,
    sync: true,
};

fn encode_knowledge(knowledge: &Knowledge) -> Result<Compound, AttachmentError> {
    let learned = knowledge
        .learned
        .iter()
        .map(|id| Tag::String(id.as_str().into()))
        .collect();
    let mut data: Compound = [
        (
            "emc".into(),
            Tag::Long(i64::try_from(knowledge.emc).unwrap_or(i64::MAX)),
        ),
        ("learned".into(), Tag::List(learned)),
        ("full".into(), Tag::Byte(i8::from(knowledge.full))),
    ]
    .into();
    // What a number of the save has no room for, which a version before 1.1.2 leaves out.
    if i64::try_from(knowledge.emc).is_err() {
        let all = Tag::String(knowledge.emc.to_string().as_str().into());
        data.insert("emc_all".into(), all);
    }
    Ok(data)
}

fn decode_knowledge(data: &Compound) -> Result<Knowledge, AttachmentError> {
    let emc = match data.get(&"emc".into()) {
        Some(Tag::Long(n)) => u128::try_from(*n).unwrap_or(0),
        None => 0,
        _ => return Err(AttachmentError::Decode),
    };
    let all = match data.get(&"emc_all".into()) {
        Some(Tag::String(digits)) => digits.to_string().ok().and_then(|d| d.parse().ok()),
        _ => None,
    };
    let emc = all.unwrap_or(emc);
    let mut learned = std::collections::BTreeSet::new();
    if let Some(Tag::List(list)) = data.get(&"learned".into()) {
        for tag in list.iter().take(rules::MAX_LEARNED) {
            if let Tag::String(id) = tag
                && let Ok(id) = id.to_string()
            {
                learned.insert(id);
            }
        }
    }
    // Not there before the Tome of Knowledge was.
    let full = matches!(data.get(&"full".into()), Some(Tag::Byte(full)) if *full != 0);
    Ok(Knowledge { emc, learned, full })
}

/// A copy of every player's knowledge in the level's own saved data, written every few seconds.
/// Horizon nightly-2026-12-13 drops a single-player host's player attachments when it saves
/// (fixed upstream in #23506); level attachments are saved in another file and are kept.
static BACKUP: AttachmentType<BTreeMap<u128, Knowledge>> = AttachmentType {
    namespace: NS,
    name: "knowledge_backup",
    default: BTreeMap::new,
    codec: Some(AttachmentCodec {
        encode: encode_backup,
        decode: decode_backup,
    }),
    copy_on_death: false,
    sync: false,
};
/// The most players one backup holds.
const MAX_BACKUP_PLAYERS: usize = 4096;

fn encode_backup(backup: &BTreeMap<u128, Knowledge>) -> Result<Compound, AttachmentError> {
    let mut out = Compound::default();
    for (uuid, knowledge) in backup.iter().take(MAX_BACKUP_PLAYERS) {
        out.insert(
            format!("{uuid:032x}").as_str().into(),
            Tag::Compound(encode_knowledge(knowledge)?),
        );
    }
    Ok(out)
}

fn decode_backup(data: &Compound) -> Result<BTreeMap<u128, Knowledge>, AttachmentError> {
    let mut out = BTreeMap::new();
    for (key, tag) in data.iter().take(MAX_BACKUP_PLAYERS) {
        let (Ok(key), Tag::Compound(knowledge)) = (key.to_string(), tag) else {
            continue;
        };
        if let (Ok(uuid), Ok(knowledge)) =
            (u128::from_str_radix(&key, 16), decode_knowledge(knowledge))
        {
            out.insert(uuid, knowledge);
        }
    }
    Ok(out)
}

/// Players whose knowledge was already checked against the backup since they joined.
static CHECKED: Mutex<std::collections::BTreeSet<u128>> =
    Mutex::new(std::collections::BTreeSet::new());

/// Writes the player's knowledge into the level's backup. Called where the knowledge itself was
/// just written, so the player's storage is known to be open.
fn save_backup(host: &mut dyn ServerHost, player: u128, knowledge: &Knowledge) {
    let mut backup = match BACKUP.get(host, Holder::Level) {
        Ok(backup) => backup,
        Err(error) => {
            log_later(
                ConsoleLevel::Warn,
                format!("backup: could not read the world's copy: {error:?}"),
            );
            return;
        }
    };
    if backup.get(&player) == Some(knowledge)
        || (!backup.contains_key(&player) && backup.len() >= MAX_BACKUP_PLAYERS)
    {
        return;
    }
    backup.insert(player, knowledge.clone());
    if let Err(error) = BACKUP.set(host, Holder::Level, backup) {
        log_later(
            ConsoleLevel::Warn,
            format!("backup: could not write the world's copy: {error:?}"),
        );
    }
}

/// Once per session, before the player's knowledge is used: bring back what the save lost.
fn ensure_restored(host: &mut dyn ServerHost, player: u128, when: &str) {
    if CHECKED
        .lock()
        .map(|set| set.contains(&player))
        .unwrap_or(true)
    {
        return;
    }
    let own = match KNOWLEDGE.get_existing(host, Holder::Player(player)) {
        Ok(own) => own,
        Err(error) => {
            log_later(
                ConsoleLevel::Warn,
                format!("backup ({when}): the player's data is not readable yet: {error:?}"),
            );
            return;
        }
    };
    let backup = match BACKUP.get_existing(host, Holder::Level) {
        Ok(backup) => backup.unwrap_or_default(),
        Err(error) => {
            log_later(
                ConsoleLevel::Warn,
                format!("backup ({when}): the world's copy is not readable yet: {error:?}"),
            );
            return;
        }
    };
    if let Ok(mut set) = CHECKED.lock() {
        set.insert(player);
    }
    let describe = |k: Option<&Knowledge>| match k {
        Some(k) => format!("{} EMC, {} learned", k.emc, k.learned.len()),
        None => "nothing".to_string(),
    };
    log_later(
        ConsoleLevel::Info,
        format!(
            "backup ({when}): player has {}, world copy has {}",
            describe(own.as_ref()),
            describe(backup.get(&player))
        ),
    );
    if let Some(restored) = rules::restore(own.as_ref(), backup.get(&player)) {
        match KNOWLEDGE.set(host, Holder::Player(player), restored) {
            Ok(()) => log_later(
                ConsoleLevel::Info,
                "backup: restored the player's EMC and learned items".into(),
            ),
            Err(error) => log_later(
                ConsoleLevel::Warn,
                format!("backup: could not restore: {error:?}"),
            ),
        }
    }
}

/// This client's copy of its player's knowledge, for the tooltip.
static CLIENT_KNOWLEDGE: RwLock<Option<Knowledge>> = RwLock::new(None);
static CLIENT_TICKS: AtomicU32 = AtomicU32::new(0);
/// Set by `tags_updated`; the next server tick sends the new values to everyone.
static BROADCAST_PENDING: AtomicBool = AtomicBool::new(false);

fn item_key(host: &dyn Host, id: &str) -> Option<ItemKey> {
    host.item_key(&Identifier::parse(id).ok()?)
}

fn plain(color: &str, text: Text) -> Text {
    let mut style = text::TextStyle::default();
    style.color = Some(color.into());
    style.italic = Some(false);
    text.with_style(style)
}

fn emc_text(value: impl Into<u128>) -> Text {
    let value = value.into();
    match rules::short_form(value) {
        Some((index, number)) => Text::translate(
            format!("emc.{NS}.postfix.{index}"),
            vec![Text::literal(number)],
        ),
        None => Text::literal(rules::group_digits(value)),
    }
}

/// Copies this player's synced knowledge where the hooks with a shared host can read it.
fn read_knowledge(host: &mut dyn ClientHost) {
    let Some(uuid) = host.local_player().map(|player| player.uuid()) else {
        return;
    };
    let Ok(Some(knowledge)) = KNOWLEDGE.get_existing(host, Holder::Player(uuid)) else {
        return;
    };
    if let Ok(mut slot) = CLIENT_KNOWLEDGE.write()
        && slot.as_ref() != Some(&knowledge)
    {
        *slot = Some(knowledge);
    }
}

/// What the tooltip says of an item. A player who never learned anything has no knowledge at all
/// yet, not even an empty one: everything is unlearned to them.
fn learned_words(known: Option<&Knowledge>, id: &str) -> (&'static str, &'static str) {
    if known.is_some_and(|known| known.knows(id)) {
        ("has_knowledge", "green")
    } else {
        ("no_knowledge", "red")
    }
}

/// An unreadable save is an error, never a player who knows nothing: writing over it would lose
/// all they have.
fn knowledge_of(host: &mut dyn ServerHost, player: u128) -> Result<Knowledge, String> {
    KNOWLEDGE
        .get(host, Holder::Player(player))
        .map_err(|error| format!("what the player knows can't be read: {error:?}"))
}

fn tell(host: &mut dyn ServerHost, player: u128, text: Text) {
    if let Some(player) = host.player(player) {
        let _ = player.tell(host, text);
    }
}

/// The boxes inside boxes whose items are counted. The game itself puts none in another.
const MOST_INSIDE: u32 = 8;

/// The items in a box or a bundle, and the star in a Mercurial Eye. None when one of them can't
/// be read: it would be lost without a word.
fn stacks_inside(host: &dyn Host, stack: &ItemStack) -> Option<Vec<ItemStack>> {
    let written = |id: &str| {
        let parts = stack.components()?.as_nbt().get(&id.into())?;
        match parts {
            Tag::List(entries) => Some(entries.len()),
            _ => None,
        }
    };
    let mut inside = stack.contained_stacks(host);
    let all = ["minecraft:container", "minecraft:bundle_contents"]
        .into_iter()
        .filter_map(written)
        .sum::<usize>();
    if inside.len() != all {
        return None;
    }
    if eye::has_star(stack) {
        inside.push(eye::star(host, stack)?);
    }
    Some(inside)
}

/// What one of `stack` is worth, by what `known` says of each item: its value, and how much it
/// wears. Less for a worn tool, more for the EMC in a Klein Star and for every item in a box. None
/// for what has no value, and for a box with an item in it that has none (`ContainerProcessor`,
/// `BundleProcessor`).
fn worth(
    host: &dyn Host,
    known: &dyn Fn(ItemKey) -> Option<(u64, u32)>,
    stack: &ItemStack,
    deeper: u32,
) -> Option<u64> {
    if lock::is_locked(stack) {
        return None;
    }
    let (value, wears) = known(stack.item())?;
    let mut all = rules::stack_value(value, 1, stack.damage(), wears)
        .saturating_add(klein::held(stack).unwrap_or(0))
        .saturating_add(storage::held(stack).unwrap_or(0));
    for inside in stacks_inside(host, stack)? {
        let one = worth(host, known, &inside, deeper.checked_sub(1)?)?;
        all = all.saturating_add(one.saturating_mul(u64::from(inside.count())));
    }
    (all > 0).then_some(all)
}

/// `worth` by the values `value` knows.
fn one_value(
    host: &dyn Host,
    value: &dyn Fn(&str) -> Option<u64>,
    stack: &ItemStack,
) -> Option<u64> {
    let known = |item: ItemKey| {
        let value = value(&item.id(host).to_string())?;
        Some((value, host.max_damage(item).unwrap_or(0)))
    };
    worth(host, &known, stack, MOST_INSIDE)
}

/// `worth` by the server's own values.
fn unit_value(host: &dyn Host, stack: &ItemStack) -> Option<u64> {
    let known = |item| {
        let fact = facts::of(host, item);
        Some((fact.value?, fact.wears))
    };
    worth(host, &known, stack, MOST_INSIDE)
}

fn read_emc(nbt: &Compound) -> u64 {
    match nbt.get(&"emc".into()) {
        Some(Tag::Long(n)) => u64::try_from(*n).unwrap_or(0),
        _ => 0,
    }
}

fn read_target(nbt: &Compound) -> Option<String> {
    match nbt.get(&"target".into()) {
        Some(Tag::String(id)) => id.to_string().ok().filter(|id| !id.is_empty()),
        _ => None,
    }
}

/// The condenser's menu data for its target and EMC.
fn condenser_data(target_index: Option<usize>, emc: u64) -> Vec<i32> {
    let mut data = Vec::with_capacity(CONDENSER_DATA);
    data.push(target_index.map_or(0, |i| i32::try_from(i + 1).unwrap_or(0)));
    push_parts(&mut data, emc);
    data
}

/// Adds an amount to a menu's data. The screen has room for 60 bits; the machine itself keeps it
/// all.
fn push_parts(data: &mut Vec<i32>, amount: u64) {
    let amount = amount.min((1 << 60) - 1);
    data.extend((0..4).map(|part| ((amount >> (15 * part)) & 0x7FFF) as i32));
}

/// The amount whose parts start at `first`.
fn read_parts(data: &[i32], first: usize) -> u64 {
    (0..4).fold(0, |amount, part| {
        let bits = u64::from(data.get(first + part).copied().unwrap_or(0) as u16 & 0x7FFF);
        amount | (bits << (15 * part))
    })
}

fn data_emc(data: &[i32]) -> u64 {
    read_parts(data, 1)
}

/// The items with an EMC value in id order: the condenser names its target by its place here.
fn client_value_ids() -> Vec<String> {
    let Ok(values) = CLIENT_VALUES.read() else {
        return Vec::new();
    };
    let mut ids: Vec<String> = values
        .as_ref()
        .map(|v| v.keys().cloned().collect())
        .unwrap_or_default();
    ids.sort();
    ids
}

/// The screen of the chest and of the bags: 8 rows of 13 slots, drawn in its picture.
fn chest_screen() -> Screen {
    Screen {
        width: SCREEN_SIZE,
        height: SCREEN_SIZE,
        slots: (0..CHEST_SLOTS)
            .map(|i| {
                let (column, row) = (i % COLUMNS, i / COLUMNS);
                slot(12.0 + column as f32 * 18.0, 19.0 + row as f32 * 18.0)
            })
            .collect(),
        inventory_y: 168.0,
        inventory_x: 48.0,
        own_labels: true,
        own_background: true,
        ..Default::default()
    }
}

fn draw_chest(draw: &mut dyn DrawContext, origin: [f32; 2]) {
    draw_picture(draw, "alchemical_chest", origin, [SCREEN_SIZE; 2]);
}

fn inside(at: [f32; 2], rect: [f32; 4]) -> bool {
    at[0] >= rect[0] && at[0] < rect[0] + rect[2] && at[1] >= rect[1] && at[1] < rect[1] + rect[3]
}

/// The Alchemical Chest: 104 slots on its own screen.
struct AlchemicalChest;

#[mod_api::horizon_part]
impl BlockPart for AlchemicalChest {
    fn state_for_placement(
        &self,
        level: &dyn LevelHost,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        lids::placed(level, event).map(Some)
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for AlchemicalChest {
    fn block_entity_ticks(&self, _host: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// Only a Black Hole Band or a Gem of Eternal Density in it gives the chest something to do.
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let lid = lids::tick(event);
        let changed = rings::chest_tick(host, event.pos, &mut event.entity.items);
        if !changed && !lid {
            *event.reply = BlockEntityTickReply::Unchanged;
        }
    }

    fn block_entity_tick_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut BlockEntityTickPostEvent<'_>,
    ) {
        lids::tick_post(host, event.entity);
        rings::chest_pull(host, event.entity);
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        Some(lids::update_tag(event))
    }

    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        lids::submit(host, event, "alchemical_chest");
    }

    fn screen(&self, _host: &dyn Host, _event: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(chest_screen())
    }

    fn screen_draw(&self, _host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        draw_chest(event.draw, event.origin);
    }
}

/// The Energy Condenser: its target is a copy of an item (a ghost, set by clicking the box at the
/// top left), the 91 slots its storage. Each tick it turns one stored item into EMC and makes a
/// copy of the target once it holds the target's value.
///
/// The MK2 has 42 slots to put items in and 42 for the copies: each tick it makes all the copies
/// its EMC pays, then turns a whole stack into EMC. The MK3 has 70 of each, and does so five times.
struct Condenser(&'static CondenserKind);

#[mod_api::horizon_part]
impl BlockPart for Condenser {
    fn state_for_placement(
        &self,
        level: &dyn LevelHost,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        lids::placed(level, event).map(Some)
    }
}

impl Condenser {
    /// One tick's work.
    fn work(&self, host: &dyn Host, event: &mut BlockEntityTickEvent<'_>, place: Place) -> Did {
        let id = read_target(&event.entity.nbt);
        let target = id
            .as_deref()
            .map_or_else(Target::default, |id| facts::target(host, id));
        let pattern = target.item.map(ItemStack::of);
        let slots: Vec<Option<condenser::Slot>> = event
            .entity
            .items
            .iter()
            .map(|stack| {
                stack.as_ref().map(|stack| condenser::Slot {
                    count: stack.count(),
                    max: facts::of(host, stack.item()).stacks,
                    value: unit_value(host, stack),
                    matches_target: pattern.as_ref().is_some_and(|t| t.is_stackable_with(stack)),
                })
            })
            .collect();
        let given = flow::of(place, flow::Machine::take);
        let mut stored = read_emc(&event.entity.nbt).saturating_add(given);
        let did = if self.0.split {
            let pattern = pattern.map(|stack| {
                let max = facts::of(host, stack.item()).stacks;
                (stack, max)
            });
            Self::by_stacks(self.0.slots, event, target, pattern, &slots, &mut stored)
        } else {
            Self::by_items(event, target, pattern, &slots, &mut stored)
        };
        flow::of(place, |me| {
            // Without a target it takes no EMC.
            me.holds(stored, if id.is_some() { u64::MAX } else { 0 });
            me.target = Some(id);
        });
        did
    }

    /// One tick of the MK1: an item becomes EMC, and a copy is made once it is paid.
    fn by_items(
        event: &mut BlockEntityTickEvent<'_>,
        target: Target,
        pattern: Option<ItemStack>,
        slots: &[Option<condenser::Slot>],
        stored: &mut u64,
    ) -> Did {
        let step = condenser::step(target.value, slots, stored);
        let data = condenser_data(target.index, *stored);
        if step == condenser::Step::default()
            && *stored == read_emc(&event.entity.nbt)
            && event.entity.data == data
        {
            return Did::Nothing;
        }
        let fields = &mut *event.entity;
        if let Some(i) = step.consume {
            let slot = &mut fields.items[i];
            *slot = slot.take().and_then(|stack| stack.shrink(1));
        }
        if let (Some(i), Some(pattern)) = (step.produce, pattern) {
            let slot = &mut fields.items[i];
            match slot {
                Some(stack) => {
                    let _ = stack.grow(1);
                }
                None => *slot = Some(pattern),
            }
        }
        fields.nbt.insert("emc".into(), long(*stored));
        fields.data = data;
        Did::Changed
    }

    /// One tick of the MK2 (`CondenserMK2BlockEntity.condense`), whose copies start at `half`.
    fn by_stacks(
        half: usize,
        event: &mut BlockEntityTickEvent<'_>,
        target: Target,
        pattern: Option<(ItemStack, u32)>,
        slots: &[Option<condenser::Slot>],
        stored: &mut u64,
    ) -> Did {
        let (inputs, outputs) = slots.split_at(half.min(slots.len()));
        let most = pattern.as_ref().map_or(0, |(_, max)| *max);
        let room_in = |slot: &Option<condenser::Slot>| match slot {
            None => most,
            Some(slot) if slot.matches_target => slot.max.saturating_sub(slot.count),
            Some(_) => 0,
        };
        let room = outputs.iter().map(|slot| u64::from(room_in(slot))).sum();
        let (mut made, eaten) = condenser::batch(target.value, inputs, room, stored);
        let data = condenser_data(target.index, *stored);
        if made == 0
            && eaten.is_none()
            && *stored == read_emc(&event.entity.nbt)
            && event.entity.data == data
        {
            return Did::Nothing;
        }
        let fields = &mut *event.entity;
        if let Some(i) = eaten {
            fields.items[i] = None;
        }
        // Copies first join those already there, then fill empty slots.
        for full in [true, false] {
            for (i, seen) in outputs.iter().enumerate() {
                let count = u32::try_from(made.min(room_in(seen).into())).unwrap_or(0);
                if seen.is_some() != full || count == 0 {
                    continue;
                }
                let slot = &mut fields.items[half + i];
                match (slot.as_mut(), &pattern) {
                    (Some(stack), _) => {
                        let _ = stack.grow(count);
                    }
                    (None, Some((pattern, _))) => {
                        let mut stack = pattern.clone();
                        if count > 1 {
                            let _ = stack.grow(count - 1);
                        }
                        *slot = Some(stack);
                    }
                    (None, None) => {}
                }
                made -= u64::from(count);
            }
        }
        fields.nbt.insert("emc".into(), long(*stored));
        fields.data = data;
        Did::Changed
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for Condenser {
    fn block_entity_ticks(&self, _host: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let lid = lids::tick(event);
        hurried(host, event, |host, event, place| {
            let mut did = Did::Nothing;
            for _ in 0..self.0.stacks {
                match self.work(&*host, event, place) {
                    Did::Nothing => break,
                    more => did = more,
                }
            }
            did
        });
        if lid {
            *event.reply = BlockEntityTickReply::Changed;
        }
    }

    fn block_entity_tick_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut BlockEntityTickPostEvent<'_>,
    ) {
        lids::tick_post(host, event.entity);
        ticked(&*host, event.entity);
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        Some(lids::update_tag(event))
    }

    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        lids::submit(host, event, self.0.name);
    }

    /// The target box: what the player carries becomes the target (they keep it); an empty hand
    /// clears it. Only an item with an EMC value can be a target.
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        set_ghost(&*host, event, |id| server_values().contains_key(id));
    }

    fn screen(&self, _host: &dyn Host, _event: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen {
            width: self.0.width,
            height: SCREEN_SIZE,
            slots: self.0.places(),
            inventory_y: 168.0,
            inventory_x: self.0.width / 2.0 - 80.0,
            own_labels: true,
            own_background: true,
            ..Default::default()
        })
    }

    fn screen_click(
        &self,
        _host: &dyn ClientHost,
        event: &mut ScreenClickEvent<'_>,
    ) -> Option<i32> {
        inside(event.at, TARGET_BOX).then_some(0)
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let origin = event.origin;
        let draw = &mut *event.draw;
        draw_picture(draw, self.0.name, origin, [self.0.width, SCREEN_SIZE]);
        let target = draw_ghost_item(host, draw, origin, TARGET_BOX, event.data);
        let value = target.and_then(|id| client_value(&id)).unwrap_or(0);
        let emc = data_emc(event.data);
        draw_bar(draw, origin, BAR, emc, value, self.0.colors);
        let [bx, by, bw, _] = BAR;
        draw.text(
            &rules::group_digits(emc),
            [origin[0] + bx + bw + 6.0, origin[1] + by + 2.0],
            0xFFE0_E4F0,
            false,
        );
    }
}

static SERVER_TICKS: AtomicU32 = AtomicU32::new(0);

/// The menu of the condensers: only what has EMC goes in, and nothing where the MK2's and MK3's
/// copies come out.
struct CondenserMenu(&'static CondenserKind);

#[mod_api::horizon_part]
impl MenuPart for CondenserMenu {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        let kind = self.0;
        if event.container == MenuContainer::Main
            && event.slot < kind.all_slots()
            && (kind.split && event.slot >= kind.slots
                || one_value(host, &client_value, event.stack).is_none())
        {
            event.may_place = false;
        }
    }
}

/// The ghost box button: what the player carries becomes the box's item (they keep it), if
/// `allowed`; an empty hand clears it.
fn set_ghost(host: &dyn Host, event: &mut MenuButtonEvent<'_>, allowed: impl Fn(&str) -> bool) {
    if event.context.id != 0 {
        return;
    }
    let id = event
        .carried
        .as_ref()
        .map(|stack| stack.item().id(host).to_string());
    let nbt = &mut event.entity.nbt;
    match id {
        Some(id) if allowed(&id) => {
            nbt.insert("target".into(), Tag::String(id.as_str().into()));
        }
        Some(_) => {}
        None => {
            nbt.remove(&"target".into());
        }
    }
}

/// Draws in a ghost box, whose frame is in the screen's picture, the item named by `data[0]`,
/// which it returns.
fn draw_ghost_item(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    [ox, oy]: [f32; 2],
    [x, y, _, _]: [f32; 4],
    data: &[i32],
) -> Option<String> {
    let index = data.first().copied().unwrap_or(0);
    let target = usize::try_from(index - 1)
        .ok()
        .and_then(|i| client_value_ids().get(i).cloned());
    match target.as_deref().and_then(|id| item_key(host, id)) {
        Some(item) => {
            draw.item(item, [ox + x + 1.0, oy + y + 1.0], 16.0);
        }
        None => {
            // An empty box shows a faint cross-hair.
            let c = 0xFF6E_6E6E;
            draw.fill([ox + x + 4.0, oy + y + 8.5, 10.0, 1.0], c);
            draw.fill([ox + x + 8.5, oy + y + 4.0, 1.0, 10.0], c);
        }
    }
    target
}

/// A framed bar at `rect`, filled as far as `amount` goes towards `max`.
fn draw_bar(
    draw: &mut dyn DrawContext,
    [ox, oy]: [f32; 2],
    [x, y, w, h]: [f32; 4],
    amount: u64,
    max: u64,
    [frame, top, bottom]: collector::Colors,
) {
    draw.fill([ox + x - 1.0, oy + y - 1.0, w + 2.0, h + 2.0], frame);
    draw.fill([ox + x, oy + y, w, h], 0xFF2B_2B2B);
    if max > 0 {
        let part = (amount.min(max) as f64 / max as f64) as f32;
        if part > 0.0 {
            draw.fill_gradient([ox + x, oy + y, w * part, h], top, bottom);
        }
    }
}

/// A plain slot frame at `[x, y]`, for screens laid out by hand.
fn slot(x: f32, y: f32) -> Option<[f32; 2]> {
    Some([x, y])
}

fn long(value: u64) -> Tag {
    Tag::Long(i64::try_from(value).unwrap_or(i64::MAX))
}

/// The fuels a collector upgrades (ProjectE's `collector_fuel` tag, and Project Expansion's fuels
/// in it); those without EMC are left out.
const FUELS: [&str; 39] = [
    "minecraft:charcoal",
    "minecraft:redstone",
    "minecraft:redstone_block",
    "minecraft:coal",
    "minecraft:coal_block",
    "minecraft:gunpowder",
    "minecraft:glowstone_dust",
    "minecraft:blaze_powder",
    "minecraft:glowstone",
    "transmuta:alchemical_coal",
    "transmuta:alchemical_coal_block",
    "transmuta:mobius_fuel",
    "transmuta:mobius_fuel_block",
    "transmuta:aeternalis_fuel",
    "transmuta:aeternalis_fuel_block",
    "transmuta:magenta_fuel",
    "transmuta:magenta_fuel_block",
    "transmuta:pink_fuel",
    "transmuta:pink_fuel_block",
    "transmuta:purple_fuel",
    "transmuta:purple_fuel_block",
    "transmuta:violet_fuel",
    "transmuta:violet_fuel_block",
    "transmuta:blue_fuel",
    "transmuta:blue_fuel_block",
    "transmuta:cyan_fuel",
    "transmuta:cyan_fuel_block",
    "transmuta:green_fuel",
    "transmuta:green_fuel_block",
    "transmuta:lime_fuel",
    "transmuta:lime_fuel_block",
    "transmuta:yellow_fuel",
    "transmuta:yellow_fuel_block",
    "transmuta:orange_fuel",
    "transmuta:orange_fuel_block",
    "transmuta:white_fuel",
    "transmuta:white_fuel_block",
    "transmuta:fading_fuel",
    "transmuta:fading_fuel_block",
];

const LOCK_BOX: [f32; 4] = [153.0, 34.0, 18.0, 18.0];
const COLLECTOR_BAR: [f32; 4] = [62.0, 12.0, 64.0, 8.0];
const UPGRADE_BAR: [f32; 4] = [62.0, 64.0, 64.0, 8.0];
const RELAY_BAR: [f32; 4] = [62.0, 7.0, 106.0, 8.0];

/// `rect` moved by `dx` and `dy`.
fn moved([x, y, w, h]: [f32; 4], [dx, dy]: [f32; 2]) -> [f32; 4] {
    [x + dx, y + dy, w, h]
}

/// Draws the picture of a machine's screen, with its slots in it: the top left of a square one.
fn draw_picture(draw: &mut dyn DrawContext, name: &str, [ox, oy]: [f32; 2], [w, h]: [f32; 2]) {
    let picture = format!("{NS}:container/{name}");
    draw.sprite(&picture, [0.0, 0.0, w, h], [ox, oy, w, h], None);
}

/// What a machine did in its tick.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Did {
    /// Nothing, as it would if it ticked again.
    Nothing,
    /// Something, but it holds the same as before: there is nothing to save.
    Unseen,
    /// What it holds has changed.
    Changed,
}

/// A machine's tick, and those a Watch of Flowing Time adds to it, until nothing is left to do.
fn hurried(
    host: &mut dyn ServerHost,
    event: &mut BlockEntityTickEvent<'_>,
    work: impl Fn(&mut dyn ServerHost, &mut BlockEntityTickEvent<'_>, Place) -> Did,
) {
    let place = flow::here(event.pos);
    flow::starts(place);
    *event.reply = BlockEntityTickReply::Unchanged;
    for _ in 0..=watch::bonus(place) {
        match work(host, event, place) {
            Did::Nothing => break,
            Did::Unseen => {}
            Did::Changed => *event.reply = BlockEntityTickReply::Changed,
        }
    }
}

/// After a machine's tick, when the game says in which dimension it is.
fn ticked(host: &dyn Host, entity: BlockEntityRef) -> Option<(LevelRef, Place)> {
    let level = entity.level(host)?;
    Some((level, flow::ticked(level, entity.position(host)?)))
}

/// An Energy Collector: makes EMC from the light over it, upgrades the fuel in its middle
/// slot with it (up to the ghost item at the right, if set), and gives the rest to a relay or a
/// condenser beside it.
struct Collector(&'static collector::CollectorTier);

#[mod_api::horizon_part]
impl BlockPart for Collector {}

impl Collector {
    /// How much wider its screen is than the first's: a column of slots for each tier.
    fn wider(&self) -> f32 {
        (self.0.inputs / 4 - 2) as f32 * 18.0
    }

    /// Where the right side of its screen starts, from the screen's top left.
    fn right(&self) -> [f32; 2] {
        [3.0 + self.wider(), 4.0]
    }

    /// One tick's work.
    fn work(&self, host: &dyn Host, event: &mut BlockEntityTickEvent<'_>, place: Place) -> Did {
        let tier = self.0;
        let (upgrade, output) = (tier.inputs, tier.inputs + 1);
        let entity = &*event.entity;
        let before = read_emc(&entity.nbt);
        let (given, light, mut parts, sun) =
            flow::of(place, |me| (me.take(), me.light, me.parts, me.sun));
        // Under a compact sun it makes, holds and gives more.
        let more = if sun { flower::SUN_BONUS } else { 1 };
        let (rate, max) = (tier.rate * more, tier.max * more);
        // Full, it makes nothing.
        let shines = light > 0 && before < max;
        let made = if shines {
            collector::generate(light, rate, &mut parts)
        } else {
            0
        };
        let mut emc = (before + made + given).min(max.max(before));
        let fuels = facts::fuels(host);
        let lock =
            read_target(&entity.nbt).map_or_else(Target::default, |id| facts::target(host, &id));

        let mut held = entity.items[upgrade].clone();
        let mut ready = entity.items[output].clone();
        // Where the next item to upgrade comes from.
        let mut from = None;
        if held.is_none() {
            let is_fuel = |stack: &ItemStack| {
                klein::held(stack).is_some() || fuels.iter().any(|(fuel, _)| *fuel == stack.item())
            };
            from = (0..tier.inputs).find(|&i| entity.items[i].as_ref().is_some_and(is_fuel));
            held = from.and_then(|i| {
                let stack = entity.items[i].as_ref()?;
                Some(match klein::held(stack) {
                    Some(_) => stack.clone(),
                    None => ItemStack::of(stack.item()),
                })
            });
        }
        let mut cost = 0;
        // A star takes all the EMC until it is full, then lets it go to the neighbours.
        let mut charging = false;
        if let Some(star) = &held
            && let Some(inside) = klein::held(star)
        {
            charging = klein::capacity(star.item()).is_some_and(|max| inside < max);
            if let Some((star, added)) = klein::charge(star, emc.min(rate)) {
                emc -= added;
                held = Some(star);
            }
        } else if let Some(item) = held.as_ref().map(ItemStack::item) {
            let next = (lock.item != Some(item))
                .then(|| collector::next_fuel(&fuels, item, max))
                .flatten();
            if let Some((next, step)) = next {
                cost = step;
                if emc >= step {
                    emc -= step;
                    held = Some(ItemStack::of(next));
                }
            } else {
                let moved = match &mut ready {
                    None => {
                        ready = Some(ItemStack::of(item));
                        true
                    }
                    Some(out) => {
                        out.item() == item
                            && out.count() < facts::of(host, item).stacks
                            && out.grow(1).is_ok()
                    }
                };
                if moved {
                    held = None;
                }
            }
        }
        if cost == 0 && !charging {
            flow::give(place, &mut emc, rate, true);
        }
        flow::of(place, |me| {
            me.parts = parts;
            // It takes EMC only while it has a use for it.
            me.holds(emc, if cost > 0 || charging { max } else { 0 });
        });
        let mut data = condenser_data(lock.index, emc);
        data.push(light);
        push_parts(&mut data, cost);
        let moved =
            from.is_some() || held != entity.items[upgrade] || ready != entity.items[output];
        if !moved && emc == before && data == entity.data {
            return if shines { Did::Unseen } else { Did::Nothing };
        }
        let fields = &mut *event.entity;
        if let Some(i) = from {
            let slot = &mut fields.items[i];
            *slot = slot.take().and_then(|stack| stack.shrink(1));
        }
        fields.items[upgrade] = held;
        fields.items[output] = ready;
        fields.nbt.insert("emc".into(), long(emc));
        fields.data = data;
        Did::Changed
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for Collector {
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
        let Some((level, place)) = ticked(&*host, event.entity) else {
            return;
        };
        let pos = place.1;
        let above = [pos[0], pos[1] + 1, pos[2]];
        let sky = level
            .brightness(&*host, LightLayer::Sky, above)
            .unwrap_or(0);
        let darken = level.get_sky_darken(&*host).unwrap_or(0);
        // A sun right over it shines night and day.
        let sun = flower::is_sun(&*host, level, above);
        let light = if sun {
            15
        } else {
            collector::daylight(sky, darken)
        };
        flow::of(place, |me| (me.light, me.sun) = (light, sun));
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let host = &*host;
        let fuels = facts::fuels(host);
        set_ghost(host, event, |id| {
            let item = facts::target(host, id).item;
            fuels.iter().any(|(fuel, _)| Some(*fuel) == item)
        });
    }

    fn screen(&self, _host: &dyn Host, _event: &mut ScreenEvent<'_>) -> Option<Screen> {
        let dx = self.wider();
        let columns = self.0.inputs / 4;
        let mut slots: Vec<Option<[f32; 2]>> = (0..self.0.inputs)
            .map(|i| {
                let (column, row) = (i % columns, i / columns);
                slot(21.0 + column as f32 * 18.0, 12.0 + row as f32 * 18.0)
            })
            .collect();
        slots.push(slot(137.0 + dx, 66.0));
        slots.push(slot(137.0 + dx, 12.0));
        Some(Screen {
            width: 184.0 + dx,
            height: 176.0,
            slots,
            inventory_y: 90.0,
            inventory_x: 12.0 + dx / 2.0,
            own_labels: true,
            own_background: true,
            ..Default::default()
        })
    }

    fn screen_click(
        &self,
        _host: &dyn ClientHost,
        event: &mut ScreenClickEvent<'_>,
    ) -> Option<i32> {
        inside(event.at, moved(LOCK_BOX, self.right())).then_some(0)
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let [left, top] = event.origin;
        let [dx, dy] = self.right();
        let origin @ [ox, oy] = [left + dx, top + dy];
        let draw = &mut *event.draw;
        let size = [184.0 + self.wider(), 176.0];
        draw_picture(draw, self.0.picture, event.origin, size);
        draw_ghost_item(host, draw, origin, LOCK_BOX, event.data);
        let emc = data_emc(event.data);
        draw_bar(draw, origin, COLLECTOR_BAR, emc, self.0.max, self.0.colors);
        draw.text(
            &rules::group_digits(emc),
            [ox + 62.0, oy + 26.0],
            0xFFFF_F0D0,
            false,
        );
        let cost = read_parts(event.data, 6);
        draw_bar(draw, origin, UPGRADE_BAR, emc, cost, self.0.colors);
        // The sun: brighter with the light the collector sees.
        let light = event.data.get(5).copied().unwrap_or(0).clamp(0, 15) as u32;
        let glow = 0x40 + light * 0xBF / 15;
        draw.fill(
            [ox + 137.0, oy + 38.0, 10.0, 10.0],
            0xFF00_0000 | (glow << 16) | (glow << 8) | (glow / 4),
        );
        draw.fill(
            [ox + 139.0, oy + 40.0, 6.0, 6.0],
            0xFF00_0000 | (glow << 16) | ((glow * 7 / 8) << 8) | (glow / 3),
        );
    }
}

/// An Anti-Matter Relay: burns the items put in it into EMC, takes what collectors beside
/// it give, and passes it on to a condenser beside it.
struct Relay(&'static collector::RelayTier);

#[mod_api::horizon_part]
impl BlockPart for Relay {}

impl Relay {
    /// The columns of its storage, and how much wider and higher its screen is than the first's.
    fn bigger(&self) -> (usize, f32, f32) {
        match self.0.inputs {
            ..=6 => (2, 0.0, 0.0),
            7..=12 => (3, 18.0, 18.0),
            _ => (4, 36.0, 36.0),
        }
    }

    /// One tick's work.
    fn work(&self, host: &dyn Host, event: &mut BlockEntityTickEvent<'_>, place: Place) -> Did {
        let tier = self.0;
        let (burning, charging) = (tier.inputs, tier.inputs + 1);
        let entity = &*event.entity;
        let before = read_emc(&entity.nbt);
        let given = flow::of(place, |me| {
            let ticks = me.take_bonus();
            me.take() + collector::bonus(ticks, tier.bonus, &mut me.parts)
        });
        let mut emc = (before + given).min(tier.max);
        let mut burn = entity.items[burning].clone();
        // The stack that burns next, when nothing does.
        let mut from = None;
        if burn.is_none() {
            from = (0..tier.inputs).find(|&i| entity.items[i].is_some());
            burn = from.and_then(|i| entity.items[i].clone());
        }
        if let Some(star) = burn.as_ref().filter(|stack| klein::held(stack).is_some()) {
            // A star is emptied, not burnt.
            if let Some((star, got)) = klein::draw(star, tier.rate.min(tier.max - emc)) {
                emc += got;
                burn = Some(star);
            }
        } else if let Some(more) = burn
            .as_ref()
            .and_then(|stack| emc.checked_add(unit_value(host, stack)?))
            .filter(|more| *more <= tier.max)
        {
            emc = more;
            burn = burn.and_then(|stack| stack.shrink(1));
        }
        flow::give(place, &mut emc, tier.rate, false);
        // A relay of an old save may lack this slot.
        let star = entity.items.get(charging).and_then(Option::as_ref);
        let charged = star.and_then(|star| klein::charge(star, emc.min(tier.rate)));
        emc -= charged.as_ref().map_or(0, |(_, added)| *added);
        flow::of(place, |me| me.relays(emc, tier.max));
        let data = condenser_data(None, emc);
        // What it burns may leave at once: its EMC is the same, but the item is gone.
        let moved = from.is_some() || burn != entity.items[burning] || charged.is_some();
        if !moved && emc == before && data == entity.data {
            return Did::Nothing;
        }
        let fields = &mut *event.entity;
        if let Some(i) = from {
            fields.items[i] = None;
        }
        fields.items[burning] = burn;
        if let Some((star, _)) = charged {
            fields.items[charging] = Some(star);
        }
        fields.nbt.insert("emc".into(), long(emc));
        fields.data = data;
        Did::Changed
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for Relay {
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
        ticked(&*host, event.entity);
    }

    fn screen(&self, _host: &dyn Host, _event: &mut ScreenEvent<'_>) -> Option<Screen> {
        let (columns, dx, dy) = self.bigger();
        let mut slots: Vec<Option<[f32; 2]>> = (0..self.0.inputs)
            .map(|i| {
                let (column, row) = (i % columns, i / columns);
                slot(29.0 + column as f32 * 18.0, 23.0 + row as f32 * 18.0)
            })
            .collect();
        slots.push(slot(83.0 + dx, 41.0 + dy / 2.0));
        slots.push(slot(137.0 + dx, 41.0 + dy / 2.0));
        Some(Screen {
            width: 184.0 + dx,
            height: 176.0 + dy,
            slots,
            inventory_y: 90.0 + dy,
            inventory_x: 12.0 + dx / 2.0,
            own_labels: true,
            own_background: true,
            ..Default::default()
        })
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        let [left, top] = event.origin;
        let (_, dx, dy) = self.bigger();
        let (ox, oy) = (left + 3.0 + dx, top + 5.0 + dy / 2.0);
        let draw = &mut *event.draw;
        draw_picture(draw, self.0.name, event.origin, [184.0 + dx, 176.0 + dy]);
        let emc = data_emc(event.data);
        let title = host.translate(self.0.title).unwrap_or_default();
        draw.text(&title, [left + 12.0, top + 11.0], 0xFFE8_E8F0, false);
        draw_bar(
            draw,
            [ox, top + 5.0],
            RELAY_BAR,
            emc,
            self.0.max,
            self.0.colors,
        );
        draw.text(
            &rules::group_digits(emc),
            [ox + 102.0, oy + 22.0],
            0xFFE8_E8F0,
            false,
        );
    }
}

/// Registers a machine's block entity and storage: the slots hoppers reach, those they fill and
/// those they empty.
fn register_machine(
    registrar: &mut dyn Registrar,
    name: &str,
    reached: Vec<usize>,
    inputs: Vec<usize>,
    outputs: Vec<usize>,
    part: impl BlockEntityPart + 'static,
) {
    let block = registrar.block_key(&format!("{NS}:{name}"));
    let slots = collector::RELAYS
        .iter()
        .find(|tier| tier.name == name)
        .map_or(reached.len(), |tier| tier.inputs + 2);
    registrar.block_container(
        &block,
        ModContainer {
            slots,
            faces: std::array::from_fn(|_| reached.clone()),
            inputs,
            outputs,
            menu: Some(format!("{NS}:{name}")),
        },
    );
    let kind = registrar.block_entity_type(name).blocks(&[name]).build();
    if let Err(error) = registrar.block_entity_part(&kind, part) {
        log_later(
            ConsoleLevel::Warn,
            format!("{name} part refused: {error:?}"),
        );
    }
}

/// The transmutation table block: using it opens the table.
struct TableBlock {
    arcane: bool,
}

#[mod_api::horizon_part]
impl BlockPart for TableBlock {
    fn use_without_item(
        &self,
        host: &mut dyn ServerHost,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        ensure_restored(host, event.click.player, "table opened");
        table::open(host, event.click.player, None, self.arcane);
        Some(InteractionResult::SuccessServer)
    }
}

/// The Transmutation Tablet: the table, opened from the hand.
struct Tablet {
    arcane: bool,
}

#[mod_api::horizon_part]
impl ItemPart for Tablet {
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Consume);
        };
        ensure_restored(host, event.player, "tablet opened");
        table::open(host, event.player, Some(event.hand), self.arcane);
        Some(InteractionResult::SuccessServer)
    }
}

/// The Philosopher's Stone: using it on a block turns the block into another, as the world
/// transmutation files say; sneaking gives the other result.
struct PhilosophersStone;

#[mod_api::horizon_part]
impl ItemPart for PhilosophersStone {
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let rules = WORLD_RULES.read().ok()?.clone()?;
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let settings = stone_settings(event.player);
        let plan = stone_plan(&*host, player, &rules, settings, event.pos, event.face);
        let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
        let mut changed = 0;
        for (pos, state) in plan {
            match level.set_block(host, pos, state, flags) {
                Ok(true) => changed += 1,
                Ok(false) => {}
                Err(error) => {
                    log_later(
                        ConsoleLevel::Warn,
                        format!("transmutation refused: {error:?}"),
                    );
                }
            }
        }
        if changed == 0 {
            return None;
        }
        let [x, y, z] = event.pos;
        let at = [x as f64 + 0.5, y as f64 + 0.5, z as f64 + 0.5];
        let _ = level.play_sound(
            host,
            "minecraft:block.amethyst_block.chime",
            at,
            SoundSource::Players,
            1.0,
            1.0,
        );
        Some(InteractionResult::SuccessServer)
    }
}

// ---------------------------------------------------------------------------------------------
// The matter tools: their charge, the pickaxe's modes and their right-click powers.
// ---------------------------------------------------------------------------------------------

const CHARGE_DATA: &str = "transmuta_charge";
const MODE_DATA: &str = "transmuta_pick_mode";

/// The tools whose charge adds to their attack damage, by item key.
static CHARGE_HITTERS: OnceLock<Vec<ItemKey>> = OnceLock::new();

fn custom_int(stack: &ItemStack, key: &str) -> i32 {
    let data = stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:custom_data".into()).cloned());
    match data {
        Some(Tag::Compound(data)) => match data.get(&key.into()) {
            Some(Tag::Int(n)) => *n,
            _ => 0,
        },
        _ => 0,
    }
}

fn tool_charge(stack: &ItemStack) -> u8 {
    u8::try_from(custom_int(stack, CHARGE_DATA).clamp(0, i32::from(tools::MAX_CHARGE))).unwrap_or(0)
}

/// The tool's mode, by its place in the list of the tool's own modes.
fn tool_mode(stack: &ItemStack) -> i32 {
    custom_int(stack, MODE_DATA)
}

fn matter_tool(host: &dyn Host, stack: &ItemStack) -> Option<tools::Tool> {
    tools::Tool::from_id(&stack.item().id(host).to_string())
}

fn float(value: f32) -> Tag {
    Tag::Float(value.to_bits())
}

/// The `minecraft:tool` component of a tool at a charge.
fn tool_component(kind: tools::Tool, charge: u8) -> Compound {
    let rules = tools::rules(kind, charge)
        .into_iter()
        .map(|rule| {
            let mut entry = Compound::new();
            entry.insert("blocks".into(), Tag::String(rule.blocks.into()));
            if let Some(speed) = rule.speed {
                entry.insert("speed".into(), float(speed));
            }
            if let Some(drops) = rule.correct_for_drops {
                entry.insert("correct_for_drops".into(), Tag::Byte(i8::from(drops)));
            }
            Tag::Compound(entry)
        })
        .collect();
    let mut tool = Compound::new();
    tool.insert("rules".into(), Tag::List(rules));
    tool.insert("default_mining_speed".into(), float(kind.default_speed()));
    tool.insert("damage_per_block".into(), Tag::Int(0));
    tool
}

/// The tool with a new charge and mode, its speeds following the charge.
fn with_tool_data(
    stack: &ItemStack,
    kind: tools::Tool,
    charge: u8,
    mode: i32,
) -> Option<ItemStack> {
    let mut data = match stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:custom_data".into()).cloned())
    {
        Some(Tag::Compound(data)) => data,
        _ => Compound::new(),
    };
    data.insert(CHARGE_DATA.into(), Tag::Int(i32::from(charge)));
    data.insert(MODE_DATA.into(), Tag::Int(mode));
    let mut patch = Compound::new();
    patch.insert("minecraft:custom_data".into(), Tag::Compound(data));
    patch.insert(
        "minecraft:tool".into(),
        Tag::Compound(tool_component(kind, charge)),
    );
    let mut out = stack.clone();
    out.apply_components(&patch).ok()?;
    Some(out)
}

/// On the server: the charge or mode key for a matter tool in either hand, as ProjectE's
/// `KeyPressPKT` tries the main hand, then the other. Whether a tool took it.
fn tool_key(host: &mut dyn ServerHost, player: PlayerRef, key: u8) -> bool {
    let Some(living) = host.living(player.entity()) else {
        return false;
    };
    let sneaking = player.entity().is_shift_key_down(&*host).unwrap_or(false);
    for hand in Hand::BOTH {
        let Some(stack) = living.hand_item(&*host, hand) else {
            continue;
        };
        let Some(kind) = matter_tool(&*host, &stack) else {
            continue;
        };
        let (charge, mode) = (tool_charge(&stack), tool_mode(&stack));
        let (new_charge, new_mode) = if key == KEY_CHARGE {
            match tools::next_charge(charge, kind.max_charge(), sneaking) {
                Some(next) => (next, mode),
                None => continue,
            }
        } else if let Some(next) = kind.next_mode(mode) {
            (charge, next)
        } else {
            continue;
        };
        let Some(new) = with_tool_data(&stack, kind, new_charge, new_mode) else {
            continue;
        };
        if !matches!(living.set_hand_item(host, hand, Some(new)), Ok(true)) {
            continue;
        }
        if key == KEY_CHARGE {
            charge_sound(host, player, charge, kind.max_charge(), sneaking);
        } else if let Some(name) = kind.mode_key(new_mode) {
            let line = Text::translate(
                format!("mode.{NS}.switch"),
                vec![Text::translate(name, vec![])],
            );
            let _ = player.action_bar(host, line);
        }
        return true;
    }
    false
}

/// The sound of the charge key, higher with the charge it had.
fn charge_sound(host: &mut dyn ServerHost, player: PlayerRef, charge: u8, max: u8, down: bool) {
    let pitch = 0.5 + 0.5 / f32::from(max) * f32::from(charge);
    let sound = if down {
        "minecraft:block.beacon.deactivate"
    } else {
        "minecraft:block.beacon.power_select"
    };
    rings::sound_at(host, player, sound, 1.0, pitch);
}

fn block_id(host: &dyn Host, state: BlockState) -> Option<String> {
    let text = host.block_state_string(state)?;
    Some(text.split('[').next().unwrap_or(&text).to_string())
}

fn in_tag(host: &dyn Host, state: BlockState, tag: &str) -> bool {
    host.block_in_tag(state.block(), tag.trim_start_matches('#')) == Some(true)
}

fn is_air(host: &dyn Host, state: BlockState) -> bool {
    block_id(host, state).is_some_and(|id| {
        matches!(
            id.as_str(),
            "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
        )
    })
}

/// Whether the tool mines `state` and gets its drops (`isCorrectToolForDrops`).
fn correct_for(host: &dyn Host, kind: tools::Tool, state: BlockState) -> bool {
    tools::rules(kind, 0)
        .into_iter()
        .find_map(|rule| {
            let hit = match rule.blocks.strip_prefix('#') {
                Some(tag) => in_tag(host, state, tag),
                None => block_id(host, state).as_deref() == Some(rule.blocks),
            };
            hit.then_some(rule.correct_for_drops).flatten()
        })
        .unwrap_or(false)
}

/// Takes a block away as ProjectE's powers do (`Block.getDrops`, then `Level.removeBlock`): its
/// drops go to `drops`, and the player gets no hunger, no experience and no wear from it.
fn take_block(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    tool: &ItemStack,
    at: [i32; 3],
    drops: &mut Vec<ItemStack>,
) -> bool {
    if player.may_build(&*host) != Some(true) || player.may_interact(&*host, at) != Some(true) {
        return false;
    }
    let Ok(Some(found)) = level.block_drops(host, at, Some(tool), Some(player.entity())) else {
        return false;
    };
    if !level.remove_block(host, at, false) {
        return false;
    }
    let found = found
        .into_iter()
        .map(|drop| (drop, at.map(|v| f64::from(v) + 0.5)));
    for (drop, _) in collection::collect(player.uuid(), tool, found) {
        add_drop(&*host, drops, drop);
    }
    true
}

/// Adds a drop to the pile, filling the stacks it has first (`WorldHelper.createLootDrop`).
fn add_drop(host: &dyn Host, pile: &mut Vec<ItemStack>, mut drop: ItemStack) {
    let max = host.max_stack_size(drop.item()).unwrap_or(1);
    for stack in pile.iter_mut().rev() {
        if !stack.same_item(&drop) || !stack.same_components(&drop) {
            continue;
        }
        let moved = max.saturating_sub(stack.count()).min(drop.count());
        if moved == 0 {
            continue;
        }
        if stack.grow(moved).is_ok() {
            match drop.shrink(moved) {
                Some(rest) => drop = rest,
                None => return,
            }
        }
        break;
    }
    pile.push(drop);
}

/// Sets the pile down in one place.
fn drop_pile(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3], pile: Vec<ItemStack>) {
    let [x, y, z] = at;
    for stack in pile {
        let _ = level.spawn_item(host, x, y, z, stack, 0);
    }
}

/// What a tool power breaks.
#[derive(Clone, Copy)]
enum Want {
    /// What the tool mines (`ToolHelper.digAOE`).
    Dig(tools::Tool),
    /// The blocks of a tag (`ToolHelper.clearTagAOE`).
    Tag(&'static str),
    /// One block, as a vein of ore (`ToolHelper.tryVeinMine`).
    Block(BlockKey),
}

impl Want {
    fn fits(self, host: &dyn Host, state: BlockState) -> bool {
        match self {
            Want::Dig(kind) => !is_air(host, state) && correct_for(host, kind, state),
            Want::Tag(tag) => in_tag(host, state, tag),
            Want::Block(block) => state.block() == block,
        }
    }
}

/// A tool power at work. A big one takes a few ticks, so it never holds the game up; its drops
/// come down together at the end.
struct Job {
    player: PlayerRef,
    level: LevelRef,
    tool: ItemStack,
    want: Want,
    todo: std::collections::VecDeque<[i32; 3]>,
    /// For a vein: the blocks already looked at, and how many broke.
    vein: Option<(std::collections::HashSet<[i32; 3]>, usize)>,
    drops: Vec<ItemStack>,
    broken: usize,
    /// Where the drops come down.
    pile: [f64; 3],
}

static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());
/// The most blocks the powers look at, and take, in one tick.
const CHECKS_PER_TICK: usize = 8192;
const BREAKS_PER_TICK: usize = 256;

/// The tool in use, and where its drops come down.
struct Work<'a> {
    player: PlayerRef,
    level: LevelRef,
    tool: &'a ItemStack,
    pile: [f64; 3],
}

fn start_job(work: &Work<'_>, want: Want, area: tools::Area, vein: bool) {
    let todo: std::collections::VecDeque<[i32; 3]> = tools::positions(area).collect();
    let vein = vein.then(|| (todo.iter().copied().collect(), 0));
    if let Ok(mut jobs) = JOBS.lock() {
        jobs.push(Job {
            player: work.player,
            level: work.level,
            tool: work.tool.clone(),
            want,
            todo,
            vein,
            drops: Vec::new(),
            broken: 0,
            pile: work.pile,
        });
    }
}

/// Each server tick: moves the tool powers on.
fn run_jobs(host: &mut dyn ServerHost) {
    let Ok(mut jobs) = JOBS.lock().map(|mut jobs| std::mem::take(&mut *jobs)) else {
        return;
    };
    let (mut checks, mut breaks) = (0, 0);
    for job in &mut jobs {
        while checks < CHECKS_PER_TICK && breaks < BREAKS_PER_TICK {
            let Some(at) = job.todo.pop_front() else {
                break;
            };
            checks += 1;
            let fits = job
                .level
                .block_state(&*host, at)
                .is_some_and(|state| job.want.fits(&*host, state));
            if !fits || !take_block(host, job.player, job.level, &job.tool, at, &mut job.drops) {
                continue;
            }
            breaks += 1;
            job.broken += 1;
            if let Some((seen, count)) = &mut job.vein {
                *count += 1;
                if *count >= tools::MAX_VEIN {
                    job.todo.clear();
                    break;
                }
                for next in tools::around(at) {
                    if seen.insert(next) {
                        job.todo.push_back(next);
                    }
                }
            }
        }
    }
    let (done, mut jobs): (Vec<Job>, Vec<Job>) =
        jobs.into_iter().partition(|job| job.todo.is_empty());
    for job in done {
        if job.broken > 0 {
            let sound = "minecraft:entity.generic.explode";
            let _ = job
                .level
                .play_sound(host, sound, job.pile, SoundSource::Players, 0.4, 1.4);
        }
        drop_pile(host, job.level, job.pile, job.drops);
    }
    if let Ok(mut slot) = JOBS.lock() {
        jobs.append(&mut slot);
        *slot = jobs;
    }
}

/// Turns blocks into others where the tool's rule allows it, as `ToolHelper.useAOE` does:
/// the clicked block, then those around it that would become the same.
fn change_area(
    host: &mut dyn ServerHost,
    level: LevelRef,
    blocks: Vec<[i32; 3]>,
    result: &str,
) -> usize {
    let Some(state) = host.block_state_id(result) else {
        return 0;
    };
    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
    blocks
        .into_iter()
        .filter(|&at| matches!(level.set_block(host, at, state, flags), Ok(true)))
        .count()
}

fn above_free(host: &dyn Host, level: LevelRef, at: [i32; 3]) -> bool {
    level
        .block_state(host, [at[0], at[1] + 1, at[2]])
        .is_some_and(|state| is_air(host, state))
}

fn play_at(host: &mut dyn ServerHost, level: LevelRef, at: [i32; 3], sound: &str) {
    let [x, y, z] = at;
    let at = [f64::from(x) + 0.5, f64::from(y) + 0.5, f64::from(z) + 0.5];
    let _ = level.play_sound(host, sound, at, SoundSource::Blocks, 1.0, 1.0);
}

/// A player who breaks the table or the chest gets it back, as its loot table says. Horizon
/// rolled no drop for the chest on the barrel template (0.4.3), so the mod adds the block's
/// item when the drops lack it, and logs what it found.
fn own_drops(level: &dyn LevelHost, event: &mut BlockDropsEvent<'_>) {
    if event.cancelled {
        return;
    }
    if event.breaker.is_none() {
        storage::drops(level, event);
        return;
    }
    let Some(block) = level.state_block(event.state) else {
        return;
    };
    let Some((id, item)) = BLOCK_ITEMS
        .get()
        .and_then(|items| items.iter().find(|(id, _)| id == block))
    else {
        return;
    };
    let has = event.drops.iter().any(|drop| drop.stack.item() == *item);
    log_later(
        ConsoleLevel::Info,
        format!(
            "{id} broken: {} drops, own item {}",
            event.drops.len(),
            if has { "present" } else { "missing, added" }
        ),
    );
    if !has {
        let pos = event.pos;
        let at = [
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        ];
        event
            .drops
            .push(ItemDrop::new(ItemStack::of(*item), at, [0.0, 0.2, 0.0], 10));
    }
    storage::drops(level, event);
}

/// The damage types of the game's `minecraft:is_fire` tag.
const FIRE_DAMAGE: [&str; 7] = [
    "minecraft:in_fire",
    "minecraft:campfire",
    "minecraft:on_fire",
    "minecraft:lava",
    "minecraft:hot_floor",
    "minecraft:unattributed_fireball",
    "minecraft:fireball",
];

/// The matter armour each entity wears, as `armor::Piece` bits. A hit cannot read what
/// its victim wears, so this is kept as it changes.
static WORN: Mutex<BTreeMap<u32, u16>> = Mutex::new(BTreeMap::new());

fn armor_piece(host: &dyn Host, stack: &ItemStack) -> Option<armor::Piece> {
    armor::Piece::from_id(&stack.item().id(host).to_string())
}

fn set_worn(entity: u32, worn: u16) {
    if let Ok(mut map) = WORN.lock() {
        if worn == 0 {
            map.remove(&entity);
        } else {
            map.insert(entity, worn);
        }
    }
}

/// Reads what the players wear; mobs are heard by `living_equipment_change`.
fn track_player_armor(host: &dyn ServerHost) {
    for player in host.players().server_players() {
        let entity = player.entity();
        let Some(living) = host.living(entity) else {
            continue;
        };
        let worn = [
            EquipmentSlot::Feet,
            EquipmentSlot::Legs,
            EquipmentSlot::Chest,
            EquipmentSlot::Head,
        ]
        .into_iter()
        .filter_map(|slot| armor_piece(host, &living.equipment(host, slot)?))
        .fold(0, |worn, piece| worn | piece.bit());
        set_worn(entity.id(), worn);
    }
}

/// ProjectE's damage type for blows that go through armour.
const PIERCING: &str = "transmuta:player_attack";

/// Writes in the log whether the game took ProjectE's damage type and its armour tag.
fn log_damage_type(host: &dyn ServerHost) {
    let pierces = Identifier::parse("minecraft:bypasses_armor")
        .ok()
        .and_then(|id| host.tags().key(&id))
        .and_then(|tag| host.tags().damage_type_in_tag(PIERCING, tag));
    let (level, line) = match pierces {
        Some(true) => (ConsoleLevel::Info, "goes through armour"),
        Some(false) => (ConsoleLevel::Warn, "does not go through armour"),
        None => (ConsoleLevel::Warn, "is unknown to the game"),
    };
    log_later(level, format!("damage type {PIERCING} {line}"));
}

fn entity_id(host: &dyn Host, entity: EntityRef) -> Option<String> {
    Some(entity.kind(host)?.id(host).to_string())
}

/// The extra function key with a matter sword or katar: once its attack is ready, hits every
/// monster around, or every living thing in the Slay All mode, further with the charge
/// (`PESword.doExtraFunction`, `PEKatar.doExtraFunction`, `attackAOE`).
fn sword_area_attack(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    let by = player.entity();
    let Some(living) = host.living(by) else {
        return false;
    };
    let sword = Hand::BOTH.into_iter().find_map(|hand| {
        let stack = living.hand_item(&*host, hand)?;
        let tool = matter_tool(&*host, &stack)?;
        tool.strikes_around().then_some((hand, stack, tool))
    });
    let Some((hand, stack, tool)) = sword else {
        return false;
    };
    if player
        .attack_strength_scale(&*host, 0.0)
        .is_none_or(|scale| scale < 1.0)
    {
        return true;
    }
    let (Some(level), Some(body), Some(damage)) = (
        player.level(&*host),
        by.bounding_box(&*host),
        living.attribute_value(&*host, "minecraft:attack_damage"),
    ) else {
        return true;
    };
    let [min, max] = tools::inflate(body, [2.5 * f64::from(tool_charge(&stack)); 3]);
    let all = tool.slays_all(tool_mode(&stack));
    let damage = if tool.kind == tools::Kind::Katar {
        settings::death_aura(&*host)
    } else {
        damage as f32
    };
    let monsters: Vec<EntityRef> = level
        .entities_in(&*host, min, max)
        .unwrap_or_default()
        .into_iter()
        .filter(|&entity| {
            entity != by
                && (entity_id(&*host, entity).is_some_and(|id| host.entity_type_is_enemy(&id))
                    || (all
                        && host.living(entity).is_some()
                        && entity.spectator(&*host) != Some(true)))
        })
        .collect();
    let any = !monsters.is_empty();
    for monster in monsters {
        let _ = monster.hurt(host, PIERCING, damage, Some(by), Some(by));
    }
    if any {
        if let Some(at) = by.position(&*host) {
            let sound = "minecraft:block.beacon.power_select";
            let _ = level.play_sound(host, sound, at, SoundSource::Players, 1.0, 1.0);
        }
        living.swing(host, hand, true);
    }
    player.set_attack_strength_ticker(host, 0);
    true
}

/// Shears the mobs around the player, each giving its drops twice, and now and then a young
/// one of its kind appears.
fn shear_around(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    charge: u8,
) -> Option<InteractionResult> {
    let level = player.level(&*host)?;
    let body = player.entity().bounding_box(&*host)?;
    let [min, max] = tools::inflate(body, tools::shear_reach(charge));
    let mobs: Vec<(EntityRef, String)> = level
        .entities_in(&*host, min, max)?
        .into_iter()
        .filter_map(|entity| Some((entity, entity_id(&*host, entity)?)))
        .filter(|(_, id)| tools::SHEARABLE.contains(&id.as_str()))
        .collect();
    if mobs.is_empty() {
        return None;
    }
    let before: std::collections::HashSet<EntityRef> = level
        .item_entities(&*host)?
        .into_iter()
        .map(|(entity, _)| entity)
        .collect();
    let mut sheared = 0;
    for (entity, id) in mobs {
        let at = entity.position(&*host);
        if host.mob(entity).is_some_and(|mob| mob.shear(host)) {
            sheared += 1;
        }
        let lucky = level.with_random(host, |random| random.next_float() < 0.01) == Some(true);
        if lucky
            && let Some(at) = at
            && let Some(young) = level.spawn_mob(host, &id, at, SpawnReason::Event)
            && let Some(mob) = host.mob(young)
        {
            mob.set_baby(host, true);
        }
    }
    let drops: Vec<(EntityRef, ItemStack)> = level
        .item_entities(&*host)
        .unwrap_or_default()
        .into_iter()
        .filter(|(entity, _)| !before.contains(entity))
        .collect();
    for (entity, stack) in drops {
        if let Some([x, y, z]) = entity.position(&*host) {
            let _ = level.spawn_item(host, x, y, z, stack, 10);
        }
    }
    (sheared > 0).then_some(InteractionResult::SuccessServer)
}

/// A matter tool.
struct MatterTool(tools::Tool);

#[mod_api::horizon_part]
impl ItemPart for MatterTool {
    /// The katar sweeps as a sword does, though it is not one.
    fn can_perform_action(&self, _host: &dyn Host, event: &mut CanPerformActionEvent<'_>) {
        if self.0.kind == tools::Kind::Katar && event.ability == "sword_sweep" {
            event.can_perform = true;
        }
    }

    fn item_bar(&self, _host: &dyn ClientHost, event: &mut ItemBarEvent<'_>) {
        *event.bar = Some(tools::bar(tool_charge(event.stack), self.0.max_charge()));
    }

    /// A sword, hammer, katar or morning star's extra blow, through armour once charged
    /// (`ToolHelper.attackWithCharge`). The game's damage cooldown still applies to it.
    fn hurt_enemy(&self, host: &mut dyn ServerHost, event: &mut HurtEnemyEvent<'_>) {
        if !self.0.charge_hits() {
            return;
        }
        let Some(by) = host.acting_player().map(|player| player.entity()) else {
            return;
        };
        let Some(target) = host.entity(event.entity) else {
            return;
        };
        let charge = tool_charge(event.stack);
        let kind = if charge > 0 {
            PIERCING
        } else {
            "minecraft:player_attack"
        };
        let _ = target.hurt(host, kind, 1.0 + f32::from(charge), Some(by), Some(by));
    }

    /// The shears and the katar shear every mob around (`ToolHelper.shearEntityAOE`).
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        if !matches!(self.0.kind, tools::Kind::Shears | tools::Kind::Katar) {
            return None;
        }
        let player = host.player(event.player)?;
        shear_around(host, player, tool_charge(event.stack))
    }

    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let state = level.block_state(&*host, event.pos)?;
        let id = block_id(&*host, state)?;
        let charge = i32::from(tool_charge(event.stack));
        let (pos, face) = (event.pos, event.face);
        let deep = tools::broad_deep_box(pos, face, charge, 2 * charge);
        let click = Click {
            level,
            state,
            id,
            pos,
            face,
            charge,
        };
        let work = Work {
            player,
            level,
            tool: event.stack,
            pile: pos.map(f64::from),
        };
        let still = settings::on(&*host, settings::NO_RADIUS);
        let dig = |area| {
            if still {
                return None;
            }
            start_job(&work, Want::Dig(self.0), area, false);
            Some(InteractionResult::SuccessServer)
        };
        let vein = |want| {
            if still {
                return None;
            }
            start_job(&work, want, deep, true);
            Some(InteractionResult::SuccessServer)
        };
        let ore = in_tag(&*host, state, "c:ores") && correct_for(&*host, self.0, state);
        match self.0.kind {
            tools::Kind::Pick if ore => vein(Want::Block(state.block())),
            tools::Kind::Hammer if charge > 0 => dig(deep),
            tools::Kind::Shovel | tools::Kind::MorningStar => {
                if let Some(done) = make_path(host, &click) {
                    return Some(done);
                }
                if click.id.ends_with("campfire") {
                    return None;
                }
                if in_tag(&*host, state, SHOVEL_VEIN) {
                    return vein(Want::Tag(SHOVEL_VEIN));
                }
                let star = self.0.kind == tools::Kind::MorningStar;
                if star && ore {
                    return vein(Want::Block(state.block()));
                }
                // The morning star goes deep, but in soft ground.
                let soft = click.id == "minecraft:grass_block"
                    || in_tag(&*host, state, "minecraft:sand")
                    || in_tag(&*host, state, "minecraft:dirt");
                if charge == 0 {
                    None
                } else if star && !soft {
                    dig(deep)
                } else {
                    dig(tools::flat_box(pos, charge))
                }
            }
            tools::Kind::Hoe => till(host, &click),
            tools::Kind::Axe | tools::Kind::Katar => {
                let katar = self.0.kind == tools::Kind::Katar;
                if let Some(done) = strip_or_scrape(host, &click) {
                    return Some(done);
                }
                if katar && let Some(done) = till(host, &click) {
                    return Some(done);
                }
                if charge > 0 && in_tag(&*host, state, "minecraft:logs") {
                    return clear_around(&*host, &work, charge, "minecraft:logs");
                }
                if katar && charge > 0 && in_tag(&*host, state, "minecraft:leaves") {
                    return clear_around(&*host, &work, charge, "minecraft:leaves");
                }
                None
            }
            tools::Kind::Shears => {
                if charge > 0 && in_tag(&*host, state, "minecraft:leaves") {
                    clear_around(&*host, &work, charge, "minecraft:leaves");
                }
                None
            }
            _ => None,
        }
    }
}

const SHOVEL_VEIN: &str = "transmuta:vein/shovel";

/// A tool used on a block.
struct Click {
    level: LevelRef,
    state: BlockState,
    id: String,
    pos: [i32; 3],
    face: [i32; 3],
    charge: i32,
}

fn success(changed: usize) -> Option<InteractionResult> {
    (changed > 0).then_some(InteractionResult::SuccessServer)
}

/// Changes the ground around the clicked block to what `made` gives for it, where the block
/// above is free.
fn change_ground(
    host: &mut dyn ServerHost,
    click: &Click,
    made: fn(&str) -> Option<&'static str>,
    sound: &str,
) -> Option<InteractionResult> {
    let level = click.level;
    let result = made(&click.id)?;
    let blocks = tools::positions(tools::flat_box(click.pos, click.charge))
        .filter(|&at| {
            level
                .block_state(&*host, at)
                .and_then(|s| block_id(&*host, s))
                .is_some_and(|b| made(&b) == Some(result))
                && above_free(&*host, level, at)
        })
        .collect();
    let n = change_area(host, level, blocks, result);
    if n > 0 {
        play_at(host, level, click.pos, sound);
    }
    success(n)
}

fn till(host: &mut dyn ServerHost, click: &Click) -> Option<InteractionResult> {
    change_ground(host, click, tools::tilled, "minecraft:item.hoe.till")
}

fn make_path(host: &mut dyn ServerHost, click: &Click) -> Option<InteractionResult> {
    if click.face == [0, -1, 0] || !above_free(&*host, click.level, click.pos) {
        return None;
    }
    change_ground(
        host,
        click,
        tools::flattened,
        "minecraft:item.shovel.flatten",
    )
}

/// Strips the same logs around, or scrapes or unwaxes the same copper.
fn strip_or_scrape(host: &mut dyn ServerHost, click: &Click) -> Option<InteractionResult> {
    let level = click.level;
    // The particles are LevelEvent's wax-off and scrape.
    let (made, sound, particles) = if let Some(stripped) = tools::stripped(&click.id) {
        (stripped, "minecraft:item.axe.strip", None)
    } else {
        let (bare, wax) = tools::scraped(&click.id)?;
        if wax {
            (bare, "minecraft:item.axe.wax_off", Some(3004))
        } else {
            (bare, "minecraft:item.axe.scrape", Some(3005))
        }
    };
    let text = host.block_state_string(click.state)?;
    let result = format!("{made}{}", text.strip_prefix(&click.id).unwrap_or(""));
    host.block_state_id(&result)?;
    let area = tools::broad_deep_box(click.pos, click.face, click.charge, 0);
    let blocks: Vec<[i32; 3]> = tools::positions(area)
        .filter(|&at| {
            level
                .block_state(&*host, at)
                .and_then(|s| host.block_state_string(s))
                .is_some_and(|t| t == text)
        })
        .collect();
    let n = change_area(host, level, blocks.clone(), &result);
    if let Some(particles) = particles {
        for at in blocks {
            level.level_event(host, particles, at, 0);
        }
    }
    play_at(host, level, click.pos, sound);
    success(n)
}

/// `ToolHelper.clearTagAOE`: breaks the blocks of a tag around the player.
fn clear_around(
    host: &dyn Host,
    work: &Work<'_>,
    charge: i32,
    tag: &'static str,
) -> Option<InteractionResult> {
    if settings::on(host, settings::NO_RADIUS) {
        return None;
    }
    let pile = work.player.entity().position(host)?;
    let area = tools::clear_box(pile, u8::try_from(charge).unwrap_or(0));
    start_job(&Work { pile, ..*work }, Want::Tag(tag), area, false);
    Some(InteractionResult::SuccessServer)
}

// ---------------------------------------------------------------------------------------------
// The hooks.
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct Mod;

#[mod_api::horizon_mod]
impl Hooks for Mod {
    fn explosion_detonate(
        &self,
        host: &mut dyn ServerHost,
        event: &mut ExplosionDetonateEvent<'_>,
    ) {
        nova::detonate(host, event);
    }

    fn register(&self, registrar: &mut dyn Registrar, _cx: &RegistrationContext) {
        for (arcane, kind) in [(false, ""), (true, "arcane_")] {
            let table = registrar.block_key(&format!("{NS}:{kind}transmutation_table"));
            registrar.block_part(table, TableBlock { arcane });
            let tablet = registrar.item_key(&format!("{NS}:{kind}transmutation_tablet"));
            registrar.item_part(tablet, Tablet { arcane });
        }
        let stone = registrar.item_key(&format!("{NS}:philosophers_stone"));
        registrar.item_part(stone, PhilosophersStone);
        bags::register(registrar);
        rings::register(registrar);
        let mut hitters = Vec::new();
        for tool in tools::Tool::all() {
            let key = registrar.item_key(&format!("{NS}:{}", tool.name()));
            if tool.charge_hits() {
                hitters.push(key);
            }
            registrar.item_part(key, MatterTool(tool));
        }
        let _ = CHARGE_HITTERS.set(hitters);
        klein::register(registrar);
        furnace::register(registrar);
        nova::register(registrar);
        pedestal::register(registrar);
        torch::register(registrar);
        gem_armor::register(registrar);
        settings::register(registrar);
        randomizer::register(registrar);
        covalence::register(registrar);
        for kind in &CONDENSERS {
            let storage: Vec<usize> = (0..kind.all_slots()).collect();
            let (inputs, outputs) = if kind.split {
                let (inputs, outputs) = storage.split_at(kind.slots);
                (inputs.to_vec(), outputs.to_vec())
            } else {
                (storage.clone(), storage.clone())
            };
            registrar.menu_part(&format!("{NS}:{}", kind.name), CondenserMenu(kind));
            register_machine(
                registrar,
                kind.name,
                storage,
                inputs,
                outputs,
                Condenser(kind),
            );
        }
        table::register(registrar);
        for tier in collector::COLLECTORS.iter().chain(&collector::EXPANDED) {
            let slots: Vec<usize> = (0..tier.inputs + 2).collect();
            // Hoppers fill the storage and only take the upgraded fuel.
            let (inputs, output) = (slots[..tier.inputs].to_vec(), vec![tier.inputs + 1]);
            let part = Collector(tier);
            register_machine(registrar, tier.name, slots, inputs, output, part);
        }
        for tier in &collector::RELAYS {
            // Hoppers leave the star being charged alone, and take nothing out.
            let slots: Vec<usize> = (0..=tier.inputs).collect();
            let part = Relay(tier);
            register_machine(registrar, tier.name, slots.clone(), slots, Vec::new(), part);
        }
        expansion::register(registrar);
        endless::register(registrar);
        sharing::register(registrar);
        upgrader::register(registrar);
        vault::register(registrar);
        books::register(registrar);
        flower::register(registrar);
        link::register(registrar);
        storage::register(registrar);
        pipe::register(registrar);
        refinery::register(registrar);
        interface::register(registrar);
        grid::register(registrar);
        let chest = registrar.block_key(&format!("{NS}:alchemical_chest"));
        let _ = BLOCK_ITEMS.set(
            [
                "transmutation_table",
                "alchemical_chest",
                "condenser_mk1",
                "condenser_mk2",
                "collector_mk1",
                "collector_mk2",
                "collector_mk3",
                "relay_mk1",
                "relay_mk2",
                "relay_mk3",
                furnace::NAMES[0],
                furnace::NAMES[1],
                "nova_catalyst",
                "nova_cataclysm",
                pedestal::NAME,
                torch::NAME,
                torch::WALL,
            ]
            .into_iter()
            .chain(expansion::blocks())
            .map(|name| {
                let id = format!("{NS}:{name}");
                // A torch on a wall gives the only torch there is.
                let item = if name == torch::WALL {
                    torch::NAME
                } else {
                    name
                };
                let key = registrar.item_key(&format!("{NS}:{item}"));
                (id, key)
            })
            .collect(),
        );
        // The chest's slots live on its block entity: without one it has nowhere to keep them.
        let chest_kind = registrar
            .block_entity_type("alchemical_chest")
            .blocks(&["alchemical_chest"])
            .build();
        if let Err(error) = registrar.block_entity_part(&chest_kind, AlchemicalChest) {
            log_later(ConsoleLevel::Warn, format!("chest part refused: {error:?}"));
        }
        let all: Vec<usize> = (0..CHEST_SLOTS).collect();
        registrar.block_container(
            &chest,
            ModContainer {
                slots: CHEST_SLOTS,
                faces: std::array::from_fn(|_| all.clone()),
                inputs: all.clone(),
                outputs: all,
                menu: Some(format!("{NS}:alchemical_chest")),
            },
        );

        let mut payloads = registrar.payload_handlers();
        let mut view = payloads.registrar("1");
        let token = view.play_to_client_typed::<EmcValues>(
            PayloadId(format!("{NS}:emc_values")),
            |message, _| receive_values(message),
        );
        let _ = SEND_VALUES.set(token);
        lock::register(&mut view);
        books::register_messages(&mut view);
        let key = view
            .play_to_server_typed::<StoneKey>(PayloadId(format!("{NS}:stone_key")), receive_key);
        let _ = SEND_KEY.set(key);
        let rules = view.play_to_client_typed::<WorldRules>(
            PayloadId(format!("{NS}:world_rules")),
            |message, _| receive_rules(message),
        );
        let _ = SEND_RULES.set(rules);
        let stone = view.play_to_client_typed::<StoneState>(
            PayloadId(format!("{NS}:stone_state")),
            |message, _| receive_stone(message),
        );
        let _ = SEND_STONE.set(stone);
        trail::set_token(view.play_to_client_typed::<trail::Launch>(
            PayloadId(format!("{NS}:launch")),
            |message, _| trail::receive(message),
        ));
        nova::set_token(
            view.play_to_client_typed::<nova::Fuse>(
                PayloadId(format!("{NS}:fuse")),
                |message, _| nova::receive(message),
            ),
        );

        for (which, id, label, key) in STONE_KEYS {
            // The bit of Shift.
            let shift = u32::from(which == KEY_HELMET);
            registrar.register_key_mapping(
                KeyRegistration::new(id, key)
                    .modifiers(ClientModifiers::new(shift))
                    .label(label)
                    .context(KeyConflictContext::InGame),
            );
        }
    }

    fn register_configs(&self, _host: HostSide<'_>, event: &mut RegisterConfigsEvent<'_>) {
        event.configs.push(commands::config());
    }

    fn config_loading(&self, _host: HostSide<'_>, event: &mut ConfigLoadingEvent<'_>) {
        commands::read(event.config);
    }

    fn config_reloading(&self, _host: HostSide<'_>, event: &mut ConfigReloadingEvent<'_>) {
        commands::read(event.config);
    }

    fn register_commands(&self, _host: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        commands::register(event.commands);
    }

    fn run_mod_command(
        &self,
        host: &mut dyn ServerHost,
        event: &mut RunModCommandEvent<'_>,
    ) -> Flow {
        commands::run(host, event.command)
    }

    fn add_server_reload_listeners(
        &self,
        _host: &dyn Host,
        event: &mut AddServerReloadListenersEvent<'_>,
    ) {
        let Ok(id) = Identifier::parse(&format!("{NS}:custom_conversions")) else {
            return;
        };
        let added = FileToIdConverter::json("custom_conversions")
            .map_err(|e| format!("{e:?}"))
            .and_then(|converter| {
                event
                    .listeners
                    .add_listener(id, converter, Arc::new(ConversionsListener))
                    .map_err(|e| format!("{e:?}"))
            });
        if let Err(error) = added {
            log_later(
                ConsoleLevel::Error,
                format!("the conversion files will not load: {error}"),
            );
        }
        let Ok(id) = Identifier::parse(&format!("{NS}:world_transmutations")) else {
            return;
        };
        let added = FileToIdConverter::json("world_transmutations")
            .map_err(|e| format!("{e:?}"))
            .and_then(|converter| {
                event
                    .listeners
                    .add_listener(id, converter, Arc::new(WorldTransmutationsListener))
                    .map_err(|e| format!("{e:?}"))
            });
        if let Err(error) = added {
            log_later(
                ConsoleLevel::Error,
                format!("the world transmutation files will not load: {error}"),
            );
        }
    }

    /// The dark matter pickaxe's modes break two more blocks with the one the player broke
    /// (`ToolHelper.digBasedOnMode`).
    fn player_destroyed_block(
        &self,
        host: &mut dyn ServerHost,
        event: &mut PlayerDestroyedBlockEvent,
    ) {
        let Some(player) = host.acting_player() else {
            return;
        };
        let Some(stack) = host
            .living(player.entity())
            .and_then(|living| living.hand_item(&*host, Hand::Main))
        else {
            return;
        };
        let Some(tool) = matter_tool(&*host, &stack).filter(|tool| tool.digs_by_mode()) else {
            return;
        };
        let mode = tools::PickMode::from_index(tool_mode(&stack));
        if mode == tools::PickMode::Standard || settings::on(&*host, settings::NO_RADIUS) {
            return;
        }
        let entity = player.entity();
        let (Some(level), Some(eye), Some(look)) = (
            player.level(&*host),
            entity.eye_position(&*host),
            entity.view_vector(&*host),
        ) else {
            return;
        };
        let face = tools::entry_face(eye, look, event.pos);
        let facing_x = look[0].abs() > look[2].abs();
        let blocks: Vec<[i32; 3]> = tools::mode_targets(event.pos, face, facing_x, mode)
            .into_iter()
            .filter(|&at| at != event.pos)
            .filter(|&at| {
                level
                    .block_state(&*host, at)
                    .is_some_and(|state| !is_air(&*host, state) && correct_for(&*host, tool, state))
            })
            .collect();
        let mut drops = Vec::new();
        for at in blocks {
            take_block(host, player, level, &stack, at, &mut drops);
        }
        drop_pile(host, level, event.pos.map(f64::from), drops);
    }

    /// A matter sword, hammer, katar or morning star hits one more per charge (`ToolHelper.applyChargeAttributes`).
    fn item_attribute_modifier(&self, event: &mut ItemAttributeModifierEvent<'_>) {
        let hits = CHARGE_HITTERS
            .get()
            .is_some_and(|keys| keys.contains(&event.stack.item()));
        let charge = tool_charge(event.stack);
        if !hits || charge == 0 {
            return;
        }
        let (Ok(attribute), Ok(id)) = (
            Identifier::parse("minecraft:attack_damage"),
            Identifier::parse(&format!("{NS}:charge_modifier")),
        ) else {
            return;
        };
        event.modifiers.replace(
            attribute,
            AttributeModifier::new(id, f64::from(charge), AttributeOperation::AddValue),
            EquipmentSlotGroup::MainHand,
        );
    }

    fn block_drops(&self, level: &dyn LevelHost, event: &mut BlockDropsEvent<'_>) -> Flow {
        own_drops(level, event);
        collection::drops(event);
        Flow::Continue
    }

    fn mod_container_viewers(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut ModContainerViewersEvent<'_>,
    ) {
        lids::viewers(event);
    }

    fn tags_updated(&self, host: HostSide<'_>, _event: &mut TagsUpdatedEvent) {
        // Runs in the Reloading phase: no messages and no payloads here, only
        // published data reads. The next server tick logs and sends.
        if let HostSide::Server(host) = host {
            let values = recompute(&*host);
            if let Ok(mut slot) = SERVER_VALUES.write() {
                *slot = Some(values);
            }
            facts::forget_all();
            BROADCAST_PENDING.store(true, Ordering::Relaxed);
        }
    }

    /// A hopper gives a condenser only what has EMC, and not its target; it takes out of it only
    /// copies of the target.
    fn inventory_move_item(
        &self,
        _host: &dyn Host,
        event: &mut InventoryMoveItemEvent<'_>,
    ) -> Flow {
        let copy = |target: Option<String>| target.as_deref() == Some(event.item);
        if flow::condenser(event.source).is_some_and(|target| !copy(target))
            || flow::condenser(event.destination)
                .is_some_and(|target| copy(target) || !server_values().contains_key(event.item))
        {
            return Flow::Cancel;
        }
        Flow::Continue
    }

    fn level_tick_pre(&self, host: HostSide<'_>, event: &mut LevelTickPreEvent) {
        if matches!(host, HostSide::Server(_)) {
            flow::level_starts(event.level);
        }
    }

    fn server_tick(&self, host: &mut dyn ServerHost, event: &mut ServerTickEvent<'_>) {
        bags::show_opened(host);
        table::show_waiting(host);
        // The game calls this before and after its tick: what counts ticks works before only.
        if matches!(event.phase, ServerTickPhase::ServerTickStart { .. }) {
            SERVER_TICKS.fetch_add(1, Ordering::Relaxed);
            rings::tick(host);
            flower::tick(host);
            endless::tick(host, SERVER_TICKS.load(Ordering::Relaxed));
        }
        collection::tick(host);
        flush_log(&*host);
        run_jobs(host);
        track_player_armor(&*host);
        if BROADCAST_PENDING.swap(false, Ordering::Relaxed) {
            send_values(host, None);
            send_rules(host, None);
            let values = server_values();
            covalence::learn(&*host, |id| values.get(id).copied());
        }
    }

    fn player_logged_in(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedInEvent<'_>) {
        ensure_restored(host, event.player, "login");
        log_damage_type(&*host);
        if let Some(player) = host.player(event.player) {
            send_values(host, Some(player));
            send_rules(host, Some(player));
            send_stone(host, player);
        }
    }

    fn block_step_on(&self, event: &mut BlockStepOnEvent<'_>) {
        flower::stepped(event);
    }

    fn server_stopping(&self, host: &mut dyn ServerHost, _event: &mut ServerStoppingEvent) {
        flower::pay(host);
        collection::tick(host);
        endless::tick(host, 0);
    }

    fn player_logged_out(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedOutEvent<'_>) {
        flower::pay(host);
        collection::tick(host);
        endless::tick(host, 0);
        if let Ok(mut checked) = CHECKED.lock() {
            checked.remove(&event.player);
        }
    }

    fn living_equipment_change(
        &self,
        host: &mut dyn ServerHost,
        event: &mut LivingEquipmentChangeEvent<'_>,
    ) {
        let Some(place) = armor::Place::from_slot(event.slot) else {
            return;
        };
        let worn = WORN
            .lock()
            .ok()
            .and_then(|map| map.get(&event.entity).copied())
            .unwrap_or(0);
        let on = event
            .to
            .and_then(|stack| armor_piece(&*host, stack))
            .filter(|piece| piece.place == place)
            .map_or(0, armor::Piece::bit);
        set_worn(event.entity, worn & !place.bits() | on);
    }

    fn use_item_on_block(
        &self,
        mut host: HostSide<'_>,
        event: &mut UseItemOnBlockEvent<'_>,
    ) -> Flow {
        if let Some(result) = grid::click(host.reborrow(), event) {
            *event.cancellation_result = result;
            return Flow::Cancel;
        }
        if let HostSide::Client(host) = host
            && pedestal::foreseen(&*host, event)
        {
            *event.cancellation_result = InteractionResult::Success;
            return Flow::Cancel;
        }
        Flow::Continue
    }

    fn hears_projectile_impacts(&self, _host: &dyn Host, event: &mut HearsProjectileImpactsEvent) {
        event.hears = true;
    }

    fn projectile_impact(
        &self,
        host: &mut dyn ServerHost,
        event: &mut ProjectileImpactEvent<'_>,
    ) -> Flow {
        if nova::impact(host, event) {
            return Flow::Cancel;
        }
        rings::impact(host, event)
    }

    fn left_click_block(&self, host: &mut dyn ServerHost, event: &mut LeftClickBlockEvent) -> Flow {
        if let Some(player) = host.acting_player() {
            powers::hit(player.uuid());
            if !event.cancelled {
                pedestal::struck(&*host, player, event.pos);
            }
        }
        Flow::Continue
    }

    fn left_click_empty(&self, host: &mut dyn ClientHost, _event: &mut LeftClickEmptyEvent) {
        let holds = host
            .local_player()
            .and_then(|player| host.living(player.entity()))
            .and_then(|living| living.hand_item(&*host, Hand::Main))
            .is_some_and(|stack| stack.item().id(&*host) == format!("{NS}:archangel_smite"));
        if holds && let Some(token) = SEND_KEY.get() {
            let _ = token.send(host, &StoneKey { key: HIT_AIR });
        }
    }

    /// Fire does not hurt who carries a Volcanite Amulet or an Ignition Ring in the hotbar or the off hand.
    fn entity_invulnerability_check(
        &self,
        _level: LevelSide,
        event: &mut EntityInvulnerabilityCheckEvent<'_>,
    ) {
        if event.kind == "minecraft:player"
            && FIRE_DAMAGE.contains(&event.source.damage_type)
            && rings::fireproof(event.entity.cast_unsigned())
        {
            event.invulnerable = true;
        }
    }

    /// The matter armour's own protection, beside its armour points.
    fn living_damage_pre(
        &self,
        level: &mut dyn LevelRandomHost,
        event: &mut LivingDamagePreEvent<'_>,
    ) {
        let worn = WORN
            .lock()
            .ok()
            .and_then(|map| map.get(&event.entity.cast_unsigned()).copied());
        let Some(worn) = worn else {
            return;
        };
        let now = event.container.new_damage();
        if now <= 0.0 {
            return;
        }
        let kind = event.source.damage_type;
        let tags = level.tags();
        let is = |tag: &str| {
            Identifier::parse(tag)
                .ok()
                .and_then(|id| tags.key(&id))
                .and_then(|key| tags.damage_type_in_tag(kind, key))
                == Some(true)
        };
        let hit = armor::Hit {
            explosion: is("minecraft:is_explosion"),
            fall: is("minecraft:is_fall"),
            drowning: is("minecraft:is_drowning"),
            bypasses_armor: is("minecraft:bypasses_armor"),
        };
        let took = |by| event.container.reduction(by);
        let after_armor = now
            + took(Reduction::Enchantments)
            + took(Reduction::MobEffects)
            + took(Reduction::InnateResistance);
        let left = armor::left(worn, hit, took(Reduction::Armor), after_armor, now);
        event.container.set_new_damage(left);
    }

    fn server_stopped(&self, _host: &mut dyn ServerHost, _event: &mut ServerStoppedEvent) {
        bags::forget_all();
        rings::forget_all();
        if let Ok(mut worn) = WORN.lock() {
            worn.clear();
        }
        if let Ok(mut jobs) = JOBS.lock() {
            jobs.clear();
        }
        if let Ok(mut checked) = CHECKED.lock() {
            checked.clear();
        }
        if let Ok(mut slot) = SERVER_VALUES.write() {
            *slot = None;
        }
        facts::forget_all();
        flow::forget_all();
        flower::forget_all();
        link::forget_all();
        grid::forget_all();
        pipe::forget_all();
        interface::forget_all();
        table::forget_all();
        books::forget_all();
        endless::forget_all();
        collection::forget_all();
    }

    fn render_level_stage(&self, host: &dyn ClientHost, event: &mut RenderLevelStageEvent<'_>) {
        if event.stage == RenderLevelStage::AfterTranslucentBlocks {
            // A wave every 350 milliseconds or so, as the game's ticks count them.
            let pulse = settings::on(host, settings::PULSE)
                .then(|| f64::from(CLIENT_TICKS.load(Ordering::Relaxed)) / 7.0);
            draw_preview(event.draw, pulse);
        }
    }

    fn register_gui_layers(
        &self,
        _context: &RegistrationContext,
        event: &mut RegisterGuiLayersEvent<'_>,
    ) {
        event.layers.push(display::layer());
    }

    fn gui_layer_draw(&self, host: &dyn ClientHost, event: &mut GuiLayerDrawEvent<'_>) {
        display::draw(host, event);
    }

    fn can_eat_with_player(
        &self,
        host: &dyn Host,
        event: &mut CanEatWithPlayerEvent<'_>,
    ) -> Option<bool> {
        endless::may_eat(host, event)
    }

    fn living_entity_use_item_finish(
        &self,
        host: HostSide<'_>,
        event: &mut LivingEntityUseItemFinishEvent<'_>,
    ) {
        endless::eaten(host, event);
    }

    fn render_gui_post(&self, _host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
        let item = PREVIEW
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().and_then(|p| p.result));
        if let Some(item) = item {
            let (x, y) = event.corners.place(Corner::TopLeft, 16.0, 16.0);
            event.draw.item(item, [x, y], 16.0);
        }
    }

    fn render_non_living_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut RenderNonLivingPreEvent<'_>,
    ) -> Flow {
        if event.kind == "minecraft:tnt" {
            return nova::draw(event);
        }
        trail::draw(host, event)
    }

    fn client_player_logging_out(
        &self,
        _host: &mut dyn ClientHost,
        _event: &mut ClientPlayerLoggingOutEvent,
    ) {
        trail::forget_paths();
        nova::forget_shown();
        lids::forget_shown();
        display::forget();
        // What the next world's player knows, and what things are worth there, is their own.
        if let Ok(mut known) = CLIENT_KNOWLEDGE.write() {
            *known = None;
        }
        if let Ok(mut incoming) = CLIENT_INCOMING.lock() {
            incoming.clear();
        }
        if let Ok(mut values) = CLIENT_VALUES.write() {
            *values = None;
        }
    }

    fn item_tooltip(&self, host: &dyn ClientHost, event: &mut ItemTooltipEvent<'_>) {
        let id = event.stack.item().id(host).to_string();
        if id == format!("{NS}:philosophers_stone") {
            let (_, mode) = CLIENT_STONE.lock().map(|s| *s).unwrap_or_default();
            event.lines.push((
                Text::translate(
                    format!("mode.{NS}.current"),
                    vec![plain("aqua", Text::translate(mode.lang_key(), vec![]))],
                ),
                u32::MAX,
            ));
            let key = host
                .mod_key(NS, "extra_function")
                .map(|(key, _)| Text::literal(rules::key_label(&key)))
                .unwrap_or_else(|| Text::literal("C"));
            event.lines.push((
                Text::translate(format!("tooltip.{NS}.philostone"), vec![key]),
                u32::MAX,
            ));
            let key = host
                .mod_key(NS, "fire_projectile")
                .map(|(key, _)| Text::literal(rules::key_label(&key)))
                .unwrap_or_else(|| Text::literal("R"));
            event.lines.push((
                Text::translate(format!("{NS}.horizon.philostone.throw"), vec![key]),
                u32::MAX,
            ));
        }
        for (ring, lines) in RING_HELP {
            if id != format!("{NS}:{ring}") {
                continue;
            }
            let key = |name: &str, usual: &str| {
                host.mod_key(NS, name)
                    .map(|(key, _)| Text::literal(rules::key_label(&key)))
                    .unwrap_or_else(|| Text::literal(usual))
            };
            for line in 1..=lines {
                let words = vec![
                    key("mode", "B"),
                    key("fire_projectile", "R"),
                    key("charge", "V"),
                    key("extra_function", "C"),
                ];
                let text = Text::translate(format!("tooltip.{NS}.{ring}.{line}"), words);
                event.lines.push((text, u32::MAX));
            }
        }
        if gem::is_gem(event.stack.item()) {
            let what = plain("aqua", gem::target_name(event.stack));
            let line = Text::translate(format!("{NS}.horizon.gem.target"), vec![what]);
            event.lines.push((line, u32::MAX));
        }
        if let Some(max) = klein::capacity(event.stack.item()) {
            let line = Text::translate(format!("{NS}.horizon.klein.max"), vec![emc_text(max)]);
            event.lines.push((plain("gray", line), u32::MAX));
        }
        if let Some(kept) = stones::kept(event.stack) {
            let kept = plain(
                "green",
                Text::literal(rules::group_digits(u64::from(kept.unsigned_abs()))),
            );
            let line = Text::translate(format!("tooltip.{NS}.stored_xp"), vec![kept]);
            event.lines.push((line, u32::MAX));
        }
        if let Some(range) = nova::mode_name(event.stack) {
            let line = Text::translate(format!("mode.{NS}.current"), vec![plain("aqua", range)]);
            event.lines.push((line, u32::MAX));
        }
        if eye::is_eye(event.stack.item()) {
            let mode = plain("aqua", eye::mode_name(event.stack));
            let line = Text::translate(format!("mode.{NS}.current"), vec![mode]);
            event.lines.push((line, u32::MAX));
        }
        if arcana::is_arcana(event.stack.item()) {
            let line = if rings::is_on(event.stack) {
                let name = plain("aqua", arcana::mode_name(event.stack));
                Text::translate(format!("mode.{NS}.current"), vec![name])
            } else {
                let off = Text::translate(format!("tooltip.{NS}.arcana.inactive"), vec![]);
                plain("red", off)
            };
            event.lines.push((line, u32::MAX));
        }
        if watch::is_watch(event.stack.item()) {
            let way = watch::course(event.stack).name();
            let way = plain(
                "aqua",
                Text::translate(format!("{NS}.horizon.time.{way}"), vec![]),
            );
            let line = Text::translate(format!("{NS}.horizon.time.current"), vec![way]);
            event.lines.push((line, u32::MAX));
        }
        for amulet in ["evertide", "volcanite"] {
            if id != format!("{NS}:{amulet}_amulet") {
                continue;
            }
            let key = host
                .mod_key(NS, "fire_projectile")
                .map(|(key, _)| Text::literal(rules::key_label(&key)))
                .unwrap_or_else(|| Text::literal("R"));
            for line in 1..=4 {
                let words = if line == 1 { vec![key.clone()] } else { vec![] };
                let text = Text::translate(format!("tooltip.{NS}.{amulet}.{line}"), words);
                event.lines.push((text, u32::MAX));
            }
        }
        if let Some(mode) =
            tools::Tool::from_id(&id).and_then(|tool| tool.mode_key(tool_mode(event.stack)))
        {
            event.lines.push((
                Text::translate(
                    format!("mode.{NS}.current"),
                    vec![plain("aqua", Text::translate(mode, vec![]))],
                ),
                u32::MAX,
            ));
        }
        if id == rules::TOME {
            let line = Text::translate(format!("tooltip.{NS}.tome"), vec![]);
            event.lines.push((line, u32::MAX));
        }
        gem_armor::tooltip(host, event.stack, event.lines);
        pedestal::tooltip(&id, event.lines, settings::on(host, settings::PEDESTAL));
        expansion::tooltip(&id, event.stack.count(), event.lines);
        storage::tooltip(event.stack, event.lines);
        endless::tooltip(&id, event.stack, event.lines);
        sharing::tooltip(&id, event.stack, event.lines);
        books::tooltip(&id, event.stack, event.lines);
        vault::tooltip(&id, event.lines);
        upgrader::tooltip(&id, event.lines);
        lock::tooltip(event.stack, event.lines);
        let key = host
            .mod_key(NS, "extra_function")
            .map(|(key, _)| Text::literal(rules::key_label(&key)))
            .unwrap_or_else(|| Text::literal("C"));
        collection::tooltip(event.stack, key, event.lines);
        pipe::tooltip(&id, event.stack, event.lines);
        held::tooltip(host, event);
        let Some(one) = one_value(host, &client_value, event.stack) else {
            return;
        };
        if !settings::on(host, settings::EMC) {
            table::tooltip(host, event, one);
            return;
        }
        let shift = host.modifiers().shift();
        if shift || !settings::on(host, settings::EMC_SHIFT) {
            let kept = eye::star(host, event.stack);
            let star = klein::held(kept.as_ref().unwrap_or(event.stack)).unwrap_or(0);
            event.lines.push((
                plain(
                    "yellow",
                    Text::translate(format!("emc.{NS}.tooltip"), vec![emc_text(one)]),
                ),
                u32::MAX,
            ));
            if star > 0 {
                let amount = plain("white", emc_text(star));
                let line = Text::translate(format!("emc.{NS}.stored"), vec![amount]);
                event.lines.push((plain("yellow", line), u32::MAX));
            }
            let count = event.stack.count();
            if count > 1 {
                event.lines.push((
                    plain(
                        "yellow",
                        Text::translate(
                            format!("emc.{NS}.tooltip.stack"),
                            vec![emc_text(one.saturating_mul(count as u64))],
                        ),
                    ),
                    u32::MAX,
                ));
            }
        }
        if (shift || !settings::on(host, settings::LEARNED_SHIFT))
            && let Ok(known) = CLIENT_KNOWLEDGE.read()
        {
            let (key, color) = learned_words(known.as_ref(), &id);
            event.lines.push((
                plain(color, Text::translate(format!("emc.{NS}.{key}"), vec![])),
                u32::MAX,
            ));
        }
        table::tooltip(host, event, one);
    }

    fn movement_input(&self, _host: &dyn ClientHost, event: &mut MovementInputEvent) {
        gem_armor::input(event);
    }

    fn player_tick_pre(&self, host: HostSide<'_>, event: &mut PlayerTickPreEvent) {
        if let HostSide::Client(host) = host {
            gem_armor::client_tick(host, event.player);
        }
    }

    fn compute_fov_modifier(&self, host: &dyn ClientHost, event: &mut ComputeFovModifierEvent<'_>) {
        gem_armor::view(host, event);
    }

    fn client_tick_post(&self, host: &mut dyn ClientHost, _event: &mut ClientTickPostEvent) {
        if let Some(token) = SEND_KEY.get() {
            // Shift+X clicks X's own mapping too: the helmet's, which comes first, has it alone.
            let mut helmet = false;
            for (key, id, _, _) in STONE_KEYS {
                while host.consume_click(NS, id) {
                    helmet |= key == KEY_HELMET;
                    if key != KEY_BOOTS || !helmet {
                        let _ = token.send(host, &StoneKey { key });
                    }
                }
            }
        }
        update_preview(&*host);
        nova::client_tick();
        held::client_tick(&*host);
        lock::client_tick(host);
        books::client_tick(host);
        let tick = CLIENT_TICKS.fetch_add(1, Ordering::Relaxed);
        display::client_tick(tick);
        // An open table shows what changed at once.
        if tick.is_multiple_of(10) || table::on_screen(&*host) {
            read_knowledge(host);
        }
        table::client_tick(host);
    }

    fn screen_render_foreground(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenRenderForegroundEvent<'_>,
    ) {
        table::render_foreground(host, event);
        held::draw(event);
        lock::draw(host, event);
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        books::draw(host, event);
    }

    fn screen_mouse_button_pressed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        if lock::pressed(host, event) || books::pressed(host, event) {
            return Flow::Cancel;
        }
        held::pressed(host, event.modifiers & 1 != 0);
        table::mouse_pressed(host, event)
    }

    fn screen_mouse_button_released_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonReleasedPreEvent<'_>,
    ) -> Flow {
        held::begin(held::Act::Click);
        table::mouse_released(host, event)
    }

    fn screen_mouse_dragged_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseDraggedPreEvent<'_>,
    ) -> Flow {
        table::mouse_dragged(host, event)
    }

    fn screen_mouse_scrolled_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        if books::scrolled(host, event) {
            return Flow::Cancel;
        }
        table::scrolled(event)
    }

    fn screen_key_pressed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        if books::key_pressed(host, event) {
            return Flow::Cancel;
        }
        held::begin(held::Act::Key);
        table::key_pressed(host, event)
    }

    fn screen_char_typed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        if books::char_typed(host, event) {
            return Flow::Cancel;
        }
        table::char_typed(host, event)
    }

    fn prepare_item_craft_result(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut PrepareItemCraftResultEvent<'_>,
    ) {
        klein::crafting(event);
        storage::crafting(event);
    }

    fn menu_clicked(&self, host: &mut dyn ServerHost, event: &mut MenuClickedEvent) {
        let _ = bags::clicked(host, event)
            || gem::clicked(host, event)
            || eye::clicked(host, event)
            || table::clicked(host, event);
    }

    fn menu_closed(&self, _host: &mut dyn ServerHost, event: &mut MenuClosedEvent) {
        bags::closed(event);
        gem::closed(event);
        eye::closed(event);
        table::closed(event);
    }
}

#[cfg(test)]
mod data_tests {
    use super::*;

    /// The game does not start with a part attached twice to a block, and one attached to a block
    /// entity is attached to its block too.
    #[test]
    fn no_part_is_attached_to_a_block_and_to_its_block_entity() {
        let part = |text: &str| -> String {
            let name = text.trim_start().chars();
            name.take_while(|c| c.is_alphanumeric()).collect()
        };
        let mut entities = 0;
        for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap() {
            let path = file.unwrap().path();
            let code = std::fs::read_to_string(&path).unwrap();
            let blocks: Vec<String> = code
                .split("registrar.block_part(")
                .skip(1)
                .filter_map(|call| Some(part(call.split_once(',')?.1)))
                .filter(|name| !name.is_empty())
                .collect();
            for (of, _) in code.match_indices("impl BlockEntityPart for ") {
                let name = part(&code[of + "impl BlockEntityPart for ".len()..]);
                entities += usize::from(!name.is_empty());
                assert!(!blocks.contains(&name), "{name} in {}", path.display());
            }
        }
        assert!(entities >= 9, "{entities}");
    }

    #[test]
    fn everything_is_unlearned_in_a_new_world() {
        let stone = Knowledge {
            emc: 0,
            learned: ["minecraft:stone".to_string()].into(),
            full: false,
        };
        let words = |known, id| learned_words(known, id).0;
        assert_eq!(words(None, "minecraft:stone"), "no_knowledge");
        assert_eq!(words(Some(&stone), "minecraft:dirt"), "no_knowledge");
        assert_eq!(words(Some(&stone), "minecraft:stone"), "has_knowledge");
    }

    #[test]
    fn the_next_world_starts_with_nothing_known() {
        struct Leaving;
        impl Host for Leaving {}
        impl_host_areas!(Leaving);
        impl ClientHost for Leaving {}
        impl_client_host_areas!(Leaving);

        let _alone = fake::alone();
        let known = Knowledge {
            emc: 184_467_980,
            learned: ["minecraft:stone".to_string()].into(),
            full: false,
        };
        *CLIENT_KNOWLEDGE.write().unwrap() = Some(known);
        *CLIENT_VALUES.write().unwrap() = Some(Arc::new([("minecraft:stone".into(), 9)].into()));
        *CLIENT_INCOMING.lock().unwrap() = vec![("minecraft:dirt".into(), 9)];
        let mut event = ClientPlayerLoggingOutEvent {
            player_id: None,
            uuid: None,
        };
        Hooks::client_player_logging_out(&Mod, &mut Leaving, &mut event);
        assert!(CLIENT_KNOWLEDGE.read().unwrap().is_none());
        assert!(CLIENT_VALUES.read().unwrap().is_none());
        assert!(CLIENT_INCOMING.lock().unwrap().is_empty());
    }

    #[test]
    fn the_preview_is_drawn_as_far_as_the_frame_has_room() {
        /// How many faces and edges a frame still takes.
        struct Frame(usize, usize);
        impl WorldDrawContext for Frame {
            fn quads(&mut self, quads: &[WorldQuad]) -> Result<(), DrawError> {
                let left = self.0.checked_sub(quads.len());
                self.0 = left.ok_or(DrawError::CapacityExceeded)?;
                Ok(())
            }
            fn lines(&mut self, lines: &[WorldLine]) -> Result<(), DrawError> {
                let left = self.1.checked_sub(lines.len());
                self.1 = left.ok_or(DrawError::CapacityExceeded)?;
                Ok(())
            }
        }

        let _alone = fake::alone();
        let blocks = world::area([0; 3], [0, 1, 0], world::Mode::Cube, world::MAX_CHARGE);
        *PREVIEW.lock().unwrap() = Some(Preview {
            outline: outline::around(&blocks),
            blocks,
            result: None,
        });
        let left = |mut frame: Frame| {
            draw_preview(&mut frame, None);
            (frame.0, frame.1)
        };
        // The stone's largest area, which was refused whole in 1.0.0.
        let (faces, edges) = left(Frame(4096, 4096));
        let whole = left(Frame(4096 - faces, 4096 - edges));
        let part = left(Frame(4096 - faces, 600));
        let none = left(Frame(100, 100));
        *PREVIEW.lock().unwrap() = None;
        assert_eq!((4096 - faces, 4096 - edges), (486, 972));
        assert_eq!(whole, (0, 0));
        assert_eq!(part, (0, 600 - PREVIEW_BATCH));
        assert_eq!(none, (100, 100));
    }

    #[test]
    fn a_dyed_box_is_worth_the_box_and_its_dye() {
        let _alone = fake::alone();
        fake::play(9201, |game| {
            // As data/minecraft/recipe/red_shulker_box.json, with an item of the tests' game for
            // the dye; and as map_cloning.json, which makes one more of what it takes.
            let of = |output: &str, add_count| {
                let list = |id: &str| Ingredient::of(vec![format!("minecraft:{id}")]);
                let mut recipe = Recipe::new("x:y", "minecraft:crafting_transmute", Arc::default());
                recipe.rule = Some(RecipeRule::Transmute {
                    input: list("shulker_box"),
                    material: list("redstone"),
                    min: 1,
                    max: 1,
                    add_count,
                    result: RecipeTemplate::new(Some(output.into()), 1, None),
                });
                recipe_of(&*game, &recipe)
            };
            let slots = ["minecraft:shulker_box", "minecraft:redstone"].map(|id| vec![id.into()]);
            let red = "minecraft:red_shulker_box";
            let made = mapper::Recipe {
                output: red.into(),
                count: 1,
                slots: slots.into(),
            };
            assert_eq!(of(red, false), Some(made));
            assert_eq!(of("minecraft:shulker_box", true), None);
        });
    }

    #[test]
    fn the_condenser_emc_survives_the_menu_data() {
        for emc in [0, 1, 8_987, 393_216, 1 << 40, (1 << 60) - 1] {
            let data = condenser_data(Some(4), emc);
            assert_eq!(data.len(), CONDENSER_DATA);
            assert!(data.iter().all(|v| (0..=0x7FFF).contains(v)));
            assert_eq!(data[0], 5);
            assert_eq!(data_emc(&data), emc);
        }
        assert_eq!(condenser_data(None, 0)[0], 0);
        assert_eq!(data_emc(&condenser_data(None, u64::MAX)), (1 << 60) - 1);
    }
}
