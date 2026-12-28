//! Project Expansion's EMC links: a block that gives its owner the EMC its neighbours make, burns
//! what hoppers bring, and sells the item it was shown, to hoppers, to pipes and by hand.

use super::*;
use crate::collector::{ExpandedLink, LINKS};
use crate::flower::{deposit, is_theirs, owner, placed, say};
use crate::table::server_value;

/// What it sells, and what it has done in this second.
const BOUGHT: &str = "bought";
const SOLD: &str = "sold";
const POURED: &str = "poured";
const COUNTS: [&str; 3] = [BOUGHT, SOLD, POURED];
const BUCKET: u32 = 1000;

static BLOCKS: OnceLock<Vec<BlockKey>> = OnceLock::new();

/// A click on a link, answered at the end of its tick: in the click itself the game still holds
/// the player's own items.
struct Order {
    level: LevelRef,
    pos: [i32; 3],
    player: u128,
    hand: Hand,
}
static ORDERS: Mutex<Vec<Order>> = Mutex::new(Vec::new());

/// What `amount` thousandths of a bucket of fluid cost, of a full bucket worth `full`: the bucket
/// itself is taken off, or only `efficiency` hundredths of it. A part of an EMC counts as one.
fn fluid_price(full: u64, bucket: u64, efficiency: u32, amount: u32) -> u128 {
    let each = fluid_rate(full, bucket, efficiency);
    (each * u128::from(amount)).div_ceil(FLUID_PARTS)
}

/// The same for a thousandth of a bucket, in parts of an EMC.
fn fluid_rate(full: u64, bucket: u64, efficiency: u32) -> u128 {
    (u128::from(full) * 100).saturating_sub(u128::from(bucket) * u128::from(efficiency))
}
const FLUID_PARTS: u128 = 100 * BUCKET as u128;

/// How much of `wanted` thousandths of a bucket `emc` pays.
fn fluid_affordable(emc: u128, each: u128, wanted: u32) -> u32 {
    if each == 0 {
        return wanted;
    }
    let most = emc.min(u128::MAX / FLUID_PARTS) * FLUID_PARTS / each;
    u32::try_from(most).map_or(wanted, |most| most.min(wanted))
}

fn count(data: &Compound, name: &str) -> u32 {
    match data.get(&name.into()) {
        Some(Tag::Int(n)) => u32::try_from(*n).unwrap_or(0),
        _ => 0,
    }
}

/// A link that works: its owner is here.
struct Deal {
    entity: BlockEntityRef,
    data: Compound,
    owner: u128,
    known: Knowledge,
}

impl Deal {
    fn at(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<Self> {
        let entity = host.block_entity(level, pos)?;
        let data = entity.data(&*host)?;
        let owner = owner(&data)?;
        host.player(owner)?;
        let known = knowledge_of(host, owner).ok()?;
        Some(Self {
            entity,
            data,
            owner,
            known,
        })
    }

    fn sold_item(&self, host: &dyn Host) -> Option<(ItemKey, u64)> {
        let id = read_target(&self.data)?;
        Some((item_key(host, &id)?, server_value(&id)?))
    }

    /// The fluid in the bucket it sells, and its price by the thousandth.
    fn sold_fluid(&self, host: &dyn Host, tier: &ExpandedLink) -> Option<(FluidKey, u128)> {
        let (item, value) = self.sold_item(host)?;
        let fluid = host.bucket_fluid(item)?;
        let bucket = server_value("minecraft:bucket").unwrap_or(0);
        Some((fluid, fluid_rate(value, bucket, tier.efficiency)))
    }

    fn left(&self, name: &str, limit: u32) -> u32 {
        limit.saturating_sub(count(&self.data, name))
    }

    /// Saves the owner's EMC, and that `more` was done this second; false when nothing changed.
    fn close(self, host: &mut dyn ServerHost, name: &str, more: u32) -> bool {
        let done = count(&self.data, name).saturating_add(more);
        let done = i32::try_from(done).unwrap_or(i32::MAX);
        let data: Compound = [(name.into(), Tag::Int(done))].into();
        let saved = self
            .entity
            .merge_data_quiet(host, data)
            .map_err(|error| format!("{error:?}"))
            .and_then(|_| table::save_knowledge(host, self.owner, self.known));
        if let Err(why) = &saved {
            log_later(ConsoleLevel::Warn, format!("a link did nothing: {why}"));
        }
        saved.is_ok()
    }
}

/// What a hopper or a pipe sees of a link: first the item it sells, as many as its owner can pay,
/// then empty places that burn what goes in.
pub struct LinkItems {
    tier: &'static ExpandedLink,
    at: BlockSide,
}

impl LinkItems {
    /// What one of `resource` is worth here. An item that is more than its kind says, enchanted,
    /// renamed, worn or full, is not taken: that would be lost.
    pub fn worth(host: &dyn Host, resource: &ItemResource) -> Option<u64> {
        let stack = resource.as_stack();
        let bare = stack
            .components()
            .is_none_or(|parts| parts.as_nbt().is_empty());
        bare.then(|| unit_value(host, stack)).flatten()
    }

    fn deal(&self, host: &mut dyn ServerHost) -> Option<Deal> {
        Deal::at(host, self.at.level, self.at.pos)
    }
}

impl ResourceHandler<ItemResource> for LinkItems {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        self.tier.slots
    }

    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        if index != 0 || self.amount(host, index) == 0 {
            return None;
        }
        let (item, _) = self.deal(host)?.sold_item(&*host)?;
        Some(ItemResource::of(&ItemStack::of(item)))
    }

    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        let deal = (index == 0).then(|| self.deal(host)).flatten();
        deal.map_or(0, |deal| {
            let value = deal.sold_item(&*host).map_or(0, |(_, value)| value);
            rules::affordable(&deal.known, value, deal.left(SOLD, self.tier.items))
        })
    }

    fn capacity(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> u32 {
        if index > 0 && index < self.tier.slots && Self::worth(&*host, resource).is_some() {
            self.tier.items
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
        if index == 0 || index >= self.tier.slots {
            return 0;
        }
        let (Some(value), Some(mut deal)) = (Self::worth(&*host, resource), self.deal(host)) else {
            return 0;
        };
        let count = amount.min(deal.left(BOUGHT, self.tier.items));
        if count == 0 {
            return 0;
        }
        let id = resource.item().id(&*host).to_string();
        rules::learn(&mut deal.known, &id, value.saturating_mul(count.into()));
        if deal.close(host, BOUGHT, count) {
            count
        } else {
            0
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
        let Some(mut deal) = (index == 0).then(|| self.deal(host)).flatten() else {
            return 0;
        };
        let Some((item, value)) = deal.sold_item(&*host) else {
            return 0;
        };
        if !resource.matches(&ItemStack::of(item)) {
            return 0;
        }
        let wanted = amount.min(deal.left(SOLD, self.tier.items));
        let count = rules::affordable(&deal.known, value, wanted);
        if count > 0 && rules::pay(&mut deal.known, value, count) && deal.close(host, SOLD, count) {
            count
        } else {
            0
        }
    }
}

/// The fluid of the bucket it sells, for pipes: nothing goes in.
struct LinkFluid {
    tier: &'static ExpandedLink,
    at: BlockSide,
}

impl LinkFluid {
    /// The deal, the fluid, its price, and how much of `wanted` can come out now.
    fn deal(&self, host: &mut dyn ServerHost, wanted: u32) -> Option<(Deal, FluidKey, u128, u32)> {
        let deal = Deal::at(host, self.at.level, self.at.pos)?;
        let (fluid, each) = deal.sold_fluid(&*host, self.tier)?;
        let wanted = wanted.min(deal.left(POURED, self.tier.fluid));
        let most = fluid_affordable(deal.known.emc, each, wanted);
        Some((deal, fluid, each, most))
    }
}

impl ResourceHandler<FluidResource> for LinkFluid {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        1
    }

    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<FluidResource> {
        let (_, fluid, _, most) = (index == 0).then(|| self.deal(host, u32::MAX)).flatten()?;
        (most > 0).then(|| FluidResource::of(&FluidStack::new(fluid, 1)))
    }

    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        let deal = (index == 0).then(|| self.deal(host, u32::MAX)).flatten();
        deal.map_or(0, |(_, _, _, most)| most)
    }

    fn capacity(&self, _host: &mut dyn ServerHost, _index: usize, _of: &FluidResource) -> u32 {
        0
    }

    fn insert(
        &self,
        _host: &mut dyn ServerHost,
        _tx: &Transaction,
        _index: usize,
        _resource: &FluidResource,
        _amount: u32,
    ) -> u32 {
        0
    }

    fn extract(
        &self,
        host: &mut dyn ServerHost,
        _tx: &Transaction,
        index: usize,
        resource: &FluidResource,
        amount: u32,
    ) -> u32 {
        let deal = (index == 0).then(|| self.deal(host, amount)).flatten();
        let Some((mut deal, fluid, each, most)) = deal else {
            return 0;
        };
        if most == 0 || !resource.matches(&FluidStack::new(fluid, 1)) {
            return 0;
        }
        let price = (each * u128::from(most)).div_ceil(FLUID_PARTS);
        deal.known.emc = deal.known.emc.saturating_sub(price);
        if deal.close(host, POURED, most) {
            most
        } else {
            0
        }
    }
}

/// The block and its tick.
pub struct Link(pub &'static ExpandedLink);

#[mod_api::horizon_part]
impl BlockPart for Link {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        placed(host, event);
    }

    fn use_item_on(
        &self,
        host: &mut dyn ServerHost,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let click = event.click;
        let level = host.player(click.player)?.level(&*host)?;
        if let Ok(mut orders) = ORDERS.lock() {
            // Those of a link that ticks no more would stay for ever.
            if orders.len() >= 64 {
                orders.remove(0);
            }
            orders.push(Order {
                level,
                pos: click.pos,
                player: click.player,
                hand: click.hand,
            });
        }
        Some(InteractionResult::Success)
    }
}

impl Link {
    fn work(&self, host: &dyn Host, event: &mut BlockEntityTickEvent<'_>, place: Place) -> Did {
        let nbt = &event.entity.nbt;
        let (owner, before) = (owner(nbt), read_emc(nbt));
        let (given, due, used) = flow::of(place, |me| {
            let (given, due) = (me.take(), me.second());
            me.used = if due { given } else { me.used + given };
            (given, due, me.used)
        });
        let mut emc = before.saturating_add(given);
        if owner.is_some_and(|owner| deposit(host, owner, emc)) {
            emc = 0;
        }
        // One whose owner is away keeps a second's worth for them.
        let most = if owner.is_some() { self.0.emc } else { 0 };
        flow::of(place, |me| me.holds(used.max(emc), most));
        let counted = due && COUNTS.iter().any(|name| count(nbt, name) > 0);
        if emc == before && !counted {
            return if used > 0 { Did::Unseen } else { Did::Nothing };
        }
        let nbt = &mut event.entity.nbt;
        if counted {
            for name in COUNTS {
                nbt.remove(&name.into());
            }
        }
        nbt.insert("emc".into(), long(emc));
        Did::Changed
    }

    /// A player's click (`BlockEntityEMCLink.handleActivation`).
    fn clicked(&self, host: &mut dyn ServerHost, order: &Order, entity: BlockEntityRef) {
        let by = order.player;
        if !is_theirs(host, entity, by) {
            return;
        }
        let (Some(player), Some(deal)) = (
            host.player(by),
            Deal::at(host, order.level, order.pos).filter(|deal| deal.owner == by),
        ) else {
            return;
        };
        let Some(slot) = powers::hand_slot(&*host, player, order.hand) else {
            return;
        };
        let held = powers::in_slot(&*host, player, slot);
        let sneaks = player.entity().is_shift_key_down(&*host) == Some(true);
        let target = read_target(&deal.data);
        let (Some(target), false) = (&target, sneaks && held.is_none()) else {
            let Some(shown) = held else {
                if target.is_some() {
                    set_target(host, entity, "");
                    say(host, by, "red", "link.cleared", vec![]);
                } else {
                    say(host, by, "red", "link.not_set", vec![]);
                }
                return;
            };
            let id = shown.item().id(&*host).to_string();
            if server_value(&id).is_none() {
                say(host, by, "red", "no_value", vec![]);
                return;
            }
            set_target(host, entity, &id);
            let name = item_name(&*host, shown.item());
            say(host, by, "green", "link.set", vec![name]);
            return;
        };
        let Some((item, value)) = deal.sold_item(&*host) else {
            say(host, by, "red", "no_value", vec![]);
            return;
        };
        let carries = |id: &str| {
            let held = held.as_ref().map(|stack| stack.item().id(&*host));
            held.is_some_and(|held| *held == *id)
        };
        let refused = if carries("minecraft:bucket") && host.bucket_fluid(item).is_some() {
            self.fill(host, order, deal, (player, slot), held.as_ref())
        } else if held.is_none() || carries(target) {
            self.sell(host, order, deal, player, (item, value))
        } else {
            Err(("link.empty_hand", vec![]))
        };
        if let Err((key, with)) = refused {
            say(host, by, "red", key, with);
        }
    }

    /// A stack of what it sells, at the player's feet, who picks it up at once.
    fn sell(
        &self,
        host: &mut dyn ServerHost,
        order: &Order,
        mut deal: Deal,
        player: PlayerRef,
        (item, value): (ItemKey, u64),
    ) -> Result<(), Refusal> {
        let left = deal.left(SOLD, self.0.items);
        if left == 0 {
            return Err(("link.wait", vec![]));
        }
        let most = host.max_stack_size(item).unwrap_or(64).max(1);
        let count = rules::affordable(&deal.known, value, left.min(most));
        let Some(stack) = ItemStack::new(item, count).filter(|_| count > 0) else {
            return Err(("link.too_dear", vec![emc_text(value)]));
        };
        let _ = host.transaction(|host, _| {
            let sold = rules::pay(&mut deal.known, value, count)
                && hand_over(host, player, order.level, stack)
                && deal.close(host, SOLD, count);
            if sold { Ok(()) } else { Err(()) }
        });
        Ok(())
    }

    /// Fills one bucket of those in the hand.
    fn fill(
        &self,
        host: &mut dyn ServerHost,
        order: &Order,
        mut deal: Deal,
        (player, slot): (PlayerRef, u32),
        held: Option<&ItemStack>,
    ) -> Result<(), Refusal> {
        if deal.left(POURED, self.0.fluid) < BUCKET {
            return Err(("link.wait", vec![]));
        }
        let (Some((item, value)), Some(held)) = (deal.sold_item(&*host), held) else {
            return Ok(());
        };
        let bucket = server_value("minecraft:bucket").unwrap_or(0);
        let price = fluid_price(value, bucket, self.0.efficiency, BUCKET);
        if deal.known.emc < price {
            return Err(("link.too_dear", vec![emc_text(price)]));
        }
        deal.known.emc -= price;
        let full = ItemStack::of(item);
        let rest = held.clone().shrink(1);
        let _ = host.transaction(|host, _| {
            let filled = if rest.is_none() {
                player.set_inventory_slot(host, slot, Some(full)).is_ok()
            } else {
                player.set_inventory_slot(host, slot, rest).is_ok()
                    && hand_over(host, player, order.level, full)
            };
            if filled && deal.close(host, POURED, BUCKET) {
                Ok(())
            } else {
                Err(())
            }
        });
        Ok(())
    }
}

/// Why a link does nothing: the words, and what goes in them.
type Refusal = (&'static str, Vec<Text>);

fn item_name(host: &dyn Host, item: ItemKey) -> Text {
    let name = host.hover_name_text(&ItemStack::of(item));
    name.unwrap_or_else(|_| Text::literal(item.id(host).to_string()))
}

fn hand_over(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    level: LevelRef,
    stack: ItemStack,
) -> bool {
    let Some([x, y, z]) = player.entity().position(&*host) else {
        return false;
    };
    matches!(level.spawn_item(host, x, y, z, stack, 0), Ok(Some(_)))
}

/// Merging can't take a name away: an empty one is none.
fn set_target(host: &mut dyn ServerHost, entity: BlockEntityRef, id: &str) {
    let data: Compound = [("target".into(), Tag::String(id.into()))].into();
    if let Err(error) = entity.merge_data_quiet(host, data) {
        log_later(
            ConsoleLevel::Warn,
            format!("a link kept its item: {error:?}"),
        );
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for Link {
    fn block_entity_ticks(&self, _host: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        hurried(host, event, |host, event, place| {
            self.work(&*host, event, place)
        });
    }

    fn block_entity_tick_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut BlockEntityTickPostEvent<'_>,
    ) {
        let Some((level, (_, pos))) = ticked(&*host, event.entity) else {
            return;
        };
        let mine: Vec<Order> = ORDERS
            .lock()
            .map(|mut orders| {
                orders
                    .extract_if(.., |order| order.pos == pos && order.level == level)
                    .collect()
            })
            .unwrap_or_default();
        for order in mine {
            self.clicked(host, &order, event.entity);
        }
    }
}

/// Whether the block at `pos` is a link, for the player's own game: it takes the click, and the
/// block in hand is not placed.
pub fn is_link(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    let state = level.block_state(host, pos);
    let links = BLOCKS.get();
    state.is_some_and(|state| links.is_some_and(|links| links.contains(&state.block())))
}

pub fn register(registrar: &mut dyn Registrar) {
    let mut blocks = Vec::new();
    for tier in &LINKS {
        let block = registrar.block_key(&format!("{NS}:{}", tier.name));
        blocks.push(block);
        let kind = registrar
            .block_entity_type(tier.name)
            .blocks(&[tier.name])
            .build();
        registrar.block_entity_capability(&ITEMS, &kind, move |_, at| {
            Some(Box::new(LinkItems { tier, at }))
        });
        registrar.block_entity_capability(&FLUIDS, &kind, move |_, at| {
            Some(Box::new(LinkFluid { tier, at }))
        });
        if let Err(error) = registrar.block_entity_part(&kind, Link(tier)) {
            log_later(
                ConsoleLevel::Warn,
                format!("{} part refused: {error:?}", tier.name),
            );
        }
    }
    let _ = BLOCKS.set(blocks);
}

pub fn forget_all() {
    if let Ok(mut orders) = ORDERS.lock() {
        orders.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fluid_costs_its_bucket_less_the_empty_one() {
        // A lava bucket of 832 EMC, an empty one of 768.
        assert_eq!(fluid_price(832, 768, 100, 1000), 64);
        assert_eq!(fluid_price(832, 768, 100, 1), 1);
        assert_eq!(fluid_price(832, 768, 0, 1000), 832);
        assert_eq!(fluid_price(832, 768, 50, 1000), 448);
        // Water is free of charge at the last link alone.
        assert_eq!(fluid_price(768, 768, 100, 1000), 0);
        assert_eq!(fluid_price(768, 768, 90, 1000), 77);
        let each = fluid_rate(832, 768, 100);
        assert_eq!(fluid_affordable(64, each, 4000), 1000);
        assert_eq!(fluid_affordable(63, each, 4000), 984);
        assert_eq!(fluid_affordable(u128::MAX, each, 4000), 4000);
        assert_eq!(fluid_affordable(0, 0, 4000), 4000);
    }
}
