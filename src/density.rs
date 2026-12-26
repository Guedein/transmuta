//! What the Gem of Eternal Density does in a tick (`GemEternalDensity.condense`), without the
//! game.

use super::clicks::Stack;
use super::pull;

/// The most EMC a gem holds.
pub const MOST: u64 = i64::MAX as u64;

/// How the gem chooses what it eats.
pub struct Diet<'a, S> {
    /// Its own slot, if it is among them.
    pub own: Option<usize>,
    /// The listed items are the only ones eaten, instead of the only ones kept.
    pub only_listed: bool,
    pub listed: &'a dyn Fn(&S) -> bool,
    pub value: &'a dyn Fn(&S) -> u64,
}

/// What a tick did: the items eaten, and whether something was made. Making anything forgets the
/// items eaten before.
#[derive(Debug, PartialEq)]
pub struct Meal<S> {
    pub eaten: Option<S>,
    pub made: bool,
}

/// Eats half of the first stack worth less than the target, then makes as many targets as the
/// EMC and the room allow.
pub fn condense<S: Stack>(
    slots: &mut [Option<S>],
    diet: &Diet<'_, S>,
    target: &S,
    worth: u64,
    stored: &mut u64,
) -> Meal<S> {
    let mut meal = Meal {
        eaten: None,
        made: false,
    };
    if worth == 0 {
        return meal;
    }
    let room = MOST.saturating_sub(*stored);
    for (at, slot) in slots.iter_mut().enumerate() {
        let Some(stack) = slot.as_ref().filter(|_| diet.own != Some(at)) else {
            continue;
        };
        // Tools and the like only go when they are asked for.
        if stack.max() == 1 && !diet.only_listed {
            continue;
        }
        let value = (diet.value)(stack);
        if value == 0 || value >= worth || value > room || (diet.listed)(stack) != diet.only_listed
        {
            continue;
        }
        let half = u64::from((stack.count() / 2).max(1));
        let bite = u32::try_from(half.min(room / value)).unwrap_or(1);
        let eaten = stack.with(bite);
        let left = stack.count() - bite;
        *stored += value * u64::from(bite);
        *slot = (left > 0).then(|| eaten.with(left));
        meal.eaten = Some(eaten);
        break;
    }
    let mut wanted = *stored / worth;
    while wanted > 0 {
        let count = u32::try_from(wanted.min(u64::from(target.max()))).unwrap_or(1);
        let left = pull::insert(slots, target.with(count)).map_or(0, |left| left.count());
        if left == count {
            break;
        }
        let put = u64::from(count - left);
        wanted -= put;
        *stored -= worth * put;
        meal.made = true;
    }
    meal
}

#[cfg(test)]
mod tests {
    use super::*;

    type S = (char, u32);

    fn value(stack: &S) -> u64 {
        match stack.0 {
            'c' => 1,
            'i' => 256,
            'b' => 100,
            'r' => 2048,
            _ => 0,
        }
    }

    fn run(slots: &mut [Option<S>], only: bool, list: &str, stored: &mut u64) -> Meal<S> {
        let diet = Diet {
            own: None,
            only_listed: only,
            listed: &|stack: &S| list.contains(stack.0),
            value: &value,
        };
        condense(slots, &diet, &('i', 1), 256, stored)
    }

    #[test]
    fn the_gem_eats_by_halves_and_makes_its_target() {
        let mut slots = vec![Some(('c', 64)), None];
        let mut stored = 200;
        let meal = run(&mut slots, false, "", &mut stored);
        assert_eq!((meal.eaten, meal.made), (Some(('c', 32)), false));
        assert_eq!((slots[0], stored), (Some(('c', 32)), 232));
        run(&mut slots, false, "", &mut stored);
        let meal = run(&mut slots, false, "", &mut stored);
        assert_eq!((meal.eaten, meal.made), (Some(('c', 8)), true));
        assert_eq!(slots, [Some(('c', 8)), Some(('i', 1))]);
        assert_eq!(stored, 0);
    }

    #[test]
    fn the_gem_leaves_what_it_must() {
        // The target itself, what is worth more, what has no value, and tools.
        let kept = [
            Some(('i', 5)),
            Some(('r', 2)),
            Some(('x', 9)),
            Some(('b', 1)),
        ];
        let mut slots = kept.to_vec();
        let mut stored = 0;
        assert_eq!(run(&mut slots, false, "", &mut stored).eaten, None);
        assert_eq!((&slots[..], stored), (&kept[..], 0));
        // On the list of what is eaten, a tool goes.
        let meal = run(&mut slots, true, "b", &mut stored);
        assert_eq!((meal.eaten, slots[3], stored), (Some(('b', 1)), None, 100));
    }

    #[test]
    fn the_list_keeps_or_chooses() {
        let mut slots = vec![Some(('c', 10))];
        let mut stored = 0;
        assert_eq!(run(&mut slots, false, "c", &mut stored).eaten, None);
        assert_eq!(run(&mut slots, true, "", &mut stored).eaten, None);
        let meal = run(&mut slots, true, "c", &mut stored);
        assert_eq!(meal.eaten, Some(('c', 5)));
    }

    #[test]
    fn without_room_the_emc_stays() {
        let mut slots = vec![Some(('x', 64))];
        let mut stored = 600;
        let meal = run(&mut slots, false, "", &mut stored);
        assert_eq!((meal.made, stored), (false, 600));
        // A little room takes a part.
        let mut slots = vec![Some(('i', 63))];
        run(&mut slots, false, "", &mut stored);
        assert_eq!((slots[0], stored), (Some(('i', 64)), 344));
    }
}
