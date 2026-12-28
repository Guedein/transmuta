//! The item an open screen came out of: the tablet, a bag, a gem or an eye. As in ProjectE's
//! `PEHandContainer`, no click moves it while its screen is open. The server refuses to
//! (`clicks::Menu::locked`); this tells the player's own game, which guesses each click before
//! the server answers, and shows it on the slot.

use std::sync::atomic::{AtomicU8, Ordering};

use mod_api::*;

use super::{NS, plain, powers, rings};

/// The inventory number of the off hand's slot, beside the hotbar's 0 to 8.
pub const OFF_HAND: usize = rings::OFF_HAND as usize;
/// No slot is held: a block opened the screen.
pub const NOTHING: usize = 255;

/// The item whose screen is open, if the player still has it in the hand they opened it with
/// (`PEHandContainer.stillValid`).
pub fn still(host: &dyn Host, player: PlayerRef, held: usize) -> Option<ItemStack> {
    if held != OFF_HAND && player.selected_slot(host) != Some(held) {
        return None;
    }
    powers::in_slot(host, player, u32::try_from(held).ok()?)
}

/// Closes the player's screen, unless another one took its place meanwhile. The game gives back
/// what the pointer carries.
pub fn close(host: &mut dyn ServerHost, player: u128, window: i32) {
    if host.menu(player, window).is_some() {
        host.close_menu(player);
    }
}

/// What the player's game is told of it as the screen opens (`screen_extra_data`).
pub fn message(held: usize) -> Vec<u8> {
    vec![u8::try_from(held).unwrap_or(u8::MAX)]
}

// ---------------------------------------------------------------------------------------------
// The player's side.
// ---------------------------------------------------------------------------------------------

/// The menus opened from the hand: how many slots they have before the player's own, and where
/// the player's own are drawn.
const MENUS: [(&str, usize, [f32; 2]); 5] = [
    ("transmutation_table", 46, [47.0, 145.0]),
    ("arcane_transmutation_table", 56, [47.0, 145.0]),
    ("alchemical_bag", 104, [48.0, 168.0]),
    ("gem_of_eternal_density", 9, [8.0, 93.0]),
    ("mercurial_eye", 2, [8.0, 58.0]),
];
/// From the first row of the player's items down to the hotbar.
const DOWN_TO_HOTBAR: f32 = 58.0;

/// The held slot of the open screen, or `NOTHING`.
static HELD: AtomicU8 = AtomicU8::new(u8::MAX);

fn held() -> usize {
    usize::from(HELD.load(Ordering::Relaxed))
}

/// Whether the open bag, tablet or gem lies in `slot`.
pub fn is_held(slot: usize) -> bool {
    held() == slot
}

fn menu(id: &str) -> Option<(usize, [f32; 2])> {
    let name = id.strip_prefix(NS)?.strip_prefix(':')?;
    let (_, slots, at) = MENUS.into_iter().find(|(menu, ..)| *menu == name)?;
    Some((slots, at))
}

/// Each client tick: which slot the open screen holds.
pub fn client_tick(host: &dyn ClientHost) {
    let open = host.current_screen().and_then(|screen| screen.menu);
    let told = open
        .filter(|id| menu(id).is_some())
        .and_then(|_| host.screen_extra_data())
        .and_then(|data| data.first().copied());
    HELD.store(told.unwrap_or(u8::MAX), Ordering::Relaxed);
}

/// What the player is doing, for what their game guesses of it.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Act {
    /// The button goes down with an empty hand, or up.
    Click,
    /// A key: a number swaps the slot under the pointer with one of the hotbar.
    Key,
    /// The button goes down with a stack in hand, and may drag it over many slots.
    Drag,
    /// Shift and the button go down with an empty hand.
    Shift,
    /// The button goes up after the second of two fast clicks on one learned item.
    Again,
}

static ACT: AtomicU8 = AtomicU8::new(Act::Click as u8);

pub fn begin(act: Act) {
    ACT.store(act as u8, Ordering::Relaxed);
}

pub fn doing(act: Act) -> bool {
    ACT.load(Ordering::Relaxed) == act as u8
}

/// The button goes down on a screen, with or without Shift.
pub fn pressed(host: &dyn ClientHost, shift: bool) {
    let carries = host
        .screen_menu()
        .is_some_and(|menu| menu.carried(host).flatten().is_some());
    begin(match (carries, shift) {
        (true, _) => Act::Drag,
        (false, true) => Act::Shift,
        (false, false) => Act::Click,
    });
}

/// The held item is not picked up.
pub fn pickup(event: &mut MenuSlotPickupEvent<'_>) {
    if event.container == MenuContainer::Player && event.slot == held() {
        event.may_pickup = false;
    }
}

/// Nor does a number key put it elsewhere. `same` says whether the stack asked about is of its
/// kind: the game asks where it would go, not where it comes from.
pub fn rules(event: &mut MenuSlotRulesEvent<'_>, same: bool) {
    if same && held() != NOTHING && doing(Act::Key) {
        event.may_place = false;
    }
}

const DARK: u32 = 0xFF10_1218;
const GOLD: u32 = 0xFFFF_D060;
/// A padlock of 7 by 8 pixels: its shadow, its body, its shackle and the hole for the key.
const PADLOCK: [([f32; 4], u32); 7] = [
    ([0.0, -1.0, 7.0, 4.0], DARK),
    ([-1.0, 2.0, 9.0, 7.0], DARK),
    ([0.0, 3.0, 7.0, 5.0], GOLD),
    ([2.0, 0.0, 3.0, 1.0], GOLD),
    ([1.0, 1.0, 1.0, 2.0], GOLD),
    ([5.0, 1.0, 1.0, 2.0], GOLD),
    ([3.0, 5.0, 1.0, 2.0], DARK),
];
/// Where it is on a slot's sixteen pixels.
const PADLOCK_AT: [f32; 2] = [8.0, 7.0];

/// The held slot is darker and has a padlock.
pub fn draw(event: &mut ScreenRenderForegroundEvent<'_>) {
    let Some((_, [x, y])) = event.screen.menu.and_then(menu) else {
        return;
    };
    let Some(n) = u8::try_from(held()).ok().filter(|n| *n < 9) else {
        return;
    };
    let left = event.screen.rect[0] + x + 18.0 * f32::from(n);
    let top = event.screen.rect[1] + y + DOWN_TO_HOTBAR;
    event.draw.fill([left, top, 16.0, 16.0], 0x9012_141C);
    padlock(event.draw, [left, top]);
}

/// A padlock on the slot at `left`, `top`.
pub fn padlock(draw: &mut dyn DrawContext, [left, top]: [f32; 2]) {
    let (left, top) = (left + PADLOCK_AT[0], top + PADLOCK_AT[1]);
    for ([x, y, w, h], color) in PADLOCK {
        draw.fill([left + x, top + y, w, h], color);
    }
}

/// The held item says why it stays.
pub fn tooltip(host: &dyn ClientHost, event: &mut ItemTooltipEvent<'_>) {
    let held = held();
    if held >= 9 {
        return;
    }
    let slots = host
        .current_screen()
        .and_then(|screen| screen.menu)
        .and_then(|id| menu(&id));
    let pointed = host.screen_menu().and_then(|menu| menu.hovered_slot(host));
    if let (Some((slots, _)), Some(at)) = (slots, pointed)
        && at == slots + 27 + held
    {
        let words = Text::translate(format!("{NS}.horizon.held"), vec![]);
        event.lines.push((plain("gold", words), u32::MAX));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menus_have_the_slots_their_files_say() {
        let files = [
            include_str!("../data/transmuta/horizon/menu/transmutation_table.json"),
            include_str!("../data/transmuta/horizon/menu/arcane_transmutation_table.json"),
            include_str!("../data/transmuta/horizon/menu/alchemical_bag.json"),
            include_str!("../data/transmuta/horizon/menu/gem_of_eternal_density.json"),
            include_str!("../data/transmuta/horizon/menu/mercurial_eye.json"),
        ];
        for ((name, slots, _), file) in MENUS.into_iter().zip(files) {
            assert!(file.contains(&format!("\"slots\": {slots}")), "{name}");
            assert_eq!(
                menu(&format!("{NS}:{name}")).map(|menu| menu.0),
                Some(slots)
            );
        }
        assert!(menu("minecraft:generic_9x3").is_none());
        assert!(menu("transmuta:condenser_mk1").is_none());
    }

    #[test]
    fn the_players_game_leaves_the_open_item_in_its_slot() {
        use super::super::fake::{alone, play};
        let _alone = alone();
        play(0x4E1D_0000, |game| {
            let bag = game.item("white_alchemical_bag");
            let context = MenuSlotContext::default();
            let comes = |container, slot| {
                let mut event = MenuSlotPickupEvent {
                    menu: "transmuta:alchemical_bag",
                    slot,
                    container,
                    stack: &bag,
                    context: &context,
                    may_pickup: true,
                };
                pickup(&mut event);
                event.may_pickup
            };
            let goes = |same| {
                let mut event = MenuSlotRulesEvent {
                    menu: "transmuta:alchemical_bag",
                    slot: 12,
                    container: MenuContainer::Main,
                    stack: &bag,
                    context: &context,
                    may_place: true,
                    max_stack: 1,
                };
                rules(&mut event, same);
                event.may_place
            };
            for slot in [3, OFF_HAND] {
                HELD.store(slot as u8, Ordering::Relaxed);
                assert!(!comes(MenuContainer::Player, slot));
                // Any other slot, and the menu's own of the same number, are free.
                assert!(comes(MenuContainer::Player, 4) && comes(MenuContainer::Main, slot));
                // A number key can't carry it off; another item goes where it likes.
                begin(Act::Key);
                assert!(!goes(true) && goes(false));
                begin(Act::Click);
                assert!(goes(true));
            }
            // A block opened the screen: nothing is held.
            HELD.store(u8::MAX, Ordering::Relaxed);
            begin(Act::Key);
            assert!(comes(MenuContainer::Player, 3) && goes(true));
            begin(Act::Click);
        });
    }

    #[test]
    fn the_players_game_is_told_the_slot() {
        assert_eq!(message(0), [0]);
        assert_eq!(message(OFF_HAND), [40]);
        assert_eq!(message(NOTHING), [255]);
    }

    #[test]
    fn the_padlock_stays_on_its_slot() {
        // The slot's own border is one pixel more.
        for ([x, y, w, h], _) in PADLOCK {
            let (x, y) = (PADLOCK_AT[0] + x, PADLOCK_AT[1] + y);
            assert!(x >= 0.0 && y >= 0.0 && x + w <= 17.0 && y + h <= 17.0);
        }
    }
}
