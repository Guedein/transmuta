//! What a click does in a bag's menu, as `AbstractContainerMenu.doClick` and ProjectE's
//! `PEContainer.quickMoveStack` do it. Horizon answers only plain and shift clicks in such a
//! menu, and reads its slots as rows of nine, so the mod answers them all itself.

/// A stack as the clicks see it.
pub trait Stack: Clone {
    fn count(&self) -> u32;
    /// The same stack with another count, at least 1.
    fn with(&self, count: u32) -> Self;
    fn like(&self, other: &Self) -> bool;
    fn max(&self) -> u32;
}

pub const BAG: usize = 104;
/// The player's own slots in the menu: 27 of the inventory, then the 9 of the hotbar.
const OWN: usize = 36;
const HOTBAR: usize = BAG + 27;
pub const MENU: usize = BAG + OWN;
/// Where the off hand's stack is kept after the menu's slots, for the swap key.
pub const OFFHAND: usize = MENU;
pub const ALL: usize = MENU + 1;

/// The inventory number (`Inventory.getItem`) of slot `at`, none for a bag's slot.
pub fn inventory_slot(at: usize) -> Option<usize> {
    match at {
        BAG..HOTBAR => Some(at - BAG + 9),
        HOTBAR..MENU => Some(at - HOTBAR),
        OFFHAND => Some(40),
        _ => None,
    }
}

/// The menu slot of hotbar slot `n`.
pub fn hotbar_slot(n: usize) -> usize {
    HOTBAR + n
}

/// A drag over several slots, from its first packet to its last (`quickcraftStatus`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drag {
    kind: Option<i32>,
    slots: Vec<usize>,
}

pub struct Menu<S> {
    /// The menu's slots, then the off hand.
    pub slots: Vec<Option<S>>,
    pub cursor: Option<S>,
    /// The slot holding the open bag: nothing takes it out.
    pub locked: usize,
    pub creative: bool,
    pub drag: Drag,
    /// Stacks thrown on the ground.
    pub thrown: Vec<S>,
}

fn some<S: Stack>(stack: &S, count: u32) -> Option<S> {
    (count > 0).then(|| stack.with(count))
}

impl<S: Stack> Menu<S> {
    pub fn click(&mut self, slot: i32, button: i32, mode: i32) {
        if mode == 5 {
            return self.drag(slot, button);
        }
        if self.drag.kind.is_some() {
            self.drag = Drag::default();
            return;
        }
        if mode == 0 && slot == -999 {
            return self.throw_cursor(button == 1);
        }
        let Some(at) = usize::try_from(slot).ok().filter(|at| *at < MENU) else {
            return;
        };
        match mode {
            0 => self.pick_up(at, button == 1),
            1 if at != self.locked => self.quick_move(at),
            2 => self.swap(at, button),
            3 if self.creative && self.cursor.is_none() => {
                self.cursor = self.slots[at].as_ref().map(|s| s.with(s.max()));
            }
            4 if self.cursor.is_none() && at != self.locked => {
                if let Some(stack) = self.slots[at].clone() {
                    let out = if button == 0 { 1 } else { stack.count() };
                    self.thrown.push(stack.with(out));
                    self.slots[at] = some(&stack, stack.count() - out);
                }
            }
            6 => self.collect(at, button != 0),
            _ => {}
        }
    }

    fn throw_cursor(&mut self, one: bool) {
        if let Some(held) = self.cursor.take() {
            let out = if one { 1 } else { held.count() };
            self.thrown.push(held.with(out));
            self.cursor = some(&held, held.count() - out);
        }
    }

    fn pick_up(&mut self, at: usize, right: bool) {
        if at == self.locked {
            return;
        }
        match (self.slots[at].clone(), self.cursor.clone()) {
            (None, None) => {}
            (Some(here), None) => {
                let out = if right {
                    here.count().div_ceil(2)
                } else {
                    here.count()
                };
                self.cursor = some(&here, out);
                self.slots[at] = some(&here, here.count() - out);
            }
            (Some(here), Some(held)) if !here.like(&held) => {
                if held.count() <= held.max() {
                    self.slots[at] = Some(held);
                    self.cursor = Some(here);
                }
            }
            (here, Some(held)) => {
                let have = here.map_or(0, |here| here.count());
                let put = if right { 1 } else { held.count() };
                let put = put.min(held.max().saturating_sub(have));
                self.slots[at] = some(&held, have + put);
                self.cursor = some(&held, held.count() - put);
            }
        }
    }

    /// `ContainerHelper.insertItem`: into the stacks of the same kind, or the empty slots.
    fn insert(
        &mut self,
        into: std::ops::Range<usize>,
        stack: &S,
        mut left: u32,
        empty: bool,
    ) -> u32 {
        for at in into {
            if left == 0 {
                break;
            }
            let have = match &self.slots[at] {
                None if empty => 0,
                Some(here) if !empty && here.like(stack) => here.count(),
                _ => continue,
            };
            let put = left.min(stack.max().saturating_sub(have));
            if put > 0 {
                self.slots[at] = some(stack, have + put);
                left -= put;
            }
        }
        left
    }

    fn quick_move(&mut self, at: usize) {
        let Some(stack) = self.slots[at].clone() else {
            return;
        };
        let count = stack.count();
        let mut left = count;
        if at < BAG {
            for empty in [false, true] {
                left = self.insert(HOTBAR..MENU, &stack, left, empty);
                left = self.insert(BAG..HOTBAR, &stack, left, empty);
            }
        } else {
            let other = if at < HOTBAR {
                HOTBAR..MENU
            } else {
                BAG..HOTBAR
            };
            left = self.insert(0..BAG, &stack, left, false);
            if left == count {
                left = self.insert(0..BAG, &stack, left, true);
            }
            if left == count {
                left = self.insert(other.clone(), &stack, left, false);
                left = self.insert(other, &stack, left, true);
            }
        }
        self.slots[at] = some(&stack, left);
    }

    fn swap(&mut self, at: usize, button: i32) {
        let other = match button {
            0..=8 => hotbar_slot(button as usize),
            40 => OFFHAND,
            _ => return,
        };
        if at != self.locked && other != self.locked {
            self.slots.swap(at, other);
        }
    }

    /// A double click: the same items gather on the cursor, full stacks last.
    fn collect(&mut self, at: usize, backwards: bool) {
        let Some(held) = self.cursor.clone() else {
            return;
        };
        if self.slots[at].is_some() && at != self.locked {
            return;
        }
        let mut count = held.count();
        for full in [false, true] {
            for n in 0..MENU {
                let n = if backwards { MENU - 1 - n } else { n };
                let Some(here) = self.slots[n].clone() else {
                    continue;
                };
                if n == self.locked
                    || count >= held.max()
                    || !here.like(&held)
                    || (!full && here.count() == here.max())
                {
                    continue;
                }
                let out = here.count().min(held.max() - count);
                count += out;
                self.slots[n] = some(&here, here.count() - out);
            }
        }
        self.cursor = some(&held, count);
    }

    fn takes_drag(&self, at: usize, held: &S) -> bool {
        self.slots[at]
            .as_ref()
            .is_none_or(|here| here.like(held) && here.count() <= held.max())
    }

    fn drag(&mut self, slot: i32, button: i32) {
        let kind = (button >> 2) & 3;
        let Some(held) = self.cursor.clone() else {
            self.drag = Drag::default();
            return;
        };
        match (button & 3, self.drag.kind) {
            (0, None) if kind < 2 || (kind == 2 && self.creative) => {
                self.drag = Drag {
                    kind: Some(kind),
                    slots: Vec::new(),
                };
            }
            (1, Some(kind)) => {
                if let Ok(at) = usize::try_from(slot)
                    && at < MENU
                    && !self.drag.slots.contains(&at)
                    && self.takes_drag(at, &held)
                    && (kind == 2 || held.count() as usize > self.drag.slots.len())
                {
                    self.drag.slots.push(at);
                }
            }
            (2, Some(kind)) => {
                let slots = std::mem::take(&mut self.drag).slots;
                match slots[..] {
                    [] => {}
                    [at] if kind < 2 => self.pick_up(at, kind == 1),
                    _ => self.spread(kind, &slots, &held),
                }
            }
            _ => self.drag = Drag::default(),
        }
    }

    fn spread(&mut self, kind: i32, slots: &[usize], held: &S) {
        let each = match kind {
            0 => held.count() / slots.len() as u32,
            1 => 1,
            _ => held.max(),
        };
        let mut left = held.count();
        for &at in slots {
            if !self.takes_drag(at, held) {
                continue;
            }
            let have = self.slots[at].as_ref().map_or(0, Stack::count);
            let now = (have + each).min(held.max()).max(have);
            self.slots[at] = some(held, now);
            left = left.saturating_sub(now - have);
        }
        self.cursor = some(held, left);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Stack for (char, u32) {
        fn count(&self) -> u32 {
            self.1
        }
        fn with(&self, count: u32) -> Self {
            (self.0, count)
        }
        fn like(&self, other: &Self) -> bool {
            self.0 == other.0
        }
        fn max(&self) -> u32 {
            if self.0 == 'b' { 1 } else { 64 }
        }
    }

    fn menu(with: &[(usize, (char, u32))]) -> Menu<(char, u32)> {
        let mut slots = vec![None; ALL];
        slots[HOTBAR] = Some(('b', 1));
        for (at, stack) in with {
            slots[*at] = Some(*stack);
        }
        Menu {
            slots,
            cursor: None,
            locked: HOTBAR,
            creative: false,
            drag: Drag::default(),
            thrown: Vec::new(),
        }
    }

    #[test]
    fn every_inventory_slot_gives_and_the_bag_takes() {
        for at in (BAG..MENU).filter(|at| *at != HOTBAR) {
            let mut m = menu(&[(at, ('s', 10))]);
            m.click(at as i32, 0, 0);
            assert_eq!(m.cursor, Some(('s', 10)), "slot {at}");
            m.click(103, 0, 0);
            assert_eq!((m.cursor, m.slots[103]), (None, Some(('s', 10))));
        }
    }

    #[test]
    fn right_clicks_halve_and_place_one() {
        let mut m = menu(&[(BAG, ('s', 9))]);
        m.click(BAG as i32, 1, 0);
        assert_eq!((m.cursor, m.slots[BAG]), (Some(('s', 5)), Some(('s', 4))));
        m.click(0, 1, 0);
        assert_eq!((m.cursor, m.slots[0]), (Some(('s', 4)), Some(('s', 1))));
    }

    #[test]
    fn shift_clicks_go_in_and_come_back() {
        let mut m = menu(&[(MENU - 1, ('s', 64)), (3, ('t', 5))]);
        m.click(MENU as i32 - 1, 0, 1);
        assert_eq!((m.slots[MENU - 1], m.slots[0]), (None, Some(('s', 64))));
        m.click(0, 0, 1);
        assert_eq!((m.slots[0], m.slots[HOTBAR + 1]), (None, Some(('s', 64))));
    }

    #[test]
    fn the_open_bag_never_leaves_its_slot() {
        for (slot, button, mode) in [
            (HOTBAR, 0, 0),
            (HOTBAR, 0, 1),
            (0, 0, 2),
            (HOTBAR, 40, 2),
            (HOTBAR, 1, 4),
        ] {
            let mut m = menu(&[]);
            m.click(slot as i32, button, mode);
            assert_eq!(m.slots[HOTBAR], Some(('b', 1)));
            assert!(m.cursor.is_none() && m.thrown.is_empty());
        }
    }

    #[test]
    fn drags_share_the_stack() {
        for (kind, each, left) in [(0, 3, 1), (1, 1, 7)] {
            let mut m = menu(&[]);
            m.cursor = Some(('s', 10));
            m.click(-999, kind << 2, 5);
            for at in 0..3 {
                m.click(at, (kind << 2) | 1, 5);
            }
            m.click(-999, (kind << 2) | 2, 5);
            assert_eq!(m.slots[0..3], [Some(('s', each)); 3]);
            assert_eq!(m.cursor, Some(('s', left)));
        }
    }

    #[test]
    fn no_click_makes_or_loses_items() {
        let mut m = menu(&[
            (0, ('s', 64)),
            (5, ('s', 7)),
            (BAG, ('s', 30)),
            (HOTBAR + 4, ('t', 12)),
            (OFFHAND, ('t', 3)),
        ]);
        let total = |m: &Menu<(char, u32)>| {
            let all = m.slots.iter().flatten().chain(&m.cursor).chain(&m.thrown);
            all.map(|s| s.1).sum::<u32>()
        };
        let before = total(&m);
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) % n
        };
        let places = [0, 1, 5, 103, BAG, BAG + 1, HOTBAR, HOTBAR + 4, MENU - 1];
        for _ in 0..20_000 {
            let slot = match next(12) {
                n @ 0..9 => places[n as usize] as i32,
                _ => -999,
            };
            let button = [0, 1, 2, 4, 5, 6, 8, 40][next(8) as usize];
            m.click(slot, button, next(7) as i32);
            assert_eq!(total(&m), before);
            assert_eq!(m.slots[HOTBAR], Some(('b', 1)));
        }
    }
}
