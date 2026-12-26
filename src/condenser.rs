//! The Energy Condenser's work, without the game: the target sits in the first slot; each tick
//! the condenser turns one other item of its storage into EMC, and makes one copy of the target
//! once it holds the target's value.

/// One storage slot as the condenser sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    /// The item's id.
    pub id: String,
    pub count: u32,
    /// The most one slot of this item holds.
    pub max: u32,
    /// What one of these is worth, none for an item without EMC.
    pub value: Option<u64>,
    /// Whether it stacks with the target (same item and components).
    pub matches_target: bool,
}

/// What one tick does: the storage slot to take one item from, and the slot to put a new copy
/// of the target into (one already holding it, else an empty one).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub consume: Option<usize>,
    pub produce: Option<usize>,
}

/// One tick of the condenser: `target` is the target's value, `slots` the storage (the target's
/// slot left out), `stored` its EMC, updated here.
pub fn step(target: Option<u64>, slots: &[Option<Slot>], stored: &mut u64) -> Step {
    let mut step = Step::default();
    let Some(target) = target.filter(|v| *v > 0) else {
        return step;
    };
    if *stored < target {
        step.consume = slots.iter().position(|slot| {
            slot.as_ref()
                .is_some_and(|s| !s.matches_target && s.value.is_some_and(|v| v > 0))
        });
        if let Some(Some(slot)) = step.consume.map(|i| &slots[i]) {
            *stored = stored.saturating_add(slot.value.unwrap_or(0));
        }
    }
    if *stored >= target {
        let consumed_empty =
            |i: usize| step.consume == Some(i) && slots[i].as_ref().is_some_and(|s| s.count == 1);
        step.produce = slots
            .iter()
            .position(|slot| {
                slot.as_ref()
                    .is_some_and(|s| s.matches_target && s.count < s.max)
            })
            .or_else(|| (0..slots.len()).find(|&i| slots[i].is_none() || consumed_empty(i)));
        if step.produce.is_some() {
            *stored -= target;
        }
    }
    step
}

/// One tick of the condenser MK2: the copies of the target it makes, and the slot whose whole
/// stack it then turns into EMC, while there is `room` for more copies.
pub fn batch(
    target: Option<u64>,
    inputs: &[Option<Slot>],
    room: u64,
    stored: &mut u64,
) -> (u64, Option<usize>) {
    let Some(target) = target.filter(|v| *v > 0) else {
        return (0, None);
    };
    let made = (*stored / target).min(room);
    *stored -= made * target;
    if made == room {
        return (made, None);
    }
    let worth = |slot: &Slot| slot.value.unwrap_or(0).saturating_mul(slot.count.into());
    let eaten = inputs
        .iter()
        .position(|slot| slot.as_ref().is_some_and(|s| worth(s) > 0));
    if let Some(Some(slot)) = eaten.map(|i| &inputs[i]) {
        *stored = stored.saturating_add(worth(slot));
    }
    (made, eaten)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(id: &str, count: u32, value: Option<u64>, matches_target: bool) -> Option<Slot> {
        Some(Slot {
            id: id.into(),
            count,
            max: 64,
            value,
            matches_target,
        })
    }

    #[test]
    fn the_second_condenser_works_by_whole_stacks() {
        let inputs = [
            slot("minecraft:bedrock", 1, None, false),
            slot("minecraft:gold_ingot", 64, Some(2048), false),
        ];
        let mut stored = 0;
        assert_eq!(batch(Some(256), &inputs, 2688, &mut stored), (0, Some(1)));
        assert_eq!(stored, 64 * 2048);
        assert_eq!(batch(Some(256), &[], 2688, &mut stored), (512, None));
        assert_eq!(stored, 0);
        let mut stored = 1000;
        assert_eq!(batch(Some(100), &inputs, 3, &mut stored), (3, None));
        assert_eq!(stored, 700);
        assert_eq!(batch(None, &inputs, 3, &mut stored), (0, None));
    }

    #[test]
    fn nothing_happens_without_a_target() {
        let mut stored = 0;
        let slots = [slot("minecraft:cobblestone", 64, Some(1), false)];
        assert_eq!(step(None, &slots, &mut stored), Step::default());
        assert_eq!(step(Some(0), &slots, &mut stored), Step::default());
        assert_eq!(stored, 0);
    }

    #[test]
    fn items_become_emc_until_the_target_is_paid() {
        let mut stored = 0;
        let slots = [
            slot("minecraft:bedrock", 1, None, false),
            slot("minecraft:iron_ingot", 3, Some(256), false),
            None,
        ];
        let first = step(Some(8192), &slots, &mut stored);
        assert_eq!(first.consume, Some(1));
        assert_eq!(first.produce, None);
        assert_eq!(stored, 256);
    }

    #[test]
    fn a_copy_is_made_once_the_target_is_paid() {
        let mut stored = 8000;
        let slots = [
            slot("minecraft:diamond", 5, Some(8192), true),
            slot("minecraft:gold_ingot", 1, Some(2048), false),
        ];
        let made = step(Some(8192), &slots, &mut stored);
        assert_eq!(made.consume, Some(1));
        assert_eq!(made.produce, Some(0));
        assert_eq!(stored, 8000 + 2048 - 8192);
    }

    #[test]
    fn the_target_is_never_eaten_and_a_full_condenser_keeps_its_emc() {
        let mut stored = 100;
        let slots = [slot("minecraft:diamond", 64, Some(8192), true)];
        assert_eq!(step(Some(50), &slots, &mut stored), Step::default());
        assert_eq!(stored, 100);
    }

    #[test]
    fn a_slot_emptied_this_tick_takes_the_copy() {
        let mut stored = 0;
        let slots = [slot("minecraft:gold_ingot", 1, Some(2048), false)];
        let made = step(Some(256), &slots, &mut stored);
        assert_eq!(made.consume, Some(0));
        assert_eq!(made.produce, Some(0));
        assert_eq!(stored, 2048 - 256);
    }
}
