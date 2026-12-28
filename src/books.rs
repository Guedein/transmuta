//! Project Expansion's four Alchemical Books: they keep places, and take the player to them for
//! EMC. From the second on a book can be bound to a player: the places are then theirs, the same
//! in each of their books.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use mod_api::client::widgets::{TextField, WidgetId, Widgets};
use mod_api::*;

use super::rings::{custom_data, with_data};
use super::table::{self, DIM, GOLD, GREEN, Place, RED, emc_words};
use super::{NS, flower, held, inside, knowledge_of, plain, powers, rules, sharing};

/// A book: the EMC for each block of the way, and whether it goes to other dimensions.
struct Tier {
    name: &'static str,
    per_block: u64,
    across: bool,
    binds: bool,
}

const TIERS: [Tier; 4] = [
    Tier {
        name: "basic_alchemical_book",
        per_block: 1000,
        across: false,
        binds: false,
    },
    Tier {
        name: "advanced_alchemical_book",
        per_block: 500,
        across: false,
        binds: true,
    },
    Tier {
        name: "master_alchemical_book",
        per_block: 100,
        across: true,
        binds: true,
    },
    Tier {
        name: "arcane_alchemical_book",
        per_block: 0,
        across: true,
        binds: true,
    },
];

/// What another dimension costs more.
const ACROSS: u64 = 10_000;
/// The most places a book keeps, and letters in a name.
const MOST: usize = 100;
const LETTERS: usize = 24;
const DATA: &str = "transmuta_places";

fn tier_of(id: &str) -> Option<&'static Tier> {
    let name = id.strip_prefix(NS)?.strip_prefix(':')?;
    TIERS.iter().find(|tier| tier.name == name)
}

// ---------------------------------------------------------------------------------------------
// The places.
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
struct Spot {
    name: String,
    at: [i32; 3],
    dimension: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Places {
    spots: Vec<Spot>,
    /// Where the player was before the last journey.
    back: Option<Spot>,
}

fn spot_data(spot: &Spot) -> Compound {
    let [x, y, z] = spot.at.map(Tag::Int);
    [
        ("name".into(), Tag::String(spot.name.as_str().into())),
        (
            "dimension".into(),
            Tag::String(spot.dimension.as_str().into()),
        ),
        ("x".into(), x),
        ("y".into(), y),
        ("z".into(), z),
    ]
    .into()
}

fn spot_of(tag: &Tag) -> Option<Spot> {
    let Tag::Compound(data) = tag else {
        return None;
    };
    let text = |key: &str| match data.get(&key.into()) {
        Some(Tag::String(text)) => text.to_string().ok(),
        _ => None,
    };
    let number = |key: &str| match data.get(&key.into()) {
        Some(Tag::Int(n)) => Some(*n),
        _ => None,
    };
    Some(Spot {
        name: text("name")?,
        at: [number("x")?, number("y")?, number("z")?],
        dimension: text("dimension")?,
    })
}

fn encode(places: &Places) -> Result<Compound, AttachmentError> {
    let spots = places.spots.iter().map(spot_data).map(Tag::Compound);
    let mut out: Compound = [("spots".into(), Tag::List(spots.collect()))].into();
    if let Some(back) = &places.back {
        out.insert("back".into(), Tag::Compound(spot_data(back)));
    }
    Ok(out)
}

fn decode(data: &Compound) -> Result<Places, AttachmentError> {
    let read = |tag: &Tag| spot_of(tag).ok_or(AttachmentError::Decode);
    let spots = match data.get(&"spots".into()) {
        Some(Tag::List(spots)) => spots.iter().map(read).collect::<Result<_, _>>()?,
        _ => Vec::new(),
    };
    let back = data.get(&"back".into()).map(read).transpose()?;
    Ok(Places { spots, back })
}

/// The places of the books bound to a player.
static PLACES: AttachmentType<Places> = AttachmentType {
    namespace: NS,
    name: "alchemical_book",
    default: Places::default,
    codec: Some(AttachmentCodec { encode, decode }),
    copy_on_death: true,
    sync: false,
};

impl Places {
    fn add(&mut self, name: &str, at: [i32; 3], dimension: &str) -> Result<(), &'static str> {
        let name: String = name.trim().chars().take(LETTERS).collect();
        if name.is_empty() {
            return Err("book.unnamed");
        }
        if self.spots.iter().any(|spot| spot.name == name) {
            return Err("book.twice");
        }
        if self.spots.len() >= MOST {
            return Err("book.full");
        }
        self.spots.push(Spot {
            name,
            at,
            dimension: dimension.into(),
        });
        Ok(())
    }
}

/// How far a place is, in blocks; from another dimension as if both were the Overworld.
fn distance(from: [i32; 3], from_scale: f64, to: [i32; 3], to_scale: f64) -> f64 {
    let flat = |n: usize| f64::from(from[n]) * from_scale - f64::from(to[n]) * to_scale;
    let up = f64::from(from[1]) - f64::from(to[1]);
    (flat(0).powi(2) + up.powi(2) + flat(2).powi(2)).sqrt()
}

fn cost(tier: &Tier, distance: f64, same: bool) -> u64 {
    if tier.per_block == 0 {
        return 0;
    }
    let way = (distance * tier.per_block as f64).ceil() as u64;
    way.saturating_add(if same { 0 } else { ACROSS })
}

// ---------------------------------------------------------------------------------------------
// The server's side.
// ---------------------------------------------------------------------------------------------

/// A place as the player's screen shows it.
#[derive(PayloadCodec, Clone)]
struct Row {
    name: String,
    at: String,
    dimension: String,
    distance: i32,
    cost: i64,
    /// The book can go there.
    open: bool,
}

/// What an open book shows.
#[derive(PayloadCodec, Clone)]
struct BookView {
    book: u8,
    /// Whom it is bound to; empty for nobody.
    owner: String,
    edit: bool,
    rows: Vec<Row>,
    back: Option<Row>,
    /// Why the last thing asked was not done.
    error: String,
    /// The journey began: the book closes.
    done: bool,
}

const ADD: u8 = 0;
const REMOVE: u8 = 1;
const GO: u8 = 2;
const BACK: u8 = 3;

/// What the player asks of the book they have open.
#[derive(PayloadCodec, Clone)]
struct BookAsk {
    act: u8,
    name: String,
}

static SHOW: OnceLock<ToClient<BookView>> = OnceLock::new();
static ASK: OnceLock<ToServer<BookAsk>> = OnceLock::new();
/// The slot of the book each player opened.
static OPEN: Mutex<BTreeMap<u128, usize>> = Mutex::new(BTreeMap::new());

pub fn forget_all() {
    if let Ok(mut open) = OPEN.lock() {
        open.clear();
    }
}

/// A book in a player's hand, with its places.
struct Opened {
    slot: u32,
    stack: ItemStack,
    tier: &'static Tier,
    owner: Option<u128>,
    edit: bool,
    places: Places,
}

fn opened(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    slot: usize,
) -> Result<Opened, &'static str> {
    const GONE: &str = "book.gone";
    let stack = held::still(&*host, player, slot).ok_or(GONE)?;
    let tier = tier_of(&stack.item().id(&*host).to_string()).ok_or(GONE)?;
    let data = custom_data(&stack);
    let owner = flower::owner(&data);
    let places = match owner {
        Some(owner) if host.player(owner).is_none() => return Err("book.away"),
        Some(owner) => PLACES.get(host, Holder::Player(owner)).map_err(|_| GONE)?,
        None => match data.get(&DATA.into()) {
            Some(Tag::Compound(places)) => decode(places).map_err(|_| GONE)?,
            _ => Places::default(),
        },
    };
    Ok(Opened {
        slot: slot as u32,
        stack,
        tier,
        owner,
        edit: owner.is_none_or(|owner| owner == player.uuid()),
        places,
    })
}

impl Opened {
    fn save(&self, host: &mut dyn ServerHost, player: PlayerRef, places: &Places) -> bool {
        if let Some(owner) = self.owner {
            return PLACES
                .set(host, Holder::Player(owner), places.clone())
                .is_ok();
        }
        let mut data = custom_data(&self.stack);
        let Ok(places) = encode(places) else {
            return false;
        };
        data.insert(DATA.into(), Tag::Compound(places));
        with_data(&self.stack, data).is_some_and(|stack| {
            player
                .set_inventory_slot(host, self.slot, Some(stack))
                .is_ok()
        })
    }
}

/// Where the player stands: the block, the dimension and what one block of it is in the Overworld.
struct Here {
    at: [i32; 3],
    dimension: String,
    scale: f64,
    free: bool,
}

fn here(host: &dyn ServerHost, player: PlayerRef) -> Option<Here> {
    let at = player.entity().position(host)?;
    let kind = player
        .level(host)
        .and_then(|level| level.dimension_type(host));
    Some(Here {
        at: at.map(|v| v.floor() as i32),
        dimension: player.dimension(host)?.to_string(),
        scale: kind.map_or(1.0, |kind| kind.coordinate_scale),
        free: player.has_infinite_materials(host) == Some(true),
    })
}

impl Here {
    /// How far a place is and what the way costs.
    fn way(&self, tier: &Tier, spot: &Spot) -> (f64, u64) {
        let same = spot.dimension == self.dimension;
        let to = match (same, spot.dimension.as_str()) {
            (true, _) => self.scale,
            (false, "minecraft:the_nether") => 8.0,
            _ => 1.0,
        };
        let far = if same {
            distance(self.at, 1.0, spot.at, 1.0)
        } else {
            distance(self.at, self.scale, spot.at, to)
        };
        let cost = if self.free { 0 } else { cost(tier, far, same) };
        (far, cost)
    }

    fn row(&self, tier: &Tier, spot: &Spot, back: bool) -> Row {
        let (far, cost) = self.way(tier, spot);
        let [x, y, z] = spot.at;
        Row {
            name: spot.name.clone(),
            at: format!("{x}, {y}, {z}"),
            dimension: spot.dimension.clone(),
            distance: far as i32,
            cost: if back {
                0
            } else {
                i64::try_from(cost).unwrap_or(i64::MAX)
            },
            open: tier.across || spot.dimension == self.dimension,
        }
    }
}

/// Shows the book to the player, or closes it on their screen.
fn show(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    slot: usize,
    error: &str,
    done: bool,
) -> Result<(), &'static str> {
    let book = opened(host, player, slot)?;
    let here = here(&*host, player).ok_or("book.gone")?;
    let row = |spot: &Spot| here.row(book.tier, spot, false);
    let number = TIERS.iter().position(|tier| tier.name == book.tier.name);
    let view = BookView {
        book: number.unwrap_or(0) as u8,
        owner: if book.owner.is_some() {
            flower::owner_name(&custom_data(&book.stack))
        } else {
            String::new()
        },
        edit: book.edit,
        rows: book.places.spots.iter().map(row).collect(),
        back: book
            .places
            .back
            .as_ref()
            .filter(|_| book.edit)
            .map(|spot| here.row(book.tier, spot, true)),
        error: error.into(),
        done,
    };
    if let Some(token) = SHOW.get() {
        let _ = token.send(host, player, &view);
    }
    Ok(())
}

fn ask(host: &mut dyn ServerHost, player: PlayerRef, ask: &BookAsk) -> Result<bool, &'static str> {
    let slot = OPEN
        .lock()
        .ok()
        .and_then(|open| open.get(&player.uuid()).copied());
    let book = opened(host, player, slot.ok_or("book.gone")?)?;
    let here = here(&*host, player).ok_or("book.gone")?;
    let mut places = book.places.clone();
    let editing = matches!(ask.act, ADD | REMOVE | BACK);
    if editing && !book.edit {
        return Err("book.theirs");
    }
    let to = match ask.act {
        ADD => {
            places.add(&ask.name, here.at, &here.dimension)?;
            None
        }
        REMOVE => {
            places.spots.retain(|spot| spot.name != ask.name);
            None
        }
        GO => {
            let spot = places.spots.iter().find(|spot| spot.name == ask.name);
            Some((spot.cloned().ok_or("book.nowhere")?, false))
        }
        BACK => Some((places.back.take().ok_or("book.nowhere")?, true)),
        _ => return Err("book.nowhere"),
    };
    let Some((to, back)) = to else {
        return if book.save(host, player, &places) {
            Ok(false)
        } else {
            Err("book.gone")
        };
    };
    if !book.tier.across && to.dimension != here.dimension {
        return Err("book.dimension");
    }
    if player.entity().is_alive(&*host) != Some(true) {
        return Err("book.nowhere");
    }
    let price = if back { 0 } else { here.way(book.tier, &to).1 };
    let before = knowledge_of(host, player.uuid()).map_err(|_| "book.gone")?;
    let mut knowledge = before.clone();
    if !rules::pay(&mut knowledge, price, 1) {
        return Err("book.poor");
    }
    if !back && book.edit {
        places.back = Some(Spot {
            name: String::new(),
            at: here.at,
            dimension: here.dimension.clone(),
        });
    }
    // Paid and written first: the player may be elsewhere right after.
    if (book.edit && !book.save(host, player, &places))
        || (price > 0 && table::save_knowledge(host, player.uuid(), knowledge).is_err())
    {
        return Err("book.gone");
    }
    let sound = |host: &mut dyn ServerHost| {
        let sound = "minecraft:entity.enderman.teleport";
        let _ = player.play_sound(host, sound, SoundSource::Players, 0.8, 1.0);
    };
    let at = [
        f64::from(to.at[0]) + 0.5,
        f64::from(to.at[1]),
        f64::from(to.at[2]) + 0.5,
    ];
    let entity = player.entity();
    let went = if to.dimension == here.dimension {
        entity.teleport_to(host, at, None)
    } else {
        entity.teleport_to_level(host, &to.dimension, at, None)
    };
    if !went {
        if book.edit {
            book.save(host, player, &book.places);
        }
        if price > 0 {
            let _ = table::save_knowledge(host, player.uuid(), before);
        }
        return Err("book.nowhere");
    }
    sound(host);
    Ok(true)
}

fn receive_ask(message: BookAsk, context: &mut dyn IPayloadContext) -> Result<(), String> {
    let player = context.player().map_err(|e| format!("{e:?}"))?;
    let host = context.server_host().map_err(|e| format!("{e:?}"))?;
    let (error, done) = match ask(host, player, &message) {
        Ok(done) => ("", done),
        Err(why) => (why, false),
    };
    if done {
        // The book may be out of reach for now: its screen only closes.
        if let Some(token) = SHOW.get() {
            let view = BookView {
                book: 0,
                owner: String::new(),
                edit: false,
                rows: Vec::new(),
                back: None,
                error: String::new(),
                done,
            };
            let _ = token.send(host, player, &view);
        }
        return Ok(());
    }
    let slot = OPEN
        .lock()
        .ok()
        .and_then(|open| open.get(&player.uuid()).copied());
    if let Err(why) = show(host, player, slot.unwrap_or(held::NOTHING), error, false) {
        flower::say(host, player.uuid(), "red", why, vec![]);
    }
    Ok(())
}

struct Book;

#[mod_api::horizon_part]
impl ItemPart for Book {
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Consume);
        };
        let player = host.player(event.player)?;
        let slot = powers::hand_slot(&*host, player, event.hand)?;
        let tier = tier_of(&event.stack.item().id(&*host).to_string())?;
        if tier.binds && player.entity().is_shift_key_down(&*host) == Some(true) {
            return bind(host, player, slot, event.stack);
        }
        if let Ok(mut open) = OPEN.lock() {
            open.insert(event.player, slot as usize);
        }
        match show(host, player, slot as usize, "", false) {
            Ok(()) => Some(InteractionResult::SuccessServer),
            Err(why) => {
                flower::say(host, event.player, "red", why, vec![]);
                Some(InteractionResult::Fail)
            }
        }
    }
}

/// Binds the book to the player, or frees it. Its own places wait in it meanwhile.
fn bind(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    slot: u32,
    stack: &ItemStack,
) -> Option<InteractionResult> {
    let uuid = player.uuid();
    let mut data = custom_data(stack);
    let (now, told) = match flower::owner(&data) {
        Some(owner) if owner != uuid => {
            let name = Text::literal(flower::owner_name(&data));
            flower::say(host, uuid, "red", "book.owned", vec![name]);
            return Some(InteractionResult::Fail);
        }
        Some(_) => {
            flower::unsign(&mut data);
            let mut out = with_data(stack, data)?;
            let mut parts = out.components()?.as_nbt().clone();
            parts.remove(&sharing::SHINES.into());
            out.set_components(parts).ok()?;
            (out, "book.freed")
        }
        None => (sharing::signed(&*host, stack, uuid)?, "book.bound"),
    };
    if player.set_inventory_slot(host, slot, Some(now)).is_err() {
        return Some(InteractionResult::Fail);
    }
    flower::say(host, uuid, "green", told, vec![]);
    let sound = "minecraft:item.book.page_turn";
    let _ = player.play_sound(host, sound, SoundSource::Players, 0.8, 1.0);
    Some(InteractionResult::SuccessServer)
}

// ---------------------------------------------------------------------------------------------
// The player's side: the open book.
// ---------------------------------------------------------------------------------------------

const SCREEN: [f32; 2] = [240.0, 200.0];
const ROWS: usize = 6;
const ROW: f32 = 21.0;
const LIST: [f32; 4] = [8.0, 46.0, 224.0, ROW * ROWS as f32];
const NAME: [f32; 4] = [8.0, 26.0, 150.0, 15.0];
const ADD_BUTTON: [f32; 4] = [162.0, 26.0, 70.0, 15.0];
const BACK_BUTTON: [f32; 4] = [8.0, 178.0, 110.0, 15.0];
const RED_BACK: u32 = 0xC05A_1C1C;

struct Shown {
    view: BookView,
    widgets: Widgets,
    name: WidgetId,
    first: usize,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
/// What came from the server and what goes to it, both at the client's tick.
static CAME: Mutex<Option<BookView>> = Mutex::new(None);
static ASKED: Mutex<Vec<BookAsk>> = Mutex::new(Vec::new());

fn receive_view(view: BookView) -> Result<(), String> {
    *CAME.lock().map_err(|e| e.to_string())? = Some(view);
    Ok(())
}

pub fn register_messages(registrar: &mut PayloadRegistrar<'_>) {
    let show = registrar
        .play_to_client_typed::<BookView>(PayloadId(format!("{NS}:book_view")), |view, _| {
            receive_view(view)
        });
    let _ = SHOW.set(show);
    let ask =
        registrar.play_to_server_typed::<BookAsk>(PayloadId(format!("{NS}:book_ask")), receive_ask);
    let _ = ASK.set(ask);
}

pub fn client_tick(host: &mut dyn ClientHost) {
    let ours = host.mod_screen() == Some(NS);
    let came = CAME.lock().ok().and_then(|mut came| came.take());
    let Ok(mut shown) = SHOWN.lock() else {
        return;
    };
    if !ours {
        *shown = None;
    }
    if let Some(view) = came {
        if view.done {
            if ours {
                host.mod_screen_close(NS);
            }
            *shown = None;
        } else if let Some(shown) = shown.as_mut() {
            if view.error.is_empty()
                && view.rows.len() > shown.view.rows.len()
                && let Some(field) = shown.widgets.text_field_mut(shown.name)
            {
                field.set_value("");
            }
            shown.view = view;
            shown.first = shown.first.min(shown.last());
        } else if view.error.is_empty() && host.mod_screen_open(NS) {
            let mut field = TextField::new([0.0, 0.0, NAME[2] - 8.0, 9.0], LETTERS);
            field.bordered = false;
            let mut widgets = Widgets::new();
            let name = widgets.add_text_field(field);
            *shown = Some(Shown {
                view,
                widgets,
                name,
                first: 0,
            });
        }
    }
    drop(shown);
    let asked = ASKED.lock().map(|mut asked| std::mem::take(&mut *asked));
    if let Some(token) = ASK.get() {
        for ask in asked.unwrap_or_default() {
            let _ = token.send(host, &ask);
        }
    }
}

impl Shown {
    fn last(&self) -> usize {
        self.view.rows.len().saturating_sub(ROWS)
    }

    /// The rows on show, each with its box, its name's and that of its cross.
    fn rows(&self) -> impl Iterator<Item = (&Row, [f32; 4], [f32; 4])> {
        let rows = self.view.rows.iter().skip(self.first).take(ROWS);
        rows.enumerate().map(|(n, row)| {
            let top = LIST[1] + ROW * n as f32;
            let cross = if self.view.edit { 18.0 } else { 0.0 };
            let go = [LIST[0], top, LIST[2] - cross, ROW - 2.0];
            (row, go, [LIST[0] + LIST[2] - 16.0, top, 16.0, ROW - 2.0])
        })
    }

    fn typed(&self) -> &str {
        self.widgets
            .text_field(self.name)
            .map_or("", TextField::value)
    }

    fn add(&self) {
        send(ADD, self.typed());
    }
}

fn send(act: u8, name: &str) {
    if let Ok(mut asked) = ASKED.lock() {
        asked.push(BookAsk {
            act,
            name: name.into(),
        });
    }
}

/// The book in the middle of the window.
fn place(host: &dyn ClientHost, rect: [f32; 4]) -> Place {
    let left = (rect[0] + (rect[2] - SCREEN[0]) / 2.0).round();
    let top = (rect[1] + (rect[3] - SCREEN[1]) / 2.0).round();
    Place::new(host, [left, top])
}

fn with<T>(host: &dyn ClientHost, act: impl FnOnce(&mut Shown) -> T) -> Option<T> {
    if host.mod_screen() != Some(NS) {
        return None;
    }
    SHOWN.lock().ok()?.as_mut().map(act)
}

fn words(host: &dyn ClientHost, key: &str) -> String {
    host.translate(&format!("{NS}.horizon.{key}"))
        .unwrap_or_default()
}

/// `minecraft:the_nether` as a player reads it.
fn dimension(host: &dyn ClientHost, id: &str) -> String {
    let name = id.split_once(':').map_or(id, |(_, name)| name);
    let known = match id {
        "minecraft:overworld" | "minecraft:the_nether" | "minecraft:the_end" => {
            host.translate(&format!("{NS}.horizon.book.{name}"))
        }
        _ => None,
    };
    known.unwrap_or_else(|| name.replace('_', " "))
}

fn price(host: &dyn ClientHost, row: &Row) -> String {
    if row.open && row.cost == 0 {
        words(host, "book.free")
    } else if row.open {
        format!("{} EMC", emc_words(host, row.cost.unsigned_abs()))
    } else {
        words(host, "book.shut")
    }
}

pub fn draw(host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
    let place = place(host, event.screen.rect);
    with(host, |shown| shown.draw(host, event.draw, &place));
}

impl Shown {
    fn draw(&mut self, host: &dyn ClientHost, draw: &mut dyn DrawContext, place: &Place) {
        let [x, y, w, h] = place.at([0.0, 0.0, SCREEN[0], SCREEN[1]]);
        draw.fill([x, y, w, h], 0xF21B_202B);
        table::frame(draw, [x, y, w, h], 0xFF4A_5468);
        table::frame(draw, [x + 2.0, y + 2.0, w - 4.0, h - 4.0], 0xFF9A_2A22);
        let book = &TIERS[usize::from(self.view.book).min(TIERS.len() - 1)];
        let title = host
            .translate(&format!("item.{NS}.{}", book.name))
            .unwrap_or_default();
        let left = (SCREEN[0] - draw.text_width(&title)) / 2.0;
        let top = if self.view.owner.is_empty() {
            11.0
        } else {
            7.0
        };
        draw.text(&title, place.point([left, top]), GOLD, true);
        if !self.view.owner.is_empty() {
            let line = words(host, "book.of").replace("%s", &self.view.owner);
            let left = (SCREEN[0] - draw.text_width(&line) * 0.75) / 2.0;
            draw.text_scaled(&line, place.point([left, 17.0]), DIM, false, 0.75);
        }
        if self.view.edit {
            self.draw_name(host, draw, place);
        }
        if self.view.rows.is_empty() {
            let line = words(host, "book.empty");
            let left = (SCREEN[0] - draw.text_width(&line)) / 2.0;
            draw.text(&line, place.point([left, 100.0]), DIM, false);
        }
        for (row, go, cross) in self.rows() {
            place.button(draw, go, false);
            let color = if row.open { 0xFFF0_E8D8 } else { DIM };
            draw.text(
                &row.name,
                place.point([go[0] + 5.0, go[1] + 2.0]),
                color,
                true,
            );
            let about = format!("{} · {}", dimension(host, &row.dimension), row.at);
            let at = place.point([go[0] + 5.0, go[1] + 11.5]);
            draw.text_scaled(&about, at, DIM, false, 0.7);
            let cost = price(host, row);
            let left = go[0] + go[2] - 5.0 - draw.text_width(&cost);
            let color = if row.open { GREEN } else { RED };
            draw.text(&cost, place.point([left, go[1] + 2.0]), color, true);
            let far = words(host, "book.far").replace("%s", &row.distance.to_string());
            let left = go[0] + go[2] - 5.0 - draw.text_width(&far) * 0.7;
            draw.text_scaled(&far, place.point([left, go[1] + 11.5]), DIM, false, 0.7);
            if self.view.edit {
                place.button(draw, cross, false);
                let at = place.point([cross[0] + 5.0, cross[1] + 5.0]);
                draw.text("×", at, RED, true);
            }
        }
        if self.last() > 0 {
            let high = LIST[3] * ROWS as f32 / self.view.rows.len() as f32;
            let top = (LIST[3] - high) * self.first as f32 / self.last() as f32;
            let [x, y, w, h] = place.at([LIST[0] + LIST[2] + 2.0, LIST[1] + top, 2.0, high]);
            draw.fill([x, y, w, h], GOLD);
        }
        if let Some(back) = &self.view.back {
            place.button(draw, BACK_BUTTON, false);
            let line = words(host, "book.back");
            let color = if back.open { 0xFFF0_E8D8 } else { DIM };
            let left = BACK_BUTTON[0] + (BACK_BUTTON[2] - draw.text_width(&line)) / 2.0;
            let at = place.point([left, BACK_BUTTON[1] + 4.0]);
            draw.text(&line, at, color, true);
        }
        if !self.view.error.is_empty() {
            let line = words(host, &self.view.error);
            let wide = draw.text_width(&line);
            let scale = (SCREEN[0] / wide.max(1.0)).min(1.0);
            let left = (SCREEN[0] - wide * scale) / 2.0;
            let [x, y] = place.point([0.0, SCREEN[1] + 3.0]);
            draw.fill([x, y, SCREEN[0], 13.0], RED_BACK);
            let at = place.point([left, SCREEN[1] + 6.0]);
            draw.text_scaled(&line, at, 0xFFFF_E0D8, true, scale);
        }
    }

    fn draw_name(&mut self, host: &dyn ClientHost, draw: &mut dyn DrawContext, place: &Place) {
        let [x, y, w, h] = place.at(NAME);
        draw.fill([x, y, w, h], 0xFF0C_0E15);
        let focused = self.widgets.focused() == Some(self.name);
        let edge = if focused { 0xFFE0_B048 } else { 0xFF62_6C7E };
        table::frame(draw, [x, y, w, h], edge);
        if self.typed().is_empty() && !focused {
            draw.text(&words(host, "book.name"), [x + 4.0, y + 4.0], DIM, false);
        }
        if let Some(field) = self.widgets.text_field_mut(self.name) {
            field.rect = [x + 4.0, y + 4.0, w - 8.0, 9.0];
        }
        let _ = self.widgets.draw(draw, host, host.cursor());
        place.button(draw, ADD_BUTTON, false);
        let line = words(host, "book.add");
        let wide = draw.text_width(&line);
        let scale = ((ADD_BUTTON[2] - 6.0) / wide.max(1.0)).min(1.0);
        let left = ADD_BUTTON[0] + (ADD_BUTTON[2] - wide * scale) / 2.0;
        let at = place.point([left, ADD_BUTTON[1] + 4.0]);
        draw.text_scaled(&line, at, GOLD, true, scale);
    }

    /// What the left button does at `at`.
    fn press(&mut self, host: &dyn ClientHost, at: [f32; 2], modifiers: u32) -> bool {
        if self.view.edit && inside(at, NAME) {
            self.widgets
                .mouse_pressed(host, host.cursor(), 0, modifiers);
            self.widgets.set_focus(host, Some(self.name));
            return false;
        }
        self.widgets.set_focus(host, None);
        if self.view.edit && inside(at, ADD_BUTTON) {
            self.add();
            return true;
        }
        if self.view.back.is_some() && inside(at, BACK_BUTTON) {
            send(BACK, "");
            return true;
        }
        for (row, go, cross) in self.rows() {
            if self.view.edit && inside(at, cross) {
                send(REMOVE, &row.name);
                return true;
            }
            if inside(at, go) {
                send(GO, &row.name);
                return true;
            }
        }
        false
    }
}

pub fn pressed(host: &dyn ClientHost, event: &ScreenMouseButtonPressedPreEvent<'_>) -> bool {
    let at = place(host, event.screen.rect).pointer;
    with(host, |shown| {
        if event.button == 0 && shown.press(host, at, event.modifiers) {
            table::click_sound(host);
        }
    })
    .is_some()
}

pub fn scrolled(host: &dyn ClientHost, event: &ScreenMouseScrolledPreEvent<'_>) -> bool {
    with(host, |shown| {
        let to = shown.first as f64 - event.scroll[1].signum();
        shown.first = (to.max(0.0) as usize).min(shown.last());
    })
    .is_some()
}

/// While a name is typed, no key closes the book but Escape.
pub fn key_pressed(host: &dyn ClientHost, event: &ScreenKeyPressedPreEvent<'_>) -> bool {
    with(host, |shown| {
        if event.key == "key.keyboard.escape" || shown.widgets.focused() != Some(shown.name) {
            return false;
        }
        if matches!(
            event.key,
            "key.keyboard.enter" | "key.keyboard.keypad.enter"
        ) {
            shown.add();
        } else {
            shown.widgets.key_pressed(host, event.key, event.modifiers);
        }
        true
    }) == Some(true)
}

pub fn char_typed(host: &dyn ClientHost, event: &ScreenCharTypedPreEvent<'_>) -> bool {
    with(host, |shown| {
        let typing = shown.widgets.focused() == Some(shown.name);
        if typing {
            shown.widgets.char_typed(host, event.c);
        }
        typing
    }) == Some(true)
}

pub fn tooltip(id: &str, stack: &ItemStack, lines: &mut Vec<(Text, u32)>) {
    let Some(tier) = tier_of(id) else {
        return;
    };
    let mut say = |color: &str, key: &str, with: Vec<Text>| {
        let line = Text::translate(format!("tooltip.{NS}.book{key}"), with);
        lines.push((plain(color, line), u32::MAX));
    };
    say("gray", "", vec![]);
    if tier.per_block == 0 {
        say("aqua", ".free", vec![]);
    } else {
        let cost = Text::literal(rules::group_digits(tier.per_block));
        say("aqua", ".cost", vec![cost]);
    }
    if tier.across {
        say("green", ".across", vec![]);
    }
    let data = custom_data(stack);
    if flower::owner(&data).is_some() {
        let name = Text::literal(flower::owner_name(&data));
        say("gold", ".bound", vec![name]);
    } else if tier.binds {
        say("green", ".bind", vec![]);
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    for tier in &TIERS {
        let item = registrar.item_key(&format!("{NS}:{}", tier.name));
        registrar.item_part(item, Book);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_saved_and_read_back() {
        let mut places = Places::default();
        places
            .add(" Home ", [1, 64, -7], "minecraft:overworld")
            .unwrap();
        assert_eq!(places.spots[0].name, "Home");
        assert!(
            places
                .add("Home", [0, 0, 0], "minecraft:the_nether")
                .is_err()
        );
        assert!(places.add("  ", [0, 0, 0], "minecraft:overworld").is_err());
        places.back = Some(places.spots[0].clone());
        assert_eq!(decode(&encode(&places).unwrap()).unwrap(), places);
        assert_eq!(decode(&Compound::default()).unwrap(), Places::default());
    }

    #[test]
    fn a_journey_costs_its_length_and_its_dimension() {
        let far = distance([0, 64, 0], 1.0, [30, 64, 40], 1.0);
        let costs = TIERS.each_ref().map(|tier| cost(tier, far, true));
        assert_eq!(costs, [50_000, 25_000, 5_000, 0]);
        // Eight blocks of the Overworld are one of the Nether.
        assert_eq!(distance([10, 64, 0], 8.0, [80, 64, 0], 1.0), 0.0);
        assert_eq!(cost(&TIERS[2], 0.0, false), ACROSS);
        assert_eq!(cost(&TIERS[3], 900.0, false), 0);
    }
}
