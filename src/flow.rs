//! What the mod's machines know of each other from one tick to the next: the EMC one gives
//! another, the light over a collector, the target of a condenser.
//!
//! A machine's tick says where it is, but not in which dimension. The game announces each
//! dimension before its machines (`level_starts`), which tells those at the same place in two
//! dimensions apart. A server with regions runs several dimensions at once: from the first time
//! that shows, only the place counts.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{LazyLock, Mutex, PoisonError};

use mod_api::LevelRef;

use super::{SERVER_TICKS, collector};

/// Where a machine is: its dimension, unless they can't be told apart, and its position.
pub type Place = (Option<LevelRef>, [i32; 3]);

/// What is known of a machine. What it says of itself in its tick lasts until its next one.
#[derive(Default)]
pub struct Machine {
    /// The server's tick at its last tick, and at the one before.
    last: u32,
    before: u32,
    /// The EMC it holds, and the most it takes: nothing, for one that takes none.
    held: u64,
    most: u64,
    /// A relay takes from collectors alone, which add its bonus.
    relay: bool,
    /// The EMC given to it since its last tick, and the ticks of bonus.
    given: u64,
    bonus: u64,
    /// The parts of an EMC it has made, too few to count yet.
    pub parts: u64,
    /// Its level and the light over it, read after its tick.
    pub level: Option<LevelRef>,
    pub light: i32,
    /// What a condenser makes: an item, or nothing yet.
    pub target: Option<Option<String>>,
}

impl Machine {
    /// It holds `held` EMC now, and takes some until it has `most`.
    pub fn holds(&mut self, held: u64, most: u64) {
        (self.held, self.most) = (held, most);
    }

    /// The same for a relay.
    pub fn relays(&mut self, held: u64, most: u64) {
        self.holds(held, most);
        self.relay = true;
    }

    /// The EMC given to it since the last time.
    pub fn take(&mut self) -> u64 {
        std::mem::take(&mut self.given)
    }

    /// The ticks of bonus given to it since the last time.
    pub fn take_bonus(&mut self) -> u64 {
        std::mem::take(&mut self.bonus)
    }
}

#[derive(Default)]
struct Memory {
    /// The dimension whose machines tick now.
    now: Option<LevelRef>,
    /// Several dimensions tick at once: only the place counts.
    mixed: bool,
    machines: HashMap<Place, Machine>,
}

static MEMORY: LazyLock<Mutex<Memory>> = LazyLock::new(Default::default);

/// How long a machine that no longer ticks is still taken for one: a hopper may work before it.
const FRESH: u32 = 4;

const SIDES: [[i32; 3]; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];

impl Memory {
    fn place(&self, level: Option<LevelRef>, pos: [i32; 3]) -> Place {
        (level.filter(|_| !self.mixed), pos)
    }

    /// A machine of `level` has just ticked: was it the dimension announced?
    fn confirm(&mut self, level: LevelRef) {
        if !self.mixed && self.now != Some(level) {
            self.mixed = true;
            self.machines.clear();
        }
    }

    fn starts(&mut self, place: Place, tick: u32) {
        let machine = self.machines.entry(place).or_insert_with(|| Machine {
            last: tick,
            ..Machine::default()
        });
        machine.before = std::mem::replace(&mut machine.last, tick);
        (machine.most, machine.relay, machine.target) = (0, false, None);
    }

    fn give(&mut self, place: Place, emc: &mut u64, rate: u64, collector: bool, tick: u32) {
        if *emc == 0 {
            return;
        }
        // A machine that has not ticked since this one's last tick is gone, or asleep.
        let since = self.machines.get(&place).map_or(tick, |me| me.before);
        let long_ago = tick.wrapping_sub(since);
        let mut beside = Vec::new();
        for side in SIDES {
            let at = (
                place.0,
                std::array::from_fn(|axis| place.1[axis] + side[axis]),
            );
            if let Some(other) = self.machines.get(&at)
                && tick.wrapping_sub(other.last) <= long_ago
                && other.most > 0
                && (collector || !other.relay)
            {
                let full = other.held.saturating_add(other.given);
                beside.push((at, other.most.saturating_sub(full)));
            }
        }
        let rooms: Vec<u64> = beside.iter().map(|(_, room)| *room).collect();
        let parts = collector::share(rate.min(*emc), &rooms);
        for ((at, _), part) in beside.into_iter().zip(parts) {
            let other = self.machines.entry(at).or_default();
            other.given += part;
            other.bonus += u64::from(other.relay);
            *emc -= part;
        }
    }
}

fn memory<T>(what: impl FnOnce(&mut Memory) -> T) -> T {
    what(&mut MEMORY.lock().unwrap_or_else(PoisonError::into_inner))
}

fn tick() -> u32 {
    SERVER_TICKS.load(Ordering::Relaxed)
}

/// The machines of `level` tick next.
pub fn level_starts(level: LevelRef) {
    memory(|memory| memory.now = Some(level));
}

/// The place `pos` of the dimension that ticks now.
pub fn here(pos: [i32; 3]) -> Place {
    memory(|memory| memory.place(memory.now, pos))
}

/// The place `pos` of `level`.
pub fn there(level: LevelRef, pos: [i32; 3]) -> Place {
    memory(|memory| memory.place(Some(level), pos))
}

/// The machine at `pos` has just ticked in `level`, as the game says once it has.
pub fn ticked(level: LevelRef, pos: [i32; 3]) -> Place {
    memory(|memory| {
        memory.confirm(level);
        memory.place(Some(level), pos)
    })
}

/// The machine at `place` starts its tick.
pub fn starts(place: Place) {
    memory(|memory| memory.starts(place, tick()));
}

/// Reads or changes what is known of the machine at `place`.
pub fn of<T>(place: Place, what: impl FnOnce(&mut Machine) -> T) -> T {
    memory(|memory| what(memory.machines.entry(place).or_default()))
}

/// Gives the machines beside `place` up to `rate` of `emc`, shared alike between those that have
/// room. A `collector` also gives relays, and each its bonus.
pub fn give(place: Place, emc: &mut u64, rate: u64, collector: bool) {
    memory(|memory| memory.give(place, emc, rate, collector, tick()));
}

/// The target of the condenser at `pos`, in the dimension that ticks now, or `None` where there
/// is no condenser.
pub fn condenser(pos: [i32; 3]) -> Option<Option<String>> {
    memory(|memory| {
        let machine = memory.machines.get(&memory.place(memory.now, pos))?;
        let target = machine.target.as_ref()?;
        (tick().wrapping_sub(machine.last) <= FRESH).then(|| target.clone())
    })
}

pub fn forget_all() {
    memory(|memory| *memory = Memory::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::{DimensionKey, WorldEpoch};

    const A: [i32; 3] = [10, 64, 10];
    const B: [i32; 3] = [11, 64, 10];

    fn level(world: u64, dimension: DimensionKey) -> LevelRef {
        LevelRef::new(WorldEpoch::new(world), dimension)
    }

    /// One tick of a machine at `pos` of the dimension that ticks now, which takes until `most`.
    /// What it was given.
    fn turn(memory: &mut Memory, pos: [i32; 3], tick: u32, most: u64) -> u64 {
        let place = memory.place(memory.now, pos);
        memory.starts(place, tick);
        let machine = memory.machines.get_mut(&place).unwrap();
        machine.holds(0, most);
        machine.take()
    }

    /// The machine at `A` gives 100: what is left.
    fn give(memory: &mut Memory, tick: u32) -> u64 {
        let place = memory.place(memory.now, A);
        memory.starts(place, tick);
        let mut emc = 100;
        memory.give(place, &mut emc, 100, false, tick);
        emc
    }

    #[test]
    fn two_dimensions_never_share_their_emc() {
        let [over, nether] =
            [DimensionKey::OVERWORLD, DimensionKey::NETHER].map(|dimension| level(1, dimension));
        for giver_first in [true, false] {
            let mut memory = Memory::default();
            let (mut left, mut got) = (0, 0);
            for tick in 0..10 {
                memory.now = Some(over);
                if giver_first {
                    left += give(&mut memory, tick);
                }
                got += turn(&mut memory, B, tick, 1000);
                if !giver_first {
                    left += give(&mut memory, tick);
                }
                memory.confirm(over);
                // The nether has a machine at the very place of the one that takes.
                memory.now = Some(nether);
                assert_eq!(turn(&mut memory, B, tick, 1000), 0);
                memory.confirm(nether);
            }
            // At first the giver has not seen the other yet, or the other not taken the last.
            assert_eq!((left, got), if giver_first { (100, 900) } else { (0, 900) });
            assert!(!memory.mixed);
        }
    }

    #[test]
    fn dimensions_that_tick_at_once_count_by_place_alone() {
        let [over, nether] =
            [DimensionKey::OVERWORLD, DimensionKey::NETHER].map(|dimension| level(1, dimension));
        let mut memory = Memory {
            now: Some(over),
            ..Memory::default()
        };
        turn(&mut memory, B, 0, 1000);
        // The nether is announced while the machines of the overworld still tick.
        memory.now = Some(nether);
        memory.confirm(over);
        assert!(memory.mixed);
        for tick in 1..4 {
            memory.now = Some(if tick % 2 == 0 { over } else { nether });
            turn(&mut memory, B, tick, 1000);
            assert_eq!(give(&mut memory, tick), 0);
            assert_eq!(turn(&mut memory, B, tick, 1000), 100);
            memory.confirm(over);
        }
    }

    #[test]
    fn a_machine_that_is_gone_is_given_nothing_more() {
        let mut memory = Memory::default();
        for tick in 0..3 {
            give(&mut memory, tick);
            turn(&mut memory, B, tick, 1000);
        }
        // Taken away after the tick 2: what is given in the tick 3 is lost with it, no more.
        assert_eq!(give(&mut memory, 3), 0);
        assert_eq!(give(&mut memory, 4), 100);
        assert_eq!(give(&mut memory, 5), 100);
    }

    #[test]
    fn another_machine_in_its_place_is_not_taken_for_it() {
        let mut memory = Memory::default();
        let place = (None, B);
        memory.starts(place, 0);
        let machine = memory.machines.get_mut(&place).unwrap();
        machine.relays(0, 1000);
        machine.target = Some(None);
        memory.starts(place, 1);
        let machine = &memory.machines[&place];
        assert!(!machine.relay && machine.most == 0 && machine.target.is_none());
    }

    #[test]
    fn a_slow_region_still_shares() {
        // Its machines tick only once in ten ticks of the server.
        let mut memory = Memory::default();
        give(&mut memory, 0);
        turn(&mut memory, B, 0, 1000);
        for tick in [10, 20, 30] {
            assert_eq!(give(&mut memory, tick), 0);
            assert_eq!(turn(&mut memory, B, tick, 1000), 100);
        }
    }

    #[test]
    fn only_collectors_give_relays_and_add_their_bonus() {
        let mut memory = Memory::default();
        let [giver, relay] = [A, B].map(|pos| (None, pos));
        for (collector, left, bonus) in [(false, 100, 0), (true, 40, 1)] {
            memory.starts(giver, 7);
            memory.starts(relay, 7);
            memory
                .machines
                .get_mut(&relay)
                .unwrap()
                .relays(1000 - 60, 1000);
            let mut emc = 100;
            memory.give(giver, &mut emc, 100, collector, 7);
            let taken = memory.machines.get_mut(&relay).unwrap();
            assert_eq!(emc, left);
            assert_eq!((taken.take(), taken.take_bonus()), (100 - left, bonus));
        }
        // With no EMC to give there is no bonus either; full, the relay still gets it.
        let given = |memory: &mut Memory, mut emc: u64| {
            memory.give(giver, &mut emc, 100, true, 7);
            memory.machines.get_mut(&relay).unwrap().take_bonus()
        };
        assert_eq!(given(&mut memory, 0), 0);
        memory.machines.get_mut(&relay).unwrap().relays(1000, 1000);
        assert_eq!(given(&mut memory, 5), 1);
    }
}
