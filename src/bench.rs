//! The crafting grid beside the arcane table. What a craft uses up comes back in the grid, from
//! the player's own items or else from their EMC, if they learned it.

use mod_api::*;

use super::bags::Held;
use super::rules::Knowledge;
use super::{klein, lock, one_value, pull, rules, storage, table};

pub const CELLS: usize = 9;
/// The inventory without the armour and the off hand.
const MAIN: u32 = 36;

pub type Grid = Vec<Option<ItemStack>>;

/// What a craft gives: its result, and what stays in each cell.
pub struct Made {
    pub output: ItemStack,
    pub back: Vec<Option<ItemStack>>,
}

/// What the items in the grid make.
pub fn made(host: &mut dyn ServerHost, player: PlayerRef, grid: &Grid) -> Option<Made> {
    if grid.iter().all(Option::is_none) {
        return None;
    }
    let (name, mut made) = look_up(&*host, player, grid)?;
    // The stars and the storages keep their EMC, as in any crafting table.
    let mut result = Some(made.output);
    let mut event = PrepareItemCraftResultEvent {
        player,
        name: &name,
        pos: None,
        inputs: grid,
        result: &mut result,
    };
    klein::crafting(&mut event);
    storage::crafting(&mut event);
    made.output = result?;
    Some(made)
}

/// The game's recipe for the grid, with its name.
#[cfg(not(test))]
fn look_up(host: &dyn ServerHost, player: PlayerRef, grid: &Grid) -> Option<(String, Made)> {
    let level = player.level(host)?;
    let kind = Identifier::parse("minecraft:crafting").ok()?;
    let input = RecipeInput::Crafting {
        width: 3,
        height: 3,
        slots: grid.clone(),
    };
    let found = level.recipe_for(host, &kind, &input).ok()??;
    let made = Made {
        output: found.output,
        back: found.remainders,
    };
    Some((found.recipe.to_string(), made))
}

/// The recipes of the tests, worth what they use: eight pearls make a diamond, and a pickaxe that
/// comes back turns cobblestone into stone.
#[cfg(test)]
fn look_up(host: &dyn ServerHost, _player: PlayerRef, grid: &Grid) -> Option<(String, Made)> {
    let names = grid.iter().map(|cell| {
        let id = cell.as_ref()?.item().id(host).to_string();
        Some(id.trim_start_matches("minecraft:").to_string())
    });
    let mut names: Vec<_> = names.flatten().collect();
    names.sort();
    let make = |id: &str| Some(ItemStack::of(super::item_key(host, id)?));
    let (output, back) = match names.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["cobblestone", "diamond_pickaxe"] => {
            let pick = |cell: &Option<ItemStack>| {
                cell.clone()
                    .filter(|stack| stack.item().id(host) == "minecraft:diamond_pickaxe")
            };
            (make("minecraft:stone")?, grid.iter().map(pick).collect())
        }
        ref all if all.len() == 8 && all.iter().all(|name| *name == "ender_pearl") => {
            (make("minecraft:diamond")?, vec![None; CELLS])
        }
        _ => return None,
    };
    Some(("test".into(), Made { output, back }))
}

/// One craft uses one item of each cell; what a recipe gives back stays in its cell. What finds
/// no place there is the answer.
pub fn used(host: &dyn Host, grid: &mut Grid, back: &[Option<ItemStack>]) -> Vec<ItemStack> {
    let mut over = Vec::new();
    for (n, cell) in grid.iter_mut().enumerate() {
        *cell = cell.take().and_then(|stack| stack.shrink(1));
        let Some(back) = back.get(n).cloned().flatten() else {
            continue;
        };
        let most = host.max_stack_size(back.item()).unwrap_or(64);
        match cell {
            None => *cell = Some(back),
            Some(here) if here.is_stackable_with(&back) && here.count() + back.count() <= most => {
                let _ = here.grow(back.count());
            }
            Some(_) => over.push(back),
        }
    }
    over
}

/// Puts again in the empty cells what was there `before`: out of the player's items, or paid with
/// their EMC. `bought` counts what was paid in each cell.
pub fn refill(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    held: usize,
    before: &Grid,
    grid: &mut Grid,
    bought: &mut [u32; CELLS],
    knowledge: &mut Knowledge,
) -> Result<(), String> {
    for (n, was) in before.iter().enumerate() {
        let (Some(was), None) = (was, &grid[n]) else {
            continue;
        };
        let slots = player
            .inventory_slots(&*host)
            .ok_or("the inventory can't be read")?;
        let own = slots.into_iter().find(|(slot, stack)| {
            *slot < MAIN
                && *slot as usize != held
                && stack.is_stackable_with(was)
                && !lock::is_locked(stack)
        });
        if let Some((slot, stack)) = own {
            let mut one = stack.clone();
            let _ = one.set_count(1);
            player
                .set_inventory_slot(host, slot, stack.shrink(1))
                .map_err(|error| format!("inventory slot {slot}: {error:?}"))?;
            grid[n] = Some(one);
            continue;
        }
        // Only a plain item is made of EMC.
        let plain = ItemStack::of(was.item());
        let id = was.item().id(&*host).to_string();
        if plain.is_stackable_with(was)
            && knowledge.knows(&id)
            && let Some(value) = table::server_value(&id)
            && rules::pay(knowledge, value, 1)
        {
            grid[n] = Some(plain);
            bought[n] = 1;
        }
    }
    Ok(())
}

/// Empties the grid: what was paid becomes EMC again, the rest goes to the player's items. What
/// has no room stays.
pub fn give_back(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    grid: &mut Grid,
    bought: &[u32; CELLS],
    knowledge: &mut Knowledge,
) -> Result<(), String> {
    let slots = player
        .inventory_slots(&*host)
        .ok_or("the inventory can't be read")?;
    let mut inventory: Vec<Option<Held>> = vec![None; MAIN as usize];
    for (slot, stack) in slots.into_iter().filter(|(slot, _)| *slot < MAIN) {
        inventory[slot as usize] = Some(Held::of(&*host, stack));
    }
    let before = inventory.clone();
    for (cell, bought) in grid.iter_mut().zip(bought) {
        let Some(stack) = cell.take() else {
            continue;
        };
        let sold = stack.count().min(*bought);
        let value = one_value(&*host, &table::server_value, &stack).filter(|_| sold > 0);
        let left = match value {
            Some(value) => {
                let emc = u128::from(value) * u128::from(sold);
                knowledge.emc = knowledge.emc.saturating_add(emc);
                stack.shrink(sold)
            }
            None => Some(stack),
        };
        *cell = left
            .and_then(|left| pull::insert(&mut inventory, Held::of(&*host, left)))
            .map(|left| left.stack);
    }
    for (n, (now, was)) in inventory.iter().zip(&before).enumerate() {
        if now != was {
            let stack = now.as_ref().map(|held| held.stack.clone());
            player
                .set_inventory_slot(host, n as u32, stack)
                .map_err(|error| format!("inventory slot {n}: {error:?}"))?;
        }
    }
    Ok(())
}

/// What each cell of the grid takes for a recipe. None when it doesn't fit there.
pub type Plan = [Option<Ingredient>; CELLS];

/// The cells of a recipe: those of its `pattern`, or one after the other without one.
fn cells_of(pattern: Option<Vec<String>>, ingredients: &[Ingredient]) -> Option<Plan> {
    let mut plan = Plan::default();
    let places: Vec<usize> = match pattern {
        Some(rows) => {
            if rows.len() > 3 || rows.iter().any(|row| row.chars().count() > 3) {
                return None;
            }
            let row = |(y, row): (usize, &String)| {
                let full = row.chars().enumerate().filter(|(_, c)| *c != ' ');
                full.map(|(x, _)| y * 3 + x).collect::<Vec<_>>()
            };
            rows.iter().enumerate().flat_map(row).collect()
        }
        None => (0..ingredients.len()).collect(),
    };
    if places.is_empty() || places.len() > CELLS || places.len() != ingredients.len() {
        return None;
    }
    for (place, ingredient) in places.into_iter().zip(ingredients) {
        plan[place] = Some(ingredient.clone());
    }
    Some(plan)
}

/// The cells of the game's crafting recipe `id`.
pub fn plan(host: &dyn Host, id: &str) -> Option<Plan> {
    let recipes = host.recipes_of_type("minecraft:crafting");
    let recipe = recipes.iter().find(|recipe| recipe.id == id)?;
    let rows = recipe.json.get("pattern").and_then(|rows| rows.as_array());
    let rows = rows.map(|rows| {
        let text = |row: &serde_json::Value| row.as_str().map(String::from);
        rows.iter().filter_map(text).collect()
    });
    cells_of(rows, &recipe.ingredients)
}

/// An item a recipe viewer may use up: neither locked, enchanted, renamed nor worn, as with the
/// game's own recipe book.
fn usable(stack: &ItemStack) -> bool {
    let marked = stack.components().is_some_and(|parts| {
        let parts = parts.as_nbt();
        let full = |tag: Option<&Tag>| match tag {
            None | Some(Tag::Int(0)) => false,
            Some(Tag::Compound(tag)) => !tag.is_empty(),
            Some(_) => true,
        };
        ["enchantments", "custom_name", "damage"]
            .iter()
            .any(|name| full(parts.get(&format!("minecraft:{name}").as_str().into())))
    });
    !marked && !lock::is_locked(stack)
}

/// Lays a recipe out in the empty `grid`: out of the player's items, and what they lack paid with
/// their EMC. With `many`, as many times as their own items allow.
pub fn lay(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    held: usize,
    plan: &Plan,
    many: bool,
    knowledge: &mut Knowledge,
) -> Result<(Grid, [u32; CELLS]), RecipeTransferResult> {
    const REFUSED: RecipeTransferResult = RecipeTransferResult::NoRoom;
    let mut own: Vec<(u32, ItemStack, u32)> = player
        .inventory_slots(&*host)
        .ok_or(REFUSED)?
        .into_iter()
        .filter(|(slot, stack)| *slot < MAIN && *slot as usize != held && usable(stack))
        .map(|(slot, stack)| (slot, stack.clone(), stack.count()))
        .collect();
    let mut grid: Grid = vec![None; CELLS];
    let mut bought = [0; CELLS];
    // The cells few items fit in choose first.
    let fits = |ingredient: &Ingredient| {
        let fits = own
            .iter()
            .map(|(_, stack, _)| ingredient.test(&*host, stack));
        fits.collect::<Vec<_>>()
    };
    let mut cells: Vec<(usize, &Ingredient, Vec<bool>)> = plan
        .iter()
        .enumerate()
        .filter_map(|(n, cell)| cell.as_ref().map(|cell| (n, cell, fits(cell))))
        .collect();
    cells.sort_by_key(|(.., fits)| fits.iter().filter(|fits| **fits).count());
    for (n, ingredient, fits) in &cells {
        let found = own
            .iter_mut()
            .zip(fits)
            .find(|((.., left), fits)| **fits && *left > 0);
        if let Some(((_, stack, left), _)) = found {
            *left -= 1;
            let mut one = stack.clone();
            let _ = one.set_count(1);
            grid[*n] = Some(one);
            continue;
        }
        let known = ingredient.order.iter().filter_map(|id| {
            let value = table::server_value(id).filter(|_| knowledge.knows(id))?;
            let one = ItemStack::of(super::item_key(&*host, id)?);
            ingredient.test(&*host, &one).then_some((value, one))
        });
        let (value, one) = known
            .min_by_key(|(value, _)| *value)
            .ok_or(RecipeTransferResult::Missing)?;
        if !rules::pay(knowledge, value, 1) {
            return Err(RecipeTransferResult::Missing);
        }
        (grid[*n], bought[*n]) = (Some(one), 1);
    }
    // Then whole sets more, of the same items.
    let again = many && bought == [0; CELLS];
    for _ in 0..if again { 99 } else { 0 } {
        let mut after: Vec<u32> = own.iter().map(|(.., left)| *left).collect();
        let whole = grid.iter().flatten().all(|cell| {
            let most = host.max_stack_size(cell.item()).unwrap_or(1);
            let more = own
                .iter()
                .zip(&mut after)
                .find(|((_, stack, _), left)| **left > 0 && stack.is_stackable_with(cell));
            match more {
                Some((_, left)) if cell.count() < most => {
                    *left -= 1;
                    true
                }
                _ => false,
            }
        });
        if !whole {
            break;
        }
        for (own, left) in own.iter_mut().zip(after) {
            own.2 = left;
        }
        for cell in grid.iter_mut().flatten() {
            let _ = cell.grow(1);
        }
    }
    for (slot, stack, left) in own {
        let used = stack.count() - left;
        if used > 0 {
            player
                .set_inventory_slot(host, slot, stack.shrink(used))
                .map_err(|_| REFUSED)?;
        }
    }
    Ok((grid, bought))
}

/// After a click, no cell has more paid items than it holds, and none if its item is another.
pub fn recount(before: &Grid, now: &Grid, bought: &mut [u32; CELLS]) {
    for (n, bought) in bought.iter_mut().enumerate() {
        *bought = match (&before[n], &now[n]) {
            (Some(was), Some(is)) if was.is_stackable_with(is) => (*bought).min(is.count()),
            _ => 0,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_says_where_each_ingredient_goes() {
        let one = |id: &str| Ingredient::of(vec![id.into()]);
        let list = [one("a"), one("b"), one("c")];
        let places = |rows: &[&str]| {
            let rows = rows.iter().map(ToString::to_string).collect();
            let plan = cells_of(Some(rows), &list)?;
            let full = plan.iter().enumerate();
            let full = full.filter_map(|(n, cell)| Some((n, cell.as_ref()?.order[0].clone())));
            Some(full.map(|(n, id)| format!("{n}{id}")).collect::<String>())
        };
        assert_eq!(places(&["X", "X", "/"]).as_deref(), Some("0a3b6c"));
        assert_eq!(places(&["X X", " / "]).as_deref(), Some("0a2b4c"));
        assert_eq!(places(&["XX"]), None);
        assert_eq!(places(&["XXX "]), None);
        let plan = cells_of(None, &list).unwrap();
        assert!(plan[..3].iter().all(Option::is_some) && plan[3..].iter().all(Option::is_none));
        assert!(cells_of(None, &[]).is_none());
        assert!(cells_of(None, &vec![one("a"); 10]).is_none());
    }

    #[test]
    fn the_viewer_is_told_of_the_arcane_table() {
        let file = include_str!("../assets/transmuta/jei_horizon/transfer_targets.json");
        assert!(file.contains("\"transmuta:arcane_transmutation_table\""));
        assert!(file.contains("\"minecraft:crafting\""));
    }
}
