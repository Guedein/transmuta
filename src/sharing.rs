//! The Knowledge Sharing Book: a player signs it, and another learns from it all they know.

use mod_api::*;

use super::rings::{custom_data, with_data};
use super::{
    BACKUP, KNOWLEDGE, Knowledge, NS, flower, knowledge_of, plain, powers, rules, server_values,
    table,
};

pub const BOOK: &str = "transmuta:knowledge_sharing_book";
pub const SHINES: &str = "minecraft:enchantment_glint_override";

struct Book;

/// What the author knows; from the world's copy when they are away.
fn known_by(host: &mut dyn ServerHost, author: u128) -> Option<Knowledge> {
    if host.player(author).is_some()
        && let Ok(Some(known)) = KNOWLEDGE.get_existing(host, Holder::Player(author))
    {
        return Some(known);
    }
    BACKUP
        .get_existing(host, Holder::Level)
        .ok()
        .flatten()?
        .remove(&author)
}

/// Teaches `to` what `from` knows; how many items that was.
fn teach(from: &Knowledge, to: &mut Knowledge, valued: impl Iterator<Item = String>) -> usize {
    let mut taught = 0;
    let mut one = |id: &str| {
        if id != rules::TOME && !to.knows(id) && rules::learn(to, id, 0) {
            taught += 1;
        }
    };
    // Who learned the Tome knows everything that has a value.
    if from.full {
        valued.for_each(|id| one(&id));
    }
    from.learned.iter().for_each(|id| one(id));
    taught
}

/// `stack` with `player`'s name in it; it shines.
pub fn signed(host: &dyn Host, stack: &ItemStack, player: u128) -> Option<ItemStack> {
    let mut data = custom_data(stack);
    flower::sign(host, &mut data, player);
    let mut out = with_data(stack, data)?;
    let mut parts = out.components()?.as_nbt().clone();
    parts.insert(SHINES.into(), Tag::Byte(1));
    out.set_components(parts).ok()?;
    Some(out)
}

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
        let sound = |host: &mut dyn ServerHost, sound: &str| {
            let _ = player.play_sound(host, sound, SoundSource::Players, 0.8, 1.0);
        };
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            let stack = signed(&*host, event.stack, event.player)?;
            if player.set_inventory_slot(host, slot, Some(stack)).is_ok() {
                flower::say(host, event.player, "green", "sharing.signed", vec![]);
                sound(host, "minecraft:item.book.page_turn");
            }
            return Some(InteractionResult::SuccessServer);
        }
        let data = custom_data(event.stack);
        let refuse = |host: &mut dyn ServerHost, why: &str| {
            flower::say(host, event.player, "red", why, vec![]);
            Some(InteractionResult::Fail)
        };
        let Some(author) = flower::owner(&data) else {
            return refuse(host, "sharing.blank");
        };
        if author == event.player {
            return refuse(host, "sharing.own");
        }
        let (Some(from), Ok(mut to)) = (known_by(host, author), knowledge_of(host, event.player))
        else {
            return refuse(host, "sharing.unread");
        };
        let valued = server_values();
        let taught = teach(&from, &mut to, valued.keys().cloned());
        if taught == 0 {
            return refuse(host, "sharing.nothing");
        }
        // The book goes first: a refusal must not teach for free.
        if player.set_inventory_slot(host, slot, None).is_err() {
            return Some(InteractionResult::Fail);
        }
        if table::save_knowledge(host, event.player, to).is_err() {
            let _ = player.set_inventory_slot(host, slot, Some(event.stack.clone()));
            return refuse(host, "sharing.unread");
        }
        let count = Text::literal(rules::group_digits(taught as u64));
        let name = Text::literal(flower::owner_name(&data));
        flower::say(
            host,
            event.player,
            "green",
            "sharing.learned",
            vec![count, name],
        );
        sound(host, "minecraft:entity.player.levelup");
        Some(InteractionResult::SuccessServer)
    }
}

pub fn tooltip(id: &str, stack: &ItemStack, lines: &mut Vec<(Text, u32)>) {
    if id != BOOK {
        return;
    }
    let data = custom_data(stack);
    let line = if flower::owner(&data).is_some() {
        let name = plain("aqua", Text::literal(flower::owner_name(&data)));
        Text::translate(format!("tooltip.{NS}.sharing.signed"), vec![name])
    } else {
        Text::translate(format!("tooltip.{NS}.sharing"), vec![])
    };
    lines.push((plain("gray", line), u32::MAX));
}

pub fn register(registrar: &mut dyn Registrar) {
    let book = registrar.item_key(BOOK);
    registrar.item_part(book, Book);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_book_teaches_what_its_reader_does_not_know() {
        let mut from = Knowledge::default();
        for id in ["minecraft:stone", "minecraft:dirt", rules::TOME] {
            from.learned.insert(id.into());
        }
        let mut to = Knowledge::default();
        to.learned.insert("minecraft:dirt".into());
        to.emc = 7;
        let valued = || {
            ["minecraft:stone", "minecraft:diamond"]
                .map(String::from)
                .into_iter()
        };
        assert_eq!(teach(&from, &mut to, valued()), 1);
        assert!(to.knows("minecraft:stone") && !to.knows("minecraft:diamond"));
        // The Tome's own knowledge is taught, not the Tome.
        from.full = true;
        assert_eq!(teach(&from, &mut to, valued()), 1);
        assert!(to.knows("minecraft:diamond") && !to.full && to.emc == 7);
        assert_eq!(teach(&from, &mut to, valued()), 0);
    }
}
