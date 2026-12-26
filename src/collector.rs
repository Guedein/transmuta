//! The Energy Collector and the Anti-Matter Relay, without the game: how much light makes, which
//! fuel comes next, and how EMC flows to a neighbour.

/// The colours of a machine's bars on its screen: their frame, their top and their bottom.
pub type Colors = [u32; 3];

/// A collector: its storage slots, what it holds at most, and what it makes in a second of full
/// light. It gives as much each tick to a Klein Star or to its neighbours.
#[derive(Debug)]
pub struct CollectorTier {
    pub name: &'static str,
    pub inputs: usize,
    pub max: u64,
    pub rate: u64,
    pub colors: Colors,
}

pub const COLLECTORS: [CollectorTier; 3] = [
    CollectorTier {
        name: "collector_mk1",
        inputs: 8,
        max: 10_000,
        rate: 4,
        colors: [0xFFFF_D040, 0xFFFF_F0A0, 0xFFE0_9018],
    },
    CollectorTier {
        name: "collector_mk2",
        inputs: 12,
        max: 30_000,
        rate: 12,
        colors: [0xFFA8_40FF, 0xFFC8_80FF, 0xFF70_20C0],
    },
    CollectorTier {
        name: "collector_mk3",
        inputs: 16,
        max: 60_000,
        rate: 40,
        colors: [0xFFFF_3030, 0xFFFF_7060, 0xFFB0_1018],
    },
];

/// A relay: its storage slots besides the one that burns, what it holds at most, what it gives
/// and takes each tick, and the bonus of a collector beside it, in hundredths of an EMC a tick.
#[derive(Debug)]
pub struct RelayTier {
    pub name: &'static str,
    pub title: &'static str,
    pub inputs: usize,
    pub max: u64,
    pub rate: u64,
    pub bonus: u64,
    pub colors: Colors,
}

pub const RELAYS: [RelayTier; 3] = [
    RelayTier {
        name: "relay_mk1",
        title: "gui.transmuta.relay.mk1",
        inputs: 6,
        max: 100_000,
        rate: 64,
        bonus: 5,
        colors: [0xFFD6_D8E0, 0xFFFF_FFFF, 0xFF9A_9CA8],
    },
    RelayTier {
        name: "relay_mk2",
        title: "gui.transmuta.relay.mk2",
        inputs: 12,
        max: 1_000_000,
        rate: 192,
        bonus: 15,
        colors: [0xFFA8_40FF, 0xFFC8_80FF, 0xFF70_20C0],
    },
    RelayTier {
        name: "relay_mk3",
        title: "gui.transmuta.relay.mk3",
        inputs: 20,
        max: 10_000_000,
        rate: 640,
        bonus: 50,
        colors: [0xFFFF_3030, 0xFFFF_7060, 0xFFB0_1018],
    },
];

/// A collector in full light makes its rate × light / 15 per 20 ticks, counted here in 300ths of
/// an EMC per tick.
pub const PARTS_PER_EMC: u64 = 300;

/// The whole EMC that `ticks` of bonus make, the rest staying in `parts`, in hundredths.
pub fn bonus(ticks: u64, each: u64, parts: &mut u64) -> u64 {
    *parts += ticks * each;
    let whole = *parts / 100;
    *parts %= 100;
    whole
}

/// The light a collector works with: the sky's over it, less the darkening of the time and the
/// weather, so that the night (darkened by 11) gives nothing and full day 15.
pub fn daylight(sky: i32, darken: i32) -> i32 {
    ((sky - darken - 4).max(0) * 15 / 11).min(15)
}

/// Adds one tick of light to `parts`, returning the whole EMC it made.
pub fn generate(light: i32, rate: u64, parts: &mut u64) -> u64 {
    *parts += rate * u64::try_from(light.clamp(0, 15)).unwrap_or(0);
    let whole = *parts / PARTS_PER_EMC;
    *parts %= PARTS_PER_EMC;
    whole
}

/// The fuels a collector upgrades, cheapest first: those of `fuels` with a value.
pub fn fuel_chain(fuels: &[String], value: impl Fn(&str) -> Option<u64>) -> Vec<(String, u64)> {
    let mut chain: Vec<(String, u64)> = fuels
        .iter()
        .filter_map(|id| Some((id.clone(), value(id)?)))
        .collect();
    chain.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    chain.dedup_by(|a, b| a.1 == b.1);
    chain
}

/// The fuel after `fuel` and what the step costs, unless it is the last or not a fuel.
pub fn next_fuel<T: Copy + PartialEq>(chain: &[(T, u64)], fuel: T) -> Option<(T, u64)> {
    let i = chain.iter().position(|(other, _)| *other == fuel)?;
    let (next, value) = chain.get(i + 1)?;
    Some((*next, value - chain[i].1))
}

/// What each neighbour with `rooms` gets of `emc`: as much for all those that take some, and no
/// more than their room (`EmcBlockEntity.sendToAllAcceptors`).
pub fn share(emc: u64, rooms: &[u64]) -> Vec<u64> {
    let takers = rooms.iter().filter(|room| **room > 0).count() as u64;
    let each = emc.checked_div(takers).unwrap_or(0);
    rooms.iter().map(|room| each.min(*room)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_light_makes_four_twelve_or_forty_emc_a_second() {
        for (tier, wanted) in COLLECTORS.iter().zip([4, 12, 40]) {
            let mut parts = 0;
            let made: u64 = (0..20).map(|_| generate(15, tier.rate, &mut parts)).sum();
            assert_eq!(made, wanted);
            let mut parts = 0;
            let made = (0..200).map(|_| generate(0, tier.rate, &mut parts));
            assert_eq!(made.sum::<u64>(), 0);
        }
    }

    #[test]
    fn collectors_beside_a_relay_add_a_bonus() {
        for (tier, wanted) in RELAYS.iter().zip([1, 3, 10]) {
            let mut parts = 0;
            let made: u64 = (0..20).map(|_| bonus(1, tier.bonus, &mut parts)).sum();
            assert_eq!(made, wanted);
        }
    }

    #[test]
    fn the_night_makes_nothing() {
        assert_eq!(daylight(15, 0), 15);
        assert_eq!(daylight(15, 11), 0);
        assert_eq!(daylight(0, 0), 0);
        assert!(daylight(15, 6) > 0 && daylight(15, 6) < 15);
    }

    #[test]
    fn fuels_go_up_by_their_difference() {
        let fuels = [
            "minecraft:coal",
            "minecraft:charcoal",
            "minecraft:redstone",
            "x:none",
        ]
        .map(String::from);
        let chain = fuel_chain(&fuels, |id| match id {
            "minecraft:charcoal" => Some(32),
            "minecraft:redstone" => Some(64),
            "minecraft:coal" => Some(128),
            _ => None,
        });
        let chain: Vec<(&str, u64)> = chain.iter().map(|(id, v)| (id.as_str(), *v)).collect();
        assert_eq!(
            next_fuel(&chain, "minecraft:charcoal"),
            Some(("minecraft:redstone", 32))
        );
        assert_eq!(
            next_fuel(&chain, "minecraft:redstone"),
            Some(("minecraft:coal", 64))
        );
        assert_eq!(next_fuel(&chain, "minecraft:coal"), None);
        assert_eq!(next_fuel(&chain, "x:none"), None);
    }

    #[test]
    fn emc_is_shared_alike_up_to_the_room() {
        assert_eq!(share(64, &[u64::MAX, 0, 10]), [32, 0, 10]);
        assert_eq!(share(1, &[5, 5]), [0, 0]);
        assert_eq!(share(64, &[]), [0; 0]);
        assert_eq!(share(64, &[0, 100]), [0, 64]);
    }
}
