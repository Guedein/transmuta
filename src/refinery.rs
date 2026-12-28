//! Project Expansion's EMC refinery: with EMC it makes ianthium ore, and raw ianthium, into
//! ingots. It has a store, filled by a star in it or by what is beside it.

use std::collections::HashMap;

use super::*;

pub const NAME: &str = "emc_refinery";
/// The most EMC it holds.
const ROOM: u64 = 1_000_000;
/// The ticks an ingot takes.
const TICKS: u32 = 100;
const RESULT: &str = "transmuta:ianthium_ingot";
/// What it refines, by tag, and the EMC an ingot costs then.
const REFINES: [(&str, u64); 2] = [("c:ores/ianthium", 96), ("c:raw_materials/ianthium", 64)];
const INPUT: usize = 0;
const OUTPUT: usize = 1;
const STAR: usize = 2;

static COSTS: RwLock<Option<HashMap<ItemKey, u64>>> = RwLock::new(None);

/// Reads what can be refined.
pub fn learn(host: &dyn Host) {
    let mut costs = HashMap::new();
    for (tag, cost) in REFINES {
        let items = tag_members(host, tag);
        costs.extend(
            items
                .iter()
                .filter_map(|id| Some((item_key(host, id)?, cost))),
        );
    }
    if let Ok(mut slot) = COSTS.write() {
        *slot = Some(costs);
    }
}

/// For the tests: `items` are what can be refined, with what each costs.
#[cfg(test)]
pub fn know(items: impl IntoIterator<Item = (ItemKey, u64)>) {
    *COSTS.write().unwrap() = Some(items.into_iter().collect());
}

fn cost(item: ItemKey) -> Option<u64> {
    COSTS.read().ok()?.as_ref()?.get(&item).copied()
}

fn takes(slot: usize, stack: &ItemStack) -> bool {
    match slot {
        INPUT => cost(stack.item()).is_some(),
        STAR => klein::held(stack).is_some(),
        _ => false,
    }
}

/// What the tick after `done` of them costs, of `all` for the whole ingot.
fn due(all: u64, done: u32) -> u64 {
    let paid = |ticks: u32| (all * u64::from(ticks)).div_ceil(TICKS.into());
    paid(done + 1) - paid(done)
}

fn number(nbt: &Compound, name: &str) -> i64 {
    match nbt.get(&name.into()) {
        Some(Tag::Long(n)) => *n,
        _ => 0,
    }
}

pub struct Refinery;

#[mod_api::horizon_part]
impl BlockPart for Refinery {}

impl Refinery {
    fn work(host: &dyn Host, event: &mut BlockEntityTickEvent<'_>, place: Place) -> Did {
        let entity = &*event.entity;
        if entity.items.len() <= STAR {
            return Did::Nothing;
        }
        let before = read_emc(&entity.nbt);
        let was = u32::try_from(number(&entity.nbt, "progress")).unwrap_or(0);
        let last = number(&entity.nbt, "refining");
        let mut given = flow::of(place, flow::Machine::take);
        let mut emc = before;
        let mut star = entity.items[STAR].clone();
        let all = entity.items[INPUT]
            .as_ref()
            .and_then(|stack| cost(stack.item()));
        let result = item_key(host, RESULT);
        let room = match (&entity.items[OUTPUT], result) {
            (_, None) => false,
            (None, _) => true,
            (Some(out), Some(result)) => {
                out.item() == result && out.count() < facts::of(host, result).stacks
            }
        };
        let mut progress = was;
        let mut made = false;
        if let Some(all) = all.filter(|_| room) {
            // Something else than the last time starts from nothing.
            if i64::try_from(all) != Ok(last) {
                progress = 0;
            }
            let due = due(all, progress);
            let mut left = due - due.min(given);
            let filled = star.as_ref().and_then(|star| klein::draw(star, left));
            left -= filled.as_ref().map_or(0, |(_, got)| *got);
            if left <= emc {
                given -= due.min(given);
                if let Some((after, _)) = filled {
                    star = Some(after);
                }
                emc -= left;
                progress += 1;
            }
            if progress >= TICKS {
                progress = 0;
                made = true;
            }
        } else {
            progress = 0;
        }
        let lit = made || progress > was;
        emc = (emc + given).min(ROOM);
        if let Some((after, got)) = star.as_ref().and_then(|star| klein::draw(star, ROOM - emc)) {
            star = Some(after);
            emc += got;
        }
        flow::of(place, |me| me.holds(emc, ROOM));
        let mut data = Vec::with_capacity(6);
        push_parts(&mut data, emc);
        data.push((progress * 24).div_ceil(TICKS) as i32);
        data.push(i32::try_from(all.unwrap_or(0)).unwrap_or(0));
        let same = emc == before
            && progress == was
            && star == entity.items[STAR]
            && data == entity.data
            && lit == (number(&entity.nbt, "lit") != 0);
        if same {
            return Did::Nothing;
        }
        let fields = &mut *event.entity;
        if made && let Some(result) = result {
            let input = &mut fields.items[INPUT];
            *input = input.take().and_then(|stack| stack.shrink(1));
            match &mut fields.items[OUTPUT] {
                Some(out) => {
                    let _ = out.grow(1);
                }
                out => *out = Some(ItemStack::of(result)),
            }
        }
        fields.items[STAR] = star;
        let refining = all.map_or(0, |all| i64::try_from(all).unwrap_or(0));
        for (name, value) in [
            ("progress", i64::from(progress)),
            ("refining", refining),
            ("lit", i64::from(lit)),
        ] {
            fields.nbt.insert(name.into(), Tag::Long(value));
        }
        fields.nbt.insert("emc".into(), long(emc));
        fields.data = data;
        Did::Changed
    }
}

const GAUGE: [f32; 4] = [11.0, 17.0, 10.0, 32.0];
const ARROW: [f32; 2] = [79.0, 35.0];

#[mod_api::horizon_part]
impl BlockEntityPart for Refinery {
    fn block_entity_ticks(&self, _host: &dyn Host, event: &mut BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        hurried(host, event, |host, event, place| {
            Self::work(&*host, event, place)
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
        let data = event.entity.data(&*host).unwrap_or_default();
        let lit = if number(&data, "lit") != 0 {
            "true"
        } else {
            "false"
        };
        let states = host.block_states();
        if event.state.property(&states, "lit").ok().flatten() != Some(lit)
            && let Ok(state) = event.state.with(&states, "lit", lit)
        {
            grid::set(host, level, pos, state);
        }
    }

    fn can_place_item(&self, event: &mut CanPlaceItemEvent<'_>) -> Option<bool> {
        Some(takes(event.slot as usize, event.stack))
    }

    fn screen(&self, _host: &dyn Host, _event: &mut ScreenEvent<'_>) -> Option<Screen> {
        Some(Screen {
            width: 176.0,
            height: 166.0,
            slots: vec![slot(56.0, 35.0), slot(116.0, 35.0), slot(8.0, 53.0)],
            inventory_y: 84.0,
            inventory_x: 8.0,
            own_labels: true,
            ..Default::default()
        })
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut ScreenDrawEvent<'_>) {
        const DARK: u32 = 0xFF40_4040;
        let [left, top] = event.origin;
        let draw = &mut *event.draw;
        let title = host
            .translate(&format!("block.{NS}.{NAME}"))
            .unwrap_or_default();
        draw.text(&title, [left + 8.0, top + 6.0], DARK, false);
        let words = |key: &str, emc: u64| {
            let words = host.translate(&format!("{NS}.horizon.refinery.{key}"));
            let words = words.unwrap_or_default();
            words.replace("%1$s", &table::emc_words(host, emc))
        };
        let emc = read_parts(event.data, 0);
        let [x, y, w, h] = GAUGE;
        let [x, y] = [left + x, top + y];
        draw.fill([x - 1.0, y - 1.0, w + 2.0, h + 2.0], 0xFF37_3737);
        draw.fill([x, y, w, h], 0xFF1C_1C22);
        let part = (emc.min(ROOM) as f64 / ROOM as f64) as f32 * h;
        if part > 0.0 {
            let part = part.max(1.0);
            draw.fill_gradient([x, y + h - part, w, part], 0xFFE0_70FF, 0xFF70_20C0);
        }
        draw.text(
            &words("stored", emc),
            [left + 30.0, top + 20.0],
            DARK,
            false,
        );
        let price = event.data.get(5).copied().unwrap_or(0);
        if let Ok(price @ 1..) = u64::try_from(price) {
            draw.text(
                &words("cost", price),
                [left + 30.0, top + 58.0],
                DARK,
                false,
            );
        }
        let done = event.data.get(4).copied().unwrap_or(0).clamp(0, 24) as f32;
        for [x, y, w, h] in furnace::arrow_shape() {
            let at = [left + ARROW[0] + x, top + ARROW[1] + y];
            draw.fill([at[0], at[1], w, h], 0xFF8B_8B8B);
            let far = (done - x).min(w);
            if far > 0.0 {
                draw.fill([at[0], at[1], far, h], 0xFFA0_40E0);
            }
        }
    }
}

struct RefineryMenu;

#[mod_api::horizon_part]
impl MenuPart for RefineryMenu {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main || event.slot > STAR {
            return;
        }
        if COSTS.read().is_ok_and(|costs| costs.is_none()) {
            learn(host);
        }
        if !takes(event.slot, event.stack) {
            event.may_place = false;
        }
    }
}

pub fn register(registrar: &mut dyn Registrar) {
    registrar.menu_part(&format!("{NS}:{NAME}"), RefineryMenu);
    let all = vec![INPUT, OUTPUT, STAR];
    register_machine(
        registrar,
        NAME,
        all,
        vec![INPUT, STAR],
        vec![OUTPUT],
        Refinery,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ingot_costs_what_its_ticks_add_up_to() {
        for (_, all) in REFINES {
            let ticks: Vec<u64> = (0..TICKS).map(|done| due(all, done)).collect();
            assert_eq!(ticks.iter().sum::<u64>(), all);
            assert!(ticks.iter().all(|tick| *tick <= 1));
        }
    }
}
