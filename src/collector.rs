//! The Energy Collector and the Anti-Matter Relay, without the game: how much light makes, which
//! fuel comes next, and how EMC flows to a neighbour.

/// The colours of a machine's bars on its screen: their frame, their top and their bottom.
pub type Colors = [u32; 3];

/// A collector: its storage slots, what it holds at most, and what it makes in a second of full
/// light. It gives as much each tick to a Klein Star or to its neighbours.
#[derive(Debug)]
pub struct CollectorTier {
    pub name: &'static str,
    /// The picture of its screen, by its number of slots.
    pub picture: &'static str,
    pub inputs: usize,
    pub max: u64,
    pub rate: u64,
    pub colors: Colors,
}

/// ProjectE's own, which can't be made since 1.2.0: those of older worlds still work.
pub const COLLECTORS: [CollectorTier; 3] = [
    CollectorTier {
        name: "collector_mk1",
        picture: "collector_mk1",
        inputs: 8,
        max: 10_000,
        rate: 4,
        colors: [0xFFFF_D040, 0xFFFF_F0A0, 0xFFE0_9018],
    },
    CollectorTier {
        name: "collector_mk2",
        picture: "collector_mk2",
        inputs: 12,
        max: 30_000,
        rate: 12,
        colors: [0xFFA8_40FF, 0xFFC8_80FF, 0xFF70_20C0],
    },
    CollectorTier {
        name: "collector_mk3",
        picture: "collector_mk3",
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

/// ProjectE's own, which can't be made since 1.1.10: those of older worlds still work.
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

/// One of Project Expansion's relays: the EMC it passes on at once every second, and the bonus of
/// a collector beside it, in EMC a second.
#[derive(Debug)]
pub struct ExpandedRelay {
    pub name: &'static str,
    pub rate: u64,
    pub bonus: u64,
}

/// What a collector holds: a minute of what it makes, rounded up to a quarter of its first digit's
/// unit (`Fuel.getCollectorEMCLimit`).
const fn minute(rate: u64) -> u64 {
    let minute = rate * 60;
    let mut unit = 100;
    while minute / unit >= 10 {
        unit *= 10;
    }
    let step = unit / 4;
    minute.div_ceil(step) * step
}

const fn expanded(name: &'static str, level: u32, colors: Colors) -> CollectorTier {
    let rate = 4 * 6u64.pow(level);
    let (picture, inputs) = match level {
        0 => ("collector_mk1", 8),
        1 => ("collector_mk2", 12),
        _ => ("collector_mk3", 16),
    };
    // The first ones took the place of ProjectE's three, and hold no less than they did.
    let least = match level {
        0 => 10_000,
        1 => 30_000,
        2 | 3 => 60_000,
        _ => 0,
    };
    let minute = minute(rate);
    CollectorTier {
        name,
        picture,
        inputs,
        max: if minute < least { least } else { minute },
        rate,
        colors,
    }
}

const fn expanded_relay(name: &'static str, level: u32) -> ExpandedRelay {
    let rate = if level == 15 {
        i64::MAX as u64
    } else {
        64 * 6u64.pow(level)
    };
    ExpandedRelay {
        name,
        rate,
        bonus: 6u64.pow(level),
    }
}

/// One of Project Expansion's power flowers: the EMC it makes in a second, that of eighteen
/// collectors beside thirty relays of its level.
#[derive(Debug)]
pub struct ExpandedFlower {
    pub name: &'static str,
    pub rate: u64,
}

/// One of its EMC links: the EMC it takes in a second, the items it burns and those it sells, the
/// thousandths of a bucket of fluid, its places, and the part of the empty bucket, in hundredths,
/// that a fluid does not cost.
#[derive(Debug)]
pub struct ExpandedLink {
    pub name: &'static str,
    pub emc: u64,
    pub items: u32,
    pub fluid: u32,
    pub slots: usize,
    pub efficiency: u32,
}

const fn expanded_flower(name: &'static str, level: u32) -> ExpandedFlower {
    ExpandedFlower {
        name,
        rate: (4 * 18 + 30) * 6u64.pow(level),
    }
}

const fn expanded_link(name: &'static str, level: u32) -> ExpandedLink {
    const EFFICIENCY: [u32; 16] = [0, 2, 6, 10, 15, 20, 26, 32, 39, 46, 54, 62, 71, 80, 90, 100];
    // The last has no limit.
    let last = level == 15;
    ExpandedLink {
        name,
        emc: if last { u64::MAX } else { 16u64.pow(level + 1) },
        items: if last { i32::MAX as u32 } else { 1 << level },
        fluid: if last { i32::MAX as u32 } else { 1000 << level },
        slots: 3 * (level as usize + 1),
        efficiency: EFFICIENCY[level as usize],
    }
}

macro_rules! levels {
    ($($level:literal $name:literal $colors:expr),* $(,)?) => {
        /// Project Expansion's collectors: each makes six times as much as the one before.
        pub static EXPANDED: [CollectorTier; 16] =
            [$(expanded(concat!($name, "_collector"), $level, $colors)),*];
        /// Project Expansion's relays.
        pub static EXPANDED_RELAYS: [ExpandedRelay; 16] =
            [$(expanded_relay(concat!($name, "_relay"), $level)),*];
        /// Project Expansion's power flowers.
        pub static FLOWERS: [ExpandedFlower; 16] =
            [$(expanded_flower(concat!($name, "_power_flower"), $level)),*];
        /// Project Expansion's EMC links.
        pub static LINKS: [ExpandedLink; 16] =
            [$(expanded_link(concat!($name, "_emc_link"), $level)),*];
    };
}

levels! {
    0 "basic" [0xFFD6_D8E0, 0xFFFF_FFFF, 0xFF9A_9CA8],
    1 "dark" [0xFFA8_40FF, 0xFFC8_80FF, 0xFF70_20C0],
    2 "red" [0xFFFF_3030, 0xFFFF_7060, 0xFFB0_1018],
    3 "magenta" [0xFFE0_38C0, 0xFFFF_92E0, 0xFF9A_1480],
    4 "pink" [0xFFFF_80B2, 0xFFFF_CED8, 0xFFC0_507E],
    5 "purple" [0xFF9A_34DC, 0xFFE2_8EFF, 0xFF60_1490],
    6 "violet" [0xFF62_48F0, 0xFFA4_A6FF, 0xFF38_24A8],
    7 "blue" [0xFF1E_6CFA, 0xFF5C_C8FF, 0xFF0C_40B0],
    8 "cyan" [0xFF16_C8DE, 0xFF7E_FAF0, 0xFF06_7C94],
    9 "green" [0xFF18_963A, 0xFF86_E85C, 0xFF0A_6426],
    10 "lime" [0xFF8A_E224, 0xFFDA_FC5C, 0xFF50_980E],
    11 "yellow" [0xFFFA_D622, 0xFFFF_F280, 0xFFB0_880A],
    12 "orange" [0xFFFA_8012, 0xFFFF_CE54, 0xFFB0_4E06],
    13 "white" [0xFFDE_E2F0, 0xFFFF_FFFF, 0xFFA0_A6BA],
    14 "fading" [0xFF60_E0FF, 0xFFFF_90E0, 0xFF60_50E0],
    15 "final" [0xFFFF_C43C, 0xFFFF_ECA0, 0xFF96_6010],
}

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

/// The fuel after `fuel` and what the step costs, unless it is not a fuel, the last, or the last
/// that a collector holding at most `max` can pay for.
pub fn next_fuel<T: Copy + PartialEq>(chain: &[(T, u64)], fuel: T, max: u64) -> Option<(T, u64)> {
    let i = chain.iter().position(|(other, _)| *other == fuel)?;
    let (next, value) = chain.get(i + 1)?;
    let cost = value - chain[i].1;
    (cost <= max).then_some((*next, cost))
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
    fn each_expanded_collector_makes_six_times_the_one_before() {
        let max = |n: usize| EXPANDED[n].max;
        assert_eq!(
            [max(0), max(1), max(2), max(3)],
            [10_000, 30_000, 60_000, 60_000]
        );
        assert_eq!((EXPANDED[3].rate, EXPANDED[3].inputs), (864, 16));
        assert_eq!([minute(4), minute(144)], [250, 8_750]);
        assert_eq!(EXPANDED[15].rate, 1_880_739_938_304);
        assert_eq!(max(15), 125_000_000_000_000);
        for (tier, next) in EXPANDED.iter().zip(&EXPANDED[1..]) {
            assert_eq!(tier.rate * 6, next.rate);
            assert!(tier.max >= tier.rate * 60, "{}", tier.name);
        }
        for tier in &EXPANDED {
            let mut parts = 0;
            let made: u64 = (0..20).map(|_| generate(15, tier.rate, &mut parts)).sum();
            assert_eq!(made, tier.rate, "{}", tier.name);
        }
        assert_eq!((EXPANDED_RELAYS[0].rate, EXPANDED_RELAYS[0].bonus), (64, 1));
        assert_eq!(EXPANDED_RELAYS[14].rate, 5_015_306_502_144);
        assert_eq!(EXPANDED_RELAYS[15].bonus, 470_184_984_576);
        assert_eq!((FLOWERS[0].rate, FLOWERS[1].rate), (102, 612));
        assert_eq!(FLOWERS[15].rate, 47_958_868_426_752);
        for (n, flower) in FLOWERS.iter().enumerate() {
            let made = 18 * EXPANDED[n].rate + 30 * EXPANDED_RELAYS[n].bonus;
            assert_eq!(flower.rate, made, "{}", flower.name);
        }
        let link = &LINKS[0];
        assert_eq!((link.emc, link.items, link.fluid), (16, 1, 1000));
        assert_eq!((link.slots, LINKS[15].slots), (3, 48));
        assert_eq!((LINKS[14].emc, LINKS[14].items), (1 << 60, 16_384));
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
            next_fuel(&chain, "minecraft:charcoal", 100),
            Some(("minecraft:redstone", 32))
        );
        assert_eq!(
            next_fuel(&chain, "minecraft:redstone", 100),
            Some(("minecraft:coal", 64))
        );
        assert_eq!(next_fuel(&chain, "minecraft:coal", 100), None);
        assert_eq!(next_fuel(&chain, "x:none", 100), None);
    }

    #[test]
    fn a_collector_stops_at_the_last_fuel_it_can_pay_for() {
        // The end of the chain, with the values of the game.
        let chain = [
            ("alchemical_coal_block", 4_608),
            ("aeternalis_fuel", 8_192),
            ("mobius_fuel_block", 18_432),
            ("magenta_fuel", 32_768),
            ("aeternalis_fuel_block", 73_728),
            ("pink_fuel", 131_072),
            ("magenta_fuel_block", 294_912),
            ("purple_fuel", 524_288),
        ];
        let last = |max| {
            let mut fuel = chain[0].0;
            while let Some((next, _)) = next_fuel(&chain, fuel, max) {
                fuel = next;
            }
            fuel
        };
        let stops = ["aeternalis_fuel", "magenta_fuel", "pink_fuel"];
        assert_eq!([0, 1, 2].map(|n| last(COLLECTORS[n].max)), stops);
    }

    #[test]
    fn emc_is_shared_alike_up_to_the_room() {
        assert_eq!(share(64, &[u64::MAX, 0, 10]), [32, 0, 10]);
        assert_eq!(share(1, &[5, 5]), [0, 0]);
        assert_eq!(share(64, &[]), [0; 0]);
        assert_eq!(share(64, &[0, 100]), [0, 64]);
    }
}
