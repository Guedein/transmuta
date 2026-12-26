//! The transmutation table's menu, for the block and the tablet. It does what ProjectE's table
//! does with a screen of our own:
//!
//! - the crucible, in the middle of a turning circle: what is put in it is learned and burned;
//! - eight pins around it, for the items the player makes most;
//! - every learned item on the right, with a search, three orders and a filter;
//! - a socket for a Klein Star, which is emptied or filled there and stays when the screen closes;
//! - a place to forget an item.
//!
//! The server owns all of it. The player's game only says which learned items it lists, since the
//! search is in the player's language.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use mod_api::client::widgets::{TextField, WidgetId, Widgets};
use mod_api::*;

use super::clicks::{self, Drag};
use super::held::{self, Act};
use super::rules::{self, Knowledge, Sort};
use super::{
    CLIENT_KNOWLEDGE, ConsoleLevel, KNOWLEDGE, NS, bags, client_value, client_values, draw_picture,
    inside, item_key, klein, knowledge_of, log_later, one_value, plain, powers, save_backup,
    server_values, slot, stacks_inside, tell,
};

// The menu's slots.
const CRUCIBLE: usize = 0;
const SOCKET: usize = 1;
const PINS: usize = 2;
const PIN_COUNT: usize = 8;
const LIST: usize = PINS + PIN_COUNT;
const ROWS: usize = 6;
const COLUMNS: usize = 6;
const LISTED: usize = ROWS * COLUMNS;
/// The slots of the menu, before the player's own. Its file in `data` says the same.
const PLACES: usize = LIST + LISTED;

// The buttons the server answers.
const DRAIN: i32 = 1;
const FILL: i32 = 2;
const FORGET: i32 = 3;

fn menu_id() -> String {
    format!("{NS}:transmutation_table")
}

// ---------------------------------------------------------------------------------------------
// The server's side.
// ---------------------------------------------------------------------------------------------

/// What the table keeps for each player beside their knowledge.
#[derive(Clone, Default, PartialEq)]
struct Kept {
    /// The Klein Star in the socket, as the game saves an item.
    star: Option<Compound>,
    /// The ids of the pinned items, empty where there is none.
    pins: [String; PIN_COUNT],
}

fn encode(kept: &Kept) -> Result<Compound, AttachmentError> {
    let pins = kept.pins.iter().map(|id| Tag::String(id.as_str().into()));
    let mut out: Compound = [("pins".into(), Tag::List(pins.collect()))].into();
    if let Some(star) = &kept.star {
        out.insert("star".into(), Tag::Compound(star.clone()));
    }
    Ok(out)
}

fn decode(data: &Compound) -> Result<Kept, AttachmentError> {
    let mut kept = Kept::default();
    if let Some(Tag::List(pins)) = data.get(&"pins".into()) {
        for (pin, tag) in kept.pins.iter_mut().zip(pins) {
            if let Tag::String(id) = tag {
                *pin = id.to_string().map_err(|_| AttachmentError::Decode)?;
            }
        }
    }
    match data.get(&"star".into()) {
        Some(Tag::Compound(star)) => kept.star = Some(star.clone()),
        None => {}
        _ => return Err(AttachmentError::Decode),
    }
    Ok(kept)
}

static KEPT: AttachmentType<Kept> = AttachmentType {
    namespace: NS,
    name: "transmutation_table",
    default: Kept::default,
    codec: Some(AttachmentCodec { encode, decode }),
    copy_on_death: true,
    sync: false,
};

/// The table a player has open.
#[derive(Clone)]
struct Open {
    window: i32,
    /// The inventory number of the tablet's slot, or `held::NOTHING` for the block.
    held: usize,
    /// The learned items the player's game asked for.
    listed: Vec<String>,
    /// To be filled at the next tick: this can't be done inside the player's own turn.
    stale: bool,
    drag: Drag,
}

static OPEN: Mutex<BTreeMap<u128, Open>> = Mutex::new(BTreeMap::new());

fn opened(player: u128) -> Option<Open> {
    OPEN.lock().ok()?.get(&player).cloned()
}

/// The learned items a player's screen shows now, first to last.
#[derive(PayloadCodec)]
pub struct TableView {
    ids: Vec<String>,
}

static SEND_VIEW: OnceLock<ToServer<TableView>> = OnceLock::new();

fn receive_view(view: TableView, context: &mut dyn IPayloadContext) -> Result<(), String> {
    let player = context.player().map_err(|e| format!("{e:?}"))?.uuid();
    let mut open = OPEN.lock().map_err(|e| e.to_string())?;
    if let Some(table) = open.get_mut(&player) {
        table.listed = view.ids.into_iter().take(LISTED).collect();
        table.stale = true;
    }
    Ok(())
}

fn is_tablet(host: &dyn Host, stack: &ItemStack) -> bool {
    stack.item().id(host) == format!("{NS}:transmutation_tablet")
}

/// Whether the tablet a table was opened with is still in the hand it was in. The block asks
/// for nothing.
fn still_open(host: &dyn Host, player: u128, held: usize) -> bool {
    held == held::NOTHING
        || host
            .player(player)
            .and_then(|player| held::still(host, player, held))
            .is_some_and(|stack| is_tablet(host, &stack))
}

/// Opens the table: the block's, or the tablet's in `hand`.
pub fn open(host: &mut dyn ServerHost, player: u128, hand: Option<Hand>) {
    let menus = host.menu_keys();
    let menu = menus.into_iter().find(|key| key.id(&*host) == menu_id());
    let (Some(menu), Some(player)) = (menu, host.player(player)) else {
        return;
    };
    let held = match hand {
        None => held::NOTHING,
        Some(hand) => match powers::hand_slot(&*host, player, hand) {
            Some(slot) => slot as usize,
            None => return,
        },
    };
    let title = Text::translate(format!("block.{NS}.transmutation_table"), vec![]);
    let told = held::message(held);
    match player.open_mod_menu(host, menu, title, told, None, MenuReplace::CloseFirst) {
        Ok(Some(window)) => {
            if let Ok(mut open) = OPEN.lock() {
                let table = Open {
                    window,
                    held,
                    listed: Vec::new(),
                    stale: true,
                    drag: Drag::default(),
                };
                open.insert(player.uuid(), table);
            }
        }
        Ok(None) => {}
        Err(error) => log_later(
            ConsoleLevel::Warn,
            format!("the transmutation table could not open: {error:?}"),
        ),
    }
}

/// Each server tick, for every table that is open.
pub fn show_waiting(host: &mut dyn ServerHost) {
    let players: Vec<u128> = OPEN
        .lock()
        .map(|open| open.keys().copied().collect())
        .unwrap_or_default();
    for player in players {
        tick(host, player);
    }
}

/// Fills the player's table if it waits for it, and closes it if its tablet is gone.
fn tick(host: &mut dyn ServerHost, player: u128) {
    let table = OPEN.lock().ok().and_then(|mut open| {
        let table = open.get_mut(&player)?;
        let stale = std::mem::take(&mut table.stale);
        Some((table.window, table.held, stale))
    });
    let Some((window, held, stale)) = table else {
        return;
    };
    if !still_open(&*host, player, held) {
        held::close(host, player, window);
    } else if stale {
        show(host, player);
    }
}

pub fn closed(event: &MenuClosedEvent) {
    if let Ok(mut open) = OPEN.lock()
        && open
            .get(&event.uuid)
            .is_some_and(|table| table.window == event.window)
    {
        open.remove(&event.uuid);
    }
}

pub fn forget_all() {
    if let Ok(mut open) = OPEN.lock() {
        open.clear();
    }
}

/// An unreadable save is an error, never an empty table: writing over it would lose the star.
fn kept(host: &mut dyn ServerHost, player: u128) -> Result<Kept, String> {
    KEPT.get(host, Holder::Player(player))
        .map_err(|error| format!("what the table keeps can't be read: {error:?}"))
}

fn socket(host: &dyn Host, kept: &Kept) -> Result<Option<ItemStack>, String> {
    let Some(saved) = &kept.star else {
        return Ok(None);
    };
    let star = ItemStack::from_saved_nbt(host, saved);
    Ok(Some(star.ok_or("the star in the socket is unknown")?))
}

fn star_of(host: &mut dyn ServerHost, player: u128) -> Result<Option<ItemStack>, String> {
    let kept = kept(host, player)?;
    socket(&*host, &kept)
}

fn save_kept(host: &mut dyn ServerHost, player: u128, kept: Kept) -> Result<(), String> {
    KEPT.set(host, Holder::Player(player), kept)
        .map_err(|error| format!("saving what the table keeps: {error:?}"))
}

fn save_star(
    host: &mut dyn ServerHost,
    player: u128,
    star: Option<&ItemStack>,
) -> Result<(), String> {
    let mut now = kept(host, player)?;
    now.star = match star {
        Some(star) => Some(
            star.to_saved_nbt(&*host)
                .ok_or("a star without a name can't be saved")?,
        ),
        None => None,
    };
    save_kept(host, player, now)
}

pub fn save_knowledge(
    host: &mut dyn ServerHost,
    player: u128,
    knowledge: Knowledge,
) -> Result<(), String> {
    KNOWLEDGE
        .set(host, Holder::Player(player), knowledge.clone())
        .map_err(|error| format!("saving the knowledge: {error:?}"))?;
    save_backup(host, player, &knowledge);
    Ok(())
}

/// Sends the player everything their table shows, their own items and the cursor included.
fn show(host: &mut dyn ServerHost, player: u128) {
    let Some(table) = opened(player) else {
        return;
    };
    let knowledge = knowledge_of(host, player).unwrap_or_else(|why| {
        log_later(ConsoleLevel::Warn, why);
        Knowledge::default()
    });
    let values = server_values();
    let (star, pins) = match kept(host, player) {
        Ok(kept) => (socket(&*host, &kept).unwrap_or_default(), kept.pins),
        Err(why) => {
            log_later(ConsoleLevel::Warn, why);
            Default::default()
        }
    };
    let icon = |id: &String| {
        (knowledge.knows(id) && values.contains_key(id))
            .then(|| item_key(&*host, id).map(ItemStack::of))
            .flatten()
    };
    let mut items = vec![None, star];
    items.extend(pins.iter().map(icon));
    items.extend(table.listed.iter().map(icon));
    items.resize(PLACES, None);
    if let Err(error) = host.menu_set_items(player, table.window, items) {
        log_later(
            ConsoleLevel::Warn,
            format!("the table was not shown: {error:?}"),
        );
    }
}

/// What a stack gives when it burns: nothing without a value of its own.
fn worth(host: &dyn Host, value: fn(&str) -> Option<u64>, stack: &ItemStack) -> Option<u64> {
    let one = one_value(host, &value, stack)?;
    Some(one.saturating_mul(u64::from(stack.count())))
}

/// What a stack gives in the crucible. The Tome of Knowledge is learned even without a value.
fn burnt(host: &dyn Host, stack: &ItemStack) -> Option<u64> {
    let tome = || (stack.item().id(host) == rules::TOME).then_some(0);
    worth(host, server_value, stack).or_else(tome)
}

fn server_value(id: &str) -> Option<u64> {
    server_values().get(id).copied()
}

/// A click in an open table; false when the window is not a table's.
pub fn clicked(host: &mut dyn ServerHost, event: &MenuClickedEvent) -> bool {
    let Some(table) = opened(event.uuid).filter(|table| table.window == event.window) else {
        return false;
    };
    if !still_open(&*host, event.uuid, table.held) {
        held::close(host, event.uuid, event.window);
        return true;
    }
    let drag = answer(host, event, table).unwrap_or_else(|why| {
        log_later(
            ConsoleLevel::Info,
            format!("a click in the transmutation table was refused: {why}"),
        );
        Drag::default()
    });
    if let Ok(mut open) = OPEN.lock()
        && let Some(table) = open.get_mut(&event.uuid)
    {
        table.drag = drag;
    }
    show(host, event.uuid);
    true
}

fn answer(
    host: &mut dyn ServerHost,
    event: &MenuClickedEvent,
    table: Open,
) -> Result<Drag, String> {
    let at = usize::try_from(event.slot).ok();
    if let Some(at) = at.filter(|at| *at < PLACES) {
        // A drag shares a stack between the player's own slots only (`canDragTo`).
        if event.mode == 5 {
            return Ok(table.drag);
        }
        if at >= PINS {
            click_learned(host, event, &table, at)?;
            return Ok(Drag::default());
        }
    }
    let player = host.player(event.uuid).ok_or("no player")?;
    let star = star_of(host, event.uuid)?;

    // Where the click would put a stack that is worth nothing: the player is told. The tablet
    // of the open table goes nowhere.
    let own =
        |at: usize| clicks::inventory_slot(at - PLACES + clicks::BAG).filter(|n| *n != table.held);
    let burned = match (at, event.mode) {
        (Some(CRUCIBLE), 0) => {
            let menu = host.menu(event.uuid, event.window).ok_or("no menu")?;
            menu.cursor().stack(host)
        }
        (Some(CRUCIBLE), 2) => powers::in_slot(&*host, player, event.button as u32),
        (Some(at), 1) if at >= PLACES => {
            own(at).and_then(|n| powers::in_slot(&*host, player, n as u32))
        }
        _ => None,
    };
    // A Klein Star goes in the socket first, as it goes in ProjectE's own slots for it.
    let star_first = event.mode == 1
        && star.is_none()
        && burned.as_ref().and_then(klein::held).is_some()
        && at.is_some_and(|at| at >= PLACES);
    if let Some(stack) = &burned
        && !star_first
        && burnt(&*host, stack).is_none()
    {
        let id = stack.item().id(&*host).to_string();
        let inside = stacks_inside(&*host, stack).is_none_or(|inside| !inside.is_empty());
        let key = if inside && server_value(&id).is_some() {
            "no_value_inside"
        } else {
            "no_value"
        };
        let text = Text::translate(format!("{NS}.horizon.{key}"), vec![]);
        tell(host, event.uuid, text);
        return Ok(Drag::default());
    }

    // The rest is a click between the crucible, the socket, the player's items and the cursor.
    let [crucible, socket] = if star_first { [1, 0] } else { [0, 1] };
    let slot = match at {
        Some(at) if at >= PLACES => (at - PLACES + clicks::BAG) as i32,
        _ => event.slot,
    };
    let mut top = vec![None; clicks::BAG];
    top[socket] = star.clone();
    let click = (slot, event.button, event.mode);
    let player = event.uuid;
    let keep = |host: &mut dyn ServerHost, slots: &[Option<ItemStack>]| {
        if slots[2..].iter().any(Option::is_some) {
            return Err("there is no such place in the table".to_string());
        }
        let mut knowledge = knowledge_of(host, player)?;
        if let Some(stack) = &slots[crucible] {
            let gained = burnt(&*host, stack).ok_or("it is worth nothing")?;
            let id = stack.item().id(&*host).to_string();
            rules::learn(&mut knowledge, &id, gained);
        }
        let new = slots[socket].as_ref();
        if new != star.as_ref() {
            if let Some(new) = new {
                if klein::held(new).is_none() || new.count() != 1 {
                    return Err("only a Klein Star goes in the socket".to_string());
                }
                rules::learn(&mut knowledge, &new.item().id(&*host).to_string(), 0);
            }
            save_star(host, player, new)?;
        }
        save_knowledge(host, player, knowledge)
    };
    let (drag, _) = bags::own_click(host, event, table.held, table.drag, top, click, keep)?;
    Ok(drag)
}

/// A click on a learned item, listed or pinned.
fn click_learned(
    host: &mut dyn ServerHost,
    event: &MenuClickedEvent,
    table: &Open,
    at: usize,
) -> Result<(), String> {
    let mut kept = kept(host, event.uuid)?;
    let id = match at.checked_sub(LIST) {
        Some(n) => table.listed.get(n).cloned().unwrap_or_default(),
        None => kept.pins[at - PINS].clone(),
    };
    if id.is_empty() {
        return Ok(());
    }
    // A number key pins the item there, moves its pin, or takes it off.
    if event.mode == 2 {
        let Some(pin) = usize::try_from(event.button)
            .ok()
            .filter(|pin| *pin < PIN_COUNT)
        else {
            return Ok(());
        };
        pin_item(&mut kept.pins, &id, pin, at.checked_sub(PINS));
        return save_kept(host, event.uuid, kept);
    }
    let mut knowledge = knowledge_of(host, event.uuid)?;
    let value = server_value(&id).filter(|_| knowledge.knows(&id));
    let (Some(value), Some(key)) = (value, item_key(&*host, &id)) else {
        return Ok(());
    };
    let most = host.max_stack_size(key).unwrap_or(64).max(1);
    let player = event.uuid;
    match event.mode {
        // The stack made has a place of its own, and what the click takes out of it is paid:
        // what fits in the inventory with Shift, one or all of it on the ground with the drop
        // key. In creative the middle button copies it, for nothing.
        1 | 3 | 4 => {
            let count = match event.mode {
                3 => 1,
                _ => rules::affordable(&knowledge, value, most),
            };
            let Some(made) = ItemStack::new(key, count) else {
                return Ok(());
            };
            let mut top = vec![None; clicks::BAG];
            top[0] = Some(made);
            let keep = |host: &mut dyn ServerHost, slots: &[Option<ItemStack>]| {
                let left = slots[0].as_ref().map_or(0, ItemStack::count);
                if !rules::pay(&mut knowledge, value, count - left) {
                    return Err("it costs too much".to_string());
                }
                save_knowledge(host, player, knowledge)
            };
            let click = (0, event.button, event.mode);
            let none = Drag::default();
            bags::own_click(host, event, table.held, none, top, click, keep).map(drop)
        }
        // A click: one more in the hand, or as many as it holds with the right button. Two fast
        // clicks arrive as a click and a double click.
        0 | 6 => {
            let menu = host.menu(player, event.window).ok_or("no menu")?;
            let cursor = menu.cursor();
            let made = ItemStack::of(key);
            let carried = cursor.stack(host);
            // A hand with something else in it takes nothing. The game would put the item in the
            // inventory instead.
            if carried
                .as_ref()
                .is_some_and(|stack| !stack.is_stackable_with(&made))
            {
                return Ok(());
            }
            let room = most.saturating_sub(carried.map_or(0, |stack| stack.count()));
            let wanted = if event.button == 1 { room } else { room.min(1) };
            let count = rules::affordable(&knowledge, value, wanted);
            if count == 0 {
                return Ok(());
            }
            let item = ItemResource::of(&made);
            host.transaction(|host, tx| {
                if cursor.insert(host, tx, &item, count) != count {
                    return Err("the hand did not take it".to_string());
                }
                if !rules::pay(&mut knowledge, value, count) {
                    return Err("it costs too much".to_string());
                }
                save_knowledge(host, player, knowledge)
            })
        }
        _ => Ok(()),
    }
}

/// Pins `id` at `pin`, where it was pinned at `from` or nowhere. Pinned there already, it is
/// taken off.
fn pin_item(pins: &mut [String; PIN_COUNT], id: &str, pin: usize, from: Option<usize>) {
    let from = from.filter(|from| *from < PIN_COUNT);
    if from == Some(pin) {
        pins[pin].clear();
        return;
    }
    if let Some(from) = from {
        pins.swap(from, pin);
        return;
    }
    for old in pins.iter_mut().filter(|old| *old == id) {
        old.clear();
    }
    pins[pin] = id.to_string();
}

/// Empties the star of the socket in the table, or fills it.
fn move_emc(host: &mut dyn ServerHost, player: u128, fill: bool) -> Result<(), String> {
    let Some(star) = star_of(host, player)? else {
        return Ok(());
    };
    let mut knowledge = knowledge_of(host, player)?;
    let after = if fill {
        klein::charge(&star, knowledge.emc).map(|(after, moved)| {
            knowledge.emc -= moved;
            after
        })
    } else {
        klein::draw(&star, u64::MAX - knowledge.emc).map(|(after, moved)| {
            knowledge.emc += moved;
            after
        })
    };
    let Some(after) = after else {
        return Ok(());
    };
    host.transaction(|host, _tx| {
        save_star(host, player, Some(&after))?;
        save_knowledge(host, player, knowledge)
    })
}

/// The table forgets an item: it is no longer listed nor pinned. The EMC stays.
fn forget(host: &mut dyn ServerHost, player: u128, id: &str) -> Result<(), String> {
    let mut knowledge = knowledge_of(host, player)?;
    if !knowledge.forget(id) {
        if knowledge.full {
            let text = Text::translate(format!("{NS}.horizon.table.knows_all"), vec![]);
            tell(host, player, text);
        }
        return Ok(());
    }
    let mut kept = kept(host, player)?;
    // Without the tome, what was never learned is pinned no more.
    for pin in kept.pins.iter_mut().filter(|pin| !knowledge.knows(pin)) {
        pin.clear();
    }
    host.transaction(|host, _tx| {
        save_kept(host, player, kept)?;
        save_knowledge(host, player, knowledge)
    })
}

// ---------------------------------------------------------------------------------------------
// The player's side: the screen.
// ---------------------------------------------------------------------------------------------

const SCREEN: [f32; 2] = [256.0, 236.0];
/// The middle of the circle.
const MIDDLE: [f32; 2] = [66.0, 82.0];
const PIN_PLACES: [[f32; 2]; PIN_COUNT] = [
    [58.0, 34.0],
    [86.0, 46.0],
    [98.0, 74.0],
    [86.0, 102.0],
    [58.0, 114.0],
    [30.0, 102.0],
    [18.0, 74.0],
    [30.0, 46.0],
];
const LIST_AT: [f32; 2] = [121.0, 30.0];

/// Where a learned item is shown, by its slot in the menu.
fn learned_place(at: usize) -> [f32; 2] {
    match at.checked_sub(LIST) {
        Some(n) => {
            let (column, row) = ((n % COLUMNS) as f32, (n / COLUMNS) as f32);
            [LIST_AT[0] + 18.0 * column, LIST_AT[1] + 18.0 * row]
        }
        None => PIN_PLACES[at - PINS],
    }
}

const SEARCH: [f32; 4] = [120.0, 15.0, 94.0, 13.0];
const SORT: [f32; 4] = [215.0, 15.0, 12.0, 13.0];
const ONLY: [f32; 4] = [229.0, 15.0, 12.0, 13.0];
const BAR: [f32; 4] = [232.0, 30.0, 8.0, 106.0];
const STAR_BAR: [f32; 4] = [21.0, 165.0, 16.0, 2.0];
const DRAIN_BUTTON: [f32; 4] = [20.0, 170.0, 18.0, 13.0];
const FILL_BUTTON: [f32; 4] = [20.0, 185.0, 18.0, 13.0];
const FORGET_BOX: [f32; 4] = [218.0, 145.0, 18.0, 18.0];
const HELP: [f32; 4] = [218.0, 170.0, 18.0, 13.0];
const EMC_AREA: [f32; 4] = [15.0, 15.0, 102.0, 10.0];
/// The line under the EMC, over the first pin.
const NEWS_AT: f32 = 25.0;

const GOLD: u32 = 0xFFFF_D060;
const DIM: u32 = 0xFF8A_94A6;
const GREEN: u32 = 0xFF70_F088;
const RED: u32 = 0xFFFF_7058;

/// How long the things that happen are shown, in milliseconds.
const NEWS_TIME: u64 = 1300;
const COUNT_TIME: u64 = 600;
const LEARNED_TIME: u64 = 2200;
const FLIGHT_TIME: u64 = 550;
const BURN_TIME: u64 = 450;
const SPARK_TIME: u64 = 700;
/// How long the server may take to show what was asked for, or an item again that was taken.
const ANSWER_TIME: u64 = 400;
/// Two presses on one place within this time are a double click. The game's own limit is 250.
const AGAIN_TIME: u64 = 300;

/// The items' names in the player's language, folded for the search. Asked again at each opening,
/// a few at each tick.
static NAMES: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
const NAMES_PER_TICK: usize = 250;

/// The order and the filter, kept from one opening to the next.
static CHOICE: Mutex<(Sort, bool)> = Mutex::new((Sort::Dear, false));

/// The last thing that happened, said under the EMC.
struct News {
    since: u64,
    words: String,
    color: u32,
    /// The EMC gained, or paid when it is not `more`.
    emc: Option<(bool, u64)>,
}

/// The open screen.
struct View {
    widgets: Widgets,
    search: WidgetId,
    sort: Sort,
    /// Only what the EMC pays for.
    only: bool,
    /// The first row shown of `list`, and the part of a row the wheel turned.
    row: usize,
    wheel: f64,
    /// The scroll bar is held.
    held: bool,
    /// The button pressed last was for this view: its release is too.
    took: bool,
    list: Vec<String>,
    dirty: bool,
    sent: Option<Vec<String>>,
    /// When the server was last asked for something it shows in the list.
    asked: u64,
    known: Option<Knowledge>,

    // What moves.
    last: u64,
    /// The EMC the counter shows, on its way from what it showed when the player's changed.
    emc: f64,
    emc_from: f64,
    emc_since: u64,
    energy: f32,
    turned: f32,
    news: Option<News>,
    learned: Option<(u64, Vec<String>)>,
    burned: Option<(u64, ItemKey)>,
    /// When, and whether they fly to the middle.
    sparks: Option<(u64, bool)>,
    /// The item last carried or pointed at.
    touched: Option<ItemKey>,
    /// The pinned item clicked last: when, its slot and what it is.
    taken: Option<(u64, usize, ItemKey)>,
    /// The learned item pressed last and when, and whether it was pressed twice.
    pressed_last: Option<(u64, usize)>,
    again: bool,
}

static VIEW: Mutex<Option<View>> = Mutex::new(None);

/// The slot of the learned item under the pointer as the button went down or up: the only one a
/// click takes from. A double click on the player's own items gathers none of the others.
static AIMED: AtomicUsize = AtomicUsize::new(usize::MAX);

fn ui_sound(host: &dyn ClientHost, sound: &str, volume: f32, pitch: f32) {
    let mut play = SoundPlay::ui(sound);
    play.volume = volume;
    play.pitch = pitch;
    let _ = host.play_local_sound(&play, 0);
}

fn click_sound(host: &dyn ClientHost) {
    ui_sound(host, "minecraft:ui.button.click", 0.25, 1.0);
}

/// Whether this player's game shows a table.
pub fn on_screen(host: &dyn ClientHost) -> bool {
    host.current_screen()
        .and_then(|screen| screen.menu)
        .is_some_and(|menu| menu == menu_id())
}

fn emc_words(host: &dyn ClientHost, value: u64) -> String {
    match rules::short_form(value) {
        Some((n, number)) => host
            .translate(&format!("emc.{NS}.postfix.{n}"))
            .map_or(number.clone(), |words| words.replace("%1$s", &number)),
        None => rules::group_digits(value),
    }
}

impl View {
    fn new(now: u64) -> Self {
        let mut field = TextField::new([0.0, 0.0, 86.0, 9.0], 40);
        field.bordered = false;
        let mut widgets = Widgets::new();
        let search = widgets.add_text_field(field);
        let (sort, only) = CHOICE.lock().map(|choice| *choice).unwrap_or_default();
        Self {
            widgets,
            search,
            sort,
            only,
            row: 0,
            wheel: 0.0,
            held: false,
            took: false,
            list: Vec::new(),
            dirty: true,
            sent: None,
            asked: now,
            known: None,
            last: now,
            emc: 0.0,
            emc_from: 0.0,
            emc_since: 0,
            energy: 0.0,
            turned: 0.0,
            news: None,
            learned: None,
            burned: None,
            sparks: None,
            touched: None,
            taken: None,
            pressed_last: None,
            again: false,
        }
    }

    fn query(&self) -> &str {
        self.widgets
            .text_field(self.search)
            .map_or("", TextField::value)
    }

    fn searching(&self) -> bool {
        self.widgets.focused() == Some(self.search)
    }

    fn last_row(&self) -> usize {
        self.list.len().div_ceil(COLUMNS).saturating_sub(ROWS)
    }

    fn visible(&self) -> &[String] {
        let from = (self.row * COLUMNS).min(self.list.len());
        &self.list[from..(from + LISTED).min(self.list.len())]
    }

    fn own_emc(&self) -> u64 {
        self.known.as_ref().map_or(0, |known| known.emc)
    }

    fn scroll_to(&mut self, row: usize) {
        self.row = row.min(self.last_row());
    }

    /// The bar's handle: its top and its height.
    fn handle(&self) -> [f32; 2] {
        let [_, y, _, h] = BAR;
        let last = self.last_row();
        if last == 0 {
            return [y, h];
        }
        let high = (h * ROWS as f32 / (last + ROWS) as f32).max(12.0);
        [y + (h - high) * self.row as f32 / last as f32, high]
    }

    fn drag_bar(&mut self, y: f32) {
        let [_, top, _, h] = BAR;
        let [_, high] = self.handle();
        let part = ((y - top - high / 2.0) / (h - high).max(1.0)).clamp(0.0, 1.0);
        self.scroll_to((part * self.last_row() as f32).round() as usize);
    }

    fn choose(&mut self, sort: Sort, only: bool) {
        (self.sort, self.only) = (sort, only);
        self.dirty = true;
        self.row = 0;
        if let Ok(mut choice) = CHOICE.lock() {
            *choice = (sort, only);
        }
    }

    /// The player's knowledge as their game has it now: what changed is shown.
    fn learn(&mut self, host: &dyn ClientHost, now: &Knowledge) {
        if self.known.as_ref() == Some(now) {
            return;
        }
        let time = host.millis();
        let Some(old) = self.known.replace(now.clone()) else {
            self.emc = now.emc as f64;
            self.emc_from = self.emc;
            self.dirty = true;
            return;
        };
        self.dirty |= self.only || old.learned != now.learned;
        let changed = now.emc.abs_diff(old.emc);
        if changed > 0 {
            let more = now.emc > old.emc;
            let (sign, color) = if more { ("+", GREEN) } else { ("−", RED) };
            let sum = self.sum(time, more).saturating_add(changed);
            self.news = Some(News {
                since: time,
                words: format!("{sign}{}", emc_words(host, sum)),
                color,
                emc: Some((more, sum)),
            });
            (self.emc_from, self.emc_since) = (self.emc, time);
            self.sparks = Some((time, more));
            self.energy = (self.energy + 0.6).min(1.0);
            if more && let Some(item) = self.touched {
                self.burned = Some((time, item));
            }
            let pitch = if more { 0.8 } else { 1.3 };
            ui_sound(host, "minecraft:block.amethyst_block.chime", 0.5, pitch);
        }
        let new: Vec<String> = now.learned.difference(&old.learned).cloned().collect();
        if !new.is_empty() {
            self.learned = Some((time, new));
            self.energy = 1.0;
            ui_sound(host, "minecraft:block.enchantment_table.use", 0.6, 1.1);
        } else if old.learned.len() > now.learned.len() {
            let words = host.translate(&format!("{NS}.horizon.table.forgotten"));
            self.news = Some(News {
                since: time,
                words: words.unwrap_or_default(),
                color: RED,
                emc: None,
            });
            ui_sound(host, "minecraft:block.fire.extinguish", 0.3, 1.4);
        }
    }

    /// The EMC the news on show already tells of: clicks one after the other add up in it.
    fn sum(&self, now: u64, more: bool) -> u64 {
        self.news
            .as_ref()
            .filter(|news| progress(now, news.since, NEWS_TIME).is_some())
            .and_then(|news| news.emc)
            .filter(|(was_more, _)| *was_more == more)
            .map_or(0, |(_, emc)| emc)
    }

    /// Moves the counter on. It gets there whatever the way, and slows down at the end.
    fn count(&mut self, now: u64) {
        let left = 1.0 - progress(now, self.emc_since, COUNT_TIME).unwrap_or(1.0);
        let part = f64::from(1.0 - left * left * left);
        self.emc = self.emc_from + (self.own_emc() as f64 - self.emc_from) * part;
    }

    /// The EMC the counter shows: to the unit once it no longer moves.
    fn shown_emc(&self, now: u64) -> u64 {
        match progress(now, self.emc_since, COUNT_TIME) {
            Some(_) => self.emc as u64,
            None => self.own_emc(),
        }
    }

    fn list_again(&mut self, names: &HashMap<String, String>) {
        self.dirty = false;
        let Some(known) = &self.known else {
            return;
        };
        let most = if self.only { known.emc } else { u64::MAX };
        let values = client_values();
        let learned = known.all(values.keys()).filter_map(|id| {
            let name = names.get(id).map_or("", String::as_str);
            values.get(id).map(|value| (id.as_str(), *value, name))
        });
        self.list = rules::listed(learned, self.query(), self.sort, most);
        self.scroll_to(self.row);
    }
}

/// Asks the names of a few of the items the player learned; true when it found new ones.
fn ask_names(
    host: &dyn ClientHost,
    known: &Knowledge,
    names: &mut HashMap<String, String>,
) -> bool {
    let values = client_values();
    let missing: Vec<&String> = known
        .all(values.keys())
        .filter(|id| !names.contains_key(*id))
        .take(NAMES_PER_TICK)
        .collect();
    for id in &missing {
        let name = item_key(host, id).map(|key| host.hover_name(&ItemStack::of(key)));
        names.insert((*id).clone(), rules::fold(&name.unwrap_or_default()));
    }
    !missing.is_empty()
}

/// Each client tick, after the player's knowledge was read again.
pub fn client_tick(host: &mut dyn ClientHost) {
    let (Ok(mut view), Ok(mut names)) = (VIEW.lock(), NAMES.lock()) else {
        return;
    };
    if !on_screen(&*host) {
        *view = None;
        *names = None;
        return;
    }
    let view = view.get_or_insert_with(|| View::new(host.millis()));
    let names = names.get_or_insert_with(HashMap::new);
    // A player who never used a table knows nothing yet.
    let nothing = Knowledge::default();
    if let Ok(known) = CLIENT_KNOWLEDGE.read() {
        let known = known.as_ref().unwrap_or(&nothing);
        view.learn(&*host, known);
        if ask_names(&*host, known, names) {
            view.dirty |= view.sort == Sort::Name || !view.query().is_empty();
        }
    }
    if view.dirty {
        view.list_again(names);
    }
    let visible = view.visible().to_vec();
    if view.sent.as_ref() != Some(&visible)
        && let Some(token) = SEND_VIEW.get()
        && token
            .send(
                host,
                &TableView {
                    ids: visible.clone(),
                },
            )
            .is_ok()
    {
        view.sent = Some(visible);
        view.asked = host.millis();
    }
}

/// `argb` with its alpha multiplied by `part`.
fn faded(argb: u32, part: f32) -> u32 {
    let alpha = ((argb >> 24) as f32 * part.clamp(0.0, 1.0)) as u32;
    argb & 0x00FF_FFFF | alpha << 24
}

/// How far something begun at `start` is, from 0 to 1, for as long as it lasts.
fn progress(now: u64, start: u64, time: u64) -> Option<f32> {
    let part = now.saturating_sub(start) as f32 / time as f32;
    (part < 1.0).then_some(part)
}

/// A square picture of `size` GUI pixels turned about `middle`.
fn turned_picture(
    draw: &mut dyn DrawContext,
    name: &str,
    [x, y]: [f32; 2],
    size: f32,
    angle: f32,
    tint: u32,
) {
    let (sin, cos) = angle.sin_cos();
    let half = size / 2.0;
    let corners = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]].map(|[a, b]: [f32; 2]| {
        let (a, b) = (a * half, b * half);
        [x + a * cos - b * sin, y + a * sin + b * cos]
    });
    let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    draw.sprite_quad(&format!("{NS}:container/{name}"), corners, uv, Some(tint));
}

/// A round light, strongest in its middle.
fn glow(draw: &mut dyn DrawContext, middle: [f32; 2], radius: f32, argb: u32) {
    const SIDES: usize = 24;
    let at = |n: usize| {
        let angle = n as f32 / SIDES as f32 * std::f32::consts::TAU;
        GuiVertex {
            pos: [
                middle[0] + radius * angle.cos(),
                middle[1] + radius * angle.sin(),
            ],
            argb: argb & 0x00FF_FFFF,
        }
    };
    let center = GuiVertex { pos: middle, argb };
    let sides: Vec<_> = (0..SIDES).map(|n| [center, at(n), at(n + 1)]).collect();
    draw.triangles(&sides);
}

fn frame(draw: &mut dyn DrawContext, [x, y, w, h]: [f32; 4], argb: u32) {
    draw.fill([x, y, w, 1.0], argb);
    draw.fill([x, y + h - 1.0, w, 1.0], argb);
    draw.fill([x, y + 1.0, 1.0, h - 2.0], argb);
    draw.fill([x + w - 1.0, y + 1.0, 1.0, h - 2.0], argb);
}

/// The view's place on the screen and the pointer in it.
struct Place {
    origin: [f32; 2],
    pointer: [f32; 2],
}

impl Place {
    fn new(host: &dyn ClientHost, origin: [f32; 2]) -> Self {
        let [x, y] = host.cursor();
        Self {
            origin,
            pointer: [x - origin[0], y - origin[1]],
        }
    }

    fn at(&self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        [self.origin[0] + x, self.origin[1] + y, w, h]
    }

    fn point(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        [self.origin[0] + x, self.origin[1] + y]
    }

    /// A button's box; whether the pointer is on it.
    fn button(&self, draw: &mut dyn DrawContext, rect: [f32; 4], lit: bool) -> bool {
        let over = inside(self.pointer, rect);
        let [x, y, w, h] = self.at(rect);
        let back = if over { 0xFF5A_667E } else { 0xFF34_3B4A };
        draw.fill([x, y, w, h], back);
        let edge = match (lit, over) {
            (true, _) => 0xFFE0_B048,
            (false, true) => 0xFFC8_D0E0,
            _ => 0xFF62_6C7E,
        };
        frame(draw, [x, y, w, h], edge);
        if over {
            draw.request_cursor(CursorShape::PointingHand);
        }
        over
    }
}

/// An arrow of rows of pixels, up or down, 7 wide and 6 high.
fn arrow(draw: &mut dyn DrawContext, [x, y]: [f32; 2], up: bool, argb: u32) {
    for (n, half) in [0.0, 1.0, 2.0, 3.0].into_iter().enumerate() {
        let n = n as f32;
        let row = if up { n } else { 5.0 - n };
        draw.fill([x + 3.0 - half, y + row, 1.0 + 2.0 * half, 1.0], argb);
    }
    let stem = if up { 4.0 } else { 0.0 };
    draw.fill([x + 2.0, y + stem, 3.0, 2.0], argb);
}

impl View {
    /// Everything under the items.
    fn draw(&mut self, host: &dyn ClientHost, draw: &mut dyn DrawContext, place: &Place) {
        let now = host.millis();
        let passed = now.saturating_sub(self.last).min(200) as f32;
        self.last = now;
        self.energy *= 0.5f32.powf(passed / 500.0);
        self.turned = (self.turned + passed * (0.000_18 + 0.006 * self.energy))
            % (4.0 * std::f32::consts::TAU);
        self.count(now);

        self.draw_circle(draw, place, now);
        self.draw_emc(host, draw, place, now);
        self.draw_search(host, draw, place);
        self.draw_bar(draw, place);
        self.draw_sides(host, draw, place);
    }

    fn draw_circle(&self, draw: &mut dyn DrawContext, place: &Place, now: u64) {
        let middle = place.point(MIDDLE);
        let energy = self.energy;
        let breath = (now as f32 / 900.0).sin() * 0.08;
        let light = faded(0xFFFF_6428, 0.16 + breath * 0.5 + energy * 0.55);
        glow(draw, middle, 50.0, light);
        let tint = faded(0xFFFF_FFFF, 0.85 + breath + energy * 0.2);
        let outer = -self.turned;
        turned_picture(draw, "transmutation_ring_outer", middle, 128.0, outer, tint);
        let inner = self.turned * 1.75;
        turned_picture(draw, "transmutation_ring_inner", middle, 64.0, inner, tint);
        if let Some((start, home)) = self.sparks
            && let Some(part) = progress(now, start, SPARK_TIME)
        {
            for n in 0..18 {
                let n = n as f32;
                let way = if home { 1.0 - part } else { part };
                let far = 10.0 + (30.0 + n % 5.0 * 3.0) * way;
                let angle = n * 2.4 + part * 3.0;
                let size = 1.0 + (n % 2.0);
                let at = [
                    middle[0] + far * angle.cos() - size / 2.0,
                    middle[1] + far * angle.sin() - size / 2.0,
                ];
                let color = if home { 0xFFFF_C850 } else { 0xFFFF_7040 };
                draw.fill([at[0], at[1], size, size], faded(color, 1.5 - 1.5 * part));
            }
        }
        draw_picture(draw, "transmutation_front", place.origin, SCREEN);
        glow(
            draw,
            middle,
            9.0,
            faded(0xFFFF_9030, 0.35 + breath + energy * 0.65),
        );
        if let Some((start, item)) = self.burned
            && let Some(part) = progress(now, start, BURN_TIME)
        {
            let size = 16.0 * (1.0 - part * part);
            let at = [middle[0] - size / 2.0, middle[1] - size / 2.0];
            draw.item(item, at, size);
        }
    }

    fn draw_emc(
        &mut self,
        host: &dyn ClientHost,
        draw: &mut dyn DrawContext,
        place: &Place,
        now: u64,
    ) {
        let mut centred = |words: &str, y: f32, color: u32| {
            let wide = draw.text_width(words);
            let scale = (EMC_AREA[2] / wide.max(1.0)).min(1.0);
            let at = place.point([MIDDLE[0] - wide * scale / 2.0, y]);
            draw.text_scaled(words, at, color, true, scale);
        };
        let words = format!("{} EMC", emc_words(host, self.shown_emc(now)));
        centred(&words, 16.0, GOLD);
        // What just happened is said under it, where nothing else is drawn.
        let news = self.news.as_ref().and_then(|news| {
            let part = progress(now, news.since, NEWS_TIME)?;
            Some((news, part))
        });
        if let Some((news, part)) = news {
            centred(&news.words, NEWS_AT, faded(news.color, 4.0 - 4.0 * part));
        }
        let told = news.is_some();

        // Or what the carried stack would give, over the crucible.
        let Some(menu) = host.screen_menu() else {
            return;
        };
        let hovered = menu.hovered_slot(host);
        let carried = menu.carried(host).flatten();
        let pointed = hovered.and_then(|at| menu.slot(host, at).flatten());
        if let Some(stack) = carried.as_ref().or(pointed.as_ref()) {
            self.touched = Some(stack.item());
        }
        if let (Some(CRUCIBLE), Some(stack), false) = (hovered, &carried, told) {
            let (words, color) = match worth(host, client_value, stack) {
                Some(emc) => (format!("+{}", emc_words(host, emc)), GREEN),
                None => {
                    let words = host.translate(&format!("{NS}.horizon.table.worthless"));
                    (words.unwrap_or_default(), RED)
                }
            };
            let left = MIDDLE[0] - draw.text_width(&words) / 2.0;
            draw.text(&words, place.point([left, NEWS_AT]), color, true);
        }
        for (n, [x, y]) in PIN_PLACES.into_iter().enumerate() {
            if menu.slot(host, PINS + n).flatten().is_none() {
                let at = place.point([x + 5.0, y + 4.0]);
                draw.text(&(n + 1).to_string(), at, 0x60FF_D890, false);
            }
        }
        let star = menu.slot(host, SOCKET).flatten();
        let full = star.as_ref().and_then(|star| {
            Some(klein::held(star)? as f32 / klein::capacity(star.item())? as f32)
        });
        if let Some(full) = full {
            let [x, y, w, h] = place.at(STAR_BAR);
            draw.fill([x, y, w, h], 0xFF0C_0E15);
            draw.fill([x, y, w * full.min(1.0), h], GOLD);
        }
        for (rect, up) in [(DRAIN_BUTTON, true), (FILL_BUTTON, false)] {
            place.button(draw, rect, false);
            let color = match (star.is_some(), up) {
                (false, _) => DIM,
                (true, true) => GREEN,
                (true, false) => GOLD,
            };
            arrow(draw, place.point([rect[0] + 5.5, rect[1] + 3.5]), up, color);
        }
    }

    fn draw_search(&mut self, host: &dyn ClientHost, draw: &mut dyn DrawContext, place: &Place) {
        let focused = self.searching();
        if focused || inside(place.pointer, SEARCH) {
            let edge = if focused { 0xFFE0_B048 } else { 0xFF9A_A4B8 };
            frame(draw, place.at(SEARCH), edge);
            if !focused {
                draw.request_cursor(CursorShape::Ibeam);
            }
        }
        let [x, y] = place.point([SEARCH[0] + 4.0, SEARCH[1] + 3.0]);
        if self.query().is_empty() && !focused {
            let words = host
                .translate(&format!("{NS}.horizon.table.search"))
                .unwrap_or_default();
            draw.text(&words, [x, y], DIM, false);
        }
        if let Some(field) = self.widgets.text_field_mut(self.search) {
            field.rect = [x, y, 86.0, 9.0];
        }
        let _ = self.widgets.draw(draw, host, host.cursor());

        place.button(draw, SORT, false);
        let [x, y] = place.point([SORT[0] + 2.0, SORT[1] + 3.0]);
        match self.sort {
            Sort::Name => draw.text("A", [x + 1.5, y], GOLD, false),
            sort => {
                for n in 0..4u8 {
                    let n = f32::from(n);
                    let long = if sort == Sort::Dear {
                        8.0 - 2.0 * n
                    } else {
                        2.0 + 2.0 * n
                    };
                    draw.fill([x, y + 2.0 * n, long, 1.0], GOLD);
                }
            }
        }
        place.button(draw, ONLY, self.only);
        // A check mark.
        let color = if self.only { GREEN } else { DIM };
        let [x, y] = place.point([ONLY[0] + 2.0, ONLY[1] + 3.0]);
        for (n, down) in [3.0, 4.0, 5.0, 4.0, 3.0, 2.0, 1.0, 0.0]
            .into_iter()
            .enumerate()
        {
            draw.fill([x + n as f32, y + down, 1.0, 2.0], color);
        }
    }

    fn draw_bar(&self, draw: &mut dyn DrawContext, place: &Place) {
        let [y, high] = self.handle();
        let [x, _, w, _] = BAR;
        let still = self.last_row() == 0;
        let color = match (still, self.held || inside(place.pointer, BAR)) {
            (true, _) => 0xFF2A_303C,
            (_, true) => 0xFFFF_D060,
            _ => 0xFFB0_8840,
        };
        let [x, y, w, h] = place.at([x + 1.0, y + 1.0, w - 2.0, high - 2.0]);
        draw.fill([x, y, w, h], color);
        if !still {
            draw.fill([x, y, w, 1.0], 0x60FF_FFFF);
            draw.fill([x, y + h - 1.0, w, 1.0], 0x6000_0000);
        }
    }

    /// The place to forget an item, and the help.
    fn draw_sides(&self, _host: &dyn ClientHost, draw: &mut dyn DrawContext, place: &Place) {
        let over = inside(place.pointer, FORGET_BOX);
        let [x, y, w, h] = place.at(FORGET_BOX);
        if over {
            draw.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], 0x60FF_5040);
        }
        let color = if over { 0xFFFF_9080 } else { 0xFFC8_4438 };
        for n in 0..8u8 {
            let n = f32::from(n);
            draw.fill([x + 5.0 + n, y + 5.0 + n, 1.5, 1.0], color);
            draw.fill([x + 12.0 - n, y + 5.0 + n, 1.5, 1.0], color);
        }
        place.button(draw, HELP, false);
        draw.text(
            "?",
            place.point([HELP[0] + 6.5, HELP[1] + 3.0]),
            GOLD,
            false,
        );
    }

    /// What goes over the items: what can't be paid is darker, and the news.
    fn draw_over(&self, host: &dyn ClientHost, draw: &mut dyn DrawContext, place: &Place) {
        let now = host.millis();
        let emc = self.own_emc();
        let cell = |n: usize| place.point(learned_place(LIST + n));
        let menu = host.screen_menu();
        // While the server's answer is on its way, a place of the list may still show another
        // item, or none: then the item asked for is drawn there.
        let waits = progress(now, self.asked, ANSWER_TIME).is_some()
            || self.sent.as_deref() != Some(self.visible());
        for (n, id) in self.visible().iter().enumerate() {
            let there = match &menu {
                Some(menu) if waits => menu
                    .slot(host, LIST + n)
                    .flatten()
                    .map(|stack| stack.item().id(host).to_string()),
                _ => Some(id.clone()),
            };
            let [x, y] = cell(n);
            if there.is_none()
                && let Some(item) = item_key(host, id)
            {
                draw.item(item, [x, y], 16.0);
            }
            if client_value(there.as_ref().unwrap_or(id)).is_some_and(|value| value > emc) {
                draw.fill([x, y, 16.0, 16.0], 0xB412_141C);
            }
        }
        if let Some(menu) = menu {
            // The player's game empties the place of an item it takes until the server answers.
            if let Some((start, at, item)) = self.taken
                && progress(now, start, ANSWER_TIME).is_some()
                && menu.slot(host, at).flatten().is_none()
            {
                draw.item(item, place.point(learned_place(at)), 16.0);
            }
            for (n, at) in PIN_PLACES.into_iter().enumerate() {
                let Some(stack) = menu.slot(host, PINS + n).flatten() else {
                    continue;
                };
                let value = client_value(&stack.item().id(host).to_string());
                if value.is_some_and(|value| value > emc) {
                    let [x, y] = place.point(at);
                    draw.fill([x, y, 16.0, 16.0], 0xB412_141C);
                }
            }
        }
        if self.list.is_empty() && self.known.is_some() {
            let learned = self.known.as_ref().is_some_and(|k| !k.learned.is_empty());
            let key = if learned { "no_result" } else { "nothing" };
            let words = host
                .translate(&format!("{NS}.horizon.table.{key}"))
                .unwrap_or_default();
            for (n, line) in words.split('\n').enumerate() {
                let left = LIST_AT[0] + 53.0 - draw.text_width(line) / 2.0;
                let at = place.point([left, LIST_AT[1] + 40.0 + 11.0 * n as f32]);
                draw.text(line, at, 0xFFF0_E8D8, true);
            }
        }
        if let Some((start, ids)) = &self.learned {
            self.draw_learned(host, draw, place, now.saturating_sub(*start), ids, cell);
        }
    }

    /// The letters of "learned" turn around the crucible, and what was learned flies to its
    /// place in the list.
    fn draw_learned(
        &self,
        host: &dyn ClientHost,
        draw: &mut dyn DrawContext,
        place: &Place,
        passed: u64,
        ids: &[String],
        cell: impl Fn(usize) -> [f32; 2],
    ) {
        let middle = place.point(MIDDLE);
        if let Some(part) = progress(passed, 0, LEARNED_TIME) {
            let words = host
                .translate(&format!("{NS}.horizon.table.learned"))
                .unwrap_or_default();
            let count = words.chars().count().max(1) as f32;
            let light = faded(0xFFFF_E890, (part * 8.0).min(3.0 - 3.0 * part));
            for (n, letter) in words.chars().enumerate() {
                let angle = (n as f32 / count + part * 0.6 - 0.45) * std::f32::consts::TAU;
                let far = 22.0 + 2.0 * (part * 12.0 + n as f32).sin();
                let letter = letter.to_string();
                let at = [
                    middle[0] + far * angle.cos() - draw.text_width(&letter) / 2.0,
                    middle[1] + far * angle.sin() - 4.0,
                ];
                draw.text(&letter, at, light, true);
            }
        }
        for id in ids.iter().take(4) {
            let home = self.visible().iter().position(|shown| shown == id);
            let to = home.map_or(place.point([LIST_AT[0] + 45.0, LIST_AT[1] + 45.0]), &cell);
            if let Some(part) = progress(passed, 0, FLIGHT_TIME) {
                let part = part * part * (3.0 - 2.0 * part);
                let from = [middle[0] - 8.0, middle[1] - 8.0];
                let at = [
                    from[0] + (to[0] - from[0]) * part,
                    from[1] + (to[1] - from[1]) * part - 24.0 * (part * std::f32::consts::PI).sin(),
                ];
                if let Some(item) = item_key(host, id) {
                    draw.item(item, at, 16.0);
                }
            } else if home.is_some()
                && let Some(part) = progress(passed, FLIGHT_TIME, LEARNED_TIME - FLIGHT_TIME)
            {
                draw.fill([to[0], to[1], 16.0, 16.0], faded(0x90FF_E070, 1.0 - part));
            }
        }
    }

    /// Notes the learned item under the pointer, about to be taken: its slot.
    fn aim(&mut self, host: &dyn ClientHost) -> Option<usize> {
        let menu = host.screen_menu();
        let at = menu
            .as_ref()
            .and_then(|menu| menu.hovered_slot(host))
            .filter(|at| (PINS..PLACES).contains(at));
        AIMED.store(at.unwrap_or(usize::MAX), Ordering::Relaxed);
        if let (Some(menu), Some(at)) = (menu, at)
            && let Some(stack) = menu.slot(host, at).flatten()
        {
            let now = host.millis();
            if at >= LIST {
                self.asked = now;
            } else {
                self.taken = Some((now, at, stack.item()));
            }
        }
        at
    }

    /// A press on the learned item at `at`, if on any.
    fn press(&mut self, now: u64, at: Option<usize>, button: i32) {
        let before = self.pressed_last.take();
        self.again = button == 0
            && before.is_some_and(|(then, was)| {
                Some(was) == at && now.saturating_sub(then) < AGAIN_TIME
            });
        self.pressed_last = at.map(|at| (now, at));
    }

    /// A press on what only the player's game knows; true when it took it.
    fn pressed(
        &mut self,
        host: &dyn ClientHost,
        place: &Place,
        button: i32,
        modifiers: u32,
    ) -> bool {
        let at = place.pointer;
        if inside(at, SEARCH) {
            if button == 1
                && let Some(field) = self.widgets.text_field_mut(self.search)
            {
                field.set_value("");
                (self.dirty, self.row) = (true, 0);
            }
            // The whole box counts, not only its line of text.
            let [x, y] = place.point([SEARCH[0] + 4.0, SEARCH[1] + 4.0]);
            let x = host.cursor()[0].clamp(x, x + 85.0);
            self.widgets.mouse_pressed(host, [x, y], 0, modifiers);
            return true;
        }
        self.widgets.set_focus(host, None);
        let step = button == 0 || button == 1;
        if step && inside(at, SORT) {
            self.choose(self.sort.next(), self.only);
        } else if step && inside(at, ONLY) {
            self.choose(self.sort, !self.only);
        } else if button == 0 && inside(at, BAR) {
            self.held = true;
            self.drag_bar(at[1]);
            return true;
        } else {
            return false;
        }
        click_sound(host);
        true
    }

    fn tooltip(&self, host: &dyn ClientHost, at: [f32; 2]) -> Vec<String> {
        let words = |key: &str| {
            host.translate(&format!("{NS}.horizon.table.{key}"))
                .unwrap_or_default()
        };
        let lines = |keys: &[&str]| keys.iter().map(|key| words(key)).collect();
        let near = |[x, y]: [f32; 2]| inside(at, [x - 1.0, y - 1.0, 18.0, 18.0]);
        if near([MIDDLE[0] - 8.0, MIDDLE[1] - 8.0]) {
            lines(&["crucible", "crucible.all", "crucible.one"])
        } else if let Some(n) = PIN_PLACES.into_iter().position(near) {
            let key = (n + 1).to_string();
            vec![words("pin"), words("pin.how").replace("%1$s", &key)]
        } else if inside(at, [20.0, 145.0, 18.0, 18.0]) {
            lines(&["socket", "socket.how"])
        } else if inside(at, DRAIN_BUTTON) {
            lines(&["drain"])
        } else if inside(at, FILL_BUTTON) {
            lines(&["fill"])
        } else if inside(at, FORGET_BOX) {
            lines(&["forget", "forget.how"])
        } else if inside(at, SORT) {
            let now = match self.sort {
                Sort::Dear => "sort.dear",
                Sort::Cheap => "sort.cheap",
                Sort::Name => "sort.name",
            };
            lines(&["sort", now])
        } else if inside(at, ONLY) {
            lines(&["only", if self.only { "only.on" } else { "only.off" }])
        } else if inside(at, SEARCH) && !self.searching() {
            lines(&["search.how", "search.clear"])
        } else if inside(at, BAR) {
            let learned = self
                .known
                .as_ref()
                .map_or(0, |known| known.all(client_values().keys()).count());
            let count = |key: &str, n: usize| words(key).replace("%1$s", &n.to_string());
            vec![count("count", learned), count("listed", self.list.len())]
        } else if inside(at, EMC_AREA) {
            vec![format!("{} EMC", rules::group_digits(self.own_emc()))]
        } else if inside(at, HELP) {
            (1..=8).map(|n| words(&format!("help.{n}"))).collect()
        } else {
            Vec::new()
        }
    }
}

/// The lines a learned item's tooltip gets in the table: how many the EMC pays for, and the keys.
pub fn tooltip(host: &dyn ClientHost, event: &mut ItemTooltipEvent<'_>, value: u64) {
    if !on_screen(host) {
        return;
    }
    let hovered = host.screen_menu().and_then(|menu| menu.hovered_slot(host));
    let Some(at) = hovered.filter(|at| (PINS..PLACES).contains(at)) else {
        return;
    };
    let emc = CLIENT_KNOWLEDGE
        .read()
        .ok()
        .and_then(|known| known.as_ref().map(|known| known.emc))
        .unwrap_or(0);
    let can = emc / value.max(1);
    let line = |color: &str, key: &str, with: Vec<Text>| {
        let text = Text::translate(format!("{NS}.horizon.table.{key}"), with);
        (plain(color, text), u32::MAX)
    };
    if can > 0 {
        let many = Text::literal(rules::group_digits(can));
        event.lines.push(line("aqua", "can_make", vec![many]));
    } else {
        let lacks = Text::literal(rules::group_digits(value - emc));
        event.lines.push(line("red", "lacks", vec![lacks]));
    }
    event.lines.push(line("dark_gray", "keys.take", vec![]));
    let key = if at < LIST { "keys.unpin" } else { "keys.pin" };
    event.lines.push(line("dark_gray", key, vec![]));
}

struct TableMenu;

#[mod_api::horizon_part]
impl MenuPart for TableMenu {
    /// The crucible takes what has a value, the socket a Klein Star, the rest nothing. A drag
    /// leaves them out, and a shift-click puts a star in the free socket first.
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main {
            let star = klein::held(event.stack).is_some();
            let to_socket = star
                && held::doing(Act::Shift)
                && event.context.slot(MenuContainer::Main, SOCKET).is_none();
            event.may_place = !held::doing(Act::Drag)
                && match event.slot {
                    CRUCIBLE => !to_socket && one_value(host, &client_value, event.stack).is_some(),
                    SOCKET => star,
                    _ => false,
                };
        }
        let tablet = is_tablet(host, event.stack);
        held::rules(event, tablet);
    }

    /// The player's own game doesn't take what the server will refuse to make.
    fn menu_slot_pickup(&self, host: &dyn Host, event: &mut MenuSlotPickupEvent<'_>) {
        held::pickup(event);
        // The second of two fast clicks makes one more. The game would gather the player's own
        // items of that kind instead, or make a stack of each place that shows it.
        if held::doing(Act::Again) {
            event.may_pickup = false;
        }
        if event.container != MenuContainer::Main || !(PINS..PLACES).contains(&event.slot) {
            return;
        }
        // A number key pins the item: it doesn't go to the hotbar, not even for a moment.
        if held::doing(Act::Key) || event.slot != AIMED.load(Ordering::Relaxed) {
            event.may_pickup = false;
            return;
        }
        let emc = CLIENT_KNOWLEDGE
            .read()
            .ok()
            .and_then(|known| known.as_ref().map(|known| known.emc));
        let value = client_value(&event.stack.item().id(host).to_string());
        if let (Some(emc), Some(value)) = (emc, value)
            && value > emc
        {
            event.may_pickup = false;
        }
    }

    fn menu_screen(
        &self,
        _host: &dyn ClientHost,
        _event: &mut MenuScreenEvent<'_>,
    ) -> Option<Screen> {
        let [width, height] = SCREEN;
        let mut slots = vec![slot(MIDDLE[0] - 8.0, MIDDLE[1] - 8.0), slot(21.0, 146.0)];
        slots.extend((PINS..PLACES).map(|at| Some(learned_place(at))));
        Some(Screen {
            width,
            height,
            slots,
            inventory_y: 145.0,
            inventory_x: 47.0,
            own_labels: true,
            own_background: true,
            ..Default::default()
        })
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut MenuScreenDrawEvent<'_>) {
        draw_picture(event.draw, "transmutation_table", event.origin, SCREEN);
        if let Ok(mut view) = VIEW.lock()
            && let Some(view) = view.as_mut()
        {
            view.draw(host, event.draw, &Place::new(host, event.origin));
        } else {
            draw_picture(event.draw, "transmutation_front", event.origin, SCREEN);
        }
    }

    fn menu_screen_click(
        &self,
        host: &dyn ClientHost,
        event: &mut MenuScreenClickEvent<'_>,
    ) -> Option<i32> {
        let buttons = [
            (DRAIN_BUTTON, DRAIN),
            (FILL_BUTTON, FILL),
            (FORGET_BOX, FORGET),
        ];
        let (_, id) = buttons
            .into_iter()
            .find(|(rect, _)| inside(event.at, *rect))?;
        click_sound(host);
        // What the star gives is not the item last pointed at burning.
        if id == DRAIN
            && let Ok(mut view) = VIEW.lock()
            && let Some(view) = view.as_mut()
        {
            view.touched = None;
        }
        Some(id)
    }

    fn menu_screen_tooltip(&self, host: &dyn ClientHost, event: &mut MenuScreenTooltipEvent<'_>) {
        if let Ok(view) = VIEW.lock()
            && let Some(view) = view.as_ref()
        {
            event.lines.extend(view.tooltip(host, event.at));
        }
    }

    fn menu_button_click(&self, host: &mut dyn ServerHost, event: &mut MenuButtonClickEvent<'_>) {
        let player = event.context.player;
        if opened(player).is_none() {
            return;
        }
        let done = match (event.context.id, event.carried.as_ref()) {
            (DRAIN, _) => move_emc(host, player, false),
            (FILL, _) => move_emc(host, player, true),
            (FORGET, Some(stack)) => {
                let id = stack.item().id(&*host).to_string();
                forget(host, player, &id)
            }
            _ => return,
        };
        if let Err(why) = done {
            log_later(
                ConsoleLevel::Warn,
                format!("a button of the transmutation table: {why}"),
            );
        }
        if let Ok(mut open) = OPEN.lock()
            && let Some(table) = open.get_mut(&player)
        {
            table.stale = true;
        }
    }
}

// The screen's hooks, called by the mod's own.

fn with_view<T>(screen: &ScreenView<'_>, act: impl FnOnce(&mut View) -> T) -> Option<T> {
    if screen.menu != Some(menu_id().as_str()) {
        return None;
    }
    VIEW.lock().ok()?.as_mut().map(act)
}

fn flow(taken: Option<bool>) -> Flow {
    if taken == Some(true) {
        Flow::Cancel
    } else {
        Flow::Continue
    }
}

fn origin(screen: &ScreenView<'_>) -> [f32; 2] {
    [screen.rect[0], screen.rect[1]]
}

pub fn render_foreground(host: &dyn ClientHost, event: &mut ScreenRenderForegroundEvent<'_>) {
    let place = Place::new(host, origin(event.screen));
    with_view(event.screen, |view| {
        view.draw_over(host, event.draw, &place)
    });
}

pub fn mouse_pressed(host: &dyn ClientHost, event: &ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    let place = Place::new(host, origin(event.screen));
    flow(with_view(event.screen, |view| {
        view.took = view.pressed(host, &place, event.button, event.modifiers);
        let at = view.aim(host).filter(|_| !view.took);
        view.press(host.millis(), at, event.button);
        view.took
    }))
}

pub fn mouse_released(
    host: &dyn ClientHost,
    event: &ScreenMouseButtonReleasedPreEvent<'_>,
) -> Flow {
    flow(with_view(event.screen, |view| {
        // Whichever button it was, nothing is held any more.
        view.widgets.mouse_released(0);
        view.held = false;
        view.aim(host);
        if std::mem::take(&mut view.again) {
            held::begin(Act::Again);
        }
        std::mem::take(&mut view.took)
    }))
}

pub fn mouse_dragged(host: &dyn ClientHost, event: &ScreenMouseDraggedPreEvent<'_>) -> Flow {
    let place = Place::new(host, origin(event.screen));
    flow(with_view(event.screen, |view| {
        if view.held {
            view.drag_bar(place.pointer[1]);
            return true;
        }
        let at = event.screen.mouse;
        view.widgets.mouse_dragged(host, at, event.button).handled()
    }))
}

pub fn scrolled(event: &ScreenMouseScrolledPreEvent<'_>) -> Flow {
    flow(with_view(event.screen, |view| {
        view.wheel += event.scroll[1];
        let rows = view.wheel.trunc();
        view.wheel -= rows;
        let row = view.row as f64 - rows;
        view.scroll_to(row.max(0.0) as usize);
        true
    }))
}

/// While the search has the keyboard, no key closes the screen or moves an item.
pub fn key_pressed(host: &dyn ClientHost, event: &ScreenKeyPressedPreEvent<'_>) -> Flow {
    flow(with_view(event.screen, |view| {
        if !view.searching() {
            return event.key == "key.keyboard.tab"
                && view
                    .widgets
                    .key_pressed(host, event.key, event.modifiers)
                    .handled();
        }
        if matches!(
            event.key,
            "key.keyboard.escape" | "key.keyboard.enter" | "key.keyboard.keypad.enter"
        ) {
            view.widgets.set_focus(host, None);
            return true;
        }
        let before = view.query().to_string();
        view.widgets.key_pressed(host, event.key, event.modifiers);
        if view.query() != before {
            (view.dirty, view.row) = (true, 0);
        }
        true
    }))
}

pub fn char_typed(host: &dyn ClientHost, event: &ScreenCharTypedPreEvent<'_>) -> Flow {
    flow(with_view(event.screen, |view| {
        if !view.searching() {
            return false;
        }
        view.widgets.char_typed(host, event.c);
        (view.dirty, view.row) = (true, 0);
        true
    }))
}

pub fn register(registrar: &mut dyn Registrar) {
    registrar.menu_part(&menu_id(), TableMenu);
    let mut payloads = registrar.payload_handlers();
    let mut view = payloads.registrar("1");
    let token =
        view.play_to_server_typed::<TableView>(PayloadId(format!("{NS}:table_view")), receive_view);
    let _ = SEND_VIEW.set(token);
}

#[cfg(test)]
mod tests {
    use super::super::fake::{Dice, Game, play};
    use super::*;

    #[test]
    fn the_menu_has_the_slots_its_file_says() {
        let file = include_str!("../data/transmuta/horizon/menu/transmutation_table.json");
        assert!(file.contains(&format!("\"slots\": {PLACES}")));
    }

    #[test]
    fn every_slot_is_on_the_screen_and_apart() {
        let mut slots = vec![[MIDDLE[0] - 8.0, MIDDLE[1] - 8.0], [21.0, 146.0]];
        slots.extend((PINS..PLACES).map(learned_place));
        assert_eq!(slots.len(), PLACES);
        // The player's own, where the game puts them.
        for n in 0..36u8 {
            let (column, row) = (f32::from(n % 9), f32::from(n / 9));
            let gap = if row == 3.0 { 4.0 } else { 0.0 };
            slots.push([47.0 + 18.0 * column, 145.0 + 18.0 * row + gap]);
        }
        for (n, [x, y]) in slots.iter().enumerate() {
            assert!(*x >= 8.0 && *y >= 8.0 && x + 16.0 <= 248.0 && y + 16.0 <= 228.0);
            for [a, b] in &slots[..n] {
                assert!((x - a).abs() >= 18.0 || (y - b).abs() >= 18.0);
            }
        }
    }

    #[test]
    fn what_the_table_keeps_is_saved_and_read_back() {
        let star: Compound = [
            ("id".into(), Tag::String("transmuta:klein_star_ein".into())),
            ("count".into(), Tag::Int(1)),
        ]
        .into();
        let mut kept = Kept {
            star: Some(star),
            ..Default::default()
        };
        kept.pins[3] = "minecraft:stone".into();
        assert!(decode(&encode(&kept).unwrap()).unwrap() == kept);
        assert!(decode(&Compound::default()).unwrap() == Kept::default());
        let broken: Compound = [("star".into(), Tag::Int(1))].into();
        assert!(decode(&broken).is_err());
    }

    #[test]
    fn a_number_key_pins_moves_and_takes_off() {
        let mut pins: [String; PIN_COUNT] = Default::default();
        pin_item(&mut pins, "stone", 2, None);
        assert_eq!(pins[2], "stone");
        // Pinned again elsewhere, it is there once.
        pin_item(&mut pins, "stone", 5, None);
        assert_eq!((pins[2].as_str(), pins[5].as_str()), ("", "stone"));
        pin_item(&mut pins, "dirt", 0, None);
        pin_item(&mut pins, "dirt", 5, Some(0));
        assert_eq!((pins[0].as_str(), pins[5].as_str()), ("stone", "dirt"));
        pin_item(&mut pins, "dirt", 5, Some(5));
        assert_eq!(pins[5], "");
    }

    #[test]
    fn the_scroll_bar_reaches_both_ends() {
        let mut view = View::new(0);
        view.list = (0..100).map(|n| n.to_string()).collect();
        assert_eq!(view.last_row(), 11);
        view.drag_bar(500.0);
        assert_eq!((view.row, view.visible().len()), (11, 34));
        let [y, high] = view.handle();
        assert!((y + high - BAR[1] - BAR[3]).abs() < 0.01);
        view.drag_bar(0.0);
        assert_eq!((view.row, view.visible().len()), (0, LISTED));
        view.list.truncate(3);
        view.scroll_to(9);
        assert_eq!((view.row, view.visible().len()), (0, 3));
    }

    // -----------------------------------------------------------------------------------------
    // Clicks in a table that is open, on a game of the tests' own.
    // -----------------------------------------------------------------------------------------

    /// Opens a table with the item in the inventory slot `held`, listing `ids`.
    fn open_table(game: &Game, held: usize, ids: &[&str]) {
        let table = Open {
            window: 1,
            held,
            listed: ids.iter().map(ToString::to_string).collect(),
            stale: false,
            drag: Drag::default(),
        };
        OPEN.lock().unwrap().insert(game.uuid, table);
    }

    /// The menu slot of the inventory slot `n`.
    fn own(n: usize) -> i32 {
        (PLACES + if n < 9 { 27 + n } else { n - 9 }) as i32
    }

    fn click(game: &mut Game, slot: i32, button: i32, mode: i32) {
        let event = game.click(slot, button, mode);
        game.tell(&event);
    }

    fn known(game: &mut Game) -> Knowledge {
        let player = game.uuid;
        knowledge_of(game, player).unwrap()
    }

    fn know(game: &mut Game, emc: u64, ids: &[&str]) {
        let knowledge = Knowledge {
            emc,
            learned: ids.iter().map(ToString::to_string).collect(),
            full: false,
        };
        let player = game.uuid;
        save_knowledge(game, player, knowledge).unwrap();
    }

    /// The EMC of all the player has: in the table, on them and on the ground.
    fn wealth(game: &mut Game) -> u64 {
        let player = game.uuid;
        let star = star_of(game, player).unwrap();
        let emc = known(game).emc;
        let items = game.all().chain(&star);
        emc + items
            .filter_map(|stack| worth(game, server_value, stack))
            .sum::<u64>()
    }

    fn count(game: &Game, name: &str) -> u32 {
        let item = game.item(name).item();
        let same = game.all().filter(|stack| stack.item() == item);
        same.map(ItemStack::count).sum()
    }

    #[test]
    fn the_open_tablet_never_moves_nor_burns() {
        for (test, held) in [(0, 0), (1, 4), (2, held::OFF_HAND)] {
            play(0x7AB_0000 + test, |game| {
                game.selected = held.min(8);
                game.put(held, Some(game.item("transmutation_tablet")));
                game.put(9, Some(game.stack("minecraft:cobblestone", 5)));
                let slot = if held < 9 { own(held) } else { -1 };
                let button = held as i32;
                for (slot, button, mode) in [
                    (slot, 0, 0),
                    (slot, 1, 0),
                    (slot, 0, 1),
                    (slot, 0, 4),
                    (slot, 1, 4),
                    (slot, 3, 2),
                    (CRUCIBLE as i32, button, 2),
                    (SOCKET as i32, button, 2),
                    (own(9), button, 2),
                    (LIST as i32, button, 2),
                ] {
                    open_table(game, held, &["minecraft:diamond"]);
                    know(game, 9, &["minecraft:diamond"]);
                    click(game, slot, button, mode);
                    let what = (held, slot, button, mode);
                    let tablet = game.item("transmutation_tablet");
                    assert_eq!(game.slot(held), Some(&tablet), "{what:?}");
                    assert_eq!(count(game, "minecraft:cobblestone"), 5, "{what:?}");
                    assert!(game.hand().is_none() && game.ground().is_empty());
                    assert_eq!((known(game).emc, known(game).learned.len()), (9, 1));
                }
            });
        }
    }

    #[test]
    fn another_tablet_burns_like_anything_else() {
        play(0x7AB_0010, |game| {
            game.put(0, Some(game.item("transmutation_tablet")));
            game.put(5, Some(game.item("transmutation_tablet")));
            open_table(game, 0, &[]);
            click(game, own(5), 0, 1);
            assert_eq!(count(game, "transmutation_tablet"), 1);
            assert_eq!(known(game).emc, 2_228_488);
            // And one is made again out of what it gave.
            open_table(game, 0, &["transmuta:transmutation_tablet"]);
            click(game, LIST as i32, 0, 1);
            assert_eq!(
                (known(game).emc, count(game, "transmutation_tablet")),
                (0, 2)
            );
        });
    }

    #[test]
    fn the_table_closes_once_the_tablet_is_gone() {
        play(0x7AB_0020, |game| {
            let player = game.uuid;
            game.put(0, Some(game.item("transmutation_tablet")));
            game.put(9, Some(game.item("minecraft:diamond")));
            open_table(game, 0, &[]);
            tick(game, player);
            assert_eq!(game.window, Some(1));
            // Another item in the hand: nothing burns, and the table closes at the next tick.
            game.selected = 1;
            click(game, own(9), 0, 1);
            assert_eq!((count(game, "minecraft:diamond"), game.window), (1, None));
            assert!(opened(player).is_none());

            (game.window, game.selected) = (Some(1), 0);
            open_table(game, 0, &[]);
            game.put(0, None);
            tick(game, player);
            assert_eq!(game.window, None);
            // Another screen opened meanwhile stays.
            game.window = Some(2);
            tick(game, player);
            assert_eq!(game.window, Some(2));

            // The block asks for nothing.
            game.window = Some(1);
            open_table(game, held::NOTHING, &[]);
            tick(game, player);
            assert_eq!(game.window, Some(1));
        });
    }

    #[test]
    fn a_box_burns_with_what_it_holds_or_not_at_all() {
        play(0x7AB_0030, |game| {
            let diamonds = game.stack("minecraft:diamond", 5);
            let bundle = game.full(
                "minecraft:bundle",
                &[game.stack("minecraft:ender_pearl", 3)],
            );
            let good = game.full("minecraft:shulker_box", &[diamonds, bundle]);
            let bedrock = game.item("minecraft:bedrock");
            let bad = game.full("minecraft:shulker_box", std::slice::from_ref(&bedrock));
            game.put(9, Some(good));
            game.put(10, Some(bad.clone()));
            game.put(11, Some(bedrock.clone()));
            open_table(game, held::NOTHING, &[]);
            click(game, own(9), 0, 1);
            let all = 2624 + 5 * 8192 + 76 + 3 * 1024;
            assert_eq!((known(game).emc, game.slot(9)), (all, None));

            // An item in it that is worth nothing would be lost: the player is told so.
            click(game, own(10), 0, 1);
            assert_eq!((known(game).emc, game.slot(10)), (all, Some(&bad)));
            assert!(
                game.told[0].contains("horizon.no_value_inside"),
                "{:?}",
                game.told
            );
            click(game, own(11), 0, 1);
            assert_eq!((known(game).emc, game.slot(11)), (all, Some(&bedrock)));
            assert!(
                game.told[1].contains("horizon.no_value\""),
                "{:?}",
                game.told
            );

            // So would one the game can't read.
            let unknown: Compound = [
                ("id".into(), Tag::String("gone:item".into())),
                ("count".into(), Tag::Int(1)),
            ]
            .into();
            let entry = [
                ("slot".into(), Tag::Int(0)),
                ("item".into(), Tag::Compound(unknown)),
            ];
            let entries = Tag::List(vec![Tag::Compound(entry.into())]);
            let strange = game.with("minecraft:shulker_box", "minecraft:container", entries);
            game.put(12, Some(strange.clone()));
            click(game, own(12), 0, 1);
            assert_eq!((known(game).emc, game.slot(12)), (all, Some(&strange)));
            assert!(game.told[2].contains("horizon.no_value_inside"));
        });
    }

    #[test]
    fn the_tome_burns_without_a_value_and_all_is_known() {
        play(0x7AB_0510, |game| {
            open_table(game, held::NOTHING, &["minecraft:diamond"]);
            let tome = game.item("tome");
            game.put(10, Some(tome));
            click(game, own(10), 0, 1);
            assert_eq!(game.slot(10), None, "{:?}", game.told);
            let known = known(game);
            assert!(known.full && known.knows("minecraft:diamond"));
            let data = super::super::encode_knowledge(&known).unwrap();
            assert_eq!(super::super::decode_knowledge(&data), Ok(known));
        });
    }

    #[test]
    fn a_learned_item_comes_only_in_a_hand_that_can_hold_it() {
        play(0x7AB_0040, |game| {
            let pearls = "minecraft:ender_pearl";
            open_table(game, held::NOTHING, &[pearls]);
            know(game, 1024 * 40, &[pearls]);
            let place = LIST as i32;
            click(game, place, 0, 0);
            click(game, place, 0, 6);
            assert_eq!(game.hand(), Some(&game.stack(pearls, 2)));
            click(game, place, 1, 0);
            assert_eq!(game.hand(), Some(&game.stack(pearls, 16)));
            click(game, place, 0, 0);
            click(game, place, 1, 0);
            assert_eq!((known(game).emc, count(game, pearls)), (1024 * 24, 16));

            // With something else in the hand nothing is made, and nothing is paid.
            let dirt = game.stack("minecraft:cobblestone", 3);
            game.take_in_hand(Some(dirt.clone()));
            for (button, mode) in [(0, 0), (1, 0), (0, 6), (0, 4), (1, 4)] {
                click(game, place, button, mode);
                assert_eq!(game.hand(), Some(&dirt));
                assert_eq!((known(game).emc, count(game, pearls)), (1024 * 24, 0));
            }
        });
    }

    #[test]
    fn the_drop_key_throws_what_is_paid_and_creative_copies() {
        play(0x7AB_0050, |game| {
            let pearls = "minecraft:ender_pearl";
            open_table(game, held::NOTHING, &[pearls]);
            know(game, 1024 * 20, &[pearls]);
            click(game, LIST as i32, 0, 4);
            assert_eq!(game.ground(), [game.stack(pearls, 1)]);
            click(game, LIST as i32, 1, 4);
            assert_eq!(game.ground()[1], game.stack(pearls, 16));
            assert_eq!(known(game).emc, 1024 * 3);
            // What can't be paid for is not thrown.
            click(game, LIST as i32, 1, 4);
            click(game, LIST as i32, 1, 4);
            assert_eq!((known(game).emc, count(game, pearls)), (0, 20));

            click(game, LIST as i32, 2, 3);
            assert!(game.hand().is_none());
            game.creative = true;
            click(game, LIST as i32, 2, 3);
            assert_eq!(game.hand(), Some(&game.stack(pearls, 16)));
            assert_eq!(known(game).emc, 0);
        });
    }

    #[test]
    fn a_drag_leaves_the_table_out() {
        play(0x7AB_0060, |game| {
            game.take_in_hand(Some(game.stack("minecraft:cobblestone", 10)));
            open_table(game, held::NOTHING, &["minecraft:cobblestone"]);
            know(game, 100, &["minecraft:cobblestone"]);
            click(game, -999, 0, 5);
            for slot in [own(9), CRUCIBLE as i32, SOCKET as i32, LIST as i32, own(10)] {
                click(game, slot, 1, 5);
            }
            click(game, -999, 2, 5);
            let five = game.stack("minecraft:cobblestone", 5);
            assert_eq!((game.slot(9), game.slot(10)), (Some(&five), Some(&five)));
            assert!(game.hand().is_none());
            assert_eq!(known(game).emc, 100);
        });
    }

    #[test]
    fn no_click_in_the_table_makes_or_loses_anything() {
        for (test, held) in [(0, 0), (1, held::OFF_HAND), (2, held::NOTHING)] {
            play(0x7AB_0100 + test, |game| {
                let star = klein::charge(&game.item("klein_star_ein"), 30_000)
                    .unwrap()
                    .0;
                let mut worn = game.item("minecraft:diamond_pickaxe");
                worn.set_damage(700);
                let pearls = game.stack("minecraft:ender_pearl", 9);
                let boxed = game.full("minecraft:shulker_box", &[pearls, star.clone()]);
                let bad = game.full("minecraft:shulker_box", &[game.item("minecraft:bedrock")]);
                let start = [
                    (1, game.stack("minecraft:cobblestone", 64)),
                    (2, game.stack("minecraft:diamond", 7)),
                    (8, game.stack("minecraft:bedrock", 12)),
                    (9, game.stack("minecraft:cobblestone", 30)),
                    (10, worn),
                    (12, boxed),
                    (13, bad),
                    (20, star),
                    (30, game.item("klein_star_zwei")),
                    (31, game.item("transmutation_tablet")),
                    (35, game.stack("minecraft:ender_pearl", 16)),
                ];
                for (n, stack) in start {
                    game.put(n, Some(stack));
                }
                if held != held::NOTHING {
                    game.put(held, Some(game.item("transmutation_tablet")));
                }
                let ids = [
                    "minecraft:cobblestone",
                    "minecraft:ender_pearl",
                    "minecraft:diamond",
                    "transmuta:klein_star_ein",
                    "transmuta:transmutation_tablet",
                    "minecraft:shulker_box",
                    "minecraft:bedrock",
                    "minecraft:diamond_pickaxe",
                ];
                open_table(game, held, &ids);
                know(game, 5_000_000, &ids[..3]);
                let (before, tablet) = (wealth(game), game.item("transmutation_tablet"));
                let mut dice = Dice(41 + test as u32);
                let places: Vec<usize> = (0..PINS)
                    .cycle()
                    .take(12)
                    .chain(PINS..LIST + ids.len() + 1)
                    .collect();
                let mut burned = false;
                for turn in 0..9_000 {
                    for event in dice.clicks(game, &places, PLACES) {
                        game.tell(&event);
                        let what = (turn, event.slot, event.button, event.mode);
                        assert_eq!(wealth(game), before, "{what:?}");
                        assert_eq!(game.window, Some(1), "{what:?}");
                        assert_eq!(count(game, "minecraft:bedrock"), 12, "{what:?}");
                        if held != held::NOTHING {
                            assert_eq!(game.slot(held), Some(&tablet), "{what:?}");
                        }
                        assert!(game.shown.len() == PLACES && game.shown[CRUCIBLE].is_none());
                    }
                    let player = game.uuid;
                    match dice.below(40) {
                        0 => move_emc(game, player, true).unwrap(),
                        1 => move_emc(game, player, false).unwrap(),
                        2 => forget(game, player, dice.one_of(&ids)).unwrap(),
                        3 => tick(game, player),
                        // What lies on the ground is picked up, for the clicks to go on.
                        4 | 5 => game.pick_up(),
                        _ => {}
                    }
                    assert_eq!(wealth(game), before, "{turn}");
                    burned |= known(game).learned.contains("transmuta:klein_star_zwei");
                }
                assert!(burned, "the clicks were too tame");
            });
        }
    }

    /// What the player's own game is told before it guesses a click.
    #[test]
    fn the_players_game_guesses_what_the_server_does() {
        use super::super::fake::alone;
        let _alone = alone();
        play(0x7AB_0090, |game| {
            let menu = menu_id();
            let star = game.item("klein_star_ein");
            let diamond = game.item("minecraft:diamond");
            let bedrock = game.item("minecraft:bedrock");
            let bad = game.full("minecraft:shulker_box", std::slice::from_ref(&bedrock));
            let empty = MenuSlotContext::new(None, None, vec![vec![None; PLACES]]);
            let mut taken = vec![None; PLACES];
            taken[SOCKET] = Some(star.clone());
            let taken = MenuSlotContext::new(None, None, vec![taken]);
            let goes = |slot, stack: &ItemStack, context: &MenuSlotContext| {
                let mut event = MenuSlotRulesEvent {
                    menu: &menu,
                    slot,
                    container: MenuContainer::Main,
                    stack,
                    context,
                    may_place: true,
                    max_stack: 64,
                };
                TableMenu.menu_slot_rules(game, &mut event);
                event.may_place
            };
            held::begin(Act::Click);
            for (stack, crucible, socket) in [
                (&diamond, true, false),
                (&star, true, true),
                (&bedrock, false, false),
                (&bad, false, false),
            ] {
                assert_eq!(goes(CRUCIBLE, stack, &empty), crucible);
                assert_eq!(goes(SOCKET, stack, &empty), socket);
                assert!(!goes(PINS, stack, &empty) && !goes(LIST, stack, &empty));
            }
            // A shift-click puts a star in the socket first, and burns it once that is taken.
            held::begin(Act::Shift);
            assert!(!goes(CRUCIBLE, &star, &empty) && goes(SOCKET, &star, &empty));
            assert!(goes(CRUCIBLE, &star, &taken) && goes(CRUCIBLE, &diamond, &empty));
            // A drag burns nothing on its way.
            held::begin(Act::Drag);
            assert!(!goes(CRUCIBLE, &diamond, &empty) && !goes(SOCKET, &star, &empty));

            let comes = |container, slot| {
                let mut event = MenuSlotPickupEvent {
                    menu: &menu,
                    slot,
                    container,
                    stack: &diamond,
                    context: &empty,
                    may_pickup: true,
                };
                TableMenu.menu_slot_pickup(game, &mut event);
                event.may_pickup
            };
            let rich = |emc| {
                let known = Knowledge {
                    emc,
                    ..Default::default()
                };
                *CLIENT_KNOWLEDGE.write().unwrap() = Some(known);
            };
            rich(8192);
            held::begin(Act::Click);
            AIMED.store(LIST + 3, Ordering::Relaxed);
            // Only the learned item under the pointer comes, and only if it can be paid for.
            assert!(comes(MenuContainer::Main, LIST + 3));
            assert!(!comes(MenuContainer::Main, LIST + 4) && !comes(MenuContainer::Main, PINS));
            assert!(comes(MenuContainer::Main, SOCKET) && comes(MenuContainer::Player, 12));
            rich(8191);
            assert!(!comes(MenuContainer::Main, LIST + 3));
            rich(8192);
            // A number key pins it, and the second of two fast clicks gathers nothing.
            held::begin(Act::Key);
            assert!(!comes(MenuContainer::Main, LIST + 3) && comes(MenuContainer::Player, 12));
            held::begin(Act::Again);
            assert!(!comes(MenuContainer::Main, LIST + 3) && !comes(MenuContainer::Player, 12));
            held::begin(Act::Click);
            AIMED.store(usize::MAX, Ordering::Relaxed);
            *CLIENT_KNOWLEDGE.write().unwrap() = None;
        });
    }

    #[test]
    fn two_fast_presses_on_one_learned_item_are_a_double_click() {
        let mut view = View::new(0);
        let mut press = |now, at, button| {
            view.press(now, at, button);
            view.again
        };
        assert!(!press(1000, Some(LIST), 0));
        assert!(press(1200, Some(LIST), 0));
        assert!(!press(1300, Some(LIST + 1), 0));
        assert!(!press(1400, None, 0));
        assert!(!press(1500, None, 0));
        assert!(!press(1600, Some(PINS), 0));
        assert!(!press(1600 + AGAIN_TIME, Some(PINS), 0));
        // The right button has no double click.
        assert!(!press(2000, Some(PINS), 1));
    }

    #[test]
    fn the_counter_ends_on_the_exact_emc() {
        let mut view = View::new(0);
        let emc = 184_467_980;
        view.known = Some(Knowledge {
            emc,
            ..Default::default()
        });
        (view.emc_from, view.emc_since) = (182_239_492.0, 5000);
        view.count(5000);
        assert_eq!(view.shown_emc(5000), 182_239_492);
        let mut before = 0;
        for now in 5000..5000 + COUNT_TIME {
            view.count(now);
            let shown = view.shown_emc(now);
            assert!(shown >= before && shown <= emc, "{now}");
            before = shown;
        }
        // Half of the way is behind it in a quarter of the time.
        view.count(5000 + COUNT_TIME / 4);
        assert!(view.emc > 183_353_736.0);
        view.count(5000 + COUNT_TIME);
        assert_eq!(view.shown_emc(5000 + COUNT_TIME), emc);
    }

    #[test]
    fn a_click_that_fails_halfway_changes_nothing() {
        play(0x7AB_0070, |game| {
            game.put(9, Some(game.stack("minecraft:diamond", 3)));
            game.put(10, Some(game.stack("minecraft:cobblestone", 8)));
            open_table(game, held::NOTHING, &["minecraft:diamond"]);
            know(game, 100_000, &["minecraft:diamond"]);
            let has = |game: &Game| {
                let slots: Vec<_> = (0..41).map(|n| game.slot(n).cloned()).collect();
                (slots, game.hand().cloned())
            };
            for (slot, mode) in [(own(9), 1), (LIST as i32, 1), (own(10), 0)] {
                let (before, all) = (known(game), has(game));
                game.writes = Some(0);
                click(game, slot, 0, mode);
                assert!(known(game) == before, "{slot}");
                assert_eq!(has(game), all, "{slot}");
                game.writes = None;
                click(game, slot, 0, mode);
                assert_ne!(has(game), all, "{slot}");
            }
        });
    }

    #[test]
    fn a_save_that_cannot_be_read_is_never_written_over() {
        play(0x7AB_0080, |game| {
            // Whatever is saved under the name is no knowledge.
            static OTHER: AttachmentType<u32> = AttachmentType {
                namespace: NS,
                name: "knowledge",
                default: u32::default,
                codec: None,
                copy_on_death: false,
                sync: false,
            };
            let player = game.uuid;
            let saves: &mut dyn ServerHost = game;
            OTHER.set(saves, Holder::Player(player), 7).unwrap();
            game.put(9, Some(game.item("minecraft:diamond")));
            game.put(10, Some(game.item("klein_star_ein")));
            open_table(game, held::NOTHING, &["minecraft:diamond"]);
            for (slot, button, mode) in [
                (own(9), 0, 1),
                (own(10), 0, 1),
                (LIST as i32, 0, 0),
                (LIST as i32, 0, 1),
                (LIST as i32, 0, 4),
            ] {
                click(game, slot, button, mode);
            }
            assert!(forget(game, player, "minecraft:diamond").is_err());
            let saves: &mut dyn ServerHost = game;
            assert_eq!(OTHER.get(saves, Holder::Player(player)), Ok(7));
            assert_eq!(game.all().count(), 2);
        });
    }
}
