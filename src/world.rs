//! World transmutation: what the Philosopher's Stone turns a block into.
//!
//! The rules come from `data/<namespace>/world_transmutations/*.json`, ProjectE's own data
//! format: a list of `{origin, result, alt_result}`, where each side is a block id
//! (`"minecraft:stone"`) or a state (`{"Name": "minecraft:water", "Properties": {"level": "0"}}`).
//! `alt_result` is used while the player sneaks; without it the result is the same.
//!
//! This module only works on block state strings as `/setblock` writes them
//! (`minecraft:oak_log[axis=y]`), so it is tested without the game.

use mod_api::serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

/// A block, with the properties it must have (origin) or will get (result).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockSpec {
    pub name: String,
    pub properties: BTreeMap<String, String>,
}

/// One rule of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transmutation {
    pub origin: BlockSpec,
    pub result: BlockSpec,
    pub alt_result: BlockSpec,
}

fn spec(value: &Value) -> Result<BlockSpec, String> {
    match value {
        Value::String(name) => Ok(BlockSpec {
            name: name.clone(),
            properties: BTreeMap::new(),
        }),
        Value::Object(object) => {
            let name = object
                .get("Name")
                .and_then(Value::as_str)
                .ok_or("a block state without a Name")?;
            let mut properties = BTreeMap::new();
            if let Some(props) = object.get("Properties").and_then(Value::as_object) {
                for (key, value) in props {
                    let value = match value {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    properties.insert(key.clone(), value);
                }
            }
            Ok(BlockSpec {
                name: name.to_string(),
                properties,
            })
        }
        _ => Err("a block that is neither an id nor a state".into()),
    }
}

/// Reads one `world_transmutations` file. A broken rule is left out and counted.
pub fn parse_file(text: &str) -> Result<(Vec<Transmutation>, usize), String> {
    let root: Value =
        mod_api::serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
    let list = root
        .get("transmutations")
        .and_then(Value::as_array)
        .ok_or("no \"transmutations\" list")?;
    let mut rules = Vec::new();
    let mut skipped = 0;
    for entry in list {
        let read = || -> Result<Transmutation, String> {
            let origin = spec(entry.get("origin").ok_or("no origin")?)?;
            let result = spec(entry.get("result").ok_or("no result")?)?;
            let alt_result = match entry.get("alt_result") {
                Some(alt) => spec(alt)?,
                None => result.clone(),
            };
            Ok(Transmutation {
                origin,
                result,
                alt_result,
            })
        };
        match read() {
            Ok(rule) => rules.push(rule),
            Err(_) => skipped += 1,
        }
    }
    Ok((rules, skipped))
}

/// Splits `minecraft:oak_log[axis=y,foo=bar]` into its name and properties.
pub fn split_state(state: &str) -> BlockSpec {
    let (name, rest) = match state.split_once('[') {
        Some((name, rest)) => (name, rest.trim_end_matches(']')),
        None => (state, ""),
    };
    let properties = rest
        .split(',')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    BlockSpec {
        name: name.to_string(),
        properties,
    }
}

/// Writes a block and properties back as a state string.
pub fn join_state(name: &str, properties: &BTreeMap<String, String>) -> String {
    if properties.is_empty() {
        return name.to_string();
    }
    let inner: Vec<String> = properties.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("{name}[{}]", inner.join(","))
}

/// The rule for the block in state `state`: one naming the same block whose properties the
/// state has. A rule that names properties wins over one that names only the block.
pub fn find<'a>(rules: &'a [Transmutation], state: &str) -> Option<&'a Transmutation> {
    let current = split_state(state);
    rules
        .iter()
        .filter(|rule| {
            rule.origin.name == current.name
                && rule
                    .origin
                    .properties
                    .iter()
                    .all(|(k, v)| current.properties.get(k) == Some(v))
        })
        .max_by_key(|rule| rule.origin.properties.len())
}

/// The state strings to try for the new block, best first: the result's own properties, plus
/// as many of the old block's as the new one takes (a log keeps its axis, stairs their facing).
/// `valid` says whether the game knows a state string.
pub fn result_state(
    result: &BlockSpec,
    old_state: &str,
    valid: impl Fn(&str) -> bool,
) -> Option<String> {
    let old = split_state(old_state);
    let mut properties = result.properties.clone();
    let base = join_state(&result.name, &properties);
    if !valid(&base) {
        return None;
    }
    for (key, value) in &old.properties {
        if properties.contains_key(key) {
            continue;
        }
        let mut tried = properties.clone();
        tried.insert(key.clone(), value.clone());
        if valid(&join_state(&result.name, &tried)) {
            properties = tried;
        }
    }
    Some(join_state(&result.name, &properties))
}

/// The highest charge of the stone: the area reaches this many blocks from the one clicked.
pub const MAX_CHARGE: u8 = 4;

/// The shape of the area the stone transmutes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Cube,
    Panel,
    Line,
}

impl Mode {
    /// The next mode, after the last one the first.
    pub fn next(self) -> Mode {
        match self {
            Mode::Cube => Mode::Panel,
            Mode::Panel => Mode::Line,
            Mode::Line => Mode::Cube,
        }
    }

    /// The mode as a number, to send it: 0, 1, 2.
    pub fn index(self) -> u8 {
        match self {
            Mode::Cube => 0,
            Mode::Panel => 1,
            Mode::Line => 2,
        }
    }

    /// The mode a number names; Cube for anything else.
    pub fn from_index(index: u8) -> Mode {
        match index {
            1 => Mode::Panel,
            2 => Mode::Line,
            _ => Mode::Cube,
        }
    }

    /// ProjectE's lang key for the mode's name.
    pub fn lang_key(self) -> &'static str {
        match self {
            Mode::Cube => "mode.transmuta.philosopher.1",
            Mode::Panel => "mode.transmuta.philosopher.2",
            Mode::Line => "mode.transmuta.philosopher.3",
        }
    }
}

/// The next charge: one more, and after the highest back to none.
pub fn next_charge(charge: u8) -> u8 {
    if charge >= MAX_CHARGE { 0 } else { charge + 1 }
}

/// The blocks the stone works on, the clicked one first. `face` is the side clicked, as a unit
/// vector pointing out of the block. With no charge, only the clicked block.
/// - Cube: every block within `charge` of the clicked one.
/// - Panel: the square of side `2 * charge + 1` lying on the clicked face.
/// - Line: `2 * charge + 1` blocks going into the clicked face.
pub fn area(pos: [i32; 3], face: [i32; 3], mode: Mode, charge: u8) -> Vec<[i32; 3]> {
    let r = i32::from(charge);
    let mut out = vec![pos];
    let mut push = |p: [i32; 3]| {
        if p != pos {
            out.push(p);
        }
    };
    match mode {
        Mode::Cube => {
            for dx in -r..=r {
                for dy in -r..=r {
                    for dz in -r..=r {
                        push([pos[0] + dx, pos[1] + dy, pos[2] + dz]);
                    }
                }
            }
        }
        Mode::Panel => {
            for a in -r..=r {
                for b in -r..=r {
                    let d = match face {
                        [_, 0, 0] => [0, a, b],
                        [0, _, 0] => [a, 0, b],
                        _ => [a, b, 0],
                    };
                    push([pos[0] + d[0], pos[1] + d[1], pos[2] + d[2]]);
                }
            }
        }
        Mode::Line => {
            for i in 1..=2 * r {
                push([
                    pos[0] - face[0] * i,
                    pos[1] - face[1] * i,
                    pos[2] - face[2] * i,
                ]);
            }
        }
    }
    out
}

/// What one use of the stone does: each block that changes and the state it becomes, the clicked
/// block first. `block_at` reads a block's state, `name_of` writes it as a string and `known`
/// reads one back when the game has it. A large area has few different states: the last two are
/// asked once for each. Empty when the clicked block has no rule. Only blocks of the clicked kind
/// change.
#[allow(clippy::too_many_arguments)]
pub fn plan<S: Clone + Eq + Hash>(
    rules: &[Transmutation],
    pos: [i32; 3],
    face: [i32; 3],
    mode: Mode,
    charge: u8,
    sneaking: bool,
    block_at: impl Fn([i32; 3]) -> Option<S>,
    name_of: impl Fn(S) -> Option<String>,
    known: impl Fn(&str) -> Option<S>,
) -> Vec<([i32; 3], S)> {
    let Some(clicked) = block_at(pos).and_then(&name_of) else {
        return Vec::new();
    };
    let Some(rule) = find(rules, &clicked) else {
        return Vec::new();
    };
    let block = split_state(&clicked).name;
    let target = if sneaking {
        &rule.alt_result
    } else {
        &rule.result
    };
    let becomes = |state: S| {
        let here = name_of(state)?;
        if split_state(&here).name != block
            || find(rules, &here).map(|r| &r.origin) != Some(&rule.origin)
        {
            return None;
        }
        known(&result_state(target, &here, |name| known(name).is_some())?)
    };
    let mut met: HashMap<S, Option<S>> = HashMap::new();
    let mut out = Vec::new();
    for at in area(pos, face, mode, charge) {
        let Some(here) = block_at(at) else {
            continue;
        };
        let new = met
            .entry(here.clone())
            .or_insert_with(|| becomes(here))
            .clone();
        out.extend(new.map(|new| (at, new)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"{
        "comment": "test",
        "transmutations": [
            {"origin": "minecraft:stone", "result": "minecraft:cobblestone", "alt_result": "minecraft:grass_block"},
            {"origin": "minecraft:oak_log", "result": "minecraft:spruce_log"},
            {"origin": {"Name": "minecraft:water", "Properties": {"level": "0"}}, "result": "minecraft:ice"},
            {"origin": "minecraft:ice", "result": {"Name": "minecraft:water", "Properties": {"level": "0"}}},
            {"origin": 5, "result": "minecraft:dirt"}
        ]
    }"#;

    #[test]
    fn the_file_is_read_and_a_broken_rule_is_left_out() {
        let (rules, skipped) = parse_file(FILE).unwrap();
        assert_eq!(rules.len(), 4);
        assert_eq!(skipped, 1);
        assert_eq!(rules[1].alt_result.name, "minecraft:spruce_log");
    }

    #[test]
    fn sneaking_picks_the_other_result() {
        let (rules, _) = parse_file(FILE).unwrap();
        let rule = find(&rules, "minecraft:stone").unwrap();
        assert_eq!(rule.result.name, "minecraft:cobblestone");
        assert_eq!(rule.alt_result.name, "minecraft:grass_block");
    }

    #[test]
    fn a_rule_with_properties_only_matches_that_state() {
        let (rules, _) = parse_file(FILE).unwrap();
        assert!(find(&rules, "minecraft:water[level=0]").is_some());
        assert!(find(&rules, "minecraft:water[level=3]").is_none());
        assert!(find(&rules, "minecraft:dirt").is_none());
    }

    #[test]
    fn a_log_keeps_its_axis() {
        let (rules, _) = parse_file(FILE).unwrap();
        let rule = find(&rules, "minecraft:oak_log[axis=x]").unwrap();
        let known = |s: &str| ["minecraft:spruce_log", "minecraft:spruce_log[axis=x]"].contains(&s);
        assert_eq!(
            result_state(&rule.result, "minecraft:oak_log[axis=x]", known).as_deref(),
            Some("minecraft:spruce_log[axis=x]")
        );
    }

    #[test]
    fn a_property_the_new_block_does_not_have_is_dropped() {
        let result = split_state("minecraft:cobblestone");
        let known = |s: &str| s == "minecraft:cobblestone";
        assert_eq!(
            result_state(&result, "minecraft:oak_log[axis=x]", known).as_deref(),
            Some("minecraft:cobblestone")
        );
        assert_eq!(result_state(&result, "x", |_| false), None);
    }

    #[test]
    fn with_no_charge_only_the_clicked_block_changes() {
        for mode in [Mode::Cube, Mode::Panel, Mode::Line] {
            assert_eq!(area([1, 2, 3], [0, 1, 0], mode, 0), vec![[1, 2, 3]]);
        }
    }

    #[test]
    fn the_areas_have_the_right_size_and_shape() {
        let cube = area([0, 64, 0], [0, 1, 0], Mode::Cube, 1);
        assert_eq!(cube.len(), 27);
        let panel = area([0, 64, 0], [0, 1, 0], Mode::Panel, 2);
        assert_eq!(panel.len(), 25);
        assert!(panel.iter().all(|p| p[1] == 64));
        let wall = area([0, 64, 0], [1, 0, 0], Mode::Panel, 1);
        assert!(wall.iter().all(|p| p[0] == 0));
        let line = area([0, 64, 0], [0, 1, 0], Mode::Line, 2);
        assert_eq!(
            line,
            vec![[0, 64, 0], [0, 63, 0], [0, 62, 0], [0, 61, 0], [0, 60, 0]]
        );
    }

    #[test]
    fn charge_and_mode_go_round() {
        assert_eq!(next_charge(0), 1);
        assert_eq!(next_charge(MAX_CHARGE), 0);
        assert_eq!(Mode::Line.next(), Mode::Cube);
    }

    #[test]
    fn the_plan_changes_only_the_clicked_kind() {
        let (rules, _) = parse_file(FILE).unwrap();
        let world = |p: [i32; 3]| {
            Some(
                if p == [1, 0, 0] {
                    "minecraft:dirt"
                } else {
                    "minecraft:stone"
                }
                .to_string(),
            )
        };
        let plan = plan(
            &rules,
            [0, 0, 0],
            [0, 1, 0],
            Mode::Panel,
            1,
            false,
            world,
            Some,
            |state| Some(state.to_string()),
        );
        assert_eq!(plan.len(), 8);
        assert_eq!(plan[0], ([0, 0, 0], "minecraft:cobblestone".to_string()));
        assert!(plan.iter().all(|(p, _)| *p != [1, 0, 0]));
        let sneak = super::plan(
            &rules,
            [0, 0, 0],
            [0, 1, 0],
            Mode::Cube,
            0,
            true,
            world,
            Some,
            |state| Some(state.to_string()),
        );
        assert_eq!(
            sneak,
            vec![([0, 0, 0], "minecraft:grass_block".to_string())]
        );
        let none = super::plan(
            &rules,
            [1, 0, 0],
            [0, 1, 0],
            Mode::Cube,
            0,
            false,
            world,
            Some,
            |state| Some(state.to_string()),
        );
        assert!(none.is_empty());
    }

    #[test]
    fn each_state_of_a_large_area_is_asked_about_once() {
        let (rules, _) = parse_file(FILE).unwrap();
        // Logs of two axes, and one stone.
        let states =
            ["oak_log[axis=x]", "oak_log[axis=y]", "stone"].map(|s| format!("minecraft:{s}"));
        let named = std::cell::RefCell::new(Vec::new());
        let known = |name: &str| {
            let names = [&states[..], &["minecraft:spruce_log".into()]].concat();
            let new = |axis| format!("minecraft:spruce_log[axis={axis}]");
            let names = [names, vec![new("x"), new("y")]].concat();
            names.iter().position(|n| n == name)
        };
        let plan = plan(
            &rules,
            [0, 0, 0],
            [0, 1, 0],
            Mode::Cube,
            MAX_CHARGE,
            false,
            |at| {
                Some(if at == [1, 1, 1] {
                    2
                } else {
                    at[0].rem_euclid(2) as usize
                })
            },
            |state: usize| {
                named.borrow_mut().push(state);
                states.get(state).cloned()
            },
            known,
        );
        assert_eq!(plan.len(), 728);
        // Each log keeps its axis.
        assert!(
            plan.iter()
                .all(|(at, new)| *new == 4 + at[0].rem_euclid(2) as usize)
        );
        // The clicked one, then each of the three.
        assert_eq!(named.borrow().len(), 4);
    }

    #[test]
    fn a_mode_survives_being_sent() {
        for mode in [Mode::Cube, Mode::Panel, Mode::Line] {
            assert_eq!(Mode::from_index(mode.index()), mode);
        }
        assert_eq!(Mode::from_index(9), Mode::Cube);
    }
}
