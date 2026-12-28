//! The Klein Stars (`KleinStar`) and the bigger stars of Project Expansion (`ItemStar`): items that
//! hold EMC, charged by the collector, the relay and the transmutation table, and drawn on by
//! whatever needs the player's fuel.

use std::sync::OnceLock;

use mod_api::*;

use super::{NS, collector, rings, tools};

/// The stars, each made of four of the one before.
pub const STARS: [&str; 24] = [
    "klein_star_ein",
    "klein_star_zwei",
    "klein_star_drei",
    "klein_star_vier",
    "klein_star_sphere",
    "klein_star_omega",
    "magnum_star_ein",
    "magnum_star_zwei",
    "magnum_star_drei",
    "magnum_star_vier",
    "magnum_star_sphere",
    "magnum_star_omega",
    "colossal_star_ein",
    "colossal_star_zwei",
    "colossal_star_drei",
    "colossal_star_vier",
    "colossal_star_sphere",
    "colossal_star_omega",
    "gargantuan_star_ein",
    "gargantuan_star_zwei",
    "gargantuan_star_drei",
    "gargantuan_star_vier",
    "gargantuan_star_sphere",
    "gargantuan_star_omega",
];

/// The most EMC the star at this place of the list holds: four times as much as the one before.
const fn most(n: usize) -> u64 {
    50_000 << (2 * n)
}

pub(super) static ITEMS: OnceLock<[ItemKey; STARS.len()]> = OnceLock::new();

/// The most EMC the item holds; none when it is not a star.
pub fn capacity(item: ItemKey) -> Option<u64> {
    ITEMS.get()?.iter().position(|key| *key == item).map(most)
}

/// The EMC in a star; none for anything else.
pub fn held(stack: &ItemStack) -> Option<u64> {
    capacity(stack.item()).map(|_| rings::stored(stack))
}

/// How much of `offered` EMC goes in a star holding `held` of at most `max`.
fn room(held: u64, max: u64, offered: u64) -> u64 {
    offered.min(max.saturating_sub(held))
}

/// Charges the star with what fits of `offered`: the star after, and what went in it.
pub fn charge(stack: &ItemStack, offered: u64) -> Option<(ItemStack, u64)> {
    let held = held(stack)?;
    let added = room(held, capacity(stack.item())?, offered);
    if added == 0 {
        return None;
    }
    Some((rings::with_stored(stack, held + added)?, added))
}

/// Takes up to `wanted` EMC out of the star: the star after, and what came out.
pub fn draw(stack: &ItemStack, wanted: u64) -> Option<(ItemStack, u64)> {
    let held = held(stack)?;
    let taken = held.min(wanted);
    if taken == 0 {
        return None;
    }
    Some((rings::with_stored(stack, held - taken)?, taken))
}

/// The EMC of the star made of `stars`, which holds at most `max`.
fn merged(stars: impl Iterator<Item = u64>, max: u64) -> u64 {
    stars.fold(0u64, u64::saturating_add).min(max)
}

/// A bigger star keeps the EMC of the four it is made of (`RecipeShapelessKleinStar`).
pub fn crafting(event: &mut PrepareItemCraftResultEvent<'_>) {
    let Some(result) = event.result.as_ref() else {
        return;
    };
    let Some(max) = capacity(result.item()) else {
        return;
    };
    let emc = merged(event.inputs.iter().flatten().filter_map(held), max);
    if emc > 0
        && let Some(full) = rings::with_stored(result, emc)
    {
        *event.result = Some(full);
    }
}

struct Star(u64);

#[mod_api::horizon_part]
impl ItemPart for Star {
    /// The bar shows once there is something in the star.
    fn item_bar(&self, _host: &dyn ClientHost, event: &mut ItemBarEvent<'_>) {
        let held = rings::stored(event.stack);
        if held > 0 {
            *event.bar = Some(tools::part_bar(
                (held as f64 / self.0 as f64).min(1.0) as f32
            ));
        }
    }
}

/// Whether `stack` may go in a slot of the relay. An empty star has nothing to burn, so it only
/// goes in the charging slot, where nothing but a star goes.
fn relay_takes(inputs: usize, slot: usize, star: Option<u64>) -> bool {
    if slot <= inputs {
        star != Some(0)
    } else {
        star.is_some()
    }
}

/// The menu of a relay with this many storage slots.
struct RelayMenu(usize);

#[mod_api::horizon_part]
impl MenuPart for RelayMenu {
    fn menu_slot_rules(&self, _host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main
            && event.slot < self.0 + 2
            && !relay_takes(self.0, event.slot, held(event.stack))
        {
            event.may_place = false;
        }
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let items = STARS.map(|name| registrar.item_key(&format!("{NS}:{name}")));
    for (n, item) in items.into_iter().enumerate() {
        registrar.item_part(item, Star(most(n)));
    }
    let _ = ITEMS.set(items);
    for tier in &collector::RELAYS {
        registrar.menu_part(&format!("{NS}:{}", tier.name), RelayMenu(tier.inputs));
    }
}

#[cfg(test)]
mod tests {
    use super::super::FUELS;
    use super::*;

    #[test]
    fn a_star_takes_no_more_than_its_room() {
        assert_eq!(room(0, 50_000, 64), 64);
        assert_eq!(room(49_990, 50_000, 64), 10);
        assert_eq!(room(50_000, 50_000, 64), 0);
    }

    #[test]
    fn the_tags_list_the_stars_and_fuels_of_the_code() {
        let stars = include_str!("../data/transmuta/tags/item/klein_stars.json");
        let fuels = include_str!("../data/transmuta/tags/item/collector_fuel.json");
        let ids = |file: &str| file.matches(':').count() - 1;
        assert_eq!([ids(stars), ids(fuels)], [STARS.len(), FUELS.len()]);
        for star in STARS {
            assert!(stars.contains(&format!("\"{NS}:{star}\"")), "{star}");
        }
        for fuel in FUELS {
            assert!(fuels.contains(&format!("\"{fuel}\"")), "{fuel}");
        }
    }

    #[test]
    fn each_star_holds_four_times_as_much_as_the_one_before() {
        let holds = |name: &str| most(STARS.iter().position(|star| *star == name).unwrap());
        assert_eq!(holds("klein_star_ein"), 50_000);
        assert_eq!(holds("klein_star_omega"), 51_200_000);
        assert_eq!(holds("magnum_star_ein"), 204_800_000);
        assert_eq!(holds("magnum_star_omega"), 209_715_200_000);
        assert_eq!(holds("colossal_star_ein"), 838_860_800_000);
        assert_eq!(holds("colossal_star_omega"), 858_993_459_200_000);
        assert_eq!(holds("gargantuan_star_ein"), 3_435_973_836_800_000);
        assert_eq!(holds("gargantuan_star_omega"), 3_518_437_208_883_200_000);
        assert!((1..STARS.len()).all(|n| most(n) == 4 * most(n - 1)));
        // The game saves it as a signed number.
        assert!(i64::try_from(most(STARS.len() - 1)).is_ok());
    }

    #[test]
    fn a_bigger_star_keeps_the_emc_of_the_four() {
        assert_eq!(merged([1, 2, 3, 4].into_iter(), 200_000), 10);
        assert_eq!(merged([50_000; 4].into_iter(), 200_000), 200_000);
        assert_eq!(merged([u64::MAX; 4].into_iter(), 200_000), 200_000);
    }

    #[test]
    fn an_empty_star_only_goes_where_it_is_charged() {
        for n in [6, 12, 20] {
            assert!(!relay_takes(n, 0, Some(0)) && !relay_takes(n, n, Some(0)));
            assert!(relay_takes(n, n, Some(5)) && relay_takes(n, n, None));
            assert!(relay_takes(n, n + 1, Some(0)) && !relay_takes(n, n + 1, None));
        }
    }
}
