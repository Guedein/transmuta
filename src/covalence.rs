//! Repairing in the crafting grid with covalence dust (`RecipesCovalenceRepair`): one worn thing
//! and as much dust as wanted; each point of durability costs its share of the thing's EMC.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use mod_api::*;

use super::NS;

const DUSTS: [&str; 3] = [
    "low_covalence_dust",
    "medium_covalence_dust",
    "high_covalence_dust",
];

/// What the recipe must know of the items: it is asked without the game at hand.
#[derive(Clone, Default)]
struct Facts {
    /// The EMC of each dust.
    dusts: HashMap<ItemKey, u64>,
    /// For what can wear, the EMC of one point of durability.
    points: HashMap<ItemKey, u64>,
}
static FACTS: RwLock<Option<Arc<Facts>>> = RwLock::new(None);

/// The EMC of one point of durability (`EMCHelper.getEMCPerDurability`).
fn point(value: u64, most: u32) -> u64 {
    value.div_ceil(u64::from(most.max(1))).max(1)
}

/// The wear left on a thing worn by `worn`, or none when the dust pays for nothing.
fn mended(worn: u32, point: u64, dust: u64) -> Option<u32> {
    let points = dust / point.max(1);
    (worn > 0 && points > 0).then(|| {
        let points = u32::try_from(points).unwrap_or(u32::MAX);
        worn.saturating_sub(points)
    })
}

/// Learns the items again, as their EMC may have changed.
pub fn learn(host: &dyn Host, value: impl Fn(&str) -> Option<u64>) {
    let mut facts = Facts::default();
    for id in host.item_ids() {
        let Some(key) = host.item_key(&id) else {
            continue;
        };
        let id = id.to_string();
        let own = value(&id).unwrap_or(0);
        let name = id.strip_prefix(NS).and_then(|rest| rest.strip_prefix(':'));
        if name.is_some_and(|name| DUSTS.contains(&name)) {
            facts.dusts.insert(key, own);
        } else if let Some(most) = host.max_damage(key).filter(|most| *most > 0) {
            facts.points.insert(key, point(own, most));
        }
    }
    if let Ok(mut slot) = FACTS.write() {
        *slot = Some(Arc::new(facts));
    }
}

fn repair(facts: &Facts, cells: &[Option<ItemStack>]) -> Option<ItemStack> {
    let (mut dust, mut thing) = (0_u64, None);
    for stack in cells.iter().flatten() {
        if let Some(value) = facts.dusts.get(&stack.item()) {
            dust = dust.saturating_add(*value);
        } else if thing.is_none() && stack.damage() > 0 {
            thing = Some((stack, *facts.points.get(&stack.item())?));
        } else {
            return None;
        }
    }
    let (thing, point) = thing?;
    let left = mended(thing.damage(), point, dust)?;
    let mut new = thing.clone();
    new.set_count(1).ok()?;
    new.set_damage(left);
    Some(new)
}

struct CovalenceRepair;

impl CraftingRecipeKind for CovalenceRepair {
    type Value = String;

    fn codec(&self) -> Option<CraftingRecipeCodec<String>> {
        Some(CraftingRecipeCodec::wire())
    }

    /// The recipe says nothing but its kind: what else is written there is kept as it is.
    fn decode(&self, json: &str) -> Result<String, String> {
        Ok(json.to_string())
    }

    fn write(&self, value: &String) -> Result<String, String> {
        Ok(value.clone())
    }

    fn matches(&self, value: &String, grid: CraftingGrid) -> bool {
        self.assemble(value, grid).is_some()
    }

    fn assemble(&self, _value: &String, grid: CraftingGrid) -> Option<ItemStack> {
        let facts = FACTS.read().ok()?.clone()?;
        repair(&facts, &grid.cells)
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    registrar
        .register_crafting_recipe_serializer(&format!("{NS}:covalence_repair"), CovalenceRepair);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::play;

    #[test]
    fn a_point_costs_its_share_rounded_up() {
        assert_eq!(point(24_592, 1561), 16);
        assert_eq!(point(0, 100), 1);
        assert_eq!(point(5, 100), 1);
    }

    #[test]
    fn dust_mends_what_it_pays_for() {
        assert_eq!(mended(700, 16, 208), Some(687));
        assert_eq!(mended(5, 16, 8192), Some(0));
        assert_eq!(mended(5, 16, 15), None);
        assert_eq!(mended(0, 16, 8192), None);
    }

    #[test]
    fn one_worn_thing_and_dust_and_nothing_else() {
        play(0x7AB_0500, |game| {
            let pick = game.item("minecraft:diamond_pickaxe");
            // Any item will do for the dust here.
            let dust = game.stack("minecraft:cobblestone", 30);
            let facts = Facts {
                dusts: [(dust.item(), 8192)].into(),
                points: [(pick.item(), 16)].into(),
            };
            let mut worn = pick.clone();
            worn.set_damage(700);
            let made = |cells: Vec<Option<ItemStack>>| {
                let mut cells = cells;
                cells.resize(9, None);
                repair(&facts, &cells).map(|stack| stack.damage())
            };
            let (worn, dust) = (Some(worn), Some(dust));
            // A pile counts for one: only one is used.
            assert_eq!(made(vec![worn.clone(), dust.clone()]), Some(188));
            assert_eq!(
                made(vec![dust.clone(), worn.clone(), dust.clone()]),
                Some(0)
            );
            assert_eq!(made(vec![worn.clone()]), None);
            assert_eq!(made(vec![dust.clone()]), None);
            assert_eq!(made(vec![Some(pick), dust.clone()]), None);
            assert_eq!(made(vec![worn.clone(), worn.clone(), dust.clone()]), None);
            let stone = Some(game.item("minecraft:stone"));
            assert_eq!(made(vec![worn, dust, stone]), None);
        });
    }
}
