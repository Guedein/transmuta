//! Project Expansion's EMC storages: blocks that hold a lot of EMC, each side of which lets it in,
//! sends it out or is off, and that keep it when they are broken or made into the next.

use super::*;
use crate::grid::Side;

/// A storage: the most it holds, and the most it sends out in a tick.
pub struct Tier {
    pub name: &'static str,
    pub most: u64,
    pub rate: u64,
}

const fn tier(name: &'static str, most: u64, rate: u64) -> Tier {
    Tier { name, most, rate }
}

pub const TIERS: [Tier; 5] = [
    tier("basic_emc_storage", 1_000_000, 1024),
    tier("improved_emc_storage", 100_000_000, 65_536),
    tier("advanced_emc_storage", 10_000_000_000, 4_194_304),
    tier("ultimate_emc_storage", 1_000_000_000_000, 268_435_456),
    // In Project Expansion the last one has no limit: here it holds all a block entity can save.
    tier("infinity_emc_storage", flow::SAVED, flow::SAVED),
];

static ITEMS: OnceLock<[ItemKey; TIERS.len()]> = OnceLock::new();

/// The storage that `stack` is, by its place in `TIERS`.
fn tier_of(stack: &ItemStack) -> Option<usize> {
    ITEMS.get()?.iter().position(|item| *item == stack.item())
}

/// The EMC in a storage carried as an item; none for anything else.
pub fn held(stack: &ItemStack) -> Option<u64> {
    tier_of(stack).map(|_| rings::stored(stack))
}

/// The signal a comparator reads: at least 1 when there is something, 15 only when it is full.
fn signal(held: u64, most: u64) -> i32 {
    if held == 0 {
        return 0;
    }
    let part = u128::from(held) * 14 / u128::from(most);
    let part = i32::try_from(part).unwrap_or(14).min(14);
    (part + i32::from(held >= most)).max(1)
}

/// A storage keeps the EMC of the star, or of the storage, that it is made of.
pub fn crafting(event: &mut PrepareItemCraftResultEvent<'_>) {
    let Some(tier) = event.result.as_ref().and_then(tier_of) else {
        return;
    };
    let inside = event
        .inputs
        .iter()
        .flatten()
        .filter_map(|stack| held(stack).or_else(|| klein::held(stack)));
    let emc = inside.fold(0, u64::saturating_add).min(TIERS[tier].most);
    if emc > 0
        && let Some(full) = event
            .result
            .as_ref()
            .and_then(|result| rings::with_stored(result, emc))
    {
        *event.result = Some(full);
    }
}

/// A broken storage falls with the EMC it held.
pub fn drops(level: &dyn LevelHost, event: &mut BlockDropsEvent<'_>) {
    let Some(grid::Role::Storage(tier)) = grid::role(event.state.block()) else {
        return;
    };
    let data = event
        .block_entity
        .and_then(|entity| level.block_entity_data(entity));
    let emc = data.map_or(0, |data| read_emc(&data));
    let item = ITEMS.get().map(|items| items[tier]);
    if emc == 0 {
        return;
    }
    for drop in event.drops.iter_mut() {
        if Some(drop.stack.item()) == item
            && let Some(full) = rings::with_stored(&drop.stack, emc)
        {
            drop.stack = full;
            break;
        }
    }
}

pub struct Storage(pub &'static Tier);

#[mod_api::horizon_part]
impl BlockPart for Storage {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        let emc = event.stack.and_then(held).unwrap_or(0).min(self.0.most);
        if emc > 0
            && let Some(entity) = host.block_entity(event.level, event.pos)
        {
            grid::write(host, event.level, event.pos, entity, emc);
        }
    }

    fn has_analog_output(&self, _level: &dyn LevelHost, event: &mut HasAnalogOutputEvent) {
        event.output = true;
    }

    fn analog_output(&self, level: &dyn LevelHost, event: &mut AnalogOutputEvent) {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let data = level.block_entity_data_at(pos);
        event.output = data.map_or(0, |data| signal(read_emc(&data), self.0.most));
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for Storage {
    fn block_entity_ticks(&self, _host: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    /// It takes what its neighbours gave it.
    fn block_entity_tick(&self, _host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let place = flow::here(event.pos);
        flow::starts(place);
        let before = read_emc(&event.entity.nbt);
        let emc = flow::of(place, |me| {
            let emc = before.saturating_add(me.take()).min(self.0.most);
            me.holds(emc, self.0.most);
            emc
        });
        *event.reply = BlockEntityTickReply::Unchanged;
        if emc != before {
            event.entity.nbt.insert("emc".into(), long(emc));
            *event.reply = BlockEntityTickReply::Changed;
        }
    }

    /// Then it sends its own out of the sides set to.
    fn block_entity_tick_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut BlockEntityTickPostEvent<'_>,
    ) {
        let Some((level, place)) = ticked(&*host, event.entity) else {
            return;
        };
        let sides = grid::sides(&host.block_states(), event.state);
        let held = flow::of(place, |me| {
            me.closed = sides.map(|side| side != Side::Input);
            me.held()
        });
        if held == 0 || !sides.contains(&Side::Output) {
            return;
        }
        let ticks = u64::from(watch::bonus(place)) + 1;
        let most = held.min(self.0.rate.saturating_mul(ticks));
        let mut left = most;
        for side in Direction::ALL {
            if sides[side as usize] == Side::Output {
                let to = (flow::beside(place.1, side), side.opposite());
                left -= grid::send(host, level, place, to, left);
            }
        }
        if left < most {
            grid::write(host, level, place.1, event.entity, held - (most - left));
        }
    }
}

/// What the tooltip says of a storage.
pub fn tooltip(stack: &ItemStack, lines: &mut Vec<(Text, u32)>) {
    let Some(tier) = tier_of(stack).map(|n| &TIERS[n]) else {
        return;
    };
    let limit = |value: u64| {
        if value == flow::SAVED {
            Text::literal("INFINITY")
        } else {
            emc_text(value)
        }
    };
    let mut say = |key: &str, value: Option<Text>| {
        let words = value.map(|value| plain("green", value));
        let line = Text::translate(
            format!("tooltip.{NS}.storage{key}"),
            words.into_iter().collect::<Vec<_>>(),
        );
        lines.push((plain("gray", line), u32::MAX));
    };
    say("", None);
    say(".sides", None);
    say(".capacity", Some(limit(tier.most)));
    say(".rate", Some(limit(tier.rate)));
    let held = rings::stored(stack);
    if held > 0 {
        say(".stored", Some(emc_text(held)));
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let _ = ITEMS.set(TIERS.map(|tier| registrar.item_key(&format!("{NS}:{}", tier.name))));
    for tier in &TIERS {
        let kind = registrar
            .block_entity_type(tier.name)
            .blocks(&[tier.name])
            .build();
        if let Err(error) = registrar.block_entity_part(&kind, Storage(tier)) {
            log_later(
                ConsoleLevel::Warn,
                format!("{} part refused: {error:?}", tier.name),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comparator_reads_how_full_it_is() {
        let most = TIERS[0].most;
        for (held, seen) in [(0, 0), (1, 1), (most / 2, 7), (most - 1, 13), (most, 15)] {
            assert_eq!(signal(held, most), seen, "{held}");
        }
        assert_eq!(signal(flow::SAVED, flow::SAVED), 15);
    }
}
