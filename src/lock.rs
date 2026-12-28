//! The EMC lock: an item the player marked can't become EMC by mistake. It has no value while it
//! is locked, so nothing of the mod takes it for one.

use std::sync::{Mutex, OnceLock};

use mod_api::*;

use super::rings::{custom_data, with_data};
use super::{NS, held, plain, powers, unit_value};

const LOCKED: &str = "transmuta_locked";

/// The player asked for the item in one of their slots to be locked, or unlocked.
#[derive(PayloadCodec)]
struct LockKey {
    slot: u8,
}

static SEND: OnceLock<ToServer<LockKey>> = OnceLock::new();
/// The slot just clicked: a click may not send anything itself.
static CLICKED: Mutex<Option<u8>> = Mutex::new(None);

pub fn is_locked(stack: &ItemStack) -> bool {
    stack.components().is_some() && custom_data(stack).contains_key(&LOCKED.into())
}

fn turned(stack: &ItemStack) -> Option<ItemStack> {
    let mut data = custom_data(stack);
    if data.remove(&LOCKED.into()).is_none() {
        data.insert(LOCKED.into(), Tag::Byte(1));
    }
    with_data(stack, data)
}

pub fn register(registrar: &mut PayloadRegistrar<'_>) {
    let token = registrar.play_to_server_typed::<LockKey>(PayloadId(format!("{NS}:lock")), receive);
    let _ = SEND.set(token);
}

fn receive(key: LockKey, context: &mut dyn IPayloadContext) -> Result<(), String> {
    let player = context.player().map_err(|e| format!("{e:?}"))?;
    let host = context.server_host().map_err(|e| format!("{e:?}"))?;
    let slot = u32::from(key.slot);
    if player.is_spectator(&*host) == Some(true) {
        return Ok(());
    }
    if let Some(stack) = powers::in_slot(&*host, player, slot)
        && (is_locked(&stack) || unit_value(&*host, &stack).is_some())
        && let Some(stack) = turned(&stack)
    {
        let pitch = if is_locked(&stack) { 1.2 } else { 0.8 };
        if player.set_inventory_slot(host, slot, Some(stack)).is_ok() {
            let sound = "minecraft:block.iron_trapdoor.close";
            let _ = player.play_sound(host, sound, SoundSource::Players, 0.4, pitch);
        }
    }
    Ok(())
}

fn slot_at(boxes: &[Option<[f32; 4]>], [x, y]: [f32; 2]) -> Option<usize> {
    // The frame around a slot counts as the slot.
    let over = |[left, top, wide, high]: [f32; 4]| {
        (left - 1.0..left + wide + 1.0).contains(&x) && (top - 1.0..top + high + 1.0).contains(&y)
    };
    boxes.iter().position(|slot| slot.is_some_and(over))
}

/// A padlock on each locked item the player carries, on every screen that shows their slots.
pub fn draw(host: &dyn ClientHost, event: &mut ScreenRenderForegroundEvent<'_>) {
    let Some(menu) = host.screen_menu() else {
        return;
    };
    for (n, at) in menu.slot_boxes(host).unwrap_or_default().iter().enumerate() {
        let Some([left, top, ..]) = *at else {
            continue;
        };
        if matches!(menu.slot_backing(host, n), Some(MenuSlotBacking::Player(_)))
            && let Some(Some(stack)) = menu.slot(host, n)
            && is_locked(&stack)
        {
            held::padlock(event.draw, [left, top]);
        }
    }
}

/// Alt and a click on one of the player's own slots; the click then does nothing else.
pub fn pressed(host: &dyn ClientHost, event: &ScreenMouseButtonPressedPreEvent<'_>) -> bool {
    if event.button != 0 || !ClientModifiers::new(event.modifiers).alt() {
        return false;
    }
    let Some(menu) = host.screen_menu() else {
        return false;
    };
    // The game names the slot under the mouse in survival only.
    let Some(at) = menu
        .slot_boxes(host)
        .and_then(|boxes| slot_at(&boxes, event.screen.mouse))
    else {
        return false;
    };
    let Some(MenuSlotBacking::Player(slot)) = menu.slot_backing(host, at) else {
        return false;
    };
    // The bag or the tablet the player looks into stays as it is.
    if !matches!(menu.slot(host, at), Some(Some(_))) || held::is_held(slot) {
        return false;
    }
    if let Ok(mut clicked) = CLICKED.lock() {
        *clicked = u8::try_from(slot).ok();
    }
    true
}

pub fn client_tick(host: &mut dyn ClientHost) {
    let clicked = CLICKED.lock().ok().and_then(|mut clicked| clicked.take());
    if let (Some(token), Some(slot)) = (SEND.get(), clicked) {
        let _ = token.send(host, &LockKey { slot });
    }
}

pub fn tooltip(stack: &ItemStack, lines: &mut Vec<(Text, u32)>) {
    if is_locked(stack) {
        let line = Text::translate(format!("tooltip.{NS}.locked"), vec![]);
        lines.push((plain("gold", line), u32::MAX));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slot_under_the_mouse_is_found() {
        let boxes = [
            None,
            Some([10.0, 10.0, 16.0, 16.0]),
            Some([28.0, 10.0, 16.0, 16.0]),
        ];
        assert_eq!(slot_at(&boxes, [12.0, 20.0]), Some(1));
        assert_eq!(slot_at(&boxes, [27.5, 9.5]), Some(2));
        assert_eq!(slot_at(&boxes, [60.0, 20.0]), None);
    }

    #[test]
    fn a_locked_item_has_no_value_until_it_is_unlocked() {
        use super::super::fake::{alone, play};
        let _alone = alone();
        play(0x4E1D_0200, |game| {
            let diamond = game.item("minecraft:diamond");
            assert_eq!(unit_value(game, &diamond), Some(8192));
            let locked = turned(&diamond).unwrap();
            assert!(is_locked(&locked) && !is_locked(&diamond));
            assert_eq!(unit_value(game, &locked), None);
            // Nor has a box with one inside: it would be lost with the box.
            let full = game.full("minecraft:shulker_box", std::slice::from_ref(&locked));
            assert_eq!(unit_value(game, &full), None);
            let again = turned(&locked).unwrap();
            assert_eq!(unit_value(game, &again), Some(8192));
            assert!(again.is_stackable_with(&diamond));
        });
    }
}
