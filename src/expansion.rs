//! Project Expansion's sixteen collectors and relays: the relay that passes EMC on once a second,
//! and what the tooltips say of them.

use super::*;
use crate::collector::{EXPANDED, EXPANDED_RELAYS, ExpandedRelay, FLOWERS, LINKS};

/// The most EMC a relay holds: all that a block entity can save.
const RELAY_MOST: u64 = i64::MAX as u64;

/// A relay without slots nor screen: it takes what the collectors beside it give, adds their
/// bonus, and passes it all on once a second, to anything but another relay.
pub struct Relay(pub &'static ExpandedRelay);

#[mod_api::horizon_part]
impl BlockPart for Relay {}

impl Relay {
    fn work(&self, event: &mut BlockEntityTickEvent<'_>, place: Place) -> Did {
        let before = read_emc(&event.entity.nbt);
        let (given, due) = flow::of(place, |me| {
            // A bonus a second is five hundredths of it a tick.
            let ticks = me.take_bonus();
            let bonus = collector::bonus(ticks, self.0.bonus * 5, &mut me.parts);
            (me.take().saturating_add(bonus), me.second())
        });
        let mut emc = before.saturating_add(given).min(RELAY_MOST);
        if due {
            flow::give(place, &mut emc, self.0.rate, false);
        }
        flow::of(place, |me| me.relays(emc, RELAY_MOST));
        if emc != before {
            event.entity.nbt.insert("emc".into(), long(emc));
            Did::Changed
        } else if emc > 0 {
            // It waits for its second.
            Did::Unseen
        } else {
            Did::Nothing
        }
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for Relay {
    fn block_entity_ticks(&self, _host: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        hurried(host, event, |_, event, place| self.work(event, place));
    }

    fn block_entity_tick_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut BlockEntityTickPostEvent<'_>,
    ) {
        ticked(&*host, event.entity);
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    for tier in &EXPANDED_RELAYS {
        let kind = registrar
            .block_entity_type(tier.name)
            .blocks(&[tier.name])
            .build();
        if let Err(error) = registrar.block_entity_part(&kind, Relay(tier)) {
            log_later(
                ConsoleLevel::Warn,
                format!("{} part refused: {error:?}", tier.name),
            );
        }
    }
}

/// The blocks of the last steps that stand alone.
const BLOCKS: [&str; 7] = [
    "arcane_transmutation_table",
    grid::PIPE,
    refinery::NAME,
    "condenser_mk3",
    interface::NAME,
    "ianthium_block",
    "raw_ianthium_block",
];

/// The names of the blocks, which must drop when a player breaks them.
pub fn blocks() -> impl Iterator<Item = &'static str> {
    let collectors = EXPANDED.iter().map(|tier| tier.name);
    collectors
        .chain(EXPANDED_RELAYS.iter().map(|tier| tier.name))
        .chain(FLOWERS.iter().map(|tier| tier.name))
        .chain(LINKS.iter().map(|tier| tier.name))
        .chain([flower::SUN])
        .chain(storage::TIERS.iter().map(|tier| tier.name))
        .chain(BLOCKS)
        .chain(vault::names())
}

/// What the tooltip says of `count` of the item `id`.
pub fn tooltip(id: &str, count: u32, lines: &mut Vec<(Text, u32)>) {
    let Some(name) = id.strip_prefix(NS).and_then(|rest| rest.strip_prefix(':')) else {
        return;
    };
    let mut say = |key: &str, value: Option<Text>| {
        let words = value.map(|value| plain("green", value));
        let line = Text::translate(
            format!("tooltip.{NS}.{key}"),
            words.into_iter().collect::<Vec<_>>(),
        );
        lines.push((plain("gray", line), u32::MAX));
    };
    if let Some(tier) = EXPANDED.iter().find(|tier| tier.name == name) {
        say("collector", None);
        say("collector.emc", Some(emc_text(tier.rate)));
        if count > 1 {
            let all = tier.rate.saturating_mul(u64::from(count));
            say("collector.stack_emc", Some(emc_text(all)));
        }
        say("collector.max_storage", Some(emc_text(tier.max)));
    } else if let Some(tier) = EXPANDED_RELAYS.iter().find(|tier| tier.name == name) {
        say("relay", None);
        say("relay.bonus", Some(emc_text(tier.bonus)));
        let transfer = if tier.rate == RELAY_MOST {
            Text::literal("INFINITY")
        } else {
            emc_text(tier.rate)
        };
        say("relay.transfer", Some(transfer));
    } else if let Some(tier) = FLOWERS.iter().find(|tier| tier.name == name) {
        say("flower", None);
        say("flower.emc", Some(emc_text(tier.rate)));
        if count > 1 {
            let all = tier.rate.saturating_mul(u64::from(count));
            say("flower.stack_emc", Some(emc_text(all)));
        }
    } else if let Some(tier) = LINKS.iter().find(|tier| tier.name == name) {
        let limit = |value: u64| {
            if tier.emc == u64::MAX {
                Text::literal("INFINITY")
            } else {
                emc_text(value)
            }
        };
        say("link", None);
        say("link.items", Some(limit(tier.items.into())));
        say("link.fluids", Some(limit(tier.fluid.into())));
        let part = Text::literal(format!("{}%", tier.efficiency));
        say("link.efficiency", Some(part));
        say("link.emc", Some(limit(tier.emc)));
    } else if name == flower::SUN {
        say("sun", None);
        say("sun.bonus", Some(emc_text(flower::SUN_BONUS)));
    } else if name == refinery::NAME {
        say("refinery", None);
    } else if name == "condenser_mk3" {
        say("condenser_mk3", None);
    } else if name == interface::NAME {
        say("interface", None);
    } else if name == "final_star" {
        say("final_star", None);
    } else if name == "final_star_shard" || name.ends_with("_compressed_collector") {
        say("ingredient", None);
    }
}
