//! What the server's game and values say of an item, asked once: the machines look at every item
//! they hold each tick. Forgotten when the data packs or the values change.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use mod_api::*;

use super::{FUELS, collector, item_key, server_values};

/// An item: what it is worth new, how many stack, and how much it wears.
#[derive(Clone, Copy)]
pub struct Fact {
    pub value: Option<u64>,
    pub stacks: u32,
    pub wears: u32,
}

/// An item a machine is set to, by its id: its key, its place among those with a value, by which
/// a menu names it, and what it is worth.
#[derive(Clone, Copy, Default)]
pub struct Target {
    pub item: Option<ItemKey>,
    pub index: Option<usize>,
    pub value: Option<u64>,
}

/// The fuels a collector upgrades, cheapest first, with their values.
pub type Fuels = Arc<Vec<(ItemKey, u64)>>;

#[derive(Default)]
struct Known {
    items: HashMap<ItemKey, Fact>,
    targets: HashMap<String, Target>,
    fuels: Option<Fuels>,
}

static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Default::default);

fn known<T>(what: impl FnOnce(&mut Known) -> T) -> T {
    what(&mut KNOWN.lock().unwrap_or_else(PoisonError::into_inner))
}

pub fn of(host: &dyn Host, item: ItemKey) -> Fact {
    if let Some(fact) = known(|known| known.items.get(&item).copied()) {
        return fact;
    }
    let fact = Fact {
        value: server_values().get(&item.id(host).to_string()).copied(),
        stacks: host.max_stack_size(item).unwrap_or(64),
        wears: host.max_damage(item).unwrap_or(0),
    };
    known(|known| known.items.insert(item, fact));
    fact
}

pub fn target(host: &dyn Host, id: &str) -> Target {
    if let Some(target) = known(|known| known.targets.get(id).copied()) {
        return target;
    }
    let values = server_values();
    let target = Target {
        item: item_key(host, id),
        index: values.keys().position(|known| known == id),
        value: values.get(id).copied(),
    };
    known(|known| known.targets.insert(id.into(), target));
    target
}

pub fn fuels(host: &dyn Host) -> Fuels {
    if let Some(fuels) = known(|known| known.fuels.clone()) {
        return fuels;
    }
    let values = server_values();
    let chain = collector::fuel_chain(&FUELS.map(String::from), |id| values.get(id).copied());
    let keys = |(id, value): &(String, u64)| Some((item_key(host, id)?, *value));
    let fuels: Fuels = Arc::new(chain.iter().filter_map(keys).collect());
    known(|known| known.fuels = Some(fuels.clone()));
    fuels
}

pub fn forget_all() {
    known(|known| *known = Known::default());
}
