//! Project Expansion's transmutation interface: other mods' networks see all its owner knows as
//! items in a chest, buy them with their EMC, and sell what goes in.

use std::collections::HashMap;

use super::*;
use crate::flower::{owner, placed};
use crate::link::LinkItems;

pub const NAME: &str = "transmutation_interface";
/// The items an owner can buy, with what each is worth.
type Goods = Arc<Vec<(ItemKey, u64)>>;

/// The most of an item it says it has.
const MOST: u32 = i32::MAX as u32;

/// What an owner can buy, with what each is worth, as last worked out.
struct Shop {
    tick: u32,
    emc: u128,
    learned: usize,
    full: bool,
    values: Arc<BTreeMap<String, u64>>,
    items: Goods,
}
static SHOPS: Mutex<Option<HashMap<u128, Shop>>> = Mutex::new(None);

/// The owner of the interface at `at`, if they are in the game.
fn owner_at(host: &dyn Host, at: BlockSide) -> Option<u128> {
    let data = host.block_entity(at.level, at.pos)?.data(host)?;
    owner(&data).filter(|owner| host.player(*owner).is_some())
}

/// What `owner` can buy, and their EMC.
fn shop(host: &mut dyn ServerHost, owner: u128) -> Option<(Goods, u128)> {
    let tick = SERVER_TICKS.load(Ordering::Relaxed);
    let last = SHOPS.lock().ok().and_then(|shops| {
        let shop = shops.as_ref()?.get(&owner)?;
        (shop.tick == tick).then(|| (shop.items.clone(), shop.emc))
    });
    if last.is_some() {
        return last;
    }
    let known = knowledge_of(host, owner).ok()?;
    let values = server_values();
    let mut shops = SHOPS.lock().ok()?;
    let shops = shops.get_or_insert_with(HashMap::new);
    let same = shops.get(&owner).filter(|shop| {
        shop.learned == known.learned.len()
            && shop.full == known.full
            && Arc::ptr_eq(&shop.values, &values)
    });
    let items = same.map(|shop| shop.items.clone()).unwrap_or_else(|| {
        let mut ids: Vec<&String> = known.all(values.keys()).collect();
        ids.sort();
        let priced = ids.into_iter().filter_map(|id| {
            let value = values.get(id).copied().filter(|value| *value > 0)?;
            Some((item_key(&*host, id)?, value))
        });
        Arc::new(priced.collect())
    });
    let shop = Shop {
        tick,
        emc: known.emc,
        learned: known.learned.len(),
        full: known.full,
        values,
        items: items.clone(),
    };
    shops.insert(owner, shop);
    Some((items, known.emc))
}

/// The next question works it out again: something was bought or sold.
fn changed(owner: u128) {
    if let Ok(mut shops) = SHOPS.lock()
        && let Some(shops) = shops.as_mut()
    {
        shops.remove(&owner);
    }
}

fn affordable(emc: u128, value: u64) -> u32 {
    u32::try_from(emc / u128::from(value.max(1))).map_or(MOST, |count| count.min(MOST))
}

/// The first place takes what is sold; each of the others is an item its owner knows.
struct Shelves(BlockSide);

impl Shelves {
    fn item(&self, host: &mut dyn ServerHost, index: usize) -> Option<(u128, ItemKey, u64, u32)> {
        let place = index.checked_sub(1)?;
        let owner = owner_at(&*host, self.0)?;
        let (items, emc) = shop(host, owner)?;
        let (item, value) = *items.get(place)?;
        Some((owner, item, value, affordable(emc, value)))
    }
}

impl ResourceHandler<ItemResource> for Shelves {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        let owner = owner_at(&*host, self.0);
        1 + owner
            .and_then(|owner| shop(host, owner))
            .map_or(0, |(items, _)| items.len())
    }

    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        let (_, item, _, count) = self.item(host, index)?;
        (count > 0).then(|| ItemResource::of(&ItemStack::of(item)))
    }

    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.item(host, index).map_or(0, |(_, _, _, count)| count)
    }

    fn capacity(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> u32 {
        if index == 0 && LinkItems::worth(&*host, resource).is_some() {
            MOST
        } else {
            0
        }
    }

    fn insert(
        &self,
        host: &mut dyn ServerHost,
        _tx: &Transaction,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> u32 {
        if index != 0 || amount == 0 {
            return 0;
        }
        let (Some(value), Some(owner)) =
            (LinkItems::worth(&*host, resource), owner_at(&*host, self.0))
        else {
            return 0;
        };
        let Ok(mut known) = knowledge_of(host, owner) else {
            return 0;
        };
        let id = resource.item().id(&*host).to_string();
        rules::learn(&mut known, &id, value.saturating_mul(amount.into()));
        changed(owner);
        match table::save_knowledge(host, owner, known) {
            Ok(()) => amount,
            Err(_) => 0,
        }
    }

    fn extract(
        &self,
        host: &mut dyn ServerHost,
        _tx: &Transaction,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> u32 {
        let Some((owner, item, value, _)) = self.item(host, index) else {
            return 0;
        };
        if !resource.matches(&ItemStack::of(item)) {
            return 0;
        }
        let Ok(mut known) = knowledge_of(host, owner) else {
            return 0;
        };
        let count = rules::affordable(&known, value, amount);
        if count == 0 || !rules::pay(&mut known, value, count) {
            return 0;
        }
        changed(owner);
        match table::save_knowledge(host, owner, known) {
            Ok(()) => count,
            Err(_) => 0,
        }
    }
}

struct Interface;

#[mod_api::horizon_part]
impl BlockPart for Interface {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        placed(host, event);
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for Interface {}

pub fn register(registrar: &mut dyn Registrar) {
    let kind = registrar.block_entity_type(NAME).blocks(&[NAME]).build();
    registrar.block_entity_capability(&ITEMS, &kind, |_, at| Some(Box::new(Shelves(at))));
    if let Err(error) = registrar.block_entity_part(&kind, Interface) {
        log_later(
            ConsoleLevel::Warn,
            format!("{NAME} part refused: {error:?}"),
        );
    }
}

pub fn forget_all() {
    if let Ok(mut shops) = SHOPS.lock() {
        *shops = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_never_says_more_than_its_owner_can_pay() {
        assert_eq!(affordable(0, 5), 0);
        assert_eq!(affordable(14, 5), 2);
        assert_eq!(affordable(u128::MAX, 1), MOST);
    }
}
