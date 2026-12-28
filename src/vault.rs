//! Project Expansion's sixteen Advanced Alchemical Chests: each opens the alchemical bag of its
//! colour of the player who placed it. A hopper beside it reaches the bag too.

use mod_api::*;

use super::bags::{self, COLORS, Held};
use super::*;

const SIGNAL: &str = "signal";
/// How often a chest reads how full its bag is, in ticks.
const EVERY: u32 = 10;

static BLOCKS: OnceLock<Vec<BlockKey>> = OnceLock::new();
static NAMES: OnceLock<Vec<String>> = OnceLock::new();

fn name(color: usize) -> String {
    format!("{}_advanced_alchemical_chest", COLORS[color])
}

/// The blocks' names, by colour.
pub fn names() -> impl Iterator<Item = &'static str> {
    let names = NAMES.get_or_init(|| (0..COLORS.len()).map(name).collect());
    names.iter().map(String::as_str)
}

/// The colour of the chest `block` is.
pub fn color(block: BlockKey) -> Option<usize> {
    BLOCKS.get()?.iter().position(|key| *key == block)
}

/// The colour and the owner of the chest at `pos`.
pub fn chest_at(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<(usize, u128)> {
    let color = color(level.block_state(host, pos)?.block())?;
    let data = host.block_entity(level, pos)?.data(host)?;
    Some((color, flower::owner(&data)?))
}

/// The bag `stack` used on a chest by a player who sneaks gives the chest its colour. None when
/// there is no chest there.
pub fn recolor(
    host: &mut dyn ServerHost,
    uuid: u128,
    pos: [i32; 3],
    to: usize,
) -> Option<InteractionResult> {
    let player = host.player(uuid)?;
    let level = player.level(&*host)?;
    let old = level.block_state(&*host, pos)?;
    let from = color(old.block())?;
    if from == to {
        return Some(InteractionResult::Consume);
    }
    let entity = host.block_entity(level, pos)?;
    if player.may_build(&*host) != Some(true)
        || player.may_interact(&*host, pos) != Some(true)
        || !flower::is_theirs(host, entity, uuid)
    {
        return Some(InteractionResult::Fail);
    }
    let new = upgrader::alike(&*host, old, &format!("{NS}:{}", name(to)))?;
    if !upgrader::swap(host, level, pos, old, new) {
        return Some(InteractionResult::Fail);
    }
    let bag = Text::translate(format!("item.{NS}.{}_alchemical_bag", COLORS[to]), vec![]);
    flower::say(host, uuid, "green", "chest.color", vec![bag]);
    let middle = pos.map(|v| f64::from(v) + 0.5);
    let _ = level.play_sound(
        host,
        "minecraft:item.dye.use",
        middle,
        SoundSource::Blocks,
        1.0,
        1.0,
    );
    Some(InteractionResult::SuccessServer)
}

struct Vault;

#[mod_api::horizon_part]
impl BlockPart for Vault {
    fn state_for_placement(
        &self,
        level: &dyn LevelHost,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        lids::placed(level, event).map(Some)
    }

    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        flower::placed(host, event);
    }

    fn use_without_item(
        &self,
        host: &mut dyn ServerHost,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let (uuid, pos) = (event.click.player, event.click.pos);
        let level = host.player(uuid)?.level(&*host)?;
        let Some((color, owner)) = chest_at(&*host, level, pos) else {
            // Nobody placed it: it is of the first who opens it.
            let entity = host.block_entity(level, pos)?;
            flower::claim(host, entity, uuid);
            return Some(InteractionResult::SuccessServer);
        };
        if host.player(owner).is_none() {
            let data = host.block_entity(level, pos)?.data(&*host)?;
            let name = Text::literal(flower::owner_name(&data));
            flower::say(host, uuid, "red", "chest.away", vec![name]);
            return Some(InteractionResult::Fail);
        }
        bags::open_chest(host, uuid, owner, color, pos)
    }

    fn has_analog_output(&self, _level: &dyn LevelHost, event: &mut HasAnalogOutputEvent) {
        event.output = true;
    }

    fn analog_output(&self, level: &dyn LevelHost, event: &mut AnalogOutputEvent) {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let data = level.block_entity_data_at(pos);
        event.output = data.map_or(0, |data| signal(&data));
    }
}

fn signal(data: &Compound) -> i32 {
    match data.get(&SIGNAL.into()) {
        Some(Tag::Byte(n)) => i32::from(*n),
        _ => 0,
    }
}

#[mod_api::horizon_part]
impl BlockEntityPart for Vault {
    fn block_entity_ticks(&self, _host: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, _host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let lid = lids::tick(event);
        // How full it is was read after its last tick.
        let owner = flower::owner(&event.entity.nbt);
        let seen = event.entity.nbt.get(&"bag".into()).cloned();
        let now = match (owner, seen) {
            (Some(owner), Some(Tag::Byte(color))) => bags::fullness(owner, color as usize),
            _ => None,
        };
        let changed = now.is_some_and(|now| now != signal(&event.entity.nbt));
        if let Some(now) = now.filter(|_| changed) {
            let now = Tag::Byte(now as i8);
            event.entity.nbt.insert(SIGNAL.into(), now);
        }
        if !lid && !changed {
            *event.reply = BlockEntityTickReply::Unchanged;
        }
    }

    fn block_entity_tick_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut BlockEntityTickPostEvent<'_>,
    ) {
        lids::tick_post(host, event.entity);
        if !SERVER_TICKS.load(Ordering::Relaxed).is_multiple_of(EVERY) {
            return;
        }
        let (Some(color), Some(data)) = (color(event.state.block()), event.entity.data(&*host))
        else {
            return;
        };
        let mark = Tag::Byte(color as i8);
        if data.get(&"bag".into()) != Some(&mark) {
            let _ = event
                .entity
                .merge_data_quiet(host, [("bag".into(), mark)].into());
        }
        // Read once, then known: whatever writes the bag says how full it is.
        if let Some(owner) = flower::owner(&data)
            && bags::fullness(owner, color).is_none()
            && host.player(owner).is_some()
        {
            bags::active(host, owner, color);
        }
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        Some(lids::update_tag(event))
    }

    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        if let Some(color) = color(event.state.block()) {
            lids::submit(host, event, &name(color));
        }
    }
}

/// The slots of the bag a chest opens, for hoppers and pipes.
struct Slots(Option<(usize, u128)>);

impl Slots {
    fn seen(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemStack> {
        let (color, owner) = self.0?;
        bags::peek(host, owner, color, index)
    }
}

impl ResourceHandler<ItemResource> for Slots {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        match self.0 {
            Some((_, owner)) if host.player(owner).is_some() => bags::SLOTS,
            _ => 0,
        }
    }

    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        self.seen(host, index).map(|stack| ItemResource::of(&stack))
    }

    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.seen(host, index).map_or(0, |stack| stack.count())
    }

    fn capacity(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> u32 {
        if index >= self.size(host) {
            return 0;
        }
        resource
            .to_stack(1)
            .and_then(|stack| host.max_stack_size(stack.item()))
            .unwrap_or(0)
    }

    fn insert(
        &self,
        host: &mut dyn ServerHost,
        _tx: &Transaction,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> u32 {
        // One look, kept for the whole tick, before the bag is read again.
        let here = self.seen(host, index);
        if here.is_some_and(|here| !resource.matches(&here)) {
            return 0;
        }
        self.change(host, index, |host, slot| put(host, slot, resource, amount))
    }

    fn insert_any(
        &self,
        host: &mut dyn ServerHost,
        _tx: &Transaction,
        resource: &ItemResource,
        amount: u32,
    ) -> u32 {
        match (self.0, resource.to_stack(amount)) {
            (Some((color, owner)), Some(stack)) => bags::insert_outside(host, owner, color, stack),
            _ => 0,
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
        let here = self.seen(host, index);
        if !here.is_some_and(|here| resource.matches(&here)) {
            return 0;
        }
        self.change(host, index, |_, slot| take(slot, resource, amount))
    }
}

impl Slots {
    fn change(
        &self,
        host: &mut dyn ServerHost,
        index: usize,
        how: impl FnOnce(&dyn Host, &mut Option<ItemStack>) -> u32,
    ) -> u32 {
        let Some((color, owner)) = self.0 else {
            return 0;
        };
        bags::change_slot(host, owner, color, index, how)
    }
}

/// Puts up to `amount` of `resource` in `slot`: how many went in.
fn put(host: &dyn Host, slot: &mut Option<ItemStack>, resource: &ItemResource, amount: u32) -> u32 {
    let Some(stack) = resource.to_stack(1).map(|stack| Held::of(host, stack)) else {
        return 0;
    };
    let have = match slot {
        Some(here) if !here.is_stackable_with(&stack.stack) => return 0,
        Some(here) => here.count(),
        None => 0,
    };
    let moved = amount.min(clicks::Stack::max(&stack).saturating_sub(have));
    if moved > 0 {
        *slot = Some(clicks::Stack::with(&stack, have + moved).stack);
    }
    moved
}

/// Takes up to `amount` of `resource` out of `slot`: how many came out.
fn take(slot: &mut Option<ItemStack>, resource: &ItemResource, amount: u32) -> u32 {
    let Some(here) = slot.as_ref().filter(|here| resource.matches(here)) else {
        return 0;
    };
    let moved = amount.min(here.count());
    *slot = slot.take().and_then(|here| here.shrink(moved));
    moved
}

pub fn tooltip(id: &str, lines: &mut Vec<(Text, u32)>) {
    if id.ends_with("_advanced_alchemical_chest") && id.starts_with(NS) {
        for (color, key) in [("gray", "chest"), ("green", "chest.color")] {
            let line = Text::translate(format!("tooltip.{NS}.{key}"), vec![]);
            lines.push((plain(color, line), u32::MAX));
        }
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    let blocks: Vec<&str> = names().collect();
    let keys = blocks
        .iter()
        .map(|name| registrar.block_key(&format!("{NS}:{name}")));
    let _ = BLOCKS.set(keys.collect());
    let kind = registrar
        .block_entity_type("advanced_alchemical_chest")
        .blocks(&blocks)
        .build();
    if let Err(error) = registrar.block_entity_part(&kind, Vault) {
        log_later(
            ConsoleLevel::Warn,
            format!("the coloured chests' part refused: {error:?}"),
        );
    }
    registrar.block_entity_capability(&ITEMS, &kind, |host, at| {
        let chest = chest_at(&*host, at.level, at.pos);
        Some(Box::new(Slots(chest)) as Box<dyn ResourceHandler<ItemResource>>)
    });
}

#[cfg(test)]
mod tests {
    use super::super::fake::play;
    use super::*;

    #[test]
    fn a_hopper_reaches_the_bag_of_the_owner() {
        play(0x7AB_0300, |game| {
            let slots = Slots(Some((3, game_owner(game))));
            let cobble = ItemResource::of(&game.stack("minecraft:cobblestone", 1));
            let dirt = ItemResource::of(&game.stack("minecraft:dirt", 1));
            let tx =
                |game: &mut super::super::fake::Game,
                 what: &dyn Fn(&mut dyn ServerHost, &Transaction) -> u32| {
                    game.transaction(|host, tx| Ok::<_, String>(what(host, tx)))
                        .unwrap()
                };
            assert_eq!(slots.size(game), bags::SLOTS);
            let put = |n, what: ItemResource, count| {
                move |host: &mut dyn ServerHost, tx: &Transaction| {
                    slots_of(host).insert(host, tx, n, &what, count)
                }
            };
            assert_eq!(tx(game, &put(5, cobble.clone(), 40)), 40);
            assert_eq!(tx(game, &put(5, cobble.clone(), 40)), 24);
            assert_eq!(tx(game, &put(5, dirt, 1)), 0);
            assert_eq!(slots.amount(game, 5), 64);
            let out = |host: &mut dyn ServerHost, tx: &Transaction| {
                slots_of(host).extract(host, tx, 5, &cobble, 100)
            };
            assert_eq!(tx(game, &out), 64);
            assert!(slots.resource(game, 5).is_none());
            // An undone move leaves the bag as it was.
            let undone = game.transaction(|host, tx| {
                assert_eq!(put(5, cobble.clone(), 7)(host, tx), 7);
                Err::<(), String>("undone".into())
            });
            assert!(undone.is_err());
            assert!(bags::read(game, 0x7AB_0300, 3).unwrap()[5].is_none());
            // Nobody's chest, or that of a player who is away, has no slots.
            assert_eq!(Slots(None).size(game), 0);
            assert_eq!(Slots(Some((3, 9))).size(game), 0);
        });
    }

    fn game_owner(game: &super::super::fake::Game) -> u128 {
        game.uuid
    }

    fn slots_of(_host: &mut dyn ServerHost) -> Slots {
        Slots(Some((3, 0x7AB_0300)))
    }
}
