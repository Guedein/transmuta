//! Plain rules of the transmutation table and the tooltip: no game types, tested without the game.

use std::collections::BTreeSet;

/// What a player owns: their EMC and the items they learned.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Knowledge {
    pub emc: u128,
    pub learned: BTreeSet<String>,
    /// The Tome of Knowledge was learned: everything that has EMC is known.
    pub full: bool,
}

/// What makes everything known.
pub const TOME: &str = "transmuta:tome";

impl Knowledge {
    pub fn knows(&self, item: &str) -> bool {
        self.full || self.learned.contains(item)
    }

    /// Forgets an item; false when it can't be. With the tome all stay known but the tome itself,
    /// which leaves what was learned before it (`KnowledgeImpl.removeKnowledge`).
    pub fn forget(&mut self, item: &str) -> bool {
        if self.full && item != TOME {
            return false;
        }
        self.full = false;
        self.learned.remove(item)
    }

    /// All the player knows, among the items that have a value.
    pub fn all<'a>(
        &'a self,
        valued: impl Iterator<Item = &'a String>,
    ) -> impl Iterator<Item = &'a String> {
        let more = valued.filter(|id| self.full && !self.learned.contains(*id));
        self.learned.iter().chain(more)
    }
}

/// The most items one player can learn: a bound, so a broken save can't grow without end.
pub const MAX_LEARNED: usize = 65_536;

/// What a stack is worth: its item's value, scaled down by its wear, times its count.
/// `damage` and `max_damage` are the stack's; an item that can't wear has `max_damage` 0.
pub fn stack_value(value: u64, count: u32, damage: u32, max_damage: u32) -> u64 {
    let one = if max_damage > 0 && damage > 0 {
        let left = max_damage.saturating_sub(damage) as u128;
        (value as u128 * left / max_damage as u128) as u64
    } else {
        value
    };
    one.saturating_mul(count as u64)
}

/// Learning: the item becomes known and the stack's value is added. Returns whether it was new.
pub fn learn(knowledge: &mut Knowledge, item: &str, gained: u64) -> bool {
    knowledge.emc = knowledge.emc.saturating_add(gained.into());
    // Nothing is left to learn after the tome.
    if knowledge.full || (item != TOME && knowledge.learned.len() >= MAX_LEARNED) {
        return false;
    }
    knowledge.full = item == TOME;
    knowledge.learned.insert(item.to_string())
}

/// After a world loads, which knowledge a player should have: their own, unless it came back
/// missing or empty while the world's backup still holds some. Horizon builds up to
/// nightly-2026-12-13 lose a single-player host's attachments on save (fixed upstream in #23506).
pub fn restore(own: Option<&Knowledge>, backup: Option<&Knowledge>) -> Option<Knowledge> {
    let empty = |k: &Knowledge| k.emc == 0 && k.learned.is_empty();
    match (own, backup) {
        (_, None) => None,
        (Some(own), Some(_)) if !empty(own) => None,
        (_, Some(backup)) if empty(backup) => None,
        (_, Some(backup)) => Some(backup.clone()),
    }
}

/// How many of an item worth `value` the player can make, up to `wanted`.
pub fn affordable(knowledge: &Knowledge, value: u64, wanted: u32) -> u32 {
    if value == 0 {
        return 0;
    }
    (knowledge.emc / u128::from(value)).min(wanted.into()) as u32
}

/// Pays for `count` items worth `value` each; false (and nothing paid) if the player can't.
pub fn pay(knowledge: &mut Knowledge, value: u64, count: u32) -> bool {
    let cost = u128::from(value) * u128::from(count);
    let enough = cost <= knowledge.emc;
    if enough {
        knowledge.emc -= cost;
    }
    enough
}

/// The order the table lists the learned items in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Dear,
    Cheap,
    Name,
}

impl Sort {
    pub fn next(self) -> Self {
        match self {
            Self::Dear => Self::Cheap,
            Self::Cheap => Self::Name,
            Self::Name => Self::Dear,
        }
    }
}

/// A text as the search compares it: small letters without accents.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        match c {
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => out.push('a'),
            'é' | 'è' | 'ê' | 'ë' => out.push('e'),
            'î' | 'ï' | 'í' | 'ì' => out.push('i'),
            'ô' | 'ö' | 'ó' | 'ò' | 'õ' => out.push('o'),
            'ù' | 'û' | 'ü' | 'ú' => out.push('u'),
            'ç' => out.push('c'),
            'ñ' => out.push('n'),
            'œ' => out.push_str("oe"),
            'æ' => out.push_str("ae"),
            '’' => out.push('\''),
            c => out.push(c),
        }
    }
    out
}

/// The learned items the table lists, each with its value and its folded name: those with every
/// word of `query` in their name or id and worth at most `most`, in the order of `sort` (then by
/// id, so the order is stable).
pub fn listed<'a>(
    learned: impl IntoIterator<Item = (&'a str, u64, &'a str)>,
    query: &str,
    sort: Sort,
    most: u64,
) -> Vec<String> {
    let query = fold(query);
    let found = |text: &str| query.split_whitespace().all(|word| text.contains(word));
    let mut items: Vec<_> = learned
        .into_iter()
        .filter(|(id, value, name)| *value <= most && (found(name) || found(id)))
        .collect();
    items.sort_by(|a, b| {
        let order = match sort {
            Sort::Dear => b.1.cmp(&a.1),
            Sort::Cheap => a.1.cmp(&b.1),
            Sort::Name => a.2.cmp(b.2),
        };
        order.then(a.0.cmp(b.0))
    });
    items.into_iter().map(|(id, _, _)| id.to_string()).collect()
}

/// A number with a comma every three digits, as ProjectE's tooltip writes it: `1,234,567`.
pub fn group_digits(value: impl Into<u128>) -> String {
    let digits = value.into().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A value too large to read in full: ProjectE's `emc.transmuta.postfix.<n>` key (0 is trillion,
/// 1 quadrillion, up to 8, undecillion) and the number to put in it, with two decimals.
pub fn short_form(value: impl Into<u128>) -> Option<(usize, String)> {
    let value = value.into();
    const TRILLION: u128 = 1_000_000_000_000;
    if value < TRILLION {
        return None;
    }
    let mut index = 0;
    let mut unit = TRILLION;
    while index < 8 && value / unit >= 1000 {
        unit *= 1000;
        index += 1;
    }
    let hundredths = value / (unit / 100);
    Some((
        index,
        format!("{}.{:02}", hundredths / 100, hundredths % 100),
    ))
}

/// The name of a key as players read it, from the game's key id: `key.keyboard.c` is `C`,
/// `key.keyboard.left.shift` is `Left Shift`, `key.mouse.4` is `Mouse 4`.
pub fn key_label(id: &str) -> String {
    let words = |rest: &str| {
        rest.split('.')
            .map(|word| {
                let mut chars = word.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    if let Some(rest) = id.strip_prefix("key.keyboard.") {
        if rest == "unknown" {
            return "?".into();
        }
        return words(rest);
    }
    if let Some(rest) = id.strip_prefix("key.mouse.") {
        return format!("Mouse {}", words(rest));
    }
    id.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worn_items_are_worth_their_remaining_durability() {
        assert_eq!(stack_value(1000, 1, 0, 250), 1000);
        assert_eq!(stack_value(1000, 1, 125, 250), 500);
        assert_eq!(stack_value(1000, 1, 249, 250), 4);
        assert_eq!(stack_value(1000, 1, 250, 250), 0);
        assert_eq!(stack_value(8, 64, 0, 0), 512);
        assert_eq!(stack_value(u64::MAX, 64, 0, 0), u64::MAX);
    }

    #[test]
    fn learning_adds_emc_and_knows_the_item_once() {
        let mut k = Knowledge::default();
        assert!(learn(&mut k, "minecraft:dirt", 64));
        assert!(!learn(&mut k, "minecraft:dirt", 1));
        assert_eq!(k.emc, 65);
        assert_eq!(k.learned.len(), 1);
    }

    #[test]
    fn making_costs_exactly_and_never_goes_below_zero() {
        let mut k = Knowledge {
            emc: 20,
            ..Default::default()
        };
        assert_eq!(affordable(&k, 8, 64), 2);
        assert!(pay(&mut k, 8, 2));
        assert_eq!(k.emc, 4);
        assert!(!pay(&mut k, 8, 1));
        assert_eq!(k.emc, 4);
        assert!(!pay(&mut k, u64::MAX, 2));
        assert_eq!(affordable(&k, 0, 64), 0);
    }

    #[test]
    fn the_tome_teaches_all_until_it_is_forgotten() {
        let mut k = Knowledge::default();
        learn(&mut k, "minecraft:dirt", 1);
        assert!(!k.knows("minecraft:stone"));
        assert!(learn(&mut k, TOME, 0));
        assert!(k.knows("minecraft:stone"));
        assert!(!learn(&mut k, "minecraft:stone", 1));
        assert_eq!(k.emc, 2);
        let valued = ["minecraft:dirt", "minecraft:stone"].map(String::from);
        let all = |k: &Knowledge| k.all(valued.iter()).cloned().collect::<Vec<_>>();
        assert_eq!(all(&k), ["minecraft:dirt", TOME, "minecraft:stone"]);
        assert!(!k.forget("minecraft:dirt"));
        assert!(k.forget(TOME));
        assert!(!k.knows("minecraft:stone"));
        assert_eq!(all(&k), ["minecraft:dirt"]);
        assert!(k.forget("minecraft:dirt"));
    }

    #[test]
    fn the_table_sorts_and_searches_what_is_learned() {
        let learned = [
            ("minecraft:dirt", 1, "terre"),
            ("minecraft:diamond", 8192, "diamant"),
            ("minecraft:apple", 128, "pomme"),
            ("transmuta:rm_pick", 9000, "pioche en matiere rouge"),
        ];
        let list = |query, sort, most| listed(learned, query, sort, most);
        let all = u64::MAX;
        let by = |sort| list("", sort, all);
        assert_eq!(
            by(Sort::Dear)[..2],
            ["transmuta:rm_pick", "minecraft:diamond"]
        );
        assert_eq!(by(Sort::Cheap)[..2], ["minecraft:dirt", "minecraft:apple"]);
        assert_eq!(
            by(Sort::Name)[..2],
            ["minecraft:diamond", "transmuta:rm_pick"]
        );
        assert_eq!(list("Matière PIO", Sort::Dear, all), ["transmuta:rm_pick"]);
        assert_eq!(list("apple", Sort::Dear, all), ["minecraft:apple"]);
        assert_eq!(
            list("", Sort::Dear, 128),
            ["minecraft:apple", "minecraft:dirt"]
        );
        assert!(list("zzz", Sort::Dear, all).is_empty());
    }

    #[test]
    fn numbers_are_grouped_and_huge_ones_shortened() {
        assert_eq!(group_digits(0_u64), "0");
        assert_eq!(group_digits(999_u64), "999");
        assert_eq!(group_digits(1000_u64), "1,000");
        assert_eq!(group_digits(139_264_u64), "139,264");
        assert_eq!(group_digits(1_234_567_u64), "1,234,567");
        assert_eq!(short_form(999_999_999_999_u64), None);
        assert_eq!(short_form(1_500_000_000_000_u64), Some((0, "1.50".into())));
        assert_eq!(
            short_form(2_340_000_000_000_000_u64),
            Some((1, "2.34".into()))
        );
        assert_eq!(short_form(u64::MAX), Some((2, "18.44".into())));
    }

    #[test]
    fn a_lost_knowledge_comes_back_from_the_backup_and_a_kept_one_stays() {
        let mut saved = Knowledge::default();
        learn(&mut saved, "minecraft:diamond", 8192);
        let empty = Knowledge::default();
        assert_eq!(restore(None, Some(&saved)), Some(saved.clone()));
        assert_eq!(restore(Some(&empty), Some(&saved)), Some(saved.clone()));
        let mut newer = saved.clone();
        newer.emc = 1;
        assert_eq!(restore(Some(&newer), Some(&saved)), None);
        assert_eq!(restore(None, None), None);
        assert_eq!(restore(None, Some(&empty)), None);
    }

    #[test]
    fn a_key_reads_as_its_name() {
        assert_eq!(key_label("key.keyboard.c"), "C");
        assert_eq!(key_label("key.keyboard.left.shift"), "Left Shift");
        assert_eq!(key_label("key.mouse.4"), "Mouse 4");
        assert_eq!(key_label("key.keyboard.unknown"), "?");
    }
}
