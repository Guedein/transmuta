//! The plain rules of the bands and amulets: how items are pulled, what fits, and which fuel an
//! item burns. No game here, so they are tested alone.

use super::clicks::Stack;

/// The EMC a Volcanite Amulet spends each time (`VolcaniteAmulet.useOn`).
pub const LAVA_COST: u64 = 32;
/// The longest an amulet's shot flies, in ticks (`NoGravityThrowableProjectile.tick`).
pub const SHOT_LIFE: u32 = 400;
/// How far around it a shot changes the blocks, in blocks.
pub const SHOT_REACH: i32 = 3;

/// What an item at `from` gains of speed towards `to` (`WorldHelper.gravitateEntityTowards`).
pub fn pull(from: [f64; 3], to: [f64; 3]) -> Option<[f64; 3]> {
    let diff: [f64; 3] = std::array::from_fn(|i| to[i] - from[i]);
    let length = diff.iter().map(|d| d * d).sum::<f64>().sqrt();
    let strength = 1.0 - length / 15.0;
    // `Vec3.normalize` gives zero for a vector this short.
    if strength <= 0.0 || length < 1.0e-5 {
        return None;
    }
    let scale = [0.1, 0.2, 0.1];
    Some(std::array::from_fn(|i| {
        diff[i] / length * strength * strength * scale[i]
    }))
}

pub fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

/// Whether any of `stack` fits (`ItemHelper.simulateFit` below its count).
pub fn fits<S: Stack>(slots: &[Option<S>], stack: &S) -> bool {
    slots.iter().any(|slot| match slot {
        None => true,
        Some(held) => held.like(stack) && held.count() < held.max(),
    })
}

/// Puts `stack` in the slots, on the like stacks first, then in the first empty slots
/// (`ItemHandlerHelper.insertItemStacked`). What is left over.
pub fn insert<S: Stack>(slots: &mut [Option<S>], stack: S) -> Option<S> {
    let mut left = stack.count();
    for held in slots.iter_mut().flatten().filter(|held| held.like(&stack)) {
        let moved = left.min(held.max().saturating_sub(held.count()));
        if moved > 0 {
            *held = held.with(held.count() + moved);
            left -= moved;
        }
        if left == 0 {
            return None;
        }
    }
    for slot in slots.iter_mut().filter(|slot| slot.is_none()) {
        let moved = left.min(stack.max());
        *slot = Some(stack.with(moved));
        left -= moved;
        if left == 0 {
            return None;
        }
    }
    Some(stack.with(left))
}

/// Whether an item's box, now or after its next move, meets the box a player picks up in
/// (`Player.aiStep`: their own grown by 1, 0.5 and 1).
pub fn touches(player: [[f64; 3]; 2], item: [[f64; 3]; 2], velocity: [f64; 3]) -> bool {
    let grow = [1.0, 0.5, 1.0];
    (0..3).all(|i| {
        item[0][i] + velocity[i].min(0.0) < player[1][i] + grow[i]
            && item[1][i] + velocity[i].max(0.0) > player[0][i] - grow[i]
    })
}

/// The EMC of a block of aeternalis fuel. What is worth more is a treasure rather than a fuel: it
/// burns last, and never where the EMC left over would be lost.
pub const TREASURE: u64 = 73_728;

/// The fuel to burn for `need` EMC, from `(slot, count, value of one)` in the inventory's order
/// (`EMCHelper.consumePlayerFuel`), the treasures last and the least first: how many of each slot,
/// and the EMC they give. None when there is not enough.
pub fn burn(need: u64, fuels: &[(u32, u32, u64)]) -> Option<(Vec<(u32, u32)>, u64)> {
    let mut fuels = fuels.to_vec();
    fuels.sort_by_key(|(_, _, value)| (*value).max(TREASURE));
    let mut taken = Vec::new();
    let mut got = 0u64;
    for (slot, count, value) in fuels {
        if got >= need {
            break;
        }
        if value == 0 {
            continue;
        }
        let wanted = (need - got).div_ceil(value);
        let n = count.min(u32::try_from(wanted).unwrap_or(u32::MAX));
        if n > 0 {
            taken.push((slot, n));
            got = got.saturating_add(value.saturating_mul(u64::from(n)));
        }
    }
    (got >= need).then_some((taken, got))
}

/// Whether water put on a block goes in it rather than beside it (`canPlaceLiquid`), from the
/// block state's text. A double slab has the property and takes none.
pub fn takes_water(state: &str) -> bool {
    state.contains("waterlogged=") && !state.contains("type=double")
}

/// The cauldron a full bucket makes of `block`, if it takes that fluid.
pub fn filled_cauldron(block: &str, lava: bool) -> Option<Option<&'static str>> {
    match (block, lava) {
        ("minecraft:cauldron" | "minecraft:water_cauldron", false) => {
            Some(Some("minecraft:water_cauldron[level=3]"))
        }
        ("minecraft:cauldron" | "minecraft:lava_cauldron", true) => {
            Some(Some("minecraft:lava_cauldron"))
        }
        ("minecraft:water_cauldron" | "minecraft:lava_cauldron", _) => Some(None),
        _ => None,
    }
}

/// The speed a shot leaves with.
pub const SHOT_SPEED: f64 = 1.5;

/// The velocity that keeps a shot aimed at the sky at its first speed: the air would stop it
/// after 147 blocks, too low to leave the world from the ground. Other shots slow down.
pub fn climb(velocity: [f64; 3]) -> Option<[f64; 3]> {
    let speed = velocity.iter().map(|v| v * v).sum::<f64>().sqrt();
    (speed > 1e-6 && velocity[1] / speed > 0.7).then(|| velocity.map(|v| v / speed * SHOT_SPEED))
}

/// Where a shot is `ticks` after it left, on its straight line: it slows down by a hundredth each
/// tick before it moves; a `steady` one is given that back after each move.
pub fn along(from: [f64; 3], speed: [f64; 3], steady: bool, ticks: f64) -> [f64; 3] {
    let ticks = ticks.max(0.0);
    let far = if steady {
        0.99 * ticks
    } else {
        0.99 * (1.0 - 0.99f64.powf(ticks)) / 0.01
    };
    std::array::from_fn(|i| from[i] + speed[i] * far)
}

/// Where a shot is in its flight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flight {
    On,
    /// It has flown long enough.
    Over,
    /// It left the world by the top, which changes the weather.
    Sky,
}

/// The state of a shot `age` ticks old at height `y`, in a world of `height` from `bottom`.
pub fn flight(age: u32, y: f64, bottom: i32, height: i32) -> Flight {
    if age > SHOT_LIFE {
        Flight::Over
    } else if y >= f64::from(bottom + height) {
        Flight::Sky
    } else {
        Flight::On
    }
}

/// The blocks around `at` a shot reaches, without those it already reached around `last`.
pub fn reached(at: [i32; 3], last: Option<[i32; 3]>) -> impl Iterator<Item = [i32; 3]> {
    let side = -SHOT_REACH..=SHOT_REACH;
    side.clone()
        .flat_map(move |y| {
            let side = -SHOT_REACH..=SHOT_REACH;
            side.clone()
                .flat_map(move |z| side.clone().map(move |x| [x, y, z]))
        })
        .map(move |d| [at[0] + d[0], at[1] + d[1], at[2] + d[2]])
        .filter(move |pos| {
            last.is_none_or(|last| (0..3).any(|i| (pos[i] - last[i]).abs() > SHOT_REACH))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Pile(char, u32);
    impl Stack for Pile {
        fn count(&self) -> u32 {
            self.1
        }
        fn with(&self, count: u32) -> Self {
            Pile(self.0, count)
        }
        fn like(&self, other: &Self) -> bool {
            self.0 == other.0
        }
        fn max(&self) -> u32 {
            64
        }
    }

    #[test]
    fn a_shot_at_the_sky_leaves_the_world_from_the_ground() {
        let mut y = 0.0;
        let mut velocity = [0.3, 1.2, 0.0];
        let mut age = 0;
        while flight(age, y, -64, 384) == Flight::On {
            velocity = climb(velocity.map(|v| v * 0.99)).unwrap();
            y += velocity[1];
            age += 1;
        }
        assert_eq!(flight(age, y, -64, 384), Flight::Sky);
        assert_eq!(climb([1.5, 0.2, 0.0]), None);
        assert_eq!(climb([0.0, -1.5, 0.0]), None);
        assert_eq!(climb([0.0; 3]), None);
    }

    #[test]
    fn a_shot_is_drawn_where_it_flies() {
        let (mut at, mut speed) = (0.0, 1.5);
        for tick in 1..=40 {
            speed *= 0.99;
            at += speed;
            let drawn = along([0.0, 5.0, 0.0], [1.5, 0.0, 0.0], false, f64::from(tick));
            assert!((drawn[0] - at).abs() < 1e-9 && drawn[1] == 5.0);
        }
        let steady = along([1.0; 3], [2.0, 0.0, 0.0], true, 3.0);
        assert!((steady[0] - 6.94).abs() < 1e-9 && steady[1] == 1.0);
        assert_eq!(along([1.0; 3], [2.0; 3], false, -1.0), [1.0; 3]);
    }

    #[test]
    fn a_shot_leaves_by_the_sky() {
        assert_eq!(flight(10, 319.9, -64, 384), Flight::On);
        // The first block above the world is not loaded: the weather must change there.
        assert_eq!(flight(10, 320.0, -64, 384), Flight::Sky);
        assert_eq!(flight(SHOT_LIFE + 1, 100.0, -64, 384), Flight::Over);
    }

    #[test]
    fn items_are_pulled_harder_when_near_and_not_past_fifteen() {
        let near = pull([1.0, 0.0, 0.0], [0.0; 3]).unwrap();
        let far = pull([7.0, 0.0, 0.0], [0.0; 3]).unwrap();
        assert!((near[0] + 0.1 * (14.0f64 / 15.0).powi(2)).abs() < 1e-12);
        assert!(near[0] < far[0] && far[0] < 0.0);
        let up = pull([0.0; 3], [0.0, 3.0, 0.0]).unwrap();
        assert!((up[1] - 0.2 * 0.64).abs() < 1e-12);
        assert_eq!(pull([15.0, 0.0, 0.0], [0.0; 3]), None);
        assert_eq!(pull([2.0; 3], [2.0; 3]), None);
    }

    #[test]
    fn a_picked_up_stack_joins_its_like_then_the_empty_slots() {
        let mut slots = vec![None, Some(Pile('a', 60)), Some(Pile('b', 1)), None];
        assert_eq!(insert(&mut slots, Pile('a', 10)), None);
        assert_eq!(slots[1], Some(Pile('a', 64)));
        assert_eq!(slots[0], Some(Pile('a', 6)));
        assert_eq!(insert(&mut slots, Pile('c', 64)), None);
        assert_eq!(insert(&mut slots, Pile('c', 5)), Some(Pile('c', 5)));
        assert_eq!(insert(&mut slots, Pile('b', 64)), Some(Pile('b', 1)));
        assert!(!fits(&slots, &Pile('c', 1)) && fits(&slots, &Pile('a', 64)));
    }

    #[test]
    fn a_player_reaches_items_about_to_touch_them() {
        let player = [[0.0, 0.0, 0.0], [0.6, 1.8, 0.6]];
        let item = [[2.0, 0.0, 0.0], [2.25, 0.25, 0.25]];
        assert!(!touches(player, item, [0.0; 3]));
        assert!(touches(player, item, [-0.5, 0.0, 0.0]));
        assert!(!touches(player, item, [0.5, 0.0, 0.0]));
    }

    #[test]
    fn fuel_is_burnt_in_order_and_only_when_enough() {
        let coal = (3, 5, 128);
        assert_eq!(burn(32, &[coal]), Some((vec![(3, 1)], 128)));
        let mixed = [(0, 1, 10), (4, 9, 8)];
        assert_eq!(burn(32, &mixed), Some((vec![(0, 1), (4, 3)], 34)));
        assert_eq!(burn(32, &[(0, 3, 10)]), None);
        assert_eq!(burn(32, &[]), None);
    }

    #[test]
    fn a_treasure_burns_only_when_nothing_else_does() {
        let (pink, violet) = ((0, 2, 131_072), (1, 2, 2_097_152));
        let (block, coal) = ((2, 1, TREASURE), (3, 5, 128));
        let all = [violet, pink, block, coal];
        assert_eq!(burn(64, &all), Some((vec![(2, 1)], TREASURE)));
        assert_eq!(burn(64, &[violet, pink, coal]), Some((vec![(3, 1)], 128)));
        assert_eq!(burn(64, &[violet, pink]), Some((vec![(0, 1)], 131_072)));
    }

    #[test]
    fn water_goes_in_the_blocks_that_hold_it() {
        assert!(takes_water("minecraft:oak_fence[waterlogged=false]"));
        assert!(!takes_water(
            "minecraft:oak_slab[type=double,waterlogged=false]"
        ));
        assert!(!takes_water("minecraft:stone"));
        assert_eq!(filled_cauldron("minecraft:stone", false), None);
        assert_eq!(
            filled_cauldron("minecraft:lava_cauldron", false),
            Some(None)
        );
    }

    #[test]
    fn a_shot_reaches_each_block_once() {
        assert_eq!(reached([0; 3], None).count(), 343);
        assert_eq!(reached([1, 0, 0], Some([0; 3])).count(), 49);
        assert_eq!(reached([0; 3], Some([0; 3])).count(), 0);
    }
}
