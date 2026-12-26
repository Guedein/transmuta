//! The Nova Catalyst and the Nova Cataclysm, explosives stronger than TNT, and what is made from
//! them: the Destruction Catalyst, the two lenses, and the three Divining Rods, which tell what
//! the blocks ahead are worth (`ProjectETNT`, `NovaExplosion`, `DestructionCatalyst`,
//! `HyperkineticLens`, `CataliticLens`, `DiviningRod`).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::powers::{self, POWER};
use super::{
    CHARGE_DATA, ConsoleLevel, NS, custom_int, emc_text, log_later, pull, rings, server_values,
    tools, trail, unit_value,
};

/// The two explosives, with the power of their blast.
const NOVAS: [(&str, f32); 2] = [("nova_catalyst", 16.0), ("nova_cataclysm", 48.0)];
/// A quarter of vanilla's 80 ticks.
const FUSE: i32 = 20;
/// The most lit ones a client knows.
const MOST_SHOWN: usize = 1024;
/// The most novas that blow up in one tick; the others wait for the next.
const BLASTS_PER_TICK: usize = 4;

/// What a block costs the Destruction Catalyst, and from which hardness on it leaves it.
const BREAK_COST: f64 = 8.0;
const TOO_HARD: f32 = 50.0;
/// The most blocks one catalyst looks at in one tick.
const DIGS_PER_TICK: usize = 72;
/// The most drops of a blast gathered in one tick, and for how many ticks at most.
const DROPS_PER_TICK: usize = 256;
const GATHER_TICKS: i32 = 200;
/// Its place among the items that owe EMC.
const CATALYST: u8 = 6;

/// A shot's blast and its price, by the lens's charge (`ExplosiveLensCharge`).
const SHOTS: [(f32, u64); 4] = [(4.0, 384), (8.0, 768), (12.0, 1536), (16.0, 2304)];
/// How long a shot flies at most.
const LIFE: u32 = 400;

const RANGES: [i32; 3] = [3, 16, 64];
const RANGE: &str = "transmuta_range";

struct Items {
    novas: [BlockKey; 2],
    destruction: ItemKey,
    hyperkinetic: ItemKey,
    catalytic: ItemKey,
    rods: [ItemKey; 3],
    poof: ParticleKey,
    smoke: ParticleKey,
}
static ITEMS: OnceLock<Items> = OnceLock::new();

/// Something to do at the next tick.
enum Ask {
    /// A nova is lit, whatever is at its place by now.
    Prime {
        dimension: String,
        at: [i32; 3],
        nova: usize,
        owner: Option<u128>,
        short: bool,
    },
    /// A nova was set down: redstone may light it at once.
    Look {
        dimension: String,
        at: [i32; 3],
        nova: usize,
    },
    Dig {
        player: u128,
        hand: Hand,
        at: [i32; 3],
        face: [i32; 3],
    },
    Shoot {
        player: u128,
        hand: Hand,
    },
    Divine {
        player: u128,
        hand: Hand,
        at: [i32; 3],
        face: [i32; 3],
    },
}
static ASKED: Mutex<Vec<Ask>> = Mutex::new(Vec::new());

/// A lit nova, or a lens's blast on its way: a primed TNT of the game, which blows up by itself.
/// A mod's call may only last a tenth of a second, less than such a blast can take.
struct Primed {
    entity: EntityRef,
    level: LevelRef,
    at: [f64; 3],
    power: f32,
    owner: Option<u128>,
    left: i32,
}
static PRIMED: Mutex<Vec<Primed>> = Mutex::new(Vec::new());

/// A tunnel being dug, over a few ticks when it is long.
struct Tunnel {
    player: u128,
    level: LevelRef,
    slot: u32,
    item: ItemKey,
    todo: VecDeque<[i32; 3]>,
    drops: Vec<ItemStack>,
    pile: [f64; 3],
    dug: bool,
}
static TUNNELS: Mutex<Vec<Tunnel>> = Mutex::new(Vec::new());

struct Lens {
    entity: EntityRef,
    player: u128,
    radius: f32,
    age: u32,
    hit: Option<[f64; 3]>,
}
static LENSES: Mutex<Vec<Lens>> = Mutex::new(Vec::new());

/// A blast whose drops are being gathered.
struct Gather {
    level: LevelRef,
    center: [f64; 3],
    radius: f64,
    to: [f64; 3],
    since: i32,
    pile: Vec<ItemStack>,
}
static GATHERS: Mutex<Vec<Gather>> = Mutex::new(Vec::new());
/// Where the lenses' blasts are about to be, with the thrower they spare.
static SPARED: Mutex<Vec<([f64; 3], u128)>> = Mutex::new(Vec::new());

fn put<T>(list: &Mutex<Vec<T>>, what: T) {
    if let Ok(mut list) = list.lock() {
        list.push(what);
    }
}

fn take<T>(list: &Mutex<Vec<T>>) -> Vec<T> {
    list.lock()
        .map(|mut list| std::mem::take(&mut *list))
        .unwrap_or_default()
}

pub fn forget_all() {
    take(&ASKED);
    take(&PRIMED);
    take(&TUNNELS);
    take(&LENSES);
    take(&GATHERS);
    take(&SPARED);
}

// ---------------------------------------------------------------------------------------------
// The rules.
// ---------------------------------------------------------------------------------------------

/// How many layers a catalyst digs (`calculateDepthFromCharge`).
fn depth(charge: u8, lens: bool) -> i32 {
    match (charge, lens) {
        (0, _) => 1,
        (_, true) => 8 + 8 * i32::from(charge),
        (_, false) => 1 << (1 + charge),
    }
}

/// The blast and the price of a shot; the Catalytic Lens's higher charges add nothing.
fn shot(charge: u8) -> (f32, u64) {
    SHOTS[usize::from(charge).min(SHOTS.len() - 1)]
}

/// Whether the catalyst breaks a block of this hardness.
fn breakable(hardness: f32) -> bool {
    (0.0..TOO_HARD).contains(&hardness)
}

/// The fuse of a nova lit by a blast: 2 to 6 ticks.
fn short_fuse(draw: u32) -> i32 {
    draw as i32 % (FUSE / 4) + FUSE / 8
}

/// The next range of a rod. The first rod has no use for the longest one.
fn next_range(range: usize, rod: usize) -> usize {
    let count = if rod == 0 { 2 } else { RANGES.len() };
    (range + 1) % count
}

/// The mean, and the values found, each once, highest first.
fn sum_up(found: &[u64]) -> Option<(u64, Vec<u64>)> {
    let count = u64::try_from(found.len()).ok().filter(|n| *n > 0)?;
    let total = found.iter().fold(0_u64, |sum, v| sum.saturating_add(*v));
    let mut values: Vec<u64> = found.iter().copied().filter(|v| *v > 0).collect();
    values.sort_unstable_by(|a, b| b.cmp(a));
    values.dedup();
    Some((total / count, values))
}

// ---------------------------------------------------------------------------------------------
// The items.
// ---------------------------------------------------------------------------------------------

/// The most charges of the item, for those the charge key works on.
pub fn charges(item: ItemKey) -> Option<u8> {
    let items = ITEMS.get()?;
    if item == items.destruction || item == items.hyperkinetic {
        Some(3)
    } else {
        (item == items.catalytic).then_some(7)
    }
}

pub fn charge(stack: &ItemStack) -> u8 {
    u8::try_from(custom_int(stack, CHARGE_DATA))
        .unwrap_or(0)
        .min(charges(stack.item()).unwrap_or(0))
}

fn rod(item: ItemKey) -> Option<usize> {
    ITEMS.get()?.rods.iter().position(|rod| *rod == item)
}

fn range(stack: &ItemStack) -> usize {
    usize::try_from(custom_int(stack, RANGE))
        .unwrap_or(0)
        .min(RANGES.len() - 1)
}

fn range_name(range: usize) -> Text {
    Text::translate(format!("divining_rod.{NS}.range.{}", RANGES[range]), vec![])
}

/// The rod's range, for its tooltip.
pub fn mode_name(stack: &ItemStack) -> Option<Text> {
    rod(stack.item())?;
    Some(range_name(range(stack)))
}

/// The mode key, for a rod in either hand.
pub fn mode_key(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    let Some(living) = host.living(player.entity()) else {
        return false;
    };
    for hand in Hand::BOTH {
        let Some(stack) = living.hand_item(&*host, hand) else {
            continue;
        };
        let Some(rod) = rod(stack.item()) else {
            continue;
        };
        let next = next_range(range(&stack), rod);
        let mut data = rings::custom_data(&stack);
        data.remove(&RANGE.into());
        if next > 0 {
            data.insert(RANGE.into(), Tag::Int(next as i32));
        }
        let Some(new) = rings::with_data(&stack, data) else {
            continue;
        };
        if matches!(living.set_hand_item(host, hand, Some(new)), Ok(true)) {
            let line = Text::translate(format!("mode.{NS}.switch"), vec![range_name(next)]);
            let _ = player.action_bar(host, line);
            return true;
        }
    }
    false
}

/// Whether the projectile key fires the item.
pub fn shoots(item: ItemKey) -> bool {
    ITEMS
        .get()
        .is_some_and(|items| item == items.hyperkinetic || item == items.catalytic)
}

struct Catalyst;

#[mod_api::horizon_part]
impl ItemPart for Catalyst {
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(_) = host else {
            return Some(InteractionResult::Consume);
        };
        put(
            &ASKED,
            Ask::Dig {
                player: event.player,
                hand: event.hand,
                at: event.pos,
                face: event.face,
            },
        );
        Some(InteractionResult::SuccessServer)
    }

    fn item_bar(&self, _host: &dyn ClientHost, event: &mut ItemBarEvent<'_>) {
        let most = charges(event.stack.item()).unwrap_or(1);
        *event.bar = Some(tools::bar(charge(event.stack), most));
    }
}

struct Shooter;

#[mod_api::horizon_part]
impl ItemPart for Shooter {
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(_) = host else {
            return Some(InteractionResult::Consume);
        };
        put(
            &ASKED,
            Ask::Shoot {
                player: event.player,
                hand: event.hand,
            },
        );
        Some(InteractionResult::SuccessServer)
    }

    fn item_bar(&self, _host: &dyn ClientHost, event: &mut ItemBarEvent<'_>) {
        *event.bar = Some(tools::bar(charge(event.stack), 3));
    }
}

struct Rod;

#[mod_api::horizon_part]
impl ItemPart for Rod {
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(_) = host else {
            return Some(InteractionResult::Consume);
        };
        put(
            &ASKED,
            Ask::Divine {
                player: event.player,
                hand: event.hand,
                at: event.pos,
                face: event.face,
            },
        );
        Some(InteractionResult::SuccessServer)
    }
}

// ---------------------------------------------------------------------------------------------
// The blocks.
// ---------------------------------------------------------------------------------------------

/// A nova, as a block and as an item: its place in `NOVAS`.
struct Nova(usize);

/// The `tnt_explodes` rule: without it nothing lights them.
fn may_explode(host: &dyn Host, level: LevelRef) -> bool {
    !matches!(
        level.game_rule(host, "tnt_explodes"),
        Ok(Some(GameRuleValue::Bool(false)))
    )
}

#[mod_api::horizon_part]
impl BlockPart for Nova {
    /// Flint and steel or a fire charge (`TntBlock.useItemOn`).
    fn use_item_on(
        &self,
        host: &mut dyn ServerHost,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let click = event.click;
        let held = click.stack?.item().id(&*host).to_string();
        let steel = held == "minecraft:flint_and_steel";
        if !steel && held != "minecraft:fire_charge" {
            return None;
        }
        let player = host.player(click.player)?;
        let level = player.level(&*host)?;
        if !rings::may_edit(&*host, player, click.pos) || !may_explode(&*host, level) {
            return None;
        }
        if !level.remove_block(host, click.pos, false) {
            return None;
        }
        put(
            &ASKED,
            Ask::Prime {
                dimension: click.dimension.key().id().into(),
                at: click.pos,
                nova: self.0,
                owner: Some(click.player),
                short: false,
            },
        );
        if player.is_creative(&*host) != Some(true)
            && let Some(living) = host.living(player.entity())
        {
            if steel {
                let slot = if click.hand == Hand::Off {
                    EquipmentSlot::OffHand
                } else {
                    EquipmentSlot::MainHand
                };
                living.hurt_and_break(host, slot, 1);
            } else {
                let left = click.stack.cloned().and_then(|stack| stack.shrink(1));
                let _ = living.set_hand_item(host, click.hand, left);
            }
        }
        Some(InteractionResult::SuccessServer)
    }

    fn on_place(&self, _level: &mut dyn LevelWriteHost, event: &mut OnPlaceEvent) -> Flow {
        if event.old.block() != event.state.block() {
            self.look(event.dimension, event.pos);
        }
        Flow::Continue
    }

    fn neighbor_changed(&self, _level: &mut dyn LevelTicksHost, event: &mut NeighborChangedEvent) {
        self.look(event.dimension, event.pos);
    }

    fn fire_odds(&self, _level: &dyn LevelHost, _event: &mut FireOddsEvent) -> Option<(i32, i32)> {
        Some((0, 100))
    }

    fn on_caught_fire(&self, _level: &mut dyn LevelWriteHost, event: &mut OnCaughtFireEvent) {
        put(
            &ASKED,
            Ask::Prime {
                dimension: event.dimension.key().id().into(),
                at: [event.pos.x, event.pos.y, event.pos.z],
                nova: self.0,
                owner: None,
                short: false,
            },
        );
    }

    /// A blast lights it instead of dropping it (`wasExploded`).
    fn can_drop_from_explosion(
        &self,
        _level: &dyn LevelHost,
        _event: &mut CanDropFromExplosionEvent<'_>,
    ) -> Option<bool> {
        Some(false)
    }

    fn on_block_exploded(&self, host: &mut dyn ServerHost, event: &mut OnBlockExplodedEvent<'_>) {
        let owner = event
            .explosion
            .owner
            .and_then(|id| host.entity(id))
            .and_then(|entity| entity.uuid(host));
        put(
            &ASKED,
            Ask::Prime {
                dimension: event.explosion.dimension.into(),
                at: [event.pos.x, event.pos.y, event.pos.z],
                nova: self.0,
                owner,
                short: true,
            },
        );
    }
}

impl Nova {
    fn look(&self, dimension: LevelDimension, at: BlockPos) {
        put(
            &ASKED,
            Ask::Look {
                dimension: dimension.key().id().into(),
                at: [at.x, at.y, at.z],
                nova: self.0,
            },
        );
    }
}

#[mod_api::horizon_part]
impl ItemPart for Nova {
    /// A dispenser lights it in front of itself.
    fn dispense_item(
        &self,
        host: &mut dyn ServerHost,
        event: &mut DispenseItemEvent<'_>,
    ) -> Option<Dispensed> {
        let level = host.level(event.dimension)?;
        if !may_explode(&*host, level) {
            return Some((Some(event.stack.clone()), 1001));
        }
        let out = event.facing.normal();
        let front = std::array::from_fn(|i| event.pos[i] + out[i]);
        put(
            &ASKED,
            Ask::Prime {
                dimension: event.dimension.into(),
                at: front,
                nova: self.0,
                owner: None,
                short: false,
            },
        );
        Some((event.stack.clone().shrink(1), 1000))
    }
}

fn nova_at(host: &dyn Host, level: LevelRef, at: [i32; 3]) -> Option<usize> {
    let id = super::block_id(host, level.block_state(host, at)?)?;
    let name = id.strip_prefix(NS)?.strip_prefix(':')?;
    NOVAS.iter().position(|(nova, _)| *nova == name)
}

/// A shot met something. A burning one lights a nova (`TntBlock.onProjectileHit`); a lens's
/// blows up at the next tick, from where it was. True when the game's own impact is refused.
pub fn impact(host: &mut dyn ServerHost, event: &ProjectileImpactEvent<'_>) -> bool {
    if event.kind == format!("{NS}:lens_projectile") {
        if let Ok(mut lenses) = LENSES.lock()
            && let Some(lens) = lenses
                .iter_mut()
                .find(|lens| lens.entity.id() == event.projectile)
        {
            if lens.hit.is_none() {
                lens.hit = Some(lens.entity.position(&*host).unwrap_or(event.at));
            }
            return true;
        }
        return false;
    }
    if event.entity.is_some() {
        return false;
    }
    let Some(level) = host.level(event.dimension) else {
        return false;
    };
    let Some(nova) = nova_at(&*host, level, event.block) else {
        return false;
    };
    let burning = host
        .entity(event.projectile)
        .and_then(|shot| shot.is_on_fire(&*host));
    if burning != Some(true) || !may_explode(&*host, level) {
        return false;
    }
    let owner = host
        .entity(event.owner)
        .and_then(|entity| entity.uuid(host));
    if let Some(player) = owner.and_then(|uuid| host.player(uuid))
        && !rings::may_edit(&*host, player, event.block)
    {
        return false;
    }
    if level.remove_block(host, event.block, false) {
        put(
            &ASKED,
            Ask::Prime {
                dimension: event.dimension.into(),
                at: event.block,
                nova,
                owner,
                short: false,
            },
        );
    }
    false
}

pub fn register(registrar: &mut dyn Registrar) {
    let novas = [0, 1].map(|n| {
        let id = format!("{NS}:{}", NOVAS[n].0);
        let block = registrar.block_key(&id);
        registrar.block_part(block, Nova(n));
        let item = registrar.item_key(&id);
        registrar.item_part(item, Nova(n));
        block
    });
    let mut key = |name: &str| registrar.item_key(&format!("{NS}:{name}"));
    let destruction = key("destruction_catalyst");
    let hyperkinetic = key("hyperkinetic_lens");
    let catalytic = key("catalytic_lens");
    let rods = ["divining_rod_1", "divining_rod_2", "divining_rod_3"].map(key);
    registrar.item_part(destruction, Catalyst);
    registrar.item_part(catalytic, Catalyst);
    registrar.item_part(hyperkinetic, Shooter);
    for rod in rods {
        registrar.item_part(rod, Rod);
    }
    let _ = ITEMS.set(Items {
        novas,
        destruction,
        hyperkinetic,
        catalytic,
        rods,
        poof: registrar.particle_key("minecraft:poof"),
        smoke: registrar.particle_key("minecraft:large_smoke"),
    });
}

// ---------------------------------------------------------------------------------------------
// Each tick.
// ---------------------------------------------------------------------------------------------

pub fn tick(host: &mut dyn ServerHost) {
    for gather in take(&GATHERS) {
        collect(host, gather);
    }
    burn_down(host);
    for ask in take(&ASKED) {
        answer(host, ask);
    }
    for tunnel in take(&TUNNELS) {
        dig(host, tunnel);
    }
    fly(host);
}

fn answer(host: &mut dyn ServerHost, ask: Ask) {
    match ask {
        Ask::Prime {
            dimension,
            at,
            nova,
            owner,
            short,
        } => {
            let Some(level) = host.level(&dimension) else {
                return;
            };
            if may_explode(&*host, level) {
                prime(host, level, &dimension, at, nova, owner, short);
            }
        }
        Ask::Look {
            dimension,
            at,
            nova,
        } => {
            let Some(level) = host.level(&dimension) else {
                return;
            };
            if nova_at(&*host, level, at) == Some(nova)
                && level.has_neighbor_signal(&*host, at)
                && may_explode(&*host, level)
                && level.remove_block(host, at, false)
            {
                prime(host, level, &dimension, at, nova, None, false);
            }
        }
        Ask::Dig {
            player,
            hand,
            at,
            face,
        } => begin(host, player, hand, at, face),
        Ask::Shoot { player, hand } => {
            if let Some(player) = host.player(player) {
                shoot(host, player, hand);
            }
        }
        Ask::Divine {
            player,
            hand,
            at,
            face,
        } => {
            divine(host, player, hand, at, face);
        }
    }
}

/// Lights a nova: a primed TNT that looks like it (`createAndAddEntity`).
fn prime(
    host: &mut dyn ServerHost,
    level: LevelRef,
    dimension: &str,
    at: [i32; 3],
    nova: usize,
    owner: Option<u128>,
    short: bool,
) {
    let power = NOVAS[nova].1;
    let mut dice = powers::dice(host, level);
    let left = if short {
        short_fuse(dice.below(1024))
    } else {
        FUSE
    };
    let turn = dice.part() * std::f64::consts::TAU;
    let [x, y, z] = at.map(f64::from);
    let spot = [x + 0.5, y, z + 0.5];
    let lit = Charge {
        shown: Some(nova),
        power,
        at: spot,
        speed: [-turn.sin() * 0.02, 0.2, -turn.cos() * 0.02],
        fuse: left,
        owner,
    };
    if !set(host, level, dimension, &lit) {
        return;
    }
    if !short {
        let sound = "minecraft:entity.tnt.primed";
        let _ = level.play_sound(host, sound, spot, SoundSource::Blocks, 1.0, 1.0);
    }
}

/// A primed TNT to put in the world.
struct Charge {
    /// The nova it is, or none for a lens's blast.
    shown: Option<usize>,
    power: f32,
    at: [f64; 3],
    speed: [f64; 3],
    fuse: i32,
    owner: Option<u128>,
}

fn set(host: &mut dyn ServerHost, level: LevelRef, dimension: &str, lit: &Charge) -> bool {
    let double = |value: f64| Tag::Double(value.to_bits());
    let id = format!("{NS}:{}", NOVAS[lit.shown.unwrap_or(0)].0);
    let look: Compound = [("Name".into(), Tag::String(id.as_str().into()))].into();
    let mut nbt: Compound = [
        ("fuse".into(), Tag::Short(lit.fuse as i16)),
        ("explosion_power".into(), Tag::Float(lit.power.to_bits())),
        ("block_state".into(), Tag::Compound(look)),
        (
            "Motion".into(),
            Tag::List(lit.speed.into_iter().map(double).collect()),
        ),
        (
            "NoGravity".into(),
            Tag::Byte(i8::from(lit.speed == [0.0; 3])),
        ),
    ]
    .into();
    if let Some(owner) = lit.owner {
        let parts = [96, 64, 32, 0].map(|shift| (owner >> shift) as u32 as i32);
        nbt.insert("owner".into(), Tag::IntArray(parts.to_vec()));
    }
    let entity = host
        .summon(dimension, "minecraft:tnt", lit.at, nbt)
        .and_then(|id| host.entity(id));
    let Some(entity) = entity else {
        log_later(
            ConsoleLevel::Warn,
            format!("no charge of {} at {:?}", lit.power, lit.at),
        );
        return false;
    };
    if let Some(nova) = lit.shown {
        let fuse = Fuse {
            entity: entity.id().cast_signed(),
            nova: nova as i32,
            left: lit.fuse,
        };
        if let Some(Err(error)) = SEND.get().map(|token| token.send_to_all(host, &fuse)) {
            log_later(
                ConsoleLevel::Warn,
                format!("a lit nova was not announced: {error:?}"),
            );
        }
    }
    put(
        &PRIMED,
        Primed {
            entity,
            level,
            at: lit.at,
            power: lit.power,
            owner: lit.owner,
            left: lit.fuse,
        },
    );
    true
}

/// A nova was lit: the TNT it is for the game, which nova it is and the ticks it has left.
#[derive(PayloadCodec)]
pub struct Fuse {
    entity: i32,
    nova: i32,
    left: i32,
}

static SEND: OnceLock<ToClient<Fuse>> = OnceLock::new();
/// The lit novas a client knows, by entity: which nova, and the ticks left.
static SHOWN: Mutex<BTreeMap<u32, (usize, i32)>> = Mutex::new(BTreeMap::new());

pub fn set_token(token: ToClient<Fuse>) {
    let _ = SEND.set(token);
}

pub fn receive(fuse: Fuse) -> Result<(), String> {
    let nova = usize::try_from(fuse.nova)
        .ok()
        .filter(|nova| *nova < NOVAS.len())
        .ok_or("no such nova")?;
    let mut list = SHOWN.lock().map_err(|e| e.to_string())?;
    list.insert(fuse.entity.cast_unsigned(), (nova, fuse.left));
    if list.len() > MOST_SHOWN {
        list.pop_first();
    }
    Ok(())
}

pub fn forget_shown() {
    if let Ok(mut list) = SHOWN.lock() {
        list.clear();
    }
}

/// A client's tick of the lit novas it knows. One whose blast is late stays known a while.
pub fn client_tick() {
    if let Ok(mut list) = SHOWN.lock() {
        list.retain(|_, (_, left)| {
            *left -= 1;
            *left > -10 * FUSE
        });
    }
}

/// How much a lit nova swells, and whether it shows white, with `fuse` ticks left
/// (`TntRenderer`).
fn look(fuse: f32) -> (f32, bool) {
    let near = (1.0 - fuse / 10.0).clamp(0.0, 1.0);
    (
        1.0 + near.powi(4) * 0.3,
        fuse >= 0.0 && (fuse / 5.0) as i32 % 2 == 0,
    )
}

/// Draws a lit nova in the place of the TNT the game would show. Any other TNT is left to the game.
pub fn draw(event: &mut RenderNonLivingPreEvent<'_>) -> Flow {
    let known = SHOWN
        .lock()
        .ok()
        .and_then(|list| list.get(&event.entity.id).copied());
    let (Some((nova, left)), Some(items)) = (known, ITEMS.get()) else {
        return Flow::Continue;
    };
    let name = NOVAS[nova].0;
    let (size, white) = look(left as f32 - event.entity.partial + 1.0);
    let draw = &mut *event.draw;
    draw.push();
    draw.translate([0.0, 0.5, 0.0]);
    draw.scale([size; 3]);
    draw.translate([-0.5; 3]);
    let side = format!("{NS}:block/{name}_side_lit");
    let top = format!("{NS}:block/nova_top_lit");
    let faces: [Option<CubeFace<'_>>; 6] =
        std::array::from_fn(|n| Some(CubeFace::new(if n < 2 { &top } else { &side })));
    let drawn = white && draw.cube([0.0; 3], [16.0; 3], faces, 0xFF_FFFF)
        || draw.block(items.novas[nova], &[]);
    draw.pop();
    if drawn { Flow::Cancel } else { Flow::Continue }
}

/// Follows the charges to their blast, then sees to what it dropped.
fn burn_down(host: &mut dyn ServerHost) {
    let mut blasts = 0;
    let mut waiting = Vec::new();
    for mut lit in take(&PRIMED) {
        if lit.entity.is_alive(&*host) != Some(true) {
            if lit.left <= 1 {
                gather(host, &lit);
            }
            continue;
        }
        lit.left -= 1;
        lit.at = lit.entity.position(&*host).unwrap_or(lit.at);
        if lit.left <= 1 {
            blasts += 1;
            if blasts > BLASTS_PER_TICK {
                lit.left = 2;
                lit.entity.set_fuse(host, 2);
            }
        }
        waiting.push(lit);
    }
    if let Ok(mut list) = PRIMED.lock() {
        list.append(&mut waiting);
    }
}

/// A blast's drops all come down at the feet of who lit it, or in its middle
/// (`NovaExplosion.finalizeExplosion`).
fn gather(host: &mut dyn ServerHost, blast: &Primed) {
    let to = blast
        .owner
        .and_then(|uuid| host.player(uuid))
        .filter(|player| player.level(&*host) == Some(blast.level))
        .and_then(|player| player.entity().position(&*host))
        .unwrap_or(blast.at);
    let gather = Gather {
        level: blast.level,
        center: blast.at,
        radius: f64::from(blast.power),
        to,
        since: 1,
        pile: Vec::new(),
    };
    collect(host, gather);
}

/// One tick of gathering: takes what appeared since the blast, and sets it all down once there is
/// no more.
fn collect(host: &mut dyn ServerHost, mut blast: Gather) {
    // A ray in the open goes 1.3 / 0.225 * 0.3 times as far as the blast is strong.
    let reach = blast.radius * 1.75 + 4.0;
    let low = blast.center.map(|v| v - reach);
    let high = blast.center.map(|v| v + reach);
    let mut taken = 0;
    for item in rings::items_in(&*host, blast.level, [low, high]) {
        if taken == DROPS_PER_TICK {
            break;
        }
        if item.age(&*host).is_none_or(|age| age > blast.since) {
            continue;
        }
        if let Some(stack) = item.stack(&*host)
            && item.entity().discard(host)
        {
            super::add_drop(&*host, &mut blast.pile, stack);
            taken += 1;
        }
    }
    blast.since += 1;
    if taken < DROPS_PER_TICK && blast.since > 2 || blast.since > GATHER_TICKS {
        super::drop_pile(host, blast.level, blast.to, blast.pile);
    } else {
        put(&GATHERS, blast);
    }
}

/// A lens's blast spares its thrower: in ProjectE they are the one who explodes.
pub fn detonate(host: &mut dyn ServerHost, event: &mut ExplosionDetonateEvent<'_>) {
    let Some(owner) = event.tnt_owner else {
        return;
    };
    let near = |at: [f64; 3]| (0..3).all(|i| (at[i] - event.center[i]).abs() < 0.5);
    let ours = SPARED.lock().is_ok_and(|mut spared| {
        let found = spared
            .iter()
            .position(|(at, player)| *player == owner && near(*at));
        found.map(|n| spared.swap_remove(n)).is_some()
    });
    if ours && let Some(player) = host.player(owner) {
        let thrower = player.entity().id();
        event.entities.retain(|entity| entity.id() != thrower);
    }
}

// ---------------------------------------------------------------------------------------------
// The Destruction Catalyst.
// ---------------------------------------------------------------------------------------------

fn begin(host: &mut dyn ServerHost, uuid: u128, hand: Hand, at: [i32; 3], face: [i32; 3]) {
    let (Some(player), Some(items)) = (host.player(uuid), ITEMS.get()) else {
        return;
    };
    let (Some(level), Some(slot)) = (
        player.level(&*host),
        powers::hand_slot(&*host, player, hand),
    ) else {
        return;
    };
    let Some(stack) = powers::in_slot(&*host, player, slot) else {
        return;
    };
    let item = stack.item();
    if item != items.destruction && item != items.catalytic {
        return;
    }
    let deep = depth(charge(&stack), item == items.catalytic) - 1;
    put(
        &TUNNELS,
        Tunnel {
            player: uuid,
            level,
            slot,
            item,
            todo: tools::positions(tools::broad_deep_box(at, face, 1, deep)).collect(),
            drops: Vec::new(),
            pile: at.map(|v| f64::from(v) + 0.5),
            dug: false,
        },
    );
}

/// One tick of a tunnel. It stops where the fuel does.
fn dig(host: &mut dyn ServerHost, mut tunnel: Tunnel) {
    let player = host.player(tunnel.player);
    if let Some(player) = player {
        let mut dice = powers::dice(host, tunnel.level);
        for _ in 0..DIGS_PER_TICK {
            let Some(at) = tunnel.todo.pop_front() else {
                break;
            };
            if !dig_block(host, &mut tunnel, player, at, &mut dice) {
                tunnel.todo.clear();
            }
        }
        if !tunnel.todo.is_empty() {
            put(&TUNNELS, tunnel);
            return;
        }
        if let Some(stack) =
            powers::in_slot(&*host, player, tunnel.slot).filter(|stack| stack.item() == tunnel.item)
        {
            powers::settle(host, player, tunnel.slot, &stack, CATALYST);
        }
        if tunnel.dug {
            rings::sound_at(host, player, "minecraft:entity.generic.explode", 0.5, 1.4);
        }
    }
    super::drop_pile(host, tunnel.level, tunnel.pile, tunnel.drops);
}

/// False when the catalyst is gone or can't pay.
fn dig_block(
    host: &mut dyn ServerHost,
    tunnel: &mut Tunnel,
    player: PlayerRef,
    at: [i32; 3],
    dice: &mut super::nature::Dice,
) -> bool {
    let Some(state) = tunnel.level.block_state(&*host, at) else {
        return true;
    };
    let states = host.block_states();
    if states.is_air(state) == Some(true) || !states.destroy_speed(state).is_some_and(breakable) {
        return true;
    }
    let Some(stack) =
        powers::in_slot(&*host, player, tunnel.slot).filter(|stack| stack.item() == tunnel.item)
    else {
        return false;
    };
    let refill = super::nature::REFILL;
    if !powers::drain(
        host,
        player,
        tunnel.slot,
        &stack,
        CATALYST,
        BREAK_COST,
        refill,
    ) {
        return false;
    }
    tunnel.dug = true;
    if super::take_block(host, player, tunnel.level, &stack, at, &mut tunnel.drops)
        && dice.below(8) == 0
        && let Some(items) = ITEMS.get()
    {
        let look = if dice.below(2) == 0 {
            items.poof
        } else {
            items.smoke
        };
        let look = ParticleOptions::simple(look);
        let spot = at.map(f64::from);
        tunnel
            .level
            .send_particles(host, &look, None, spot, [0.0; 3], 0.05, 2);
    }
    true
}

// ---------------------------------------------------------------------------------------------
// The lenses.
// ---------------------------------------------------------------------------------------------

/// Throws an explosive orb with the lens in `hand` (`shootProjectile`).
pub fn shoot(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> bool {
    let (Some(living), Some(slot)) = (
        host.living(player.entity()),
        powers::hand_slot(&*host, player, hand),
    ) else {
        return false;
    };
    let Some(stack) = powers::in_slot(&*host, player, slot).filter(|stack| shoots(stack.item()))
    else {
        return false;
    };
    let (radius, cost) = shot(charge(&stack));
    let orb = super::item_key(&*host, &format!("{NS}:lens_orb"));
    let kind = Identifier::parse(&format!("{NS}:lens_projectile"));
    let (Some(orb), Ok(kind)) = (orb, kind) else {
        return false;
    };
    if !rings::fill(host, player, slot, cost, cost) {
        return false;
    }
    rings::sound_at(host, player, POWER, 1.0, 1.0);
    let speed = pull::SHOT_SPEED as f32;
    let orb = ItemStack::of(orb);
    let Some(thrown) = host.spawn_projectile_from_rotation(living, &kind, &orb, 0.0, speed, 1.0)
    else {
        log_later(ConsoleLevel::Warn, "the lens threw nothing".into());
        return false;
    };
    let entity = thrown.entity();
    entity.set_no_gravity(host, true);
    let velocity = entity.velocity(&*host).unwrap_or_default();
    if let Some(from) = entity.position(&*host) {
        trail::announce(host, entity, from, velocity, false);
    }
    put(
        &LENSES,
        Lens {
            entity,
            player: player.uuid(),
            radius,
            age: 0,
            hit: None,
        },
    );
    true
}

fn fly(host: &mut dyn ServerHost) {
    for mut lens in take(&LENSES) {
        let Some(level) = lens.entity.level(&*host) else {
            continue;
        };
        if let Some(at) = lens.hit {
            lens.entity.discard(host);
            blow(host, level, at, lens.radius, lens.player);
            continue;
        }
        if lens.entity.is_alive(&*host) != Some(true) {
            continue;
        }
        let Some(at) = lens.entity.position(&*host) else {
            continue;
        };
        lens.age += 1;
        if lens.age > LIFE || !level.is_loaded(&*host, at.map(|v| v.floor() as i32)) {
            lens.entity.discard(host);
            continue;
        }
        if lens.entity.is_in_water(&*host) == Some(true) {
            quench(host, level, at);
            lens.entity.discard(host);
            continue;
        }
        put(&LENSES, lens);
    }
}

/// A blast at once, that spares the player who made it: an orb's, or the Gem Chestplate's.
pub fn blow(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3], power: f32, player: u128) {
    let dimension = level.dimension_id();
    // `PrimedTnt.explode`: a sixteenth of its height up.
    let feet = [at[0], at[1] - 0.98 * 0.0625, at[2]];
    let lit = Charge {
        shown: None,
        power,
        at: feet,
        speed: [0.0; 3],
        fuse: 1,
        owner: Some(player),
    };
    if set(host, level, dimension, &lit) {
        put(&SPARED, (at, player));
    }
}

/// An orb goes out in water.
fn quench(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3]) {
    let mut dice = powers::dice(host, level);
    let pitch = 1.6 + (dice.part() - dice.part()) * 0.4;
    let sound = "minecraft:entity.generic.burn";
    let _ = level.play_sound(host, sound, at, SoundSource::Neutral, 0.7, pitch as f32);
    if let Some(items) = ITEMS.get() {
        let look = ParticleOptions::simple(items.smoke);
        level.send_particles(host, &look, None, at, [0.0; 3], 0.0, 2);
    }
}

// ---------------------------------------------------------------------------------------------
// The Divining Rods.
// ---------------------------------------------------------------------------------------------

fn divine(
    host: &mut dyn ServerHost,
    player: u128,
    hand: Hand,
    at: [i32; 3],
    face: [i32; 3],
) -> Option<()> {
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    let stack = host.living(player.entity())?.hand_item(&*host, hand)?;
    let rod = rod(stack.item())?;
    let smelting = Identifier::parse("minecraft:smelting").ok()?;
    let values = server_values();
    let mut found = Vec::new();
    let mut smelted: HashMap<ItemKey, u64> = HashMap::new();
    for at in tools::positions(tools::broad_deep_box(at, face, 1, RANGES[range(&stack)])) {
        let air = level
            .block_state(&*host, at)
            .is_none_or(|state| host.block_states().is_air(state) == Some(true));
        if air {
            continue;
        }
        let drops = level.block_drops(host, at, Some(&stack), Some(player.entity()));
        let Some(drop) = drops
            .ok()
            .flatten()
            .and_then(|drops| drops.into_iter().next())
        else {
            continue;
        };
        // Ore that has no value of its own has that of what it smelts into.
        let item = drop.item();
        let worth = unit_value(&*host, &values, &drop).unwrap_or_else(|| {
            *smelted.entry(item).or_insert_with(|| {
                let mut one = drop;
                let made = one.set_count(1).ok().and_then(|()| {
                    level
                        .recipe_for(&*host, &smelting, &RecipeInput::Single(one))
                        .ok()?
                });
                made.and_then(|made| unit_value(&*host, &values, &made.output))
                    .unwrap_or(0)
            })
        });
        found.push(worth);
    }
    let (mean, best) = sum_up(&found)?;
    let count = Text::literal(found.len().to_string());
    let mut lines = vec![("avg_emc", vec![count, emc_text(mean)])];
    let shown = [0, 1, 3][rod];
    for (n, name) in ["max_emc", "second_max", "third_max"]
        .into_iter()
        .enumerate()
        .take(shown)
    {
        lines.push((name, vec![emc_text(best.get(n).copied().unwrap_or(1))]));
    }
    for (name, words) in lines {
        let line = Text::translate(format!("divining_rod.{NS}.{name}"), words);
        let _ = player.tell(host, line);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalysts_dig_deeper_with_their_charge() {
        assert_eq!([0, 1, 2, 3].map(|n| depth(n, false)), [1, 4, 8, 16]);
        assert_eq!([0, 1, 2, 7].map(|n| depth(n, true)), [1, 16, 24, 64]);
    }

    #[test]
    fn catalysts_leave_obsidian_and_bedrock() {
        assert!(breakable(0.0) && breakable(1.5) && breakable(49.9));
        assert!(!breakable(-1.0) && !breakable(50.0));
    }

    #[test]
    fn shots_grow_with_the_charge_up_to_three() {
        assert_eq!(shot(0), (4.0, 384));
        assert_eq!(shot(2), (12.0, 1536));
        assert_eq!(shot(3), shot(7));
    }

    #[test]
    fn a_blast_lights_novas_with_a_short_fuse() {
        let fuses: Vec<i32> = (0..5).map(short_fuse).collect();
        assert_eq!(fuses, [2, 3, 4, 5, 6]);
    }

    #[test]
    fn a_lit_nova_flashes_and_swells_as_tnt() {
        assert_eq!(look(20.0), (1.0, true));
        assert_eq!(look(15.0), (1.0, false));
        assert_eq!(look(0.0), (1.3, true));
    }

    #[test]
    fn rods_go_round_their_ranges() {
        assert_eq!([next_range(0, 0), next_range(1, 0)], [1, 0]);
        assert_eq!([0, 1, 2].map(|n| next_range(n, 2)), [1, 2, 0]);
    }

    #[test]
    fn rods_give_the_mean_and_the_best_values() {
        assert_eq!(sum_up(&[]), None);
        assert_eq!(
            sum_up(&[1, 1, 8192, 256, 0]),
            Some((1690, vec![8192, 256, 1]))
        );
    }
}
