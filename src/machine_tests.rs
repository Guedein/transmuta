//! The machines at work side by side, tick after tick, in the tests' small game.

use super::*;
use crate::fake::{alone, play};
use mod_api::item::containers::ModBlockEntityFields;

const HERE: [i32; 3] = [100, 64, 100];
const BESIDE: [i32; 3] = [101, 64, 100];

struct Machine<'a> {
    part: &'a dyn BlockEntityPart,
    pos: [i32; 3],
    entity: ModBlockEntity,
}

impl<'a> Machine<'a> {
    fn new(part: &'a dyn BlockEntityPart, name: &str, slots: usize, pos: [i32; 3]) -> Self {
        let fields = ModBlockEntityFields {
            nbt: Compound::new(),
            items: vec![None; slots],
            data: Vec::new(),
        };
        Self {
            part,
            pos,
            entity: ModBlockEntity::new(format!("{NS}:{name}"), fields),
        }
    }

    fn holding(mut self, items: impl IntoIterator<Item = ItemStack>) -> Self {
        for (slot, stack) in self.entity.items.iter_mut().zip(items) {
            *slot = Some(stack);
        }
        self
    }

    fn making(mut self, id: &str) -> Self {
        let nbt = &mut self.entity.nbt;
        nbt.insert("target".into(), Tag::String(id.into()));
        self
    }

    /// One tick: whether it changed. As in Horizon, nothing is kept of one that says it did not.
    fn tick(&mut self, host: &mut dyn ServerHost) -> bool {
        let before = self.entity.clone();
        let mut reply = BlockEntityTickReply::Changed;
        let mut event = BlockEntityTickEvent {
            reply: &mut reply,
            pos: self.pos,
            entity: ModBlockEntityView::new(&mut self.entity),
        };
        self.part.block_entity_tick(host, &mut event);
        let changed = reply == BlockEntityTickReply::Changed;
        if !changed {
            self.entity = before;
        }
        changed
    }

    fn emc(&self) -> u64 {
        read_emc(&self.entity.nbt)
    }

    fn count(&self) -> u32 {
        self.entity.items.iter().flatten().map(|s| s.count()).sum()
    }
}

/// Ticks `machines` in turn, `ticks` times: how often each changed.
fn run<const N: usize>(
    host: &mut dyn ServerHost,
    ticks: u32,
    mut machines: [&mut Machine<'_>; N],
) -> [u32; N] {
    let mut changed = [0; N];
    for _ in 0..ticks {
        SERVER_TICKS.fetch_add(1, Ordering::Relaxed);
        for (machine, changed) in machines.iter_mut().zip(&mut changed) {
            *changed += u32::from(machine.tick(host));
        }
    }
    changed
}

fn shine(pos: [i32; 3], light: i32) {
    flow::of(flow::here(pos), |me| me.light = light);
}

fn collector<'a>(tier: usize, pos: [i32; 3]) -> Machine<'a> {
    static PARTS: [Collector; 3] = [
        Collector(&collector::COLLECTORS[0]),
        Collector(&collector::COLLECTORS[1]),
        Collector(&collector::COLLECTORS[2]),
    ];
    let part = &PARTS[tier];
    Machine::new(part, part.0.name, part.0.inputs + 2, pos)
}

fn relay<'a>(pos: [i32; 3]) -> Machine<'a> {
    static PART: Relay = Relay(&collector::RELAYS[0]);
    Machine::new(&PART, PART.0.name, PART.0.inputs + 2, pos)
}

fn condenser<'a>(pos: [i32; 3]) -> Machine<'a> {
    static PART: Condenser = Condenser { second: false };
    Machine::new(&PART, "condenser_mk1", CONDENSER_SLOTS, pos)
}

fn condenser_2<'a>(pos: [i32; 3]) -> Machine<'a> {
    static PART: Condenser = Condenser { second: true };
    Machine::new(&PART, "condenser_mk2", 2 * CONDENSER_HALF, pos)
}

/// A game that knows nothing: any question to it is a failure.
struct Silent;
impl Host for Silent {}
impl_host_areas!(Silent);
impl ServerHost for Silent {}
impl_server_host_areas!(Silent);

#[test]
fn a_relay_uses_up_all_that_it_burns() {
    let _alone = alone();
    play(9101, |game| {
        for relay_first in [true, false] {
            flow::forget_all();
            // Worth less than what the relay passes on in a tick, and more.
            let mut relay = relay(HERE).holding([
                game.stack("minecraft:cobblestone", 64),
                game.stack("minecraft:iron_ingot", 3),
                game.stack("minecraft:ender_pearl", 2),
            ]);
            let mut condenser = condenser(BESIDE).making("minecraft:diamond");
            if relay_first {
                run(game, 200, [&mut relay, &mut condenser]);
            } else {
                run(game, 200, [&mut condenser, &mut relay]);
            }
            assert_eq!(relay.count(), 0);
            assert_eq!(relay.emc() + condenser.emc(), 64 + 3 * 256 + 2 * 1024);
        }
    });
}

#[test]
fn a_relay_empties_a_star_and_charges_another() {
    let _alone = alone();
    play(9111, |game| {
        flow::forget_all();
        let full = klein::charge(&game.item("klein_star_ein"), 5000).unwrap().0;
        let mut relay = relay(HERE).holding([full]);
        *relay.entity.items.last_mut().unwrap() = Some(game.item("klein_star_ein"));
        // The first tick brings the star to its place; each gives and takes 64 a tick.
        let [saved] = run(game, 200, [&mut relay]);
        let star = |slot: usize| relay.entity.items[slot].as_ref().and_then(klein::held);
        assert_eq!((star(6), star(7), relay.emc()), (Some(0), Some(5000), 0));
        assert!(saved < 100, "saved {saved} times");
    });
}

#[test]
fn a_star_in_a_relay_gets_what_a_collector_gives() {
    let _alone = alone();
    play(9113, |game| {
        flow::forget_all();
        shine(HERE, 15);
        let mut collector = collector(2, HERE);
        let mut relay = relay(BESIDE);
        *relay.entity.items.last_mut().unwrap() = Some(game.item("klein_star_ein"));
        run(game, 200, [&mut collector, &mut relay]);
        let star = relay.entity.items[7].as_ref().and_then(klein::held);
        // Two a tick, all of it passed on at once, and the relay's bonus from the second tick on.
        assert_eq!(star, Some(200 * 2 + 199 * 5 / 100));
        assert_eq!((collector.emc(), relay.emc()), (0, 0));
    });
}

#[test]
fn a_relay_of_an_old_save_works_without_its_last_slot() {
    let _alone = alone();
    play(9112, |game| {
        flow::forget_all();
        let mut relay = relay(HERE).holding([game.stack("minecraft:iron_ingot", 3)]);
        relay.entity.items.pop();
        run(game, 10, [&mut relay]);
        assert_eq!((relay.count(), relay.emc()), (0, 3 * 256));
    });
}

#[test]
fn a_collector_that_gives_all_it_makes_has_nothing_to_save() {
    let _alone = alone();
    play(9102, |game| {
        flow::forget_all();
        shine(HERE, 15);
        let mut collector = collector(2, HERE);
        let mut condenser = condenser(BESIDE).making("minecraft:diamond");
        let [saved, _] = run(game, 400, [&mut collector, &mut condenser]);
        // Forty a second for twenty seconds.
        assert_eq!((collector.emc(), condenser.emc()), (0, 800));
        // At first it has not seen the condenser yet.
        assert!(saved <= 2, "saved {saved} times");
    });
}

#[test]
fn a_collector_at_rest_changes_nothing_and_asks_nothing() {
    let _alone = alone();
    play(9103, |game| {
        for (tier, kind) in collector::COLLECTORS.iter().enumerate() {
            // At night, then full in the day with nobody to give to.
            for (light, emc) in [(0, 0), (0, 77), (15, kind.max)] {
                flow::forget_all();
                shine(HERE, light);
                let mut collector = collector(tier, HERE);
                collector.entity.nbt.insert("emc".into(), long(emc));
                run(game, 1, [&mut collector]);
                assert_eq!(run(&mut Silent, 100, [&mut collector]), [0]);
                assert_eq!(collector.emc(), emc);
            }
        }
    });
}

#[test]
fn a_collector_counts_the_light_it_does_not_save() {
    let _alone = alone();
    play(9104, |game| {
        flow::forget_all();
        shine(HERE, 15);
        // Alone, it keeps what it makes: four a second.
        let mut collector = collector(0, HERE);
        let [saved] = run(game, 200, [&mut collector]);
        assert_eq!(collector.emc(), 40);
        assert!(saved <= 41, "saved {saved} times");
    });
}

#[test]
fn a_watch_makes_a_collector_work_as_many_times_more() {
    let _alone = alone();
    play(9105, |game| {
        flow::forget_all();
        shine(HERE, 15);
        watch::hurry(flow::here(HERE), 19);
        let mut collector = collector(0, HERE);
        let mut condenser = condenser(BESIDE).making("minecraft:diamond");
        run(game, 100, [&mut collector, &mut condenser]);
        watch::forget_all();
        // Twenty times four a second, for five seconds.
        assert_eq!(collector.emc() + condenser.emc(), 400);
    });
}

#[test]
fn a_star_in_a_collector_gets_all_that_the_light_makes() {
    let _alone = alone();
    play(9106, |game| {
        flow::forget_all();
        shine(HERE, 15);
        let mut collector = collector(2, HERE).holding([game.item("klein_star_ein")]);
        run(game, 200, [&mut collector]);
        let star = collector.entity.items[16].as_ref();
        let inside = star.and_then(klein::held).unwrap();
        assert_eq!(inside + collector.emc(), 400);
        assert_eq!(collector.count(), 1);
    });
}

#[test]
fn a_collector_upgrades_fuel_for_its_price_up_to_the_item_it_is_set_to() {
    let _alone = alone();
    play(9109, |game| {
        // From charcoal, 32, to redstone, 64, or to coal, 128, the dearest here.
        for (goal, each) in [(Some("minecraft:redstone"), 32), (None, 96)] {
            flow::forget_all();
            let charcoal = game.stack("minecraft:charcoal", 10);
            let mut collector = collector(2, HERE).holding([charcoal]);
            if let Some(goal) = goal {
                collector = collector.making(goal);
            }
            collector.entity.nbt.insert("emc".into(), long(2000));
            run(game, 100, [&mut collector]);
            let made = game.stack(goal.unwrap_or("minecraft:coal"), 10);
            assert_eq!(collector.entity.items[17], Some(made));
            assert_eq!(collector.count(), 10);
            assert_eq!(collector.emc(), 2000 - 10 * each);
        }
    });
}

#[test]
fn a_furnace_with_nothing_to_smelt_takes_a_little_emc_and_rests() {
    let _alone = alone();
    play(9110, |game| {
        let level = LevelRef::new(WorldEpoch::new(1), DimensionKey::OVERWORLD);
        for (name, part, slots) in furnace::parts() {
            flow::forget_all();
            flow::of(flow::here(BESIDE), |me| me.level = Some(level));
            let mut furnace = Machine::new(&part, name, slots, BESIDE);
            // What it has made waits in its last slot.
            *furnace.entity.items.last_mut().unwrap() = Some(game.stack("minecraft:stone", 64));
            let mut relay = relay(HERE).holding([game.stack("minecraft:iron_ingot", 1)]);
            run(game, 100, [&mut relay, &mut furnace]);
            assert_eq!((relay.emc(), furnace.emc()), (256 - 64, 64), "{name}");
            let moves = run(&mut Silent, 50, [&mut relay, &mut furnace]);
            assert_eq!(moves, [0, 0], "{name}");
            assert_eq!(furnace.count(), 64);
        }
    });
}

#[test]
fn a_condenser_asks_about_each_item_once() {
    let _alone = alone();
    play(9107, |game| {
        flow::forget_all();
        let [diamond, stone, rock] = ["diamond", "cobblestone", "bedrock"]
            .map(|name| game.stack(&format!("minecraft:{name}"), 64));
        let full = |stack: &ItemStack| std::iter::repeat_n(stack.clone(), CONDENSER_SLOTS);
        // Full of copies, without a target, full of what has no value, and at work.
        let at_rest = [
            condenser(HERE)
                .holding(full(&diamond))
                .making("minecraft:diamond"),
            condenser(HERE).holding(full(&stone)),
            condenser(HERE)
                .holding(full(&rock))
                .making("minecraft:diamond"),
            condenser_2(HERE)
                .holding(full(&diamond))
                .making("minecraft:diamond"),
        ];
        for mut condenser in at_rest {
            run(game, 2, [&mut condenser]);
            assert_eq!(run(&mut Silent, 50, [&mut condenser]), [0]);
        }
        let mut busy = condenser(HERE)
            .holding(full(&stone))
            .making("minecraft:diamond");
        run(game, 1, [&mut busy]);
        assert_eq!(run(&mut Silent, 50, [&mut busy]), [50]);
        assert_eq!(busy.emc(), 51);
    });
}

#[test]
fn only_the_servers_own_dimension_counts() {
    /// The player's own game.
    struct Player;
    impl Host for Player {}
    impl_host_areas!(Player);
    impl ClientHost for Player {}
    impl_client_host_areas!(Player);

    let _alone = alone();
    flow::forget_all();
    let [over, nether] = [DimensionKey::OVERWORLD, DimensionKey::NETHER]
        .map(|dimension| LevelRef::new(WorldEpoch::new(1), dimension));
    let mut event = LevelTickPreEvent { level: over };
    Hooks::level_tick_pre(&Mod, HostSide::Server(&mut Silent), &mut event);
    let mut event = LevelTickPreEvent { level: nether };
    Hooks::level_tick_pre(&Mod, HostSide::Client(&mut Player), &mut event);
    let place = flow::here(HERE);
    flow::forget_all();
    assert_eq!(place, (Some(over), HERE));
}

#[test]
fn a_hopper_heeds_the_condenser_of_its_own_dimension() {
    let _alone = alone();
    play(9108, |game| {
        flow::forget_all();
        let [over, nether] = [DimensionKey::OVERWORLD, DimensionKey::NETHER]
            .map(|dimension| LevelRef::new(WorldEpoch::new(1), dimension));
        flow::level_starts(over);
        let mut condenser = condenser(HERE).making("minecraft:diamond");
        run(game, 1, [&mut condenser]);
        let may = |from: [i32; 3], to: [i32; 3], item: &str| {
            let mut event = InventoryMoveItemEvent {
                source: from,
                destination: to,
                item,
                cancelled: false,
            };
            let answer = Hooks::inventory_move_item(&Mod, &Silent, &mut event);
            !matches!(answer, Flow::Cancel)
        };
        let moves = || {
            [
                may(BESIDE, HERE, "minecraft:cobblestone"),
                may(BESIDE, HERE, "minecraft:bedrock"),
                may(BESIDE, HERE, "minecraft:diamond"),
                may(HERE, BESIDE, "minecraft:diamond"),
                may(HERE, BESIDE, "minecraft:cobblestone"),
            ]
        };
        assert_eq!(moves(), [true, false, false, true, false]);
        // A chest at the same place of the nether is not a condenser.
        flow::level_starts(nether);
        assert_eq!(moves(), [true; 5]);
        flow::forget_all();
    });
}
