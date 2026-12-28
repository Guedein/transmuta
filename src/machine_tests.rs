//! The machines at work side by side, tick after tick, in the tests' small game.

use super::*;
use crate::fake::{alone, play};
use mod_api::item::containers::ModBlockEntityFields;
use std::sync::LazyLock;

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

fn expanded<'a>(level: usize, pos: [i32; 3]) -> Machine<'a> {
    static PARTS: LazyLock<Vec<Collector>> =
        LazyLock::new(|| collector::EXPANDED.iter().map(Collector).collect());
    let part = &PARTS[level];
    Machine::new(part, part.0.name, part.0.inputs + 2, pos)
}

fn expanded_relay<'a>(level: usize, pos: [i32; 3]) -> Machine<'a> {
    static PARTS: LazyLock<Vec<expansion::Relay>> = LazyLock::new(|| {
        let tiers = collector::EXPANDED_RELAYS.iter();
        tiers.map(expansion::Relay).collect()
    });
    let part = &PARTS[level];
    Machine::new(part, part.0.name, 0, pos)
}

fn condenser_n<'a>(n: usize, pos: [i32; 3]) -> Machine<'a> {
    static PARTS: [Condenser; 3] = [
        Condenser(&CONDENSERS[0]),
        Condenser(&CONDENSERS[1]),
        Condenser(&CONDENSERS[2]),
    ];
    let kind = &CONDENSERS[n];
    Machine::new(&PARTS[n], kind.name, kind.all_slots(), pos)
}

fn condenser<'a>(pos: [i32; 3]) -> Machine<'a> {
    condenser_n(0, pos)
}

fn condenser_2<'a>(pos: [i32; 3]) -> Machine<'a> {
    condenser_n(1, pos)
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
fn an_expanded_relay_passes_on_its_emc_once_a_second() {
    let _alone = alone();
    play(9114, |game| {
        flow::forget_all();
        let mut relay = expanded_relay(3, HERE);
        relay.entity.nbt.insert("emc".into(), long(100_000));
        let mut condenser = condenser(BESIDE).making("minecraft:nether_star");
        let [saved, _] = run(game, 100, [&mut relay, &mut condenser]);
        // 64 × 6³ at once, and five times in a hundred ticks.
        assert_eq!((saved, relay.emc()), (5, 100_000 - 5 * 13_824));
        run(game, 1, [&mut relay, &mut condenser]);
        assert_eq!(relay.emc() + condenser.emc(), 100_000);
    });
}

#[test]
fn an_expanded_relay_adds_the_bonus_of_a_collector_and_feeds_no_relay() {
    let _alone = alone();
    play(9115, |game| {
        for level in [1, 3, 15] {
            flow::forget_all();
            shine(HERE, 15);
            let mut collector = expanded(level, HERE);
            let mut first = expanded_relay(level, BESIDE);
            let mut second = expanded_relay(level, [102, 64, 100]);
            run(game, 201, [&mut collector, &mut first, &mut second]);
            let tier = &collector::EXPANDED[level];
            let bonus = collector::EXPANDED_RELAYS[level].bonus;
            let made = tier.rate * 201 / 20 + bonus * 200 / 20;
            assert_eq!(second.emc(), 0);
            assert!(
                first.emc().abs_diff(made) <= tier.rate / 10,
                "{level}: {}",
                first.emc()
            );
        }
    });
}

#[test]
fn a_final_collector_upgrades_every_fuel_and_shows_its_price() {
    let _alone = alone();
    play(9116, |game| {
        flow::forget_all();
        shine(HERE, 15);
        let mut last = expanded(15, HERE).holding([game.item("orange_fuel")]);
        last.entity.nbt.insert("emc".into(), long(1_000));
        run(game, 1, [&mut last]);
        // The next step is known on the screen, however large.
        assert!(read_parts(&last.entity.data, 6) > 1 << 30);
        run(game, 400, [&mut last]);
        let out = last.entity.items[17].as_ref().map(ItemStack::item);
        assert_eq!(out, Some(game.item("fading_fuel_block").item()));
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
        // From charcoal, 32, to redstone, 64, or to coal, 128: the next, pink fuel, costs more
        // than the 60,000 it holds.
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
        let full = |stack: &ItemStack| std::iter::repeat_n(stack.clone(), CONDENSERS[0].slots);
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

fn flower<'a>(level: usize, owner: u128) -> Machine<'a> {
    static PARTS: LazyLock<Vec<flower::Flower>> = LazyLock::new(|| {
        let tiers = collector::FLOWERS.iter();
        tiers.map(flower::Flower).collect()
    });
    let part = &PARTS[level];
    Machine::new(part, part.0.name, 1, HERE).owned(owner)
}

fn link<'a>(level: usize, owner: u128, pos: [i32; 3]) -> Machine<'a> {
    static PARTS: LazyLock<Vec<link::Link>> =
        LazyLock::new(|| collector::LINKS.iter().map(link::Link).collect());
    let part = &PARTS[level];
    Machine::new(part, part.0.name, 0, pos).owned(owner)
}

impl Machine<'_> {
    fn owned(mut self, owner: u128) -> Self {
        let owner = Tag::String(format!("{owner:032x}").as_str().into());
        self.entity.nbt.insert("owner".into(), owner);
        self
    }

    fn set(&mut self, name: &str, value: Tag) {
        self.entity.nbt.insert(name.into(), value);
    }
}

/// What the table of the player holds once the flowers and the links have paid.
fn paid(host: &mut dyn ServerHost, player: u128) -> u128 {
    flower::pay(host);
    knowledge_of(host, player).unwrap().emc
}

#[test]
fn a_flower_gives_its_owner_its_emc_once_a_second() {
    let _alone = alone();
    let me = 0x7AB_0901;
    play(me, |host| {
        flow::forget_all();
        let mut first = flower(0, me);
        run(host, 19, [&mut first]);
        assert_eq!((first.emc(), paid(host, me)), (0, 0));
        run(host, 1, [&mut first]);
        assert_eq!((first.emc(), paid(host, me)), (0, 102));
        run(host, 200, [&mut first]);
        assert_eq!(paid(host, me), 11 * 102);
        // What is paid is not paid again.
        assert_eq!(paid(host, me), 11 * 102);
    });
}

#[test]
fn a_flower_on_a_sun_makes_forty_times_as_much() {
    let _alone = alone();
    let me = 0x7AB_0902;
    play(me, |host| {
        flow::forget_all();
        let mut last = flower(15, me);
        flow::of(flow::here(HERE), |me| me.sun = true);
        run(host, 20, [&mut last]);
        assert_eq!(paid(host, me), 47_958_868_426_752 * 40);
    });
}

#[test]
fn a_flower_keeps_its_emc_for_an_owner_who_is_away() {
    let _alone = alone();
    let (me, other) = (0x7AB_0903, 0x7AB_0999);
    play(me, |host| {
        flow::forget_all();
        let mut theirs = flower(0, other);
        run(host, 40, [&mut theirs]);
        assert_eq!((theirs.emc(), paid(host, me)), (204, 0));
        // They are back: all of it at once.
        let mut mine = theirs.owned(me);
        run(host, 20, [&mut mine]);
        assert_eq!((mine.emc(), paid(host, me)), (0, 306));
    });
}

#[test]
fn a_flower_keeps_its_emc_or_pushes_it_out() {
    let _alone = alone();
    let me = 0x7AB_0904;
    play(me, |host| {
        flow::forget_all();
        let mut flower = flower(0, me);
        flower.set("mode", Tag::Byte(1));
        let mut relay = expanded_relay(3, BESIDE);
        run(host, 60, [&mut flower, &mut relay]);
        assert_eq!((flower.emc(), relay.emc()), (306, 0));
        flower.set("mode", Tag::Byte(2));
        run(host, 20, [&mut flower, &mut relay]);
        // A relay takes it, without the bonus of a collector.
        assert_eq!((flower.emc(), relay.emc()), (0, 408));
        assert_eq!(paid(host, me), 0);
    });
}

#[test]
fn a_link_gives_its_owner_what_the_machines_beside_it_make() {
    let _alone = alone();
    let me = 0x7AB_0905;
    play(me, |host| {
        flow::forget_all();
        shine(HERE, 15);
        let (mut collector, mut link) = (expanded(0, HERE), link(0, me, BESIDE));
        run(host, 401, [&mut collector, &mut link]);
        let got = paid(host, me);
        assert!((76..=80).contains(&got), "{got}");
        assert_eq!(link.emc(), 0);
    });
}

#[test]
fn a_link_takes_no_more_than_its_limit_in_a_second() {
    let _alone = alone();
    let me = 0x7AB_0906;
    play(me, |host| {
        flow::forget_all();
        shine(HERE, 15);
        // 144 EMC a second beside a link that takes 16.
        let (mut collector, mut link) = (expanded(2, HERE), link(0, me, BESIDE));
        run(host, 200, [&mut collector, &mut link]);
        let got = paid(host, me);
        assert!((140..=192).contains(&got), "{got}");
        let all = u128::from(collector.emc()) + got;
        assert!((1430..=1440).contains(&all), "{all}");
    });
}

#[test]
fn the_counts_of_a_link_start_again_each_second() {
    let _alone = alone();
    let me = 0x7AB_0907;
    play(me, |host| {
        flow::forget_all();
        let mut link = link(0, me, HERE);
        link.set("sold", Tag::Int(1));
        link.set("target", Tag::String("minecraft:diamond".into()));
        assert_eq!(run(host, 19, [&mut link]), [0]);
        assert_eq!(run(host, 1, [&mut link]), [1]);
        assert_eq!(link.entity.nbt.get(&"sold".into()), None);
        assert!(read_target(&link.entity.nbt).is_some());
        assert_eq!(run(host, 100, [&mut link]), [0]);
    });
}

#[test]
fn a_collector_under_a_sun_makes_and_holds_forty_times_as_much() {
    let _alone = alone();
    play(0x7AB_0908, |host| {
        flow::forget_all();
        let mut collector = expanded(2, HERE);
        flow::of(flow::here(HERE), |me| (me.light, me.sun) = (15, true));
        run(host, 20, [&mut collector]);
        assert_eq!(collector.emc(), 144 * 40);
        run(host, 2000, [&mut collector]);
        assert!(collector.emc() > 60_000);
        // Without its sun it keeps what it has.
        let before = collector.emc();
        flow::of(flow::here(HERE), |me| me.sun = false);
        run(host, 20, [&mut collector]);
        assert_eq!(collector.emc(), before);
    });
}

#[test]
fn a_condenser_mk3_is_a_larger_and_faster_mk2() {
    let _alone = alone();
    play(9141, |game| {
        for (n, left) in [(1, 9), (2, 5)] {
            flow::forget_all();
            let kind = &CONDENSERS[n];
            let mut it = condenser_n(n, HERE);
            it.set("target", Tag::String("minecraft:diamond".into()));
            for slot in &mut it.entity.items[..10] {
                *slot = Some(game.stack("minecraft:gold_ingot", 64));
            }
            run(game, 1, [&mut it]);
            let (inputs, _) = it.entity.items.split_at(kind.slots);
            assert_eq!(inputs.iter().flatten().count(), left, "{}", kind.name);
            run(game, 20, [&mut it]);
            let (inputs, made) = it.entity.items.split_at(kind.slots);
            assert_eq!(inputs.iter().flatten().count(), 0);
            // Four gold ingots for a diamond.
            let made: u32 = made.iter().flatten().map(ItemStack::count).sum();
            assert_eq!(made, 160);
            assert_eq!(run(game, 5, [&mut it]), [0]);
        }
    });
}

#[test]
fn a_collector_feeds_a_condenser_mk3_from_any_side() {
    let _alone = alone();
    play(9142, |game| {
        for side in Direction::ALL {
            for target in [true, false] {
                flow::forget_all();
                let mut it = condenser_n(2, HERE);
                if target {
                    it.set("target", Tag::String("minecraft:diamond".into()));
                }
                let there = flow::beside(HERE, side);
                let mut collector = collector(0, there);
                shine(there, 15);
                run(game, 200, [&mut collector, &mut it]);
                assert_eq!(it.emc() > 0, target, "{side:?}");
            }
        }
    });
}

#[test]
fn the_slots_of_the_condensers_are_on_their_screens() {
    for kind in &CONDENSERS {
        let places: Vec<[f32; 2]> = kind.places().into_iter().flatten().collect();
        assert_eq!(places.len(), kind.all_slots());
        for (n, [x, y]) in places.iter().enumerate() {
            assert!(*x >= 12.0 && x + 18.0 <= kind.width - 10.0 && y + 18.0 <= 158.0);
            assert!(!places[..n].contains(&[*x, *y]));
        }
    }
}

#[test]
fn a_refinery_makes_an_ingot_in_a_hundred_ticks() {
    let _alone = alone();
    play(9143, |game| {
        flow::forget_all();
        let raw = game.item("raw_ianthium").item();
        refinery::know([(raw, 64)]);
        static PART: refinery::Refinery = refinery::Refinery;
        let star = klein::charge(&game.item("klein_star_ein"), 100).unwrap().0;
        let mut it = Machine::new(&PART, refinery::NAME, 3, HERE);
        it.entity.items[0] = Some(game.stack("raw_ianthium", 3));
        it.entity.items[2] = Some(star);
        run(game, 99, [&mut it]);
        assert!(it.entity.items[1].is_none());
        run(game, 1, [&mut it]);
        assert_eq!(it.entity.items[1], Some(game.item("ianthium_ingot")));
        assert_eq!(it.entity.items[0], Some(game.stack("raw_ianthium", 2)));
        // The star has given all it had: 36 are left, not enough for another.
        assert_eq!(
            (it.emc(), klein::held(it.entity.items[2].as_ref().unwrap())),
            (36, Some(0))
        );
        run(game, 200, [&mut it]);
        assert_eq!(it.emc(), 0);
        assert_eq!(it.entity.items[1], Some(game.item("ianthium_ingot")));
        // Without an ingredient its work is lost.
        it.entity.items[0] = None;
        run(game, 1, [&mut it]);
        assert_eq!(run(game, 5, [&mut it]), [0]);
    });
}

#[test]
fn a_storage_takes_until_it_is_full_and_only_by_its_open_sides() {
    let _alone = alone();
    play(9144, |game| {
        for closed in [false, true] {
            flow::forget_all();
            static PART: storage::Storage = storage::Storage(&storage::TIERS[0]);
            let mut it = Machine::new(&PART, PART.0.name, 0, BESIDE);
            let most = PART.0.most;
            it.entity.nbt.insert("emc".into(), long(most - 60));
            let mut relay = relay(HERE).holding([game.stack("minecraft:cobblestone", 64)]);
            flow::of(flow::here(BESIDE), |me| me.closed = [closed; 6]);
            run(game, 200, [&mut relay, &mut it]);
            assert_eq!(it.emc(), if closed { most - 60 } else { most });
            assert_eq!(relay.emc(), if closed { 64 } else { 4 });
        }
    });
}

/// The game opens no screen for a block whose menu file says another number of slots.
#[test]
fn the_menu_files_say_how_many_slots_the_machines_have() {
    let condensers = CONDENSERS
        .iter()
        .map(|kind| (kind.name, kind.all_slots(), CONDENSER_DATA));
    let collectors = collector::COLLECTORS.iter().chain(&collector::EXPANDED);
    let collectors = collectors.map(|tier| (tier.name, tier.inputs + 2, 10));
    let relays = collector::RELAYS.iter();
    let relays = relays.map(|tier| (tier.name, tier.inputs + 2, 5));
    for (name, slots, data) in condensers.chain(collectors).chain(relays) {
        let path = format!("data/{NS}/horizon/menu/{name}.json");
        let file = std::fs::read_to_string(&path).expect(&path);
        let file: String = file.split_whitespace().collect();
        let expected = format!("{{\"slots\":{slots},\"data_slots\":{data}}}");
        assert_eq!(file, expected, "{path}");
    }
}

/// ProjectE's collectors and relays gave way to the expanded ones: no recipe makes them, the
/// creative tab has none, and those of older worlds are worth the one that replaced them.
#[test]
fn the_old_machines_are_not_offered_any_more() {
    let read = |path: &str| std::fs::read_to_string(path).expect(path);
    let tab = read(&format!("data/{NS}/horizon/creative_tab/transmuta.json"));
    let values = read(&format!("data/{NS}/custom_conversions/old_machines.json"));
    let mut recipes = Vec::new();
    let mut folders = vec![std::path::PathBuf::from(format!("data/{NS}/recipe"))];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|end| end == "json") {
                recipes.push(std::fs::read_to_string(path).unwrap());
            }
        }
    }
    assert!(recipes.len() > 100);
    let collectors = collector::COLLECTORS.iter().map(|tier| tier.name);
    let relays = collector::RELAYS.iter().map(|tier| tier.name);
    for name in collectors.chain(relays) {
        let id = format!("\"{NS}:{name}\"");
        assert!(!tab.contains(&id), "{name} is in the creative tab");
        assert!(
            !recipes.iter().any(|recipe| recipe.contains(&id)),
            "a recipe has {name}"
        );
        assert!(values.contains(&id), "{name} has no value");
    }
}
