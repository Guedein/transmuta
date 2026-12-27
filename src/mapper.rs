//! Works out every item's EMC value from the conversion files and the game's recipes.
//!
//! What it does, as ProjectE's documentation describes it (see PORT.md for the evidence of each
//! rule): values start from the files' `before` values; a crafted item is worth what its
//! ingredients are worth, divided by how many the recipe makes; when several recipes make an
//! item, the cheapest wins; values stay exact fractions until the end, then are rounded down,
//! and an item worth less than 1 EMC has no value. No game types here.

use crate::conversions::{
    Conversion, ConversionFile, FLUID, Fixed, Node, TAG, is_item, is_other_mods,
};
use crate::tools;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A recipe from the game, already turned into item ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    /// The item made.
    pub output: String,
    /// How many are made.
    pub count: u64,
    /// One entry per slot the recipe uses: the items that can go there (a tag gives several).
    pub slots: Vec<Vec<String>>,
}

/// A recipe of another mod's machine, its tags already turned into item ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineRecipe {
    /// The nodes that can fill each slot, and how many of it.
    pub slots: Vec<(Vec<Node>, u64)>,
    /// What comes out: the node, how many, and how often in thousandths. The first is the main one.
    pub outputs: Vec<(Node, u64, u64)>,
}

/// Copper is worth as much at any age, as an axe scrapes it back (`OxidizationMapper`), and a
/// honeycomb more once waxed (`WaxableMapper`). `items` are the ids of all items.
pub fn copper(items: &BTreeSet<String>) -> Vec<Recipe> {
    let made_of = |output: &str, slots: &[&str]| Recipe {
        output: output.into(),
        count: 1,
        slots: slots.iter().map(|id| vec![id.to_string()]).collect(),
    };
    let mut recipes = Vec::new();
    for item in items {
        let Some((before, waxed)) = tools::younger(item).filter(|(id, _)| items.contains(id))
        else {
            continue;
        };
        recipes.push(if waxed {
            made_of(item, &[&before, "minecraft:honeycomb"])
        } else {
            made_of(item, &[&before])
        });
        recipes.push(made_of(&before, &[item]));
    }
    recipes
}

/// Everything the mapper reads.
pub struct Inputs<'a> {
    pub files: &'a [ConversionFile],
    pub recipes: &'a [Recipe],
    /// The members of each tag the files name, without the `#`.
    pub tags: &'a HashMap<String, Vec<String>>,
    /// The item a crafting slot gives back (`milk_bucket` gives back `bucket`).
    pub remainders: &'a HashMap<String, String>,
    /// The player's own values, items and `#tags`, over all others; zero for an item without one.
    pub custom: &'a BTreeMap<String, u64>,
    /// Other mods' machines. They never lower an item of Minecraft or of this mod by themselves.
    pub machines: &'a [MachineRecipe],
    /// Items that never get a value from a recipe: ores and raw materials, as in ProjectE.
    pub worthless: &'a HashSet<String>,
    /// The ids of all items in the game.
    pub items: &'a BTreeSet<String>,
    /// The members of the tags `other_mods` names.
    pub ceiling_tags: &'a HashMap<String, Vec<String>>,
}

/// An exact value: `num / den`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Frac {
    num: u128,
    den: u128,
}

/// Past this denominator the value is rounded down to a whole number, so the numbers stay small.
const MAX_DEN: u128 = 1 << 32;
/// Past this the value is too large to keep: the item gets none rather than a wrong one.
const MAX_NUM: u128 = 1 << 96;
/// The main calculation stops after this many passes even if values still move (a loop of
/// recipes that keeps lowering a value would otherwise never end).
const MAX_PASSES: usize = 128;
/// How many times the calculation is done again after raising or dropping values.
const MAX_ROUNDS: usize = 8;
/// In these first rounds a value that is too low is raised; after them it is dropped.
const RAISING_ROUNDS: usize = 4;

impl Frac {
    const ZERO: Self = Self { num: 0, den: 1 };

    fn whole(n: u64) -> Self {
        Self {
            num: n as u128,
            den: 1,
        }
    }

    fn new(num: u128, den: u128) -> Option<Self> {
        if den == 0 || num > MAX_NUM {
            return None;
        }
        let g = gcd(num, den);
        let (num, den) = (num / g, den / g);
        Some(if den > MAX_DEN {
            Self {
                num: num / den,
                den: 1,
            }
        } else {
            Self { num, den }
        })
    }

    fn add(self, other: Self) -> Option<Self> {
        let num = self
            .num
            .checked_mul(other.den)?
            .checked_add(other.num.checked_mul(self.den)?)?;
        Self::new(num, self.den.checked_mul(other.den)?)
    }

    fn sub_saturating(self, other: Self) -> Option<Self> {
        let left = self.num.checked_mul(other.den)?;
        let right = other.num.checked_mul(self.den)?;
        Self::new(left.saturating_sub(right), self.den.checked_mul(other.den)?)
    }

    fn mul(self, n: u64) -> Option<Self> {
        Self::new(self.num.checked_mul(n as u128)?, self.den)
    }

    fn div(self, n: u64) -> Option<Self> {
        Self::new(self.num, self.den.checked_mul(n as u128)?)
    }

    fn less_than(self, other: Self) -> bool {
        // Both sides fit: num < 2^96 and den <= 2^32.
        self.num * other.den < other.num * self.den
    }

    /// Less by more than a `parts`th: too small a step is not worth another pass.
    fn clearly_less_than(self, other: Self, parts: u128) -> bool {
        let left = (self.num * other.den).checked_mul(parts);
        let right = (other.num * self.den).checked_mul(parts - 1);
        match (left, right) {
            (Some(left), Some(right)) => left < right,
            _ => self.less_than(other),
        }
    }

    fn floor(self) -> u64 {
        u64::try_from(self.num / self.den).unwrap_or(u64::MAX)
    }
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// A node by its number in `Names`.
type Id = usize;

#[derive(Default)]
struct Names {
    ids: HashMap<Node, Id>,
    names: Vec<Node>,
}

impl Names {
    fn id(&mut self, name: &str) -> Id {
        if let Some(id) = self.ids.get(name) {
            return *id;
        }
        self.names.push(name.to_string());
        self.ids.insert(name.to_string(), self.names.len() - 1);
        self.names.len() - 1
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    /// A conversion file, or copper growing old.
    File,
    /// A tag and its members.
    Tag,
    /// A recipe of the game's own kinds.
    Recipe,
    /// Another mod's machine.
    Machine,
}

/// `count` of `output` made from what fills the slots.
struct Edge {
    source: Source,
    output: Id,
    count: u64,
    /// (the nodes that can fill the slot, how many of it)
    slots: Vec<(Vec<Id>, u64)>,
    /// What comes back or comes out besides, and how many: worth subtracting.
    remainders: Vec<(Id, u64)>,
    /// In a slot with a choice, what each item that leaves one gives back.
    given_back: Vec<(Id, Id)>,
    /// What surely comes out, in the same scale as the slots.
    sure: Vec<(Id, u64)>,
}

/// The EMC value of every item that has one, by item id.
pub fn compute(inputs: &Inputs<'_>) -> BTreeMap<String, u64> {
    let mut fixed: HashMap<Node, Frac> = HashMap::new();
    // Items of other mods that only have a tag's value: a recipe of their mod may lower it.
    let mut soft: HashSet<Node> = HashSet::new();

    // 1. `before` values, later files over earlier ones.
    for file in inputs.files {
        for (node, value) in &file.before {
            fixed.insert(node.clone(), frac_of(*value));
        }
    }
    // A tag's value goes to each of its members that has none of its own.
    let tag_values: Vec<(Node, Frac)> = fixed
        .iter()
        .filter(|(node, _)| node.starts_with(TAG))
        .map(|(node, value)| (node.clone(), *value))
        .collect();
    for (tag, value) in tag_values {
        for member in members(inputs, &tag) {
            if !fixed.contains_key(member) {
                fixed.insert(member.clone(), value);
                if is_other_mods(member) {
                    soft.insert(member.clone());
                }
            }
        }
    }

    // The player's own: a tag's first, so that an item's own wins.
    let mut custom: HashMap<Node, u64> = HashMap::new();
    for (tag, value) in inputs.custom.iter().filter(|(id, _)| id.starts_with(TAG)) {
        custom.extend(members(inputs, tag).iter().map(|id| (id.clone(), *value)));
        custom.insert(tag.clone(), *value);
    }
    for (id, value) in inputs.custom.iter().filter(|(id, _)| !id.starts_with(TAG)) {
        custom.insert(id.clone(), *value);
    }
    for (node, value) in &custom {
        soft.remove(node);
        if *value == 0 {
            fixed.remove(node);
        } else {
            fixed.insert(node.clone(), Frac::whole(*value));
        }
    }

    // 2. `values.conversion`: worked out from what is already known, in file order, then kept
    // fixed, so that the main calculation can build on them (gold blocks on gold ingots).
    for file in inputs.files {
        for pegged in &file.value_conversions {
            let output = &pegged.conversion.output;
            if custom.contains_key(output) {
                continue;
            }
            let Some(value) = pegged_value(&pegged.conversion, &fixed) else {
                continue;
            };
            fixed.insert(output.clone(), value);
            if pegged.propagate_tags && output.starts_with(TAG) {
                for member in members(inputs, output) {
                    if !custom.contains_key(member) {
                        fixed.insert(member.clone(), value);
                        if is_other_mods(member) {
                            soft.insert(member.clone());
                        }
                    }
                }
            }
        }
    }
    // 3. The main calculation over the files' conversions, the recipes and the tags.
    let ceilings = ceilings(inputs, &fixed, &custom);
    let mut names = Names::default();
    let edges = edges(inputs, &mut names);
    let start: Vec<(Id, Frac)> = fixed.iter().map(|(n, v)| (names.id(n), *v)).collect();
    let ceilings: HashMap<Id, Frac> = ceilings.iter().map(|(n, v)| (names.id(n), *v)).collect();
    let soft: HashSet<Id> = soft.iter().map(|n| names.id(n)).collect();
    let mut settled = vec![false; names.names.len()];
    let known = fixed.keys().chain(custom.keys()).chain(inputs.worthless);
    for id in known.filter_map(|n| names.ids.get(n)) {
        settled[*id] = !soft.contains(id);
    }
    let useful: Vec<&Edge> = edges
        .iter()
        .filter(|edge| {
            let output = names.names[edge.output].as_str();
            // Water, lava and milk are the game's too.
            let ours = match output.strip_prefix(FLUID) {
                Some(fluid) => fluid.starts_with(TAG),
                None => is_item(output) && !is_other_mods(output),
            };
            !settled[edge.output] && !(edge.source == Source::Machine && ours)
        })
        .collect();

    // What a thing of another mod gives may be worth more than the thing: it is then raised to
    // that, and if that is not enough it loses its value, so that no recipe makes EMC from it.
    let mut raised: HashMap<Id, Frac> = HashMap::new();
    let mut dropped: HashSet<Id> = HashSet::new();
    let mut values: Vec<Option<Frac>> = Vec::new();
    for round in 0..MAX_ROUNDS {
        values = vec![None; names.names.len()];
        for (id, value) in ceilings.iter().chain(start.iter().map(|(id, v)| (id, v))) {
            values[*id] = Some(*value);
        }
        for (id, value) in &raised {
            values[*id] = Some(*value);
        }
        for id in &dropped {
            values[*id] = None;
        }
        let mut made = vec![false; names.names.len()];
        for _ in 0..MAX_PASSES {
            let mut changed = false;
            for edge in &useful {
                if dropped.contains(&edge.output)
                    || (edge.source == Source::Tag && raised.contains_key(&edge.output))
                {
                    continue;
                }
                let Some(value) = candidate(edge, &values) else {
                    continue;
                };
                if values[edge.output].is_none_or(|old| value.clearly_less_than(old, 1_000_000)) {
                    values[edge.output] = Some(value);
                    made[edge.output] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        if ceilings.is_empty() && soft.is_empty() {
            break;
        }
        let mut again = false;
        let mut to_drop = Vec::new();
        for edge in &edges {
            if !matches!(edge.source, Source::Recipe | Source::Machine) {
                continue;
            }
            let Some((used, cost, given)) = trade(edge, &values) else {
                continue;
            };
            if !cost.clearly_less_than(given, 10_000) {
                continue;
            }
            let alone = used.iter().all(|id| *id == used[0]);
            let of_a_ceiling = |id: Id| ceilings.contains_key(&id) && !made[id];
            let of_a_tag = |id: Id| soft.contains(&id) && !made[id];
            if alone
                && round < RAISING_ROUNDS
                && is_item(&names.names[used[0]])
                && (of_a_ceiling(used[0]) || of_a_tag(used[0]))
            {
                let amount = edge.slots.iter().map(|(_, amount)| amount).sum();
                let Some(value) = given.div(amount) else {
                    continue;
                };
                let old = raised.get(&used[0]).copied().or(values[used[0]]);
                if old.is_none_or(|old| old.less_than(value)) {
                    raised.insert(used[0], value);
                    again = true;
                }
                continue;
            }
            to_drop.extend(used.iter().copied().filter(|id| of_a_ceiling(*id)));
            if alone && of_a_tag(used[0]) {
                to_drop.push(used[0]);
            }
        }
        again |= !to_drop.is_empty();
        dropped.extend(to_drop);
        if !again {
            break;
        }
    }

    // 4. `after` values win over everything.
    let mut values: HashMap<Node, Frac> = names
        .names
        .into_iter()
        .zip(values)
        .filter_map(|(node, value)| Some((node, value?)))
        .collect();
    for file in inputs.files {
        for (node, value) in &file.after {
            if !custom.contains_key(node) {
                values.insert(node.clone(), frac_of(*value));
            }
        }
    }

    values
        .into_iter()
        .filter(|(node, _)| is_item(node))
        .map(|(node, value)| (node, value.floor()))
        .filter(|(_, value)| *value > 0)
        .collect()
}

/// The most each thing of another mod is worth: its own line first, else its cheapest tag.
fn ceilings(
    inputs: &Inputs<'_>,
    fixed: &HashMap<Node, Frac>,
    custom: &HashMap<Node, u64>,
) -> HashMap<Node, Frac> {
    let mut own = HashMap::new();
    let mut by_tag: HashMap<Node, Frac> = HashMap::new();
    for (node, value) in inputs.files.iter().flat_map(|file| &file.other_mods) {
        let value = frac_of(*value);
        if let Some(tag) = node.strip_prefix(TAG) {
            let list = inputs.ceiling_tags.get(tag).into_iter().flatten();
            for member in list.filter(|id| is_other_mods(id)) {
                let old = by_tag.entry(member.clone()).or_insert(value);
                if value.less_than(*old) {
                    *old = value;
                }
            }
        } else if node.starts_with(FLUID) || (is_other_mods(node) && inputs.items.contains(node)) {
            own.insert(node.clone(), value);
        }
    }
    by_tag.extend(own);
    by_tag.retain(|node, _| {
        !fixed.contains_key(node) && !custom.contains_key(node) && !inputs.worthless.contains(node)
    });
    by_tag
}

fn edges(inputs: &Inputs<'_>, names: &mut Names) -> Vec<Edge> {
    let mut edges = Vec::new();
    for conversion in inputs.files.iter().flat_map(|file| &file.conversions) {
        edges.push(Edge {
            source: Source::File,
            output: names.id(&conversion.output),
            count: conversion.count,
            slots: conversion
                .ingredients
                .iter()
                .map(|(node, amount)| (vec![names.id(node)], *amount))
                .collect(),
            remainders: Vec::new(),
            given_back: Vec::new(),
            sure: Vec::new(),
        });
    }
    for recipe in inputs.recipes {
        if recipe.count == 0 || recipe.slots.is_empty() {
            continue;
        }
        let mut remainders = Vec::new();
        let mut given_back = Vec::new();
        for slot in &recipe.slots {
            for item in slot {
                let Some(back) = inputs.remainders.get(item) else {
                    continue;
                };
                if slot.len() == 1 {
                    remainders.push((names.id(back), 1));
                } else {
                    given_back.push((names.id(item), names.id(back)));
                }
            }
        }
        let output = names.id(&recipe.output);
        let mut sure = remainders.clone();
        sure.push((output, recipe.count));
        edges.push(Edge {
            source: Source::Recipe,
            output,
            count: recipe.count,
            slots: recipe
                .slots
                .iter()
                .map(|slot| (slot.iter().map(|id| names.id(id)).collect(), 1))
                .collect(),
            remainders,
            given_back,
            sure,
        });
    }
    edges.extend(
        inputs
            .machines
            .iter()
            .filter_map(|recipe| machine_edge(recipe, inputs, names)),
    );
    // A tag and its members go both ways: the tag is worth its cheapest member, a member without
    // a value of its own is worth the tag. Other mods' members have no say in a tag that holds
    // some of the game's: one that two halves make would bring the whole tag down to nothing.
    for (tag, list) in inputs.tags {
        let tag = names.id(&format!("{TAG}{tag}"));
        let has_ours = list.iter().any(|member| !is_other_mods(member));
        for member in list {
            let counts = !(has_ours && is_other_mods(member));
            let member = names.id(member);
            let mut link = |output: Id, from: Id| {
                edges.push(Edge {
                    source: Source::Tag,
                    output,
                    count: 1,
                    slots: vec![(vec![from], 1)],
                    remainders: Vec::new(),
                    given_back: Vec::new(),
                    sure: Vec::new(),
                })
            };
            if counts {
                link(tag, member);
            }
            link(member, tag);
        }
    }
    edges
}

/// A machine's recipe, all its amounts in thousandths so that chances stay whole numbers.
fn machine_edge(recipe: &MachineRecipe, inputs: &Inputs<'_>, names: &mut Names) -> Option<Edge> {
    const ALWAYS: u64 = crate::machines::ALWAYS;
    let main = &recipe.outputs.first()?.0;
    // Something made from itself says nothing of its worth.
    if recipe.slots.is_empty() || recipe.slots.iter().any(|(slot, _)| slot.contains(main)) {
        return None;
    }
    let mut count = 0;
    let mut remainders = Vec::new();
    let mut sure = Vec::new();
    for (node, amount, chance) in &recipe.outputs {
        let often = amount.checked_mul(*chance)?;
        if node == main {
            count += often;
        } else {
            remainders.push((names.id(node), often));
        }
        if *chance == ALWAYS {
            sure.push((names.id(node), often));
        }
    }
    let mut slots = Vec::new();
    for (slot, amount) in &recipe.slots {
        let amount = amount.checked_mul(ALWAYS)?;
        if let [item] = slot.as_slice()
            && let Some(back) = inputs.remainders.get(item)
        {
            remainders.push((names.id(back), amount));
        }
        slots.push((slot.iter().map(|node| names.id(node)).collect(), amount));
    }
    Some(Edge {
        source: Source::Machine,
        output: names.id(main),
        count,
        slots,
        remainders,
        given_back: Vec::new(),
        sure,
    })
}

/// What a recipe uses (its cheapest choices), what that costs and what surely comes out of it.
fn trade(edge: &Edge, values: &[Option<Frac>]) -> Option<(Vec<Id>, Frac, Frac)> {
    let mut used = Vec::new();
    let mut cost = Frac::ZERO;
    for (choices, amount) in &edge.slots {
        let known = choices.iter().filter_map(|id| Some((*id, values[*id]?)));
        let (id, value) = known.reduce(|a, b| if b.1.less_than(a.1) { b } else { a })?;
        used.push(id);
        cost = cost.add(value.mul(*amount)?)?;
    }
    let mut given = Frac::ZERO;
    for (id, amount) in &edge.sure {
        if let Some(value) = values[*id] {
            given = given.add(value.mul(*amount)?)?;
        }
    }
    Some((used, cost, given))
}

fn frac_of(value: Fixed) -> Frac {
    match value {
        Fixed::Value(n) => Frac::whole(n),
        Fixed::Free => Frac::ZERO,
    }
}

fn members<'a>(inputs: &'a Inputs<'_>, tag_node: &str) -> &'a [String] {
    tag_node
        .strip_prefix(TAG)
        .and_then(|tag| inputs.tags.get(tag))
        .map_or(&[], Vec::as_slice)
}

/// A pegged value, or None while an ingredient has none.
fn pegged_value(conversion: &Conversion, fixed: &HashMap<Node, Frac>) -> Option<Frac> {
    let mut total = Frac::ZERO;
    for (node, amount) in &conversion.ingredients {
        total = total.add(fixed.get(node)?.mul(*amount)?)?;
    }
    total.div(conversion.count)
}

/// What `edge` makes its output worth from `values`, or None while a slot has no known value.
fn candidate(edge: &Edge, values: &[Option<Frac>]) -> Option<Frac> {
    let mut total = Frac::ZERO;
    for (choices, amount) in &edge.slots {
        let cheapest = choices
            .iter()
            .filter_map(|id| {
                let value = values[*id]?;
                let back = edge.given_back.iter().find(|(item, _)| item == id);
                let Some(back) = back.and_then(|(_, back)| values[*back]) else {
                    return Some(value);
                };
                // An item given back whole costs nothing, which ProjectE takes as no value.
                let left = value.sub_saturating(back)?;
                Frac::ZERO.less_than(left).then_some(left)
            })
            .reduce(|a, b| if b.less_than(a) { b } else { a })?;
        total = total.add(cheapest.mul(*amount)?)?;
    }
    for (remainder, amount) in &edge.remainders {
        if let Some(value) = values[*remainder] {
            total = total.sub_saturating(value.mul(*amount)?)?;
        }
    }
    if edge.source == Source::Machine && !edge.remainders.is_empty() && total == Frac::ZERO {
        return None;
    }
    total.div(edge.count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversions::parse_file;

    fn recipe(output: &str, count: u64, slots: &[&[&str]]) -> Recipe {
        Recipe {
            output: output.into(),
            count,
            slots: slots
                .iter()
                .map(|slot| slot.iter().map(|s| s.to_string()).collect())
                .collect(),
        }
    }

    fn run(
        files: &[&str],
        recipes: &[Recipe],
        tags: &[(&str, &[&str])],
        remainders: &[(&str, &str)],
    ) -> BTreeMap<String, u64> {
        let files: Vec<_> = files.iter().map(|f| parse_file(f).unwrap()).collect();
        let tags = tags
            .iter()
            .map(|(t, m)| (t.to_string(), m.iter().map(|s| s.to_string()).collect()))
            .collect();
        let remainders = remainders
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        compute(&Inputs {
            files: &files,
            recipes,
            tags: &tags,
            remainders: &remainders,
            custom: &BTreeMap::new(),
            machines: &[],
            worthless: &HashSet::new(),
            items: &BTreeSet::new(),
            ceiling_tags: &HashMap::new(),
        })
    }

    #[test]
    fn the_players_own_values_win() {
        let file = parse_file(
            r##"{"values":{"before":{"a":4,"b":6,"c":9},"after":{"d":7},
                "conversion":[{"output":"e","ingredients":{"a":2}}]}}"##,
        )
        .unwrap();
        let tags = [(
            "minecraft:t".into(),
            vec!["minecraft:b".into(), "minecraft:c".into()],
        )];
        let custom = |all: &[(&str, u64)]| {
            let custom = all.iter().map(|(id, v)| (id.to_string(), *v)).collect();
            compute(&Inputs {
                files: std::slice::from_ref(&file),
                recipes: &[recipe("minecraft:f", 1, &[&["minecraft:a"]])],
                tags: &tags.clone().into(),
                remainders: &HashMap::new(),
                custom: &custom,
                machines: &[],
                worthless: &HashSet::new(),
                items: &BTreeSet::new(),
                ceiling_tags: &HashMap::new(),
            })
        };
        let values = custom(&[
            ("minecraft:a", 10),
            ("#minecraft:t", 3),
            ("minecraft:c", 5),
            ("minecraft:d", 1),
            ("minecraft:e", 2),
        ]);
        let of = |id: &str| values.get(&format!("minecraft:{id}")).copied();
        assert_eq!(
            ["a", "b", "c", "d", "e", "f"].map(of),
            [10, 3, 5, 1, 2, 10].map(Some)
        );
        // Taken away: what is made of it alone goes too.
        let values = custom(&[("minecraft:a", 0), ("minecraft:d", 0)]);
        for id in ["a", "d", "e", "f"] {
            assert_eq!(values.get(&format!("minecraft:{id}")), None, "{id}");
        }
    }

    #[test]
    fn crafted_value_is_ingredients_over_count() {
        // ProjectE's documented values: log 32, planks 32/4 = 8, sticks 2 planks / 4 = 4.
        let values = run(
            &[r#"{"values":{"before":{"minecraft:oak_log":32}}}"#],
            &[
                recipe("minecraft:oak_planks", 4, &[&["minecraft:oak_log"]]),
                recipe(
                    "minecraft:stick",
                    4,
                    &[&["minecraft:oak_planks"], &["minecraft:oak_planks"]],
                ),
            ],
            &[],
            &[],
        );
        assert_eq!(values["minecraft:oak_planks"], 8);
        assert_eq!(values["minecraft:stick"], 4);
    }

    #[test]
    fn fractions_stay_exact_until_the_end() {
        // An ingot of 256 makes 9 nuggets (28.44 each); 9 nuggets make the ingot back at 256,
        // not 9 * 28 = 252, because values are only rounded down at the end.
        let values = run(
            &[r#"{"values":{"before":{"minecraft:iron_ingot":256}}}"#],
            &[
                recipe("minecraft:iron_nugget", 9, &[&["minecraft:iron_ingot"]]),
                recipe(
                    "minecraft:test_from_nuggets",
                    1,
                    &[&["minecraft:iron_nugget"] as &[&str]; 9],
                ),
            ],
            &[],
            &[],
        );
        assert_eq!(values["minecraft:iron_nugget"], 28);
        assert_eq!(values["minecraft:test_from_nuggets"], 256);
    }

    #[test]
    fn cheapest_recipe_and_cheapest_choice_win() {
        let values = run(
            &[r#"{"values":{"before":{"minecraft:a":10,"minecraft:b":2,"minecraft:c":50}}}"#],
            &[
                recipe("minecraft:out", 1, &[&["minecraft:c"]]),
                recipe("minecraft:out", 1, &[&["minecraft:a", "minecraft:b"]]),
            ],
            &[],
            &[],
        );
        assert_eq!(values["minecraft:out"], 2);
    }

    #[test]
    fn items_without_a_known_source_get_no_value() {
        let values = run(
            &[r#"{"values":{"before":{"minecraft:a":10}}}"#],
            &[
                recipe(
                    "minecraft:out",
                    1,
                    &[&["minecraft:a"], &["minecraft:unknown"]],
                ),
                // Below one EMC rounds down to nothing.
                recipe("minecraft:dust", 64, &[&["minecraft:a"]]),
            ],
            &[],
            &[],
        );
        assert!(!values.contains_key("minecraft:out"));
        assert!(!values.contains_key("minecraft:dust"));
        assert!(!values.contains_key("minecraft:unknown"));
    }

    #[test]
    fn fixed_values_are_never_overwritten_by_recipes() {
        // ProjectE pegs diamonds at 8192 even though a recipe would make them cheaper.
        let values = run(
            &[r#"{"values":{"before":{"minecraft:diamond":8192,"minecraft:dirt":1}}}"#],
            &[recipe("minecraft:diamond", 1, &[&["minecraft:dirt"]])],
            &[],
            &[],
        );
        assert_eq!(values["minecraft:diamond"], 8192);
    }

    #[test]
    fn tag_values_reach_members_and_pegged_values_build_further() {
        // metals.json: iron 256 by tag, gold = 8 iron for every member of c:ingots/gold,
        // and a block of 9 gold ingots is then worth 9 * 2048.
        let values = run(
            &[r#"{"values":{
                "before":[{"type":"transmuta:item","tag":"c:ingots/iron","emc_value":256}],
                "conversion":[{"ingredients":[{"type":"transmuta:item","amount":8,"tag":"c:ingots/iron"}],
                    "output":{"type":"transmuta:item","tag":"c:ingots/gold"},"propagateTags":true}]}}"#],
            &[recipe(
                "minecraft:gold_block",
                1,
                &[&["minecraft:gold_ingot"] as &[&str]; 9],
            )],
            &[
                ("c:ingots/iron", &["minecraft:iron_ingot"]),
                ("c:ingots/gold", &["minecraft:gold_ingot"]),
            ],
            &[],
        );
        assert_eq!(values["minecraft:iron_ingot"], 256);
        assert_eq!(values["minecraft:gold_ingot"], 2048);
        assert_eq!(values["minecraft:gold_block"], 18432);
    }

    #[test]
    fn a_choice_of_containers_gives_them_back_too() {
        let iron: &[&str] = &["minecraft:iron_ingot"];
        let lava: &[&str] = &["minecraft:lava_bucket", "transmuta:volcanite_amulet"];
        let values = run(
            &[
                r#"{"values":{"before":{"minecraft:iron_ingot":256,"minecraft:bucket":768,
                "minecraft:lava_bucket":832,"transmuta:volcanite_amulet":417792}}}"#,
            ],
            &[recipe(
                "transmuta:iron_band",
                1,
                &[iron, iron, iron, iron, lava, iron, iron, iron, iron],
            )],
            &[],
            &[
                ("minecraft:lava_bucket", "minecraft:bucket"),
                ("transmuta:volcanite_amulet", "transmuta:volcanite_amulet"),
            ],
        );
        assert_eq!(values.get("transmuta:iron_band"), Some(&2112));
    }

    #[test]
    fn returned_containers_are_subtracted() {
        // A cake's three milk buckets come back as empty buckets.
        let values = run(
            &[
                r#"{"values":{"before":{"minecraft:milk_bucket":784,"minecraft:bucket":768,
                "minecraft:sugar":32,"minecraft:egg":32,"minecraft:wheat":24}}}"#,
            ],
            &[recipe(
                "minecraft:cake",
                1,
                &[
                    &["minecraft:milk_bucket"],
                    &["minecraft:milk_bucket"],
                    &["minecraft:milk_bucket"],
                    &["minecraft:sugar"],
                    &["minecraft:egg"],
                    &["minecraft:sugar"],
                    &["minecraft:wheat"],
                    &["minecraft:wheat"],
                    &["minecraft:wheat"],
                ],
            )],
            &[],
            &[("minecraft:milk_bucket", "minecraft:bucket")],
        );
        // 3 * (784 - 768) + 2 * 32 + 32 + 3 * 24 = 216
        assert_eq!(values["minecraft:cake"], 216);
    }

    #[test]
    fn copper_keeps_its_worth_as_it_ages_and_gains_that_of_its_wax() {
        let ages = ["", "exposed_", "weathered_", "oxidized_"];
        let things = ["cut_copper", "copper_chest", "lightning_rod"];
        let mut items: BTreeSet<String> = ages
            .iter()
            .flat_map(|age| things.map(|thing| format!("{age}{thing}")))
            .chain(["copper_block".into()])
            .chain(ages[1..].iter().map(|age| format!("{age}copper")))
            .flat_map(|id| [format!("minecraft:{id}"), format!("minecraft:waxed_{id}")])
            .collect();
        // One whose younger self no game has, and one that is no copper.
        items.extend(["x:oxidized_copper_hat", "x:weathered_stone"].map(String::from));
        let values = run(
            &[
                r#"{"values":{"before":{"copper_block":1152,"cut_copper":288,
                "copper_chest":1088,"lightning_rod":384,"honeycomb":16}}}"#,
            ],
            &copper(&items),
            &[],
            &[],
        );
        for age in ages {
            for (thing, worth) in things.into_iter().zip([288, 1088, 384]) {
                let of = |id: String| values.get(&id).copied();
                assert_eq!(of(format!("minecraft:{age}{thing}")), Some(worth));
                let waxed = of(format!("minecraft:waxed_{age}{thing}"));
                assert_eq!(waxed, Some(worth + 16), "{age}{thing}");
            }
        }
        assert_eq!(values["minecraft:oxidized_copper"], 1152);
        assert_eq!(values["minecraft:waxed_copper_block"], 1168);
        assert!(!values.keys().any(|id| id.starts_with("x:")));
    }

    #[test]
    fn what_the_defaults_say_no_more_is_said_again() {
        let defaults = include_str!("../data/transmuta/custom_conversions/defaults.json");
        let changes = include_str!("../data/transmuta/custom_conversions/horizon_changes.json");
        assert_eq!(parse_file(changes).unwrap().skipped, 0);
        // The game's tag of the tall flowers is there, and empty.
        let tags: [(&str, &[&str]); 1] = [("minecraft:tall_flowers", &[])];
        let of = |files: &[&str], id: &str| {
            let values = run(files, &[], &tags, &[]);
            values.get(&format!("minecraft:{id}")).copied()
        };
        let flowers = ["lilac", "peony", "rose_bush", "sunflower"];
        for id in flowers.into_iter().chain(["pitcher_plant", "pitcher_pod"]) {
            assert_eq!(of(&[defaults], id), None, "{id}");
            assert_eq!(of(&[defaults, changes], id), Some(32), "{id}");
        }
        assert_eq!(of(&[defaults], "mud"), None);
        assert_eq!(of(&[defaults, changes], "mud"), Some(1));
    }

    #[test]
    fn the_newer_items_have_a_value() {
        let newer = include_str!("../data/transmuta/custom_conversions/horizon_newer_items.json");
        assert_eq!(parse_file(newer).unwrap().skipped, 0);
        let copper = r##"{"values":{"before":{"#c:ingots/copper":128}}}"##;
        let values = run(
            &[copper, newer],
            &[
                recipe("minecraft:sulfur", 1, &[&["minecraft:sulfur_spike"][..]; 4]),
                recipe(
                    "minecraft:resin_block",
                    1,
                    &[&["minecraft:resin_clump"][..]; 9],
                ),
            ],
            &[("c:ingots/copper", &["minecraft:copper_ingot"])],
            &[],
        );
        assert_eq!(values["minecraft:cinnabar"], 16);
        assert_eq!(values["minecraft:sulfur"], 16);
        assert_eq!(values["minecraft:resin_block"], 144);
        assert_eq!(values["minecraft:copper_horse_armor"], 1024);
    }

    #[test]
    fn items_of_other_mods_get_a_value_from_recipes_tags_and_files() {
        let metals = include_str!("../data/transmuta/custom_conversions/metals.json");
        let theirs = r#"{"values":{"before":{"other:crystal":500}}}"#;
        let values = run(
            &[metals, theirs],
            &[
                recipe("other:tin_gear", 1, &[&["other:tin_ingot"][..]; 4]),
                recipe("other:lamp", 1, &[&["other:crystal"], &["other:unknown"]]),
            ],
            &[
                ("c:ingots/iron", &["minecraft:iron_ingot"]),
                ("c:ingots/tin", &["other:tin_ingot"]),
            ],
            &[],
        );
        assert_eq!(values["other:tin_ingot"], 256);
        assert_eq!(values["other:tin_gear"], 1024);
        assert_eq!(values["other:crystal"], 500);
        assert_eq!(values.get("other:lamp"), None);
    }

    /// What goes in a machine, and what comes out: how many, how often.
    type Made<'a> = (&'a [(&'a str, u64)], &'a [(&'a str, u64, u64)]);

    /// The values with other mods' machines; every item named is in the game.
    fn run_machines(
        file: &str,
        recipes: &[Recipe],
        machines: &[Made<'_>],
        tags: &[(&str, &[&str])],
    ) -> BTreeMap<String, u64> {
        let file = parse_file(file).unwrap();
        let tags: HashMap<String, Vec<String>> = tags
            .iter()
            .map(|(t, m)| (t.to_string(), m.iter().map(|s| s.to_string()).collect()))
            .collect();
        let machines: Vec<_> = machines
            .iter()
            .map(|(slots, outputs)| MachineRecipe {
                slots: slots
                    .iter()
                    .map(|(id, n)| (vec![id.to_string()], *n))
                    .collect(),
                outputs: outputs
                    .iter()
                    .map(|(id, n, c)| (id.to_string(), *n, *c))
                    .collect(),
            })
            .collect();
        let items = file.other_mods.iter().map(|(id, _)| id.clone()).collect();
        compute(&Inputs {
            files: std::slice::from_ref(&file),
            recipes,
            tags: &tags,
            remainders: &HashMap::new(),
            custom: &BTreeMap::new(),
            machines: &machines,
            worthless: &HashSet::from(["other:ore".to_string()]),
            items: &items,
            ceiling_tags: &tags,
        })
    }

    #[test]
    fn machines_give_values_but_never_to_the_games_items() {
        let values = run_machines(
            r#"{"values":{"before":{"minecraft:iron_ingot":256}}}"#,
            &[],
            &[
                (&[("minecraft:iron_ingot", 2)], &[("other:plate", 1, 1000)]),
                // Half the time a second one: 256 / 1.5.
                (
                    &[("minecraft:iron_ingot", 1)],
                    &[("other:dust", 1, 1000), ("other:dust", 1, 500)],
                ),
                (
                    &[("minecraft:iron_ingot", 1)],
                    &[("minecraft:string", 1, 1000)],
                ),
                (&[("minecraft:iron_ingot", 1)], &[("other:ore", 1, 1000)]),
                (&[("other:unknown", 1)], &[("other:thing", 1, 1000)]),
            ],
            &[],
        );
        assert_eq!(values["other:plate"], 512);
        assert_eq!(values["other:dust"], 170);
        for none in ["minecraft:string", "other:ore", "other:thing"] {
            assert_eq!(values.get(none), None, "{none}");
        }
    }

    #[test]
    fn nothing_of_another_mod_gives_more_than_it_costs() {
        let file = r##"{"values":{"before":{"minecraft:carrot":32,"minecraft:gold":2048,"#c:flowers":16,
            "minecraft:dandelion":16},
            "other_mods":{"#c:flowers":16,"other:wild_carrot":16,"other:charm":16,"other:meat":64,
            "minecraft:bone":5}}}"##;
        let values = run_machines(
            file,
            &[
                // Made for less than its tag says: it is worth what it costs.
                recipe("other:daisy", 4, &[&["minecraft:carrot"]]),
                // Two things that make one of the game's worth far more: the unsure one goes.
                recipe(
                    "minecraft:gold",
                    1,
                    &[&["other:charm"], &["minecraft:carrot"]],
                ),
            ],
            &[(
                &[("other:wild_carrot", 1)],
                &[("minecraft:carrot", 3, 1000)],
            )],
            &[(
                "c:flowers",
                &["minecraft:dandelion", "other:daisy", "other:rose"],
            )],
        );
        assert_eq!(values["other:rose"], 16);
        assert_eq!(values["other:daisy"], 8);
        // Raised to the three carrots it gives.
        assert_eq!(values["other:wild_carrot"], 96);
        assert_eq!(values["other:meat"], 64);
        assert_eq!(values.get("other:charm"), None);
        assert_eq!(values.get("minecraft:bone"), None);
    }

    #[test]
    fn a_plant_cut_in_two_does_not_bring_its_tag_to_nothing() {
        let values = run_machines(
            r##"{"values":{"before":{"minecraft:brown_mushroom":32}},"groups":{"g":{"conversions":[
                {"output":"minecraft:stew","ingredients":["#c:mushrooms"]}]}}}"##,
            &[recipe("other:mushroom", 2, &[&["other:tall_mushroom"]])],
            &[],
            &[(
                "c:mushrooms",
                &[
                    "minecraft:brown_mushroom",
                    "other:mushroom",
                    "other:tall_mushroom",
                ],
            )],
        );
        assert_eq!(values["minecraft:stew"], 32);
        assert_eq!(values["other:tall_mushroom"], 32);
        assert_eq!(values["other:mushroom"], 16);
    }

    #[test]
    fn the_list_for_other_mods_is_read_whole() {
        let list = include_str!("../data/transmuta/custom_conversions/other_mods.json");
        let list = parse_file(list).unwrap();
        assert_eq!(list.skipped, 0);
        assert!(list.other_mods.len() > 500);
        assert!(list.before.is_empty() && list.after.is_empty());
    }

    #[test]
    fn after_values_override_and_loops_end() {
        let values = run(
            &[r#"{"values":{"before":{"minecraft:a":100},"after":{"minecraft:b":7}}}"#],
            &[
                // A loop that halves a's value each turn would never settle: passes are capped.
                recipe("minecraft:b", 2, &[&["minecraft:a"]]),
                recipe("minecraft:c", 2, &[&["minecraft:b"]]),
                recipe("minecraft:b", 2, &[&["minecraft:c"]]),
            ],
            &[],
            &[],
        );
        assert_eq!(values["minecraft:a"], 100);
        assert_eq!(values["minecraft:b"], 7);
    }
}
