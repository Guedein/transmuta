//! `/transmuta` (`EMCCMD`, `KnowledgeCMD`, `SetEmcCMD`, `RemoveEmcCMD`, `ResetEmcCMD`,
//! `DumpMissingEmc`), and the player's own values in `config/transmuta/custom_emc.json`
//! (`CustomEMCParser`).

use std::collections::BTreeMap;
use std::sync::Mutex;

use mod_api::serde_json::{Map, Value, from_str, to_string_pretty};
use mod_api::*;

use super::{ConsoleLevel, NS, emc_text, item_key, log_later, plain, server_values, table};
use super::{conversions, rules};

const FILE: &str = "transmuta/custom_emc.json";
/// The level of a game master, as ProjectE asks.
const LEVEL: u8 = 2;
/// The most values the file may set.
const MOST: usize = 65_536;

/// The player's own values: an item or a `#tag`, and its EMC. Nothing for one they took away.
static CUSTOM: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());

pub fn custom() -> BTreeMap<String, u64> {
    CUSTOM.lock().map(|all| all.clone()).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// The file.
// ---------------------------------------------------------------------------------------------

pub fn config() -> Config {
    Config::new(NS, ConfigKind::Common, &written(&BTreeMap::new())).file(FILE)
}

/// The file, at the start of the game or changed by hand since.
pub fn read(file: &ConfigFile) {
    if file.mod_id != NS || file.file != FILE {
        return;
    }
    match parsed(&file.text) {
        Ok((values, skipped)) => {
            if skipped > 0 {
                let line = format!("{FILE}: {skipped} broken entries were left out");
                log_later(ConsoleLevel::Warn, line);
            }
            if let Ok(mut all) = CUSTOM.lock() {
                *all = values;
            }
        }
        Err(error) => log_later(ConsoleLevel::Warn, format!("{FILE} was skipped: {error}")),
    }
}

fn parsed(text: &str) -> Result<(BTreeMap<String, u64>, usize), String> {
    let root: Value = from_str(text).map_err(|error| format!("not valid JSON: {error}"))?;
    let entries = root
        .get("entries")
        .and_then(Value::as_object)
        .ok_or("it has no \"entries\"")?;
    let good: BTreeMap<String, u64> = entries
        .iter()
        .take(MOST)
        .filter_map(|(id, value)| Some((conversions::node_of_str(id)?, value.as_u64()?)))
        .collect();
    let skipped = entries.len() - good.len();
    Ok((good, skipped))
}

fn written(values: &BTreeMap<String, u64>) -> String {
    let entries: Map<String, Value> = values
        .iter()
        .map(|(id, value)| (id.clone(), Value::from(*value)))
        .collect();
    let mut root = Map::new();
    let comment = "Use the in-game commands to edit this file";
    root.insert("comment".into(), Value::from(comment));
    root.insert("entries".into(), Value::Object(entries));
    to_string_pretty(&Value::Object(root)).unwrap_or_default()
}

fn write(host: &dyn Host, values: BTreeMap<String, u64>) -> Result<(), String> {
    let path = ConfigPath::new(FILE).map_err(|error| error.to_string())?;
    host.config_files()
        .write(&path, written(&values).as_bytes())
        .map_err(|error| error.to_string())?;
    *CUSTOM.lock().map_err(|error| error.to_string())? = values;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The commands.
// ---------------------------------------------------------------------------------------------

const ITEM: &str = "<item:resource_or_tag:minecraft:item>";

pub fn register(commands: &mut Vec<Command>) {
    let mut add = |usage: &str| commands.push(Command::op(&format!("{NS} {usage}"), LEVEL));
    for what in ["add", "remove", "set", "test"] {
        add(&format!("emc {what} <player:player> <value:word>"));
    }
    add("emc get <player:player>");
    add("knowledge clear <targets:players>");
    for what in ["learn", "unlearn", "test"] {
        add(&format!("knowledge {what} <player:player> <item:item>"));
    }
    add("setemc <emc:long(0,9223372036854775807)>");
    add(&format!("setemc <emc:long(0,9223372036854775807)> {ITEM}"));
    for what in ["removeemc", "resetemc"] {
        add(what);
        add(&format!("{what} {ITEM}"));
    }
    add("dumpmissingemc");
}

/// What a command answers: done, or why not.
type Answer = Result<Vec<Text>, Box<Text>>;

pub fn run(host: &mut dyn ServerHost, command: &CommandInvocation) -> Flow {
    let words: Vec<&str> = command.literals.iter().map(String::as_str).collect();
    let Some((&NS, words)) = words.split_first() else {
        return Flow::Continue;
    };
    let answer = match words {
        ["emc", what] => emc(host, command, what),
        ["knowledge", "clear"] => {
            clear(host, command);
            return Flow::Cancel;
        }
        ["knowledge", what] => knowledge(host, command, what),
        [what @ ("setemc" | "removeemc" | "resetemc")] => custom_value(host, command, what),
        ["dumpmissingemc"] => Ok(vec![missing(&*host)]),
        _ => return Flow::Continue,
    };
    reply(host, answer);
    Flow::Cancel
}

fn reply(host: &mut dyn ServerHost, answer: Answer) {
    match answer {
        Ok(lines) => {
            for line in lines {
                let _ = host.commands().feedback_broadcast(line);
            }
        }
        Err(line) => {
            let _ = host.commands().failure(*line);
        }
    }
}

fn words(key: &str, with: Vec<Text>) -> Text {
    Text::translate(format!("command.{NS}.{key}"), with)
}

fn name(host: &dyn Host, player: PlayerRef) -> Text {
    let name = player.profile(host).map(|profile| profile.name);
    Text::literal(name.unwrap_or_default())
}

fn unreadable(host: &dyn Host, player: PlayerRef, why: String) -> Box<Text> {
    log_later(ConsoleLevel::Warn, why);
    words("provider.fail", vec![name(host, player)]).into()
}

fn player_of(command: &CommandInvocation) -> Option<PlayerRef> {
    match command.argument("player") {
        Some(CommandArgumentValue::Player(player)) => Some(*player),
        _ => None,
    }
}

/// What the player's EMC becomes.
#[derive(Debug, PartialEq, Eq)]
enum Change {
    /// By how much, for the words, and what is left.
    Added(u64, u64),
    Removed(u64, u64),
    Set(u64),
    Enough(u64),
    Short(u64),
    Negative(u64),
    Invalid,
}

fn change(what: &str, value: &str, now: u64) -> Change {
    let (less, digits) = match value.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, value.strip_prefix('+').unwrap_or(value)),
    };
    // `parse` would take a second sign.
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Change::Invalid;
    }
    // What is saved holds no more than this.
    let Some(value) = digits.parse().ok().filter(|v| i64::try_from(*v).is_ok()) else {
        return Change::Invalid;
    };
    let less = less && value > 0;
    match what {
        "add" | "remove" if (what == "add") != less => {
            let new = now.saturating_add(value).min(i64::MAX.unsigned_abs());
            Change::Added(value, new)
        }
        "add" | "remove" => match now.checked_sub(value) {
            Some(new) => Change::Removed(value, new),
            None => Change::Negative(value),
        },
        _ if less => Change::Invalid,
        "set" => Change::Set(value),
        _ if now >= value => Change::Enough(value),
        _ => Change::Short(value),
    }
}

fn emc(host: &mut dyn ServerHost, command: &CommandInvocation, what: &str) -> Answer {
    let Some(player) = player_of(command) else {
        return Ok(vec![]);
    };
    let who = name(&*host, player);
    let mut known =
        super::knowledge_of(host, player.uuid()).map_err(|why| unreadable(&*host, player, why))?;
    let amount = |value| plain("gray", emc_text(value));
    if what == "get" {
        return Ok(vec![words("emc.get.success", vec![who, amount(known.emc)])]);
    }
    let Some(CommandArgumentValue::String(value)) = command.argument("value") else {
        return Ok(vec![]);
    };
    let (new, line) = match change(what, value, known.emc) {
        Change::Added(by, new) => {
            let with = vec![amount(by), who, amount(new)];
            (new, words("emc.add.success", with))
        }
        Change::Removed(by, new) => {
            let with = vec![amount(by), who, amount(new)];
            (new, words("emc.remove.success", with))
        }
        Change::Set(new) => (new, words("emc.set.success", vec![who, amount(new)])),
        Change::Enough(by) => {
            let line = words("emc.test.success", vec![who, amount(by)]);
            return Ok(vec![plain("green", line)]);
        }
        Change::Short(by) => return Err(words("emc.test.fail", vec![who, amount(by)]).into()),
        Change::Negative(by) => return Err(words("emc.negative", vec![amount(by), who]).into()),
        Change::Invalid => {
            return Err(words("emc.invalid", vec![Text::literal(value.as_str())]).into());
        }
    };
    known.emc = new;
    table::save_knowledge(host, player.uuid(), known)
        .map_err(|why| unreadable(&*host, player, why))?;
    Ok(vec![line])
}

fn clear(host: &mut dyn ServerHost, command: &CommandInvocation) {
    let Some(CommandArgumentValue::Players(players)) = command.argument("targets") else {
        return;
    };
    for player in players {
        let answer = clear_one(host, *player);
        reply(host, answer);
    }
}

/// The items only: the EMC stays (`KnowledgeImpl.clearKnowledge`).
fn clear_one(host: &mut dyn ServerHost, player: PlayerRef) -> Answer {
    let who = name(&*host, player);
    let mut known =
        super::knowledge_of(host, player.uuid()).map_err(|why| unreadable(&*host, player, why))?;
    if known.learned.is_empty() && !known.full {
        return Err(words("knowledge.clear.fail", vec![who]).into());
    }
    known.learned.clear();
    known.full = false;
    table::save_knowledge(host, player.uuid(), known)
        .map_err(|why| unreadable(&*host, player, why))?;
    let line = words("knowledge.clear.success", vec![who]);
    Ok(vec![plain("green", line)])
}

fn knowledge(host: &mut dyn ServerHost, command: &CommandInvocation, what: &str) -> Answer {
    let (Some(player), Some(CommandArgumentValue::Item(stack))) =
        (player_of(command), command.argument("item"))
    else {
        return Ok(vec![]);
    };
    let id = stack.item().id(&*host).to_string();
    let shown = host
        .hover_name_text(stack)
        .unwrap_or_else(|_| Text::literal(id.as_str()));
    let item = Text::literal("[").append(shown).append(Text::literal("]"));
    if !server_values().contains_key(&id) {
        return Err(words("knowledge.invalid", vec![item]).into());
    }
    let mut known =
        super::knowledge_of(host, player.uuid()).map_err(|why| unreadable(&*host, player, why))?;
    let done = match what {
        "learn" => rules::learn(&mut known, &id, 0),
        "unlearn" => known.forget(&id),
        _ => known.knows(&id),
    };
    let with = vec![name(&*host, player), item];
    if !done {
        return Err(words(&format!("knowledge.{what}.fail"), with).into());
    }
    if what != "test" {
        table::save_knowledge(host, player.uuid(), known)
            .map_err(|why| unreadable(&*host, player, why))?;
    }
    let line = words(&format!("knowledge.{what}.success"), with);
    Ok(vec![plain("green", line)])
}

/// The item or the tag named, else what the player holds.
fn target(host: &dyn Host, command: &CommandInvocation) -> Option<String> {
    if let Some(CommandArgumentValue::ResourceOrTag { tag, id }) = command.argument("item") {
        return Some(if *tag {
            format!("{}{id}", conversions::TAG)
        } else {
            id.to_string()
        });
    }
    let living = host.living(command.player()?.entity())?;
    let held = Hand::BOTH
        .into_iter()
        .find_map(|hand| living.hand_item(host, hand))?;
    Some(held.item().id(host).to_string())
}

fn custom_value(host: &mut dyn ServerHost, command: &CommandInvocation, what: &str) -> Answer {
    let Some(id) = target(&*host, command) else {
        return Err(words("emc.no_item", vec![]).into());
    };
    let shown = Text::literal(id.as_str());
    if !id.starts_with(conversions::TAG) && item_key(&*host, &id).is_none() {
        return Err(words("emc.invalid_item", vec![shown]).into());
    }
    let mut values = custom();
    let line = match what {
        "resetemc" => {
            if values.remove(&id).is_none() {
                return Err(words("emc.invalid_item", vec![shown]).into());
            }
            words("reset.success", vec![shown])
        }
        "removeemc" => {
            values.insert(id, 0);
            words("remove.success", vec![shown])
        }
        _ => {
            let Some(CommandArgumentValue::Long(value)) = command.argument("emc") else {
                return Ok(vec![]);
            };
            let value = value.unsigned_abs();
            values.insert(id, value);
            words("set.success", vec![shown, Text::literal(value.to_string())])
        }
    };
    if let Err(error) = write(&*host, values) {
        log_later(ConsoleLevel::Warn, format!("{FILE}: {error}"));
        return Err(Text::literal(format!("{FILE}: {error}")).into());
    }
    Ok(vec![line, words("reload.notice", vec![])])
}

/// Writes the items without a value in the log.
fn missing(host: &dyn Host) -> Text {
    let values = server_values();
    let mut missing: Vec<String> = host
        .item_keys()
        .iter()
        .map(|key| key.id(host).to_string())
        .filter(|id| id != "minecraft:air" && !values.contains_key(id))
        .collect();
    missing.sort();
    let line = match missing.len() {
        0 => return words("dump_missing_emc.none_missing", vec![]),
        1 => words("dump_missing_emc.one_missing", vec![]),
        many => words(
            "dump_missing_emc.multiple_missing",
            vec![Text::literal(many.to_string())],
        ),
    };
    for part in missing.chunks(50) {
        log_later(ConsoleLevel::Info, format!("no EMC: {}", part.join(", ")));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_emc_command_never_goes_below_zero() {
        assert_eq!(change("add", "5", 10), Change::Added(5, 15));
        assert_eq!(change("add", "-5", 10), Change::Removed(5, 5));
        assert_eq!(change("remove", "-5", 10), Change::Added(5, 15));
        assert_eq!(change("remove", "11", 10), Change::Negative(11));
        assert_eq!(change("set", "0", 10), Change::Set(0));
        assert_eq!(change("set", "-1", 10), Change::Invalid);
        assert_eq!(change("test", "10", 10), Change::Enough(10));
        assert_eq!(change("test", "11", 10), Change::Short(11));
        for bad in ["", "-", "x", "1.5", "--5", "+-5", "99999999999999999999"] {
            assert_eq!(change("add", bad, 10), Change::Invalid, "{bad}");
        }
        let most = i64::MAX.unsigned_abs();
        assert_eq!(change("add", "9", most), Change::Added(9, most));
    }

    #[test]
    fn the_file_keeps_the_players_values() {
        let values: BTreeMap<String, u64> = [
            ("minecraft:dirt".to_string(), 5),
            ("#minecraft:logs".to_string(), 0),
        ]
        .into();
        assert_eq!(parsed(&written(&values)), Ok((values, 0)));
        let (good, skipped) = parsed(r#"{"entries":{"stone":2,"Bad Id":3,"dirt":-1}}"#).unwrap();
        assert_eq!(good, [("minecraft:stone".to_string(), 2)].into());
        assert_eq!(skipped, 2);
        assert!(parsed("{}").is_err() && parsed("oops").is_err());
    }

    #[test]
    fn every_usage_is_well_formed() {
        let mut commands = Vec::new();
        register(&mut commands);
        assert_eq!(commands.len(), 16);
    }
}
