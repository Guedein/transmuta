//! Works out every item's EMC value from the conversion files and the game's recipes.
//!
//! What it does, as ProjectE's documentation describes it (see PORT.md for the evidence of each
//! rule): values start from the files' `before` values; a crafted item is worth what its
//! ingredients are worth, divided by how many the recipe makes; when several recipes make an
//! item, the cheapest wins; values stay exact fractions until the end, then are rounded down,
//! and an item worth less than 1 EMC has no value. No game types here.

use crate::conversions::{Conversion, ConversionFile, Fixed, Node, TAG, is_item};
use crate::tools;
use std::collections::{BTreeMap, BTreeSet, HashMap};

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

/// How a conversion's inputs are named: one node per slot for the files' conversions, a choice of
/// items per slot for recipes.
struct Edge {
    output: Node,
    count: u64,
    /// (the nodes that can fill the slot, how many of it)
    slots: Vec<(Vec<Node>, u64)>,
    /// Items given back by the slots, worth subtracting.
    remainders: Vec<Node>,
    /// In a slot with a choice, what each item that leaves one gives back.
    given_back: Vec<(Node, Node)>,
}

/// The EMC value of every item that has one, by item id.
pub fn compute(inputs: &Inputs<'_>) -> BTreeMap<String, u64> {
    let mut values: HashMap<Node, Frac> = HashMap::new();
    let mut fixed: HashMap<Node, Frac> = HashMap::new();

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
            fixed.entry(member.clone()).or_insert(value);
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
            let edge = file_edge(&pegged.conversion);
            if custom.contains_key(&edge.output) {
                continue;
            }
            let Some(value) = candidate(&edge, &fixed) else {
                continue;
            };
            fixed.insert(edge.output.clone(), value);
            if pegged.propagate_tags && edge.output.starts_with(TAG) {
                for member in members(inputs, &edge.output) {
                    if !custom.contains_key(member) {
                        fixed.insert(member.clone(), value);
                    }
                }
            }
        }
    }
    values.extend(fixed.iter().map(|(node, value)| (node.clone(), *value)));

    // 3. The main calculation over the files' conversions, the recipes and the tags.
    let mut edges: Vec<Edge> = Vec::new();
    for file in inputs.files {
        edges.extend(file.conversions.iter().map(file_edge));
    }
    for recipe in inputs.recipes {
        if recipe.count == 0 || recipe.slots.is_empty() {
            continue;
        }
        let remainders = recipe
            .slots
            .iter()
            .filter(|slot| slot.len() == 1)
            .filter_map(|slot| inputs.remainders.get(&slot[0]).cloned())
            .collect();
        let given_back = recipe
            .slots
            .iter()
            .filter(|slot| slot.len() > 1)
            .flatten()
            .filter_map(|item| Some((item.clone(), inputs.remainders.get(item)?.clone())))
            .collect();
        edges.push(Edge {
            output: recipe.output.clone(),
            count: recipe.count,
            slots: recipe.slots.iter().map(|slot| (slot.clone(), 1)).collect(),
            remainders,
            given_back,
        });
    }
    // A tag and its members go both ways: the tag is worth its cheapest member, a member without
    // a value of its own is worth the tag.
    for (tag, list) in inputs.tags {
        let tag_node = format!("{TAG}{tag}");
        for member in list {
            edges.push(Edge {
                output: tag_node.clone(),
                count: 1,
                slots: vec![(vec![member.clone()], 1)],
                remainders: Vec::new(),
                given_back: Vec::new(),
            });
            edges.push(Edge {
                output: member.clone(),
                count: 1,
                slots: vec![(vec![tag_node.clone()], 1)],
                remainders: Vec::new(),
                given_back: Vec::new(),
            });
        }
    }

    for _ in 0..MAX_PASSES {
        let mut changed = false;
        for edge in &edges {
            if fixed.contains_key(&edge.output) || custom.contains_key(&edge.output) {
                continue;
            }
            let Some(value) = candidate(edge, &values) else {
                continue;
            };
            let better = values
                .get(&edge.output)
                .is_none_or(|old| value.less_than(*old));
            if better {
                values.insert(edge.output.clone(), value);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // 4. `after` values win over everything.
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

fn file_edge(conversion: &Conversion) -> Edge {
    Edge {
        output: conversion.output.clone(),
        count: conversion.count,
        slots: conversion
            .ingredients
            .iter()
            .map(|(node, amount)| (vec![node.clone()], *amount))
            .collect(),
        remainders: Vec::new(),
        given_back: Vec::new(),
    }
}

/// What `edge` makes its output worth from `values`, or None while a slot has no known value.
fn candidate(edge: &Edge, values: &HashMap<Node, Frac>) -> Option<Frac> {
    let mut total = Frac::ZERO;
    for (choices, amount) in &edge.slots {
        let cheapest = choices
            .iter()
            .filter_map(|node| {
                let value = *values.get(node)?;
                let back = edge.given_back.iter().find(|(item, _)| item == node);
                let Some(back) = back.and_then(|(_, back)| values.get(back)) else {
                    return Some(value);
                };
                // An item given back whole costs nothing, which ProjectE takes as no value.
                let left = value.sub_saturating(*back)?;
                Frac::ZERO.less_than(left).then_some(left)
            })
            .reduce(|a, b| if b.less_than(a) { b } else { a })?;
        total = total.add(cheapest.mul(*amount)?)?;
    }
    for remainder in &edge.remainders {
        if let Some(value) = values.get(remainder) {
            total = total.sub_saturating(*value)?;
        }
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
