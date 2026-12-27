//! Reads the recipes of other mods' machines without knowing the mods.
//!
//! Machines name their fields alike (`ingredient`, `item_input`, `result`, `main_output`…), so one
//! careful reader covers most of them. Anything it does not recognise refuses the whole recipe: an
//! item without a value is better than one with a wrong value. No game types here.

use mod_api::serde_json::{Map, Value};

/// What goes in a slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// Items and `#tags`, any of which fits.
    Any(Vec<String>),
    /// An ingredient only the game can read, as JSON.
    Json(String),
    /// A fluid or a chemical, by id or tag.
    Fluid(String),
}

/// One thing a machine gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    /// An item id, a `#tag`, or a fluid when `fluid` is set.
    pub id: String,
    pub count: u64,
    /// How often it comes out, in thousandths.
    pub chance: u64,
    pub fluid: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    pub inputs: Vec<(Input, u64)>,
    /// The main result first; it always comes out.
    pub outputs: Vec<Output>,
}

/// Always, in thousandths.
pub const ALWAYS: u64 = 1000;
/// How many times a machine takes a chemical it uses on every tick.
const TICKS: u64 = 200;

const INPUTS: [&str; 20] = [
    "ingredient",
    "ingredients",
    "input",
    "inputs",
    "item_input",
    "main_input",
    "extra_input",
    "secondary",
    "base",
    "addition",
    "template",
    "material",
    "activation_item",
    "item",
    "input_item",
    "inputitem",
    "left",
    "right",
    "reagent",
    "catalyst_consumed",
];
const FLUIDS: [&str; 5] = [
    "fluid",
    "fluid_input",
    "fluid_ingredient",
    "left_input",
    "right_input",
];
const RESULTS: [&str; 7] = [
    "result",
    "results",
    "output",
    "outputs",
    "main_output",
    "item_output",
    "result_item",
];
const BYPRODUCTS: [&str; 5] = [
    "secondary_output",
    "secondaryresult",
    "byproducts",
    "byproduct",
    "secondary_result",
];
/// Fields that say nothing of what a recipe costs, or that are read apart.
const IGNORED: [&str; 34] = [
    "type",
    "group",
    "category",
    "conditions",
    "neoforge:conditions",
    "fabric:load_conditions",
    "forge:conditions",
    "show_notification",
    "comment",
    "_comment",
    "__comment",
    "sound",
    "tool",
    "recipe_book_tab",
    "accept_mirrored",
    "heat_requirement",
    "heatrequirement",
    "seasoningtag",
    "seasoningprocessors",
    "typedisplay",
    "pentacle_id",
    "ritual_type",
    "copy",
    "container",
    "mode",
    "circumstance",
    "ritual_dummy",
    "key",
    "pattern",
    "per_tick_usage",
    "chemical_input",
    "pressmold",
    "secondary_chance",
    "id",
];
/// A field whose name holds one of these makes the result a matter of luck or of a tool.
const UNSURE: [&str; 10] = [
    "chance", "weight", "loops", "rarity", "probab", "fortune", "keep", "level", "percent", "bonus",
];

fn unsure(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    UNSURE.iter().any(|word| name.contains(word))
}

/// A whole number above zero, 1 when the field is not there.
fn number(value: Option<&Value>) -> Option<u64> {
    match value {
        None => Some(1),
        Some(value) => value.as_u64().filter(|n| *n > 0),
    }
}

/// `stone` is `minecraft:stone`.
fn named(id: &str) -> String {
    let (tag, id) = match id.strip_prefix('#') {
        Some(id) => ("#", id),
        None => ("", id),
    };
    if id.contains(':') {
        format!("{tag}{id}")
    } else {
        format!("{tag}minecraft:{id}")
    }
}

fn list_of(value: &Value) -> &[Value] {
    match value {
        Value::Array(list) => list,
        one => std::slice::from_ref(one),
    }
}

/// The items and tags an ingredient names, or None for one with rules of its own.
fn choices(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::String(id) if !id.is_empty() => Some(vec![named(id)]),
        Value::Array(list) => {
            let all: Option<Vec<_>> = list.iter().map(choices).collect();
            Some(all?.concat())
        }
        Value::Object(map) => {
            let kind = ["neoforge:ingredient_type", "fabric:type", "type"]
                .iter()
                .find_map(|key| map.get(*key)?.as_str());
            if let Some(kind) = kind.filter(|kind| !kind.starts_with("minecraft")) {
                let any = matches!(kind.rsplit(':').next(), Some("compound" | "any"));
                let children = map.get("children").or_else(|| map.get("ingredients"));
                return any.then(|| choices(children?)).flatten();
            }
            if let Some(id) = map.get("item").or_else(|| map.get("id")) {
                return choices(id);
            }
            if let Some(tag) = map.get("tag").and_then(Value::as_str) {
                return Some(vec![format!("#{}", named(tag.trim_start_matches('#')))]);
            }
            choices(map.get("items")?)
        }
        _ => None,
    }
}

fn items(value: &Value) -> Option<Input> {
    match choices(value) {
        Some(all) => (!all.is_empty()).then_some(Input::Any(all)),
        None => value.is_object().then(|| Input::Json(value.to_string())),
    }
}

fn fluid_node(id: &str) -> String {
    match named(id.trim_start_matches('#')).as_str() {
        "minecraft:water" | "c:water" => "#minecraft:water".into(),
        "minecraft:lava" | "c:lava" => "#minecraft:lava".into(),
        "minecraft:milk" | "c:milk" => "#c:milk".into(),
        other => other.into(),
    }
}

fn fluid_input(map: &Map<String, Value>) -> Option<(Input, u64)> {
    let id = ["ingredient", "fluid", "id", "fluid_tag", "tag"]
        .iter()
        .find_map(|key| map.get(*key))?
        .as_str()?;
    let amount = map.get("amount")?.as_u64().filter(|n| *n > 0)?;
    Some((Input::Fluid(fluid_node(id)), amount))
}

/// One slot and how many it takes.
fn input(value: &Value) -> Option<(Input, u64)> {
    let Value::Object(map) = value else {
        return Some((items(value)?, 1));
    };
    if ["fluid", "fluids", "fluid_tag"]
        .iter()
        .any(|key| map.contains_key(*key))
        || (map.contains_key("amount") && !map.contains_key("item"))
    {
        return fluid_input(map);
    }
    if map.keys().any(|key| unsure(key)) {
        return None;
    }
    let count = number(map.get("count").or_else(|| map.get("amount")))?;
    if let Some(inner) = map.get("ingredient") {
        if inner.get("ingredient").is_some() {
            return None;
        }
        return Some((items(inner)?, count));
    }
    if ["components", "nbt", "data"]
        .iter()
        .any(|key| map.contains_key(*key))
    {
        return None;
    }
    Some((items(value)?, count))
}

fn chance(value: Option<&Value>) -> Option<u64> {
    let Some(value) = value else {
        return Some(ALWAYS);
    };
    let chance = value.as_f64().filter(|chance| *chance > 0.0)?;
    Some(((chance * 1000.0 + 0.5) as u64).min(ALWAYS))
}

fn output(value: &Value) -> Option<Output> {
    let map = match value {
        Value::String(id) => {
            return Some(Output {
                id: named(id),
                count: 1,
                chance: ALWAYS,
                fluid: false,
            });
        }
        Value::Object(map) => map,
        _ => return None,
    };
    let often = chance(map.get("chance"))?;
    if map.keys().any(|key| key != "chance" && unsure(key)) {
        return None;
    }
    for key in ["item", "stack", "result", "output"] {
        if let Some(inner @ Value::Object(_)) = map.get(key) {
            let inner = output(inner)?;
            return Some(Output {
                count: inner.count.checked_mul(number(map.get("count"))?)?,
                chance: inner.chance * often / ALWAYS,
                ..inner
            });
        }
    }
    if let (Some(id), Some(amount)) = (
        map.get("fluid").and_then(Value::as_str),
        map.get("amount").and_then(Value::as_u64),
    ) {
        return (amount > 0).then(|| Output {
            id: fluid_node(id),
            count: amount,
            chance: often,
            fluid: true,
        });
    }
    if ["fluid", "chemical", "components", "nbt"]
        .iter()
        .any(|key| map.contains_key(*key))
    {
        return None;
    }
    let count = number(map.get("count").or_else(|| map.get("amount")))?;
    let id = match map.get("id").or_else(|| map.get("item")) {
        Some(id) => id.as_str()?.to_string(),
        None => format!("#{}", map.get("tag")?.as_str()?.trim_start_matches('#')),
    };
    let fluid = map.contains_key("amount") && !map.contains_key("count");
    let fluid = fluid && !map.contains_key("item");
    Some(Output {
        id: if fluid { fluid_node(&id) } else { named(&id) },
        count,
        chance: often,
        fluid,
    })
}

/// What the machine recipe in `file` takes and gives, or None when any of it is unclear.
pub fn read(file: &Value) -> Option<Machine> {
    let file = file.as_object()?;
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut byproducts = Vec::new();
    for (name, value) in file {
        let name = name.to_ascii_lowercase();
        let name = name.as_str();
        if IGNORED.contains(&name)
            || value.is_null()
            || value.as_array().is_some_and(|list| list.is_empty())
        {
            continue;
        }
        if INPUTS.contains(&name) {
            if matches!(name, "ingredients" | "inputs") {
                for slot in list_of(value) {
                    inputs.push(input(slot)?);
                }
            } else {
                inputs.push(input(value)?);
            }
        } else if FLUIDS.contains(&name) {
            inputs.push(fluid_input(value.as_object()?)?);
        } else if RESULTS.contains(&name) {
            for one in list_of(value) {
                outputs.push(output(one)?);
            }
        } else if BYPRODUCTS.contains(&name) {
            for one in list_of(value) {
                byproducts.push(output(one)?);
            }
        } else {
            // Times, energy and experience cost nothing; anything else may change the result.
            let harmless = match value {
                Value::Number(number) => !unsure(name) || number.as_f64() == Some(0.0),
                Value::Bool(set) => !unsure(name) || !set,
                _ => false,
            };
            if !harmless {
                return None;
            }
        }
    }
    if file.contains_key("pattern") || file.contains_key("key") {
        if !inputs.is_empty() {
            return None;
        }
        inputs = grid(file)?;
    }
    if let Some(chemical) = file.get("chemical_input") {
        let (id, amount) = fluid_input(chemical.as_object()?)?;
        let each_tick = file.get("per_tick_usage").and_then(Value::as_bool) == Some(true);
        inputs.push((id, amount * if each_tick { TICKS } else { 1 }));
    }
    if let Some(container @ (Value::Object(_) | Value::String(_))) = file.get("container") {
        inputs.push(input(container)?);
    }
    if inputs.is_empty() || outputs.first()?.chance < ALWAYS {
        return None;
    }
    if let Some(often) = file.get("secondary_chance") {
        let often = chance(Some(often))?;
        byproducts.iter_mut().for_each(|one| one.chance = often);
    }
    outputs.append(&mut byproducts);
    Some(Machine { inputs, outputs })
}

/// A pattern and its key, as on a crafting table.
fn grid(file: &Map<String, Value>) -> Option<Vec<(Input, u64)>> {
    let key = file.get("key")?.as_object()?;
    let mut counts: Vec<(char, u64)> = Vec::new();
    for row in file.get("pattern")?.as_array()? {
        for letter in row.as_str()?.chars().filter(|letter| *letter != ' ') {
            match counts.iter_mut().find(|(seen, _)| *seen == letter) {
                Some((_, count)) => *count += 1,
                None => counts.push((letter, 1)),
            }
        }
    }
    counts
        .into_iter()
        .map(|(letter, times)| {
            let (one, count) = input(key.get(letter.encode_utf8(&mut [0; 4]) as &str)?)?;
            Some((one, count * times))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Option<Machine> {
        read(&mod_api::serde_json::from_str(text).unwrap())
    }

    fn any(id: &str) -> Input {
        Input::Any(vec![id.into()])
    }

    fn item(id: &str, count: u64, chance: u64) -> Output {
        Output {
            id: id.into(),
            count,
            chance,
            fluid: false,
        }
    }

    #[test]
    fn the_usual_shapes_are_read() {
        let simple = of(
            r##"{"type":"a:crushing","experience":0.1,"input":{"count":2,"ingredient":"#c:gems/x"},
            "output":{"id":"a:dust","count":3}}"##,
        )
        .unwrap();
        assert_eq!(simple.inputs, [(any("#c:gems/x"), 2)]);
        assert_eq!(simple.outputs, [item("a:dust", 3, 1000)]);

        let lists = of(
            r#"{"type":"b:milling","processing_time":50,"ingredients":[{"item":"wheat"},{"tag":"c:x"}],
            "results":[{"id":"b:flour"},{"id":"b:flour","count":2,"chance":0.25}]}"#,
        )
        .unwrap();
        assert_eq!(
            lists.inputs,
            [(any("minecraft:wheat"), 1), (any("#c:x"), 1)]
        );
        assert_eq!(
            lists.outputs,
            [item("b:flour", 1, 1000), item("b:flour", 2, 250)]
        );

        let grid = of(
            r#"{"type":"c:table","pattern":["A A"," B "],"key":{"A":"c:a","B":["c:b","c:d"]},
            "result":{"id":"c:out"}}"#,
        )
        .unwrap();
        assert_eq!(
            grid.inputs,
            [
                (any("c:a"), 2),
                (Input::Any(vec!["c:b".into(), "c:d".into()]), 1)
            ]
        );
    }

    #[test]
    fn fluids_and_chemicals_are_counted() {
        let machine = of(
            r#"{"type":"m:infusing","chemical_input":{"amount":2,"ingredient":"m:gas"},
            "per_tick_usage":true,"item_input":{"ingredient":"m:in"},"output":{"id":"m:out"}}"#,
        )
        .unwrap();
        assert_eq!(machine.inputs[1], (Input::Fluid("m:gas".into()), 400));
        let melted = of(r#"{"type":"m:melt","input":"m:in","output":{"id":"m:gas","amount":64}}"#);
        assert!(melted.unwrap().outputs[0].fluid);
        let water = of(
            r#"{"type":"m:mix","fluid":{"id":"minecraft:water","amount":1000},"ingredient":"m:in",
            "result":{"id":"m:out"}}"#,
        );
        let water = water.unwrap();
        assert!(
            water
                .inputs
                .contains(&(Input::Fluid("#minecraft:water".into()), 1000))
        );
    }

    #[test]
    fn what_is_unclear_is_refused() {
        for text in [
            // By luck, by weight, by a tool that is kept, or from nothing.
            r#"{"type":"a:b","ingredient":"a:a","result":{"id":"a:c","chance":0.5}}"#,
            r#"{"type":"a:b","ingredient":"a:a","result":{"id":"a:c"},"weight":3}"#,
            r#"{"type":"a:b","ingredient":"a:a","result":{"id":"a:c"},"keep_held_item":true}"#,
            r#"{"type":"a:b","result":{"id":"a:c"}}"#,
            r#"{"type":"a:b","ingredient":"a:a"}"#,
            // A result with components is not the plain item.
            r#"{"type":"a:b","ingredient":"a:a","result":{"id":"a:c","components":{"x":1}}}"#,
            // A field nobody told us about.
            r#"{"type":"a:b","ingredient":"a:a","result":{"id":"a:c"},"sacrifice":{"mob":"a:d"}}"#,
        ] {
            assert_eq!(of(text), None, "{text}");
        }
    }
}
