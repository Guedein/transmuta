//! Reads ProjectE's custom conversion files (`data/<namespace>/custom_conversions/*.json`).
//!
//! Both shapes seen in ProjectE's data are accepted: the generated one (objects with `type`,
//! `id`/`tag`/`description`, `amount` and `emc_value`) and the hand-written one shown in
//! ProjectE's `example_custom_conversion.json` (strings such as `"#c:stones"`, `"FAKE|seeds"`,
//! maps of ingredient to amount). No game types here: the mapper and the tests use it as is.

use mod_api::serde_json::Value;

/// One thing a value can be attached to. Items are plain ids; the others carry a prefix so they
/// can never collide with an item id.
pub type Node = String;

/// The prefix of a tag node (`#c:ingots/iron`).
pub const TAG: &str = "#";
/// The prefix of a fake node (`fake|single_emc`), a value that only exists inside the mapper.
pub const FAKE: &str = "fake|";
/// The prefix of a fluid node (`fluid|#minecraft:water`).
pub const FLUID: &str = "fluid|";

/// A value set by a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fixed {
    /// This many EMC.
    Value(u64),
    /// `"free"`: known, but adds nothing to what it is used in.
    Free,
}

/// `count` of `output` made from `ingredients` (node, amount).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversion {
    pub output: Node,
    pub count: u64,
    pub ingredients: Vec<(Node, u64)>,
}

/// A value pegged to other values, from a file's `values.conversion` list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueConversion {
    pub conversion: Conversion,
    /// `propagateTags`: when the output is a tag, every member of it gets the value.
    pub propagate_tags: bool,
}

/// Everything one file says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConversionFile {
    /// `groups.*.conversions`: recipes of the file's own, used by the main calculation.
    pub conversions: Vec<Conversion>,
    /// `values.before`: values the main calculation starts from.
    pub before: Vec<(Node, Fixed)>,
    /// `values.after`: values set once the main calculation is done.
    pub after: Vec<(Node, Fixed)>,
    /// `values.conversion`: values pegged to other values.
    pub value_conversions: Vec<ValueConversion>,
    /// `values.other_mods`: the most that things of other mods are worth. A recipe may lower it,
    /// and it never touches an item of Minecraft or of this mod.
    pub other_mods: Vec<(Node, Fixed)>,
    /// Entries this port can't use yet (component-specific values such as one goat horn's
    /// instrument), counted so the log can say how many were left out.
    pub skipped: usize,
}

/// Reads one file. A file that is not a JSON object is refused with a reason; an entry that
/// can't be read is skipped and counted, so one typo doesn't lose the whole file.
pub fn parse_file(text: &str) -> Result<ConversionFile, String> {
    let root: Value =
        mod_api::serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
    let root = root.as_object().ok_or("the file is not a JSON object")?;
    let mut file = ConversionFile::default();

    if let Some(groups) = root.get("groups").and_then(Value::as_object) {
        for group in groups.values() {
            let Some(list) = group.get("conversions").and_then(Value::as_array) else {
                continue;
            };
            for entry in list {
                match parse_conversion(entry) {
                    Some(conversion) => file.conversions.push(conversion),
                    None => file.skipped += 1,
                }
            }
        }
    }

    if let Some(values) = root.get("values").and_then(Value::as_object) {
        if let Some(before) = values.get("before") {
            parse_values(before, &mut file.before, &mut file.skipped);
        }
        if let Some(after) = values.get("after") {
            parse_values(after, &mut file.after, &mut file.skipped);
        }
        if let Some(others) = values.get("other_mods") {
            parse_values(others, &mut file.other_mods, &mut file.skipped);
        }
        if let Some(list) = values.get("conversion").and_then(Value::as_array) {
            for entry in list {
                match parse_conversion(entry) {
                    Some(conversion) => file.value_conversions.push(ValueConversion {
                        conversion,
                        propagate_tags: entry
                            .get("propagateTags")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    }),
                    None => file.skipped += 1,
                }
            }
        }
    }
    Ok(file)
}

/// `values.before` or `values.after`: a list of entry objects, or a map of node to value.
fn parse_values(value: &Value, out: &mut Vec<(Node, Fixed)>, skipped: &mut usize) {
    match value {
        Value::Array(list) => {
            for entry in list {
                let parsed = node_of(entry).and_then(|node| {
                    let fixed = fixed_of(entry.get("emc_value")?)?;
                    Some((node, fixed))
                });
                match parsed {
                    Some(pair) => out.push(pair),
                    None => *skipped += 1,
                }
            }
        }
        Value::Object(map) => {
            for (key, value) in map {
                match (node_of_str(key), fixed_of(value)) {
                    (Some(node), Some(fixed)) => out.push((node, fixed)),
                    _ => *skipped += 1,
                }
            }
        }
        _ => *skipped += 1,
    }
}

/// A value: a positive whole number or `"free"` (any case).
fn fixed_of(value: &Value) -> Option<Fixed> {
    if let Some(text) = value.as_str() {
        return text.eq_ignore_ascii_case("free").then_some(Fixed::Free);
    }
    let number = value.as_u64()?;
    (number > 0).then_some(Fixed::Value(number))
}

/// One conversion: `output`/`out`, `count` (1 when left out) and `ingredients`/`ingr`.
fn parse_conversion(entry: &Value) -> Option<Conversion> {
    let output = node_of(entry.get("output").or_else(|| entry.get("out"))?)?;
    let count = match entry.get("count") {
        None => 1,
        Some(count) => count.as_u64().filter(|count| *count > 0)?,
    };
    let ingredients = entry.get("ingredients").or_else(|| entry.get("ingr"))?;
    let mut list = Vec::new();
    match ingredients {
        Value::Array(items) => {
            for item in items {
                let node = node_of(item)?;
                let amount = amount_of(item)?;
                add(&mut list, node, amount);
            }
        }
        Value::Object(map) => {
            for (key, amount) in map {
                let amount = amount.as_u64().filter(|amount| *amount > 0)?;
                add(&mut list, node_of_str(key)?, amount);
            }
        }
        _ => return None,
    }
    (!list.is_empty()).then_some(Conversion {
        output,
        count,
        ingredients: list,
    })
}

/// "Every occurrence counts once", as ProjectE's example says: a node listed twice adds up.
fn add(list: &mut Vec<(Node, u64)>, node: Node, amount: u64) {
    match list.iter_mut().find(|(existing, _)| *existing == node) {
        Some((_, total)) => *total = total.saturating_add(amount),
        None => list.push((node, amount)),
    }
}

/// An entry's `amount`: 1 when left out, or for a plain string entry.
fn amount_of(entry: &Value) -> Option<u64> {
    match entry.get("amount") {
        None => Some(1),
        Some(amount) => amount.as_u64().filter(|amount| *amount > 0),
    }
}

/// The node an entry names. An entry that only applies to some components of an item (`data`)
/// is not supported yet and gives `None`.
fn node_of(entry: &Value) -> Option<Node> {
    if let Some(text) = entry.as_str() {
        return node_of_str(text);
    }
    let object = entry.as_object()?;
    if object.contains_key("data") {
        return None;
    }
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("transmuta:item");
    let named = |prefix: &str| -> Option<Node> {
        if let Some(id) = object.get("id").and_then(Value::as_str) {
            return Some(format!("{prefix}{}", qualified(id)?));
        }
        let tag = object.get("tag").and_then(Value::as_str)?;
        Some(format!("{prefix}{TAG}{}", qualified(tag)?))
    };
    match kind {
        "transmuta:item" => named(""),
        "transmuta:fluid" => named(FLUID),
        "transmuta:fake" => {
            let description = object.get("description").and_then(Value::as_str)?;
            (!description.is_empty()).then(|| format!("{FAKE}{description}"))
        }
        _ => None,
    }
}

/// The hand-written form: `minecraft:stone`, `#c:stones`, `FAKE|name`, `FLUID|id`.
pub fn node_of_str(text: &str) -> Option<Node> {
    if let Some(rest) = text.strip_prefix("FAKE|") {
        return (!rest.is_empty()).then(|| format!("{FAKE}{rest}"));
    }
    if let Some(rest) = text.strip_prefix("FLUID|") {
        return node_of_str(rest).map(|node| format!("{FLUID}{node}"));
    }
    if let Some(tag) = text.strip_prefix('#') {
        return Some(format!("{TAG}{}", qualified(tag)?));
    }
    qualified(text)
}

/// `stone` is `minecraft:stone`, as the game reads ids. Ids are `[a-z0-9_.-]` with `/` in the
/// path; anything else is refused.
fn qualified(id: &str) -> Option<String> {
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    let ok = |s: &str, slash: bool| {
        !s.is_empty()
            && s.chars().all(|c| {
                c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || matches!(c, '_' | '.' | '-')
                    || (slash && c == '/')
            })
    };
    (ok(namespace, false) && ok(path, true)).then(|| format!("{namespace}:{path}"))
}

/// Whether a node is a plain item (not a tag, a fake or a fluid).
pub fn is_item(node: &str) -> bool {
    !node.starts_with(TAG) && !node.starts_with(FAKE) && !node.starts_with(FLUID)
}

/// Whether a node is an item of another mod.
pub fn is_other_mods(node: &str) -> bool {
    is_item(node) && !node.starts_with("minecraft:") && !node.starts_with("transmuta:")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_entries_read_items_tags_fakes_and_free() {
        let file = parse_file(
            r#"{"values":{"before":[
                {"type":"transmuta:item","id":"minecraft:cobblestone","emc_value":1},
                {"type":"transmuta:item","tag":"c:ingots/iron","emc_value":256},
                {"type":"transmuta:fake","description":"single_emc","emc_value":1},
                {"type":"transmuta:fluid","tag":"minecraft:water","emc_value":"free"}
            ]}}"#,
        )
        .unwrap();
        assert_eq!(
            file.before,
            vec![
                ("minecraft:cobblestone".into(), Fixed::Value(1)),
                ("#c:ingots/iron".into(), Fixed::Value(256)),
                ("fake|single_emc".into(), Fixed::Value(1)),
                ("fluid|#minecraft:water".into(), Fixed::Free),
            ]
        );
    }

    #[test]
    fn hand_written_conversions_count_repeated_ingredients() {
        // ProjectE's example: four iron ingots listed one by one make one pair of boots.
        let file = parse_file(
            r#"{"groups":{"g":{"conversions":[
                {"out":"minecraft:iron_boots","ingr":["minecraft:iron_ingot","minecraft:iron_ingot",
                    "minecraft:iron_ingot","minecraft:iron_ingot"]},
                {"output":"minecraft:furnace","count":1,"ingredients":{"minecraft:cobblestone":8}}
            ]}}}"#,
        )
        .unwrap();
        assert_eq!(
            file.conversions,
            vec![
                Conversion {
                    output: "minecraft:iron_boots".into(),
                    count: 1,
                    ingredients: vec![("minecraft:iron_ingot".into(), 4)],
                },
                Conversion {
                    output: "minecraft:furnace".into(),
                    count: 1,
                    ingredients: vec![("minecraft:cobblestone".into(), 8)],
                },
            ]
        );
    }

    #[test]
    fn component_specific_and_broken_entries_are_skipped_not_fatal() {
        let file = parse_file(
            r#"{"values":{"before":[
                {"type":"transmuta:item","data":{"minecraft:instrument":"x"},"emc_value":96,"id":"minecraft:goat_horn"},
                {"type":"transmuta:item","id":"minecraft:dirt","emc_value":0},
                {"type":"transmuta:item","id":"Bad Id","emc_value":5},
                {"type":"transmuta:item","id":"minecraft:sand","emc_value":1}
            ]}}"#,
        )
        .unwrap();
        assert_eq!(
            file.before,
            vec![("minecraft:sand".into(), Fixed::Value(1))]
        );
        assert_eq!(file.skipped, 3);
    }

    #[test]
    fn a_file_that_is_not_an_object_is_refused() {
        assert!(parse_file("[1, 2]").is_err());
        assert!(parse_file("{ nope").is_err());
    }
}
