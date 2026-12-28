//! The Alchemical Collection enchantment: while it is on, what the tool mines goes to the player
//! as EMC, and is learned.

use std::collections::BTreeMap;
use std::sync::Mutex;

use mod_api::*;

use super::rings::{custom_data, with_data};
use super::{
    ConsoleLevel, NS, flower, knowledge_of, log_later, plain, powers, rules, table, unit_value,
};

const ENCHANTMENT: &str = "transmuta:alchemical_collection";
const ON: &str = "transmuta_collects";

/// What was mined, and is still to be counted.
struct Mined {
    player: u128,
    at: [f64; 3],
    stack: ItemStack,
}

static MINED: Mutex<Vec<Mined>> = Mutex::new(Vec::new());

fn has_it(stack: &ItemStack) -> bool {
    let levels = stack.components().and_then(|parts| {
        parts
            .as_nbt()
            .get(&"minecraft:enchantments".into())
            .cloned()
    });
    matches!(levels, Some(Tag::Compound(levels)) if levels.contains_key(&ENCHANTMENT.into()))
}

fn is_on(stack: &ItemStack) -> bool {
    custom_data(stack).contains_key(&ON.into())
}

/// The key turns it on and off on the tool in hand.
pub fn toggle(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    let Some(slot) = powers::hand_slot(&*host, player, Hand::Main) else {
        return false;
    };
    let Some(stack) = powers::in_slot(&*host, player, slot).filter(has_it) else {
        return false;
    };
    let on = !is_on(&stack);
    let mut data = custom_data(&stack);
    data.remove(&ON.into());
    if on {
        data.insert(ON.into(), Tag::Byte(1));
    }
    if let Some(stack) = with_data(&stack, data) {
        let _ = player.set_inventory_slot(host, slot, Some(stack));
        let (color, key) = if on {
            ("green", "collection.on")
        } else {
            ("red", "collection.off")
        };
        flower::say(host, player.uuid(), color, key, vec![]);
    }
    true
}

/// Takes from `drops` what the tool may turn into EMC. A stack with something of its own, like a
/// full box, falls as usual.
pub fn collect(
    player: u128,
    tool: &ItemStack,
    drops: impl IntoIterator<Item = (ItemStack, [f64; 3])>,
) -> Vec<(ItemStack, [f64; 3])> {
    let mut left = Vec::new();
    let takes = has_it(tool) && is_on(tool);
    for (stack, at) in drops {
        let bare = stack
            .components()
            .is_none_or(|parts| parts.as_nbt().is_empty());
        if takes
            && bare
            && let Ok(mut mined) = MINED.lock()
        {
            mined.push(Mined { player, at, stack });
        } else {
            left.push((stack, at));
        }
    }
    left
}

/// The same for the drops of a block the game breaks.
pub fn drops(event: &mut BlockDropsEvent<'_>) {
    let (Some(player), Some(tool)) = (event.breaker, event.tool) else {
        return;
    };
    if event.cancelled || !has_it(tool) || !is_on(tool) {
        return;
    }
    event.drops.retain(|drop| {
        let stack = (drop.stack.clone(), drop.position);
        !collect(player, tool, [stack]).is_empty()
    });
}

/// Counts what was mined. What has no value falls where it would have.
pub fn tick(host: &mut dyn ServerHost) {
    let mined = match MINED.lock() {
        Ok(mut mined) if !mined.is_empty() => std::mem::take(&mut *mined),
        _ => return,
    };
    let mut by_player: BTreeMap<u128, Vec<Mined>> = BTreeMap::new();
    for one in mined {
        by_player.entry(one.player).or_default().push(one);
    }
    for (uuid, mined) in by_player {
        let mut falls = Vec::new();
        match knowledge_of(host, uuid) {
            Ok(mut known) => {
                let mut taken = Vec::new();
                for one in mined {
                    let Some(value) = unit_value(&*host, &one.stack) else {
                        falls.push(one);
                        continue;
                    };
                    let all = value.saturating_mul(u64::from(one.stack.count()));
                    let id = one.stack.item().id(&*host).to_string();
                    rules::learn(&mut known, &id, all);
                    taken.push(one);
                }
                if !taken.is_empty()
                    && let Err(why) = table::save_knowledge(host, uuid, known)
                {
                    log_later(ConsoleLevel::Warn, format!("mined items stay items: {why}"));
                    falls.append(&mut taken);
                }
                if !taken.is_empty()
                    && let Some(player) = host.player(uuid)
                {
                    let sound = "minecraft:block.amethyst_block.chime";
                    let _ = player.play_sound(host, sound, SoundSource::Players, 0.3, 1.4);
                }
            }
            Err(why) => {
                log_later(ConsoleLevel::Warn, format!("mined items stay items: {why}"));
                falls = mined;
            }
        }
        let level = host.player(uuid).and_then(|player| player.level(&*host));
        if let Some(level) = level {
            for one in falls {
                let [x, y, z] = one.at;
                let _ = level.spawn_item(host, x, y, z, one.stack, 10);
            }
        }
    }
}

pub fn forget_all() {
    if let Ok(mut mined) = MINED.lock() {
        mined.clear();
    }
}

pub fn tooltip(stack: &ItemStack, key: Text, lines: &mut Vec<(Text, u32)>) {
    if !has_it(stack) {
        return;
    }
    let (color, word) = if is_on(stack) {
        ("green", "on")
    } else {
        ("red", "off")
    };
    let word = plain(
        color,
        Text::translate(format!("tooltip.{NS}.{word}"), vec![]),
    );
    let line = Text::translate(format!("tooltip.{NS}.collection"), vec![word, key]);
    lines.push((plain("gray", line), u32::MAX));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_tool_with_the_enchantment_on_collects() {
        use super::super::fake::{alone, play};
        let _alone = alone();
        play(0x4E1D_0300, |game| {
            forget_all();
            let plain = game.item("minecraft:diamond_pickaxe");
            let levels: Compound = [(ENCHANTMENT.into(), Tag::Int(1))].into();
            let off = game.with(
                "minecraft:diamond_pickaxe",
                "minecraft:enchantments",
                Tag::Compound(levels),
            );
            let on = with_data(&off, [(ON.into(), Tag::Byte(1))].into()).unwrap();
            assert!(!has_it(&plain) && has_it(&off) && has_it(&on));
            let stone = game.stack("minecraft:cobblestone", 3);
            let box_ = game.full("minecraft:shulker_box", std::slice::from_ref(&stone));
            let drops = || [(stone.clone(), [0.0; 3]), (box_.clone(), [0.0; 3])];
            assert_eq!(collect(1, &plain, drops()).len(), 2);
            assert_eq!(collect(1, &off, drops()).len(), 2);
            let left = collect(1, &on, drops());
            assert!(left.len() == 1 && left[0].0.same_item(&box_));
            assert_eq!(MINED.lock().unwrap().len(), 1);
            forget_all();
        });
    }

    #[test]
    fn the_enchantment_is_the_one_of_the_data() {
        let file = include_str!("../data/transmuta/enchantment/alchemical_collection.json");
        assert!(file.contains("enchantment.transmuta.alchemical_collection"));
        assert!(ENCHANTMENT.ends_with(":alchemical_collection"));
    }
}
