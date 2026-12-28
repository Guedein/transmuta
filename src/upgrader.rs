//! The Matter Upgrader: a collector, a relay, a power flower or an EMC link becomes the next one
//! where it stands, with all it holds, for the difference of their values.

use mod_api::*;

use super::collector::{EXPANDED, EXPANDED_RELAYS, FLOWERS, LINKS};
use super::{
    ConsoleLevel, NS, emc_text, flower, grid, knowledge_of, log_later, plain, rules, server_values,
    table,
};

pub const UPGRADER: &str = "transmuta:matter_upgrader";
/// More slots than any of these blocks has.
const SLOTS: u32 = 64;

/// What comes after a block of one of the four families.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    Block(&'static str),
    Last,
}

/// The next block, and whether only the owner may upgrade; none for any other block.
fn next(name: &str) -> Option<(Next, bool)> {
    fn after(names: impl Iterator<Item = &'static str>, name: &str) -> Option<Next> {
        let mut names = names.skip_while(|one| *one != name);
        names.next()?;
        Some(names.next().map_or(Next::Last, Next::Block))
    }
    None.or_else(|| Some((after(EXPANDED.iter().map(|t| t.name), name)?, false)))
        .or_else(|| Some((after(EXPANDED_RELAYS.iter().map(|t| t.name), name)?, false)))
        .or_else(|| Some((after(FLOWERS.iter().map(|t| t.name), name)?, true)))
        .or_else(|| Some((after(LINKS.iter().map(|t| t.name), name)?, true)))
}

struct Upgrader;

#[mod_api::horizon_part]
impl ItemPart for Upgrader {
    fn on_item_use_first(
        &self,
        host: &mut dyn ServerHost,
        event: &mut OnItemUseFirstEvent<'_>,
    ) -> Option<InteractionResult> {
        let (uuid, pos) = (event.click.player, event.click.pos);
        let player = host.player(uuid)?;
        let level = player.level(&*host)?;
        let state = level.block_state(&*host, pos)?;
        let id = state.block().id(&*host);
        let (next, owned) = next(id.strip_prefix(NS)?.strip_prefix(':')?)?;
        if player.may_build(&*host) != Some(true) || player.may_interact(&*host, pos) != Some(true)
        {
            return Some(InteractionResult::Fail);
        }
        match upgrade(host, player, level, pos, state, next, owned) {
            Ok(cost) => {
                flower::say(host, uuid, "green", "upgraded", vec![emc_text(cost)]);
                let middle = pos.map(|v| f64::from(v) + 0.5);
                let sound = "minecraft:block.smithing_table.use";
                let _ = level.play_sound(host, sound, middle, SoundSource::Blocks, 1.0, 1.0);
                Some(InteractionResult::SuccessServer)
            }
            Err(why) => {
                if let Some((key, with)) = why {
                    flower::say(host, uuid, "red", key, with);
                }
                Some(InteractionResult::Fail)
            }
        }
    }
}

/// Why nothing changed; none when the player was told already.
type Refusal = Option<(&'static str, Vec<Text>)>;

fn upgrade(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    pos: [i32; 3],
    old: BlockState,
    next: Next,
    owned: bool,
) -> Result<u64, Refusal> {
    const FAILED: Refusal = None;
    let uuid = player.uuid();
    let Next::Block(name) = next else {
        return Err(Some(("upgrade.last", vec![])));
    };
    let entity = host.block_entity(level, pos).ok_or(FAILED)?;
    if owned && !flower::is_theirs(host, entity, uuid) {
        return Err(None);
    }
    let id = format!("{NS}:{name}");
    let free = player.has_infinite_materials(&*host) == Some(true);
    let mut known = knowledge_of(host, uuid).map_err(|_| FAILED)?;
    if !free && !known.knows(&id) {
        let name = Text::translate(format!("block.{NS}.{name}"), vec![]);
        return Err(Some(("upgrade.unlearned", vec![name])));
    }
    let values = server_values();
    let value = |id: &str| values.get(id).copied();
    let cost = match (value(&old.block().id(&*host)), value(&id)) {
        _ if free => 0,
        (Some(old), Some(new)) => new.saturating_sub(old),
        // Without a value there is no price.
        _ => return Err(Some(("upgrade.unlearned", vec![Text::literal(id)]))),
    };
    if !rules::pay(&mut known, cost, 1) {
        return Err(Some(("upgrade.poor", vec![emc_text(cost)])));
    }
    let new = alike(&*host, old, &id).ok_or(FAILED)?;
    if !swap(host, level, pos, old, new) {
        return Err(Some(("upgrade.failed", vec![])));
    }
    if cost > 0
        && let Err(why) = table::save_knowledge(host, uuid, known)
    {
        log_later(ConsoleLevel::Warn, format!("an upgrade was free: {why}"));
    }
    Ok(cost)
}

/// The state of block `id` with what it shares with `old`, such as the side it looks at.
pub fn alike(host: &dyn Host, old: BlockState, id: &str) -> Option<BlockState> {
    let states = host.block_states();
    let mut kept = Vec::new();
    old.visit_properties(&states, |name, value| {
        kept.push((name.to_string(), value.to_string()));
    })
    .ok()?;
    let mut new = host.block_state_id(id)?;
    for (name, value) in kept {
        new = new.with(&states, &name, &value).unwrap_or(new);
    }
    Some(new)
}

/// Puts `new` in the place of `old` with all the block holds. The old block is emptied before it
/// goes, so nothing of it falls and nothing is there twice.
pub fn swap(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    old: BlockState,
    new: BlockState,
) -> bool {
    let Some(entity) = host.block_entity(level, pos) else {
        return false;
    };
    let Some(data) = entity.data(&*host) else {
        return false;
    };
    let mut bare = data.clone();
    if bare.remove(&"Items".into()).is_some() {
        let _ = entity.replace_data_quiet(host, bare);
    }
    let empty = (0..SLOTS)
        .map_while(|slot| entity.item_slot(&*host, slot).ok())
        .all(|stack| stack.is_none());
    let put = |host: &mut dyn ServerHost, state| {
        grid::set(host, level, pos, state);
        level.block_state(&*host, pos) == Some(state)
            && host
                .block_entity(level, pos)
                .is_some_and(|entity| entity.replace_data(host, data.clone()).is_ok())
    };
    if empty && put(host, new) {
        return true;
    }
    if !put(host, old) {
        log_later(
            ConsoleLevel::Error,
            format!("an upgrade at {pos:?} lost what the block held: {data:?}"),
        );
    }
    false
}

pub fn tooltip(id: &str, lines: &mut Vec<(Text, u32)>) {
    if id == UPGRADER {
        for (color, key) in [("gray", "upgrader"), ("green", "upgrader.needs")] {
            let line = Text::translate(format!("tooltip.{NS}.{key}"), vec![]);
            lines.push((plain(color, line), u32::MAX));
        }
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let item = registrar.item_key(UPGRADER);
    registrar.item_part(item, Upgrader);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_family_goes_up_one_step_at_a_time() {
        for (names, owned) in [
            (EXPANDED.each_ref().map(|t| t.name), false),
            (EXPANDED_RELAYS.each_ref().map(|t| t.name), false),
            (FLOWERS.each_ref().map(|t| t.name), true),
            (LINKS.each_ref().map(|t| t.name), true),
        ] {
            for pair in names.windows(2) {
                assert_eq!(next(pair[0]), Some((Next::Block(pair[1]), owned)));
            }
            assert_eq!(next(names[15]), Some((Next::Last, owned)));
        }
        for other in ["collector_mk1", "relay_mk1", "transmutation_table", ""] {
            assert_eq!(next(other), None, "{other}");
        }
    }
}
