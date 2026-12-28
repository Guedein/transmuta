//! A game for the tests: one player with their inventory, their hand and one open menu. It moves
//! items as Horizon does (`native_item_places.rs`, build 0342a42), and panics at whatever else is
//! asked of it. Its transactions really put everything back.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError};

use mod_api::__private::game::{BackendMutRefOf, BackendRefOf, menu_ref};
use mod_api::prelude::*;
use mod_api::testing::{FakeHost, FakeJournal, with_parts_scope};
use mod_api::*;

use super::{Mod, NS, SERVER_VALUES, eye, gem, item_key, klein, pedestal};

/// The items there are: how many stack, how much they wear, and their EMC.
const ITEMS: [(&str, i32, i32, Option<u64>); 70] = [
    ("minecraft:cobblestone", 64, 0, Some(1)),
    ("minecraft:stone", 64, 0, Some(1)),
    ("minecraft:ender_pearl", 16, 0, Some(1024)),
    ("minecraft:diamond", 64, 0, Some(8192)),
    ("minecraft:diamond_pickaxe", 1, 1561, Some(24_592)),
    ("transmuta:infinite_fuel", 1, 0, Some(2_229_512)),
    ("transmuta:infinite_steak", 1, 0, Some(2_229_000)),
    ("transmuta:knowledge_sharing_book", 1, 0, None),
    ("transmuta:matter_upgrader", 1, 0, None),
    ("minecraft:dirt", 64, 0, Some(1)),
    ("minecraft:shulker_box", 1, 0, Some(2624)),
    ("minecraft:bundle", 1, 0, Some(76)),
    ("minecraft:bedrock", 64, 0, None),
    ("transmuta:transmutation_tablet", 1, 0, Some(2_228_488)),
    // Worth nothing here, though its recipe gives it a value in the game.
    ("transmuta:tome", 1, 0, None),
    ("transmuta:klein_star_ein", 1, 0, Some(24_576)),
    ("transmuta:klein_star_zwei", 1, 0, Some(98_304)),
    ("transmuta:klein_star_drei", 1, 0, Some(393_216)),
    ("transmuta:klein_star_vier", 1, 0, Some(1_572_864)),
    ("transmuta:klein_star_sphere", 1, 0, Some(6_291_456)),
    ("transmuta:klein_star_omega", 1, 0, Some(25_165_824)),
    ("transmuta:magnum_star_ein", 1, 0, Some(100_663_296)),
    ("transmuta:magnum_star_zwei", 1, 0, Some(402_653_184)),
    ("transmuta:magnum_star_drei", 1, 0, Some(1_610_612_736)),
    ("transmuta:magnum_star_vier", 1, 0, Some(6_442_450_944)),
    ("transmuta:magnum_star_sphere", 1, 0, Some(25_769_803_776)),
    ("transmuta:magnum_star_omega", 1, 0, Some(103_079_215_104)),
    ("transmuta:colossal_star_ein", 1, 0, Some(412_316_860_416)),
    (
        "transmuta:colossal_star_zwei",
        1,
        0,
        Some(1_649_267_441_664),
    ),
    (
        "transmuta:colossal_star_drei",
        1,
        0,
        Some(6_597_069_766_656),
    ),
    (
        "transmuta:colossal_star_vier",
        1,
        0,
        Some(26_388_279_066_624),
    ),
    (
        "transmuta:colossal_star_sphere",
        1,
        0,
        Some(105_553_116_266_496),
    ),
    (
        "transmuta:colossal_star_omega",
        1,
        0,
        Some(422_212_465_065_984),
    ),
    (
        "transmuta:gargantuan_star_ein",
        1,
        0,
        Some(1_688_849_860_263_936),
    ),
    (
        "transmuta:gargantuan_star_zwei",
        1,
        0,
        Some(6_755_399_441_055_744),
    ),
    (
        "transmuta:gargantuan_star_drei",
        1,
        0,
        Some(27_021_597_764_222_976),
    ),
    (
        "transmuta:gargantuan_star_vier",
        1,
        0,
        Some(108_086_391_056_891_904),
    ),
    (
        "transmuta:gargantuan_star_sphere",
        1,
        0,
        Some(432_345_564_227_567_616),
    ),
    (
        "transmuta:gargantuan_star_omega",
        1,
        0,
        Some(1_729_382_256_910_270_464),
    ),
    ("transmuta:orange_fuel", 64, 0, Some(8_589_934_592)),
    ("transmuta:fading_fuel", 64, 0, Some(137_438_953_472)),
    (
        "transmuta:fading_fuel_block",
        64,
        0,
        Some(1_236_950_581_248),
    ),
    ("transmuta:white_alchemical_bag", 1, 0, Some(4_202)),
    ("transmuta:red_alchemical_bag", 1, 0, Some(4_202)),
    ("transmuta:gem_of_eternal_density", 1, 0, Some(4_227_334)),
    ("transmuta:void_ring", 1, 0, Some(4_300_000)),
    ("transmuta:mercurial_eye", 1, 0, Some(700_000)),
    ("minecraft:iron_ingot", 64, 0, Some(256)),
    ("minecraft:gold_ingot", 64, 0, Some(2048)),
    ("minecraft:charcoal", 64, 0, Some(32)),
    ("minecraft:redstone", 64, 0, Some(64)),
    ("minecraft:coal", 64, 0, Some(128)),
    ("transmuta:pink_fuel", 64, 0, Some(131_072)),
    ("transmuta:raw_ianthium", 64, 0, None),
    ("transmuta:ianthium_ingot", 64, 0, Some(256)),
    ("transmuta:basic_emc_storage", 64, 0, Some(1000)),
    // What works on a pedestal; no test needs their EMC.
    ("transmuta:evertide_amulet", 1, 0, None),
    ("transmuta:volcanite_amulet", 1, 0, None),
    ("transmuta:repair_talisman", 1, 0, None),
    ("transmuta:archangel_smite", 1, 0, None),
    ("transmuta:black_hole_band", 1, 0, None),
    ("transmuta:body_stone", 1, 0, None),
    ("transmuta:soul_stone", 1, 0, None),
    ("transmuta:life_stone", 1, 0, None),
    ("transmuta:mind_stone", 1, 0, None),
    ("transmuta:harvest_goddess_band", 1, 0, None),
    ("transmuta:ignition_ring", 1, 0, None),
    ("transmuta:zero_ring", 1, 0, None),
    ("transmuta:swiftwolf_rending_gale", 1, 0, None),
    ("transmuta:watch_of_flowing_time", 1, 0, None),
];

/// What a transaction puts back.
#[derive(Clone)]
struct World {
    fake: FakeHost,
    slots: BTreeMap<u32, ItemStack>,
    hand: Option<ItemStack>,
    ground: Vec<ItemStack>,
}

pub struct Game {
    world: World,
    journal: FakeJournal<World>,
    pub uuid: u128,
    pub selected: usize,
    pub creative: bool,
    /// The number of the open window, if one is.
    pub window: Option<i32>,
    /// The window that was closed, which the mod is not told of yet.
    left: Option<i32>,
    /// What the open menu shows, before the player's own slots.
    pub shown: Vec<Option<ItemStack>>,
    /// The words of what the player was told.
    pub told: Vec<String>,
    /// So many more writes in the inventory go through, then they are refused.
    pub writes: Option<u32>,
}

/// What the player's own game knows of an open screen is one for all the tests: those that set it
/// run one after the other.
pub fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `test` with a player of its own: their number is theirs alone, the mod keeps one open
/// menu for each player whatever the test.
pub fn play(uuid: u128, test: impl FnOnce(&mut Game)) {
    with_parts_scope(|| {
        let mut fake = FakeHost::new();
        let ids = ITEMS.map(|(id, ..)| Identifier::parse(id).unwrap());
        fake.registries.resolve_items(ids).unwrap();
        for (id, most, wear, _) in ITEMS {
            let kind = &mut fake.registries;
            kind.item_component(id, "minecraft:max_stack_size", Tag::Int(most));
            if wear > 0 {
                kind.item_component(id, "minecraft:max_damage", Tag::Int(wear));
            }
        }
        fake.join(uuid, 1);
        let mut game = Game {
            world: World {
                fake,
                slots: BTreeMap::new(),
                hand: None,
                ground: Vec::new(),
            },
            journal: FakeJournal::default(),
            uuid,
            selected: 0,
            creative: false,
            window: Some(1),
            left: None,
            shown: Vec::new(),
            told: Vec::new(),
            writes: None,
        };
        game.start_the_mod();
        test(&mut game);
        assert_eq!(game.journal.depth(), 0, "a transaction was left open");
    });
}

impl Game {
    /// What the mod knows once it has started. The items have the same keys in every test.
    fn start_the_mod(&self) {
        let key = |name: &str| self.item(name).item();
        let _ = klein::ITEMS.set(klein::STARS.map(key));
        let _ = eye::ITEM.set(key("mercurial_eye"));
        let _ = gem::ITEM.set(key("gem_of_eternal_density"));
        let _ = gem::VOID.set(key("void_ring"));
        pedestal::know(key);
        static VALUES: Once = Once::new();
        VALUES.call_once(|| {
            let values = ITEMS
                .iter()
                .filter_map(|(id, _, _, emc)| Some((id.to_string(), (*emc)?)));
            *SERVER_VALUES.write().unwrap() = Some(Arc::new(values.collect()));
        });
    }

    /// One `minecraft:diamond`, or one of the mod's own items by its name alone.
    pub fn item(&self, name: &str) -> ItemStack {
        let id = match name.contains(':') {
            true => name.to_string(),
            false => format!("{NS}:{name}"),
        };
        ItemStack::of(item_key(self, &id).unwrap_or_else(|| panic!("no item {id}")))
    }

    pub fn stack(&self, name: &str, count: u32) -> ItemStack {
        ItemStack::new(self.item(name).item(), count).unwrap()
    }

    /// One of `name` holding `inside`, as a shulker box or a bundle does.
    pub fn full(&self, name: &str, inside: &[ItemStack]) -> ItemStack {
        let written = |stack: &ItemStack| {
            let mut saved = stack.to_saved_nbt(self).unwrap();
            saved.insert("count".into(), Tag::Int(stack.count() as i32));
            saved
        };
        let (component, entries) = if name == "minecraft:bundle" {
            let entries = inside.iter().map(|stack| Tag::Compound(written(stack)));
            ("minecraft:bundle_contents", entries.collect())
        } else {
            let entries = inside.iter().enumerate().map(|(slot, stack)| {
                let slot = ("slot".into(), Tag::Int(slot as i32));
                Tag::Compound([slot, ("item".into(), Tag::Compound(written(stack)))].into())
            });
            ("minecraft:container", entries.collect())
        };
        self.with(name, component, Tag::List(entries))
    }

    /// One of `name` with a component of its own.
    pub fn with(&self, name: &str, component: &str, value: Tag) -> ItemStack {
        let mut saved = self.item(name).to_saved_nbt(self).unwrap();
        let components: Compound = [(component.into(), value)].into();
        saved.insert("components".into(), Tag::Compound(components));
        ItemStack::from_saved_nbt(self, &saved).unwrap()
    }

    pub fn slot(&self, n: usize) -> Option<&ItemStack> {
        self.world.slots.get(&(n as u32))
    }

    pub fn put(&mut self, n: usize, stack: Option<ItemStack>) {
        match stack {
            Some(stack) => self.world.slots.insert(n as u32, stack),
            None => self.world.slots.remove(&(n as u32)),
        };
    }

    pub fn hand(&self) -> Option<&ItemStack> {
        self.world.hand.as_ref()
    }

    pub fn take_in_hand(&mut self, stack: Option<ItemStack>) {
        self.world.hand = stack;
    }

    /// How many there are of each item.
    pub fn counts(&self) -> BTreeMap<String, u32> {
        let mut counts = BTreeMap::new();
        for stack in self.all() {
            *counts.entry(stack.item().id(self).to_string()).or_default() += stack.count();
        }
        counts
    }

    /// The stacks in the inventory, in the hand and on the ground.
    pub fn all(&self) -> impl Iterator<Item = &ItemStack> {
        let World {
            slots,
            hand,
            ground,
            ..
        } = &self.world;
        slots.values().chain(hand).chain(ground)
    }

    pub fn ground(&self) -> &[ItemStack] {
        &self.world.ground
    }

    /// The player walks over what lies on the ground.
    pub fn pick_up(&mut self) {
        for stack in std::mem::take(&mut self.world.ground) {
            let rest = self.give(stack);
            self.world.ground.extend(rest);
        }
    }

    pub fn click(&self, slot: i32, button: i32, mode: i32) -> MenuClickedEvent {
        MenuClickedEvent {
            uuid: self.uuid,
            window: self.window.unwrap_or(0),
            slot,
            button,
            mode,
        }
    }

    /// Tells the mod of a click, as the game does, then of the window it closed.
    pub fn tell(&mut self, click: &MenuClickedEvent) {
        let mut event = MenuClickedEvent { ..*click };
        Hooks::menu_clicked(&Mod, self, &mut event);
        self.tell_closed();
    }

    pub fn tell_closed(&mut self) {
        if let Some(window) = self.left.take() {
            let uuid = self.uuid;
            Hooks::menu_closed(&Mod, self, &mut MenuClosedEvent { uuid, window });
        }
    }

    /// `Inventory.add`: into the stacks of the same kind, then the empty slots.
    fn give(&mut self, mut stack: ItemStack) -> Option<ItemStack> {
        let most = self.max_stack_size(stack.item()).unwrap();
        for empty in [false, true] {
            for n in 0..36 {
                let have = match self.world.slots.get(&n) {
                    None if empty => 0,
                    Some(here) if !empty && here.is_stackable_with(&stack) => here.count(),
                    _ => continue,
                };
                let put = stack.count().min(most.saturating_sub(have));
                if put == 0 {
                    continue;
                }
                let mut here = stack.clone();
                here.set_count(have + put).unwrap();
                self.world.slots.insert(n, here);
                if put == stack.count() {
                    return None;
                }
                stack.set_count(stack.count() - put).unwrap();
            }
        }
        Some(stack)
    }
}

impl Host for Game {
    fn backend(&self) -> Option<BackendRef<'_>> {
        Some(BackendRef::of(self))
    }
}
impl PlayersHost for Game {
    fn player(&self, uuid: u128) -> Option<PlayerRef> {
        self.world.fake.player(uuid)
    }
}
impl ItemsHost for Game {
    fn item_key(&self, id: &Identifier) -> Option<ItemKey> {
        self.world.fake.item_key(id)
    }
    fn item_default_component(&self, item: ItemKey, component: &str) -> Option<Tag> {
        self.world.fake.item_default_component(item, component)
    }
    fn max_stack_size(&self, item: ItemKey) -> Option<u32> {
        self.world.fake.max_stack_size(item)
    }
    fn max_damage(&self, item: ItemKey) -> Option<u32> {
        self.world.fake.max_damage(item)
    }
}
impl KeysHost for Game {
    /// There are items and no blocks.
    fn block_key(&self, _id: &str) -> Option<BlockKey> {
        None
    }
}
impl ModStateHost for Game {
    fn attachments(&mut self) -> &mut dyn AttachmentStore {
        &mut self.world.fake.attachments
    }
}
impl_host_areas!(Game, except(items, keys, mod_state, players));

impl ServerHost for Game {
    fn backend_mut(&mut self) -> Option<BackendMutRef<'_>> {
        Some(BackendMutRef::of(self))
    }
}
impl ModStateServerHost for Game {
    fn transaction_open(&mut self) -> TransactionSeal {
        self.journal.open(self.world.clone())
    }
    fn transaction_close(&mut self, seal: &TransactionSeal, commit: bool) {
        if let Some(world) = self.journal.close(seal, commit) {
            self.world = world;
        }
    }
    fn transaction_lifecycle(&self) -> TransactionLifecycle {
        match self.journal.depth() {
            0 => TransactionLifecycle::None,
            _ => TransactionLifecycle::Open,
        }
    }
    fn transaction_current(&self) -> Option<Transaction> {
        self.journal.current()
    }
    fn transaction_depth(&self, tx: &Transaction) -> Option<u32> {
        self.journal.depth_of(tx)
    }
}
impl MenusServerHost for Game {
    fn menu(&self, uuid: u128, window: i32) -> Option<MenuRef> {
        let player = self.player(uuid)?;
        (self.window == Some(window)).then(|| menu_ref(player, window, 1))
    }
    fn close_menu(&mut self, uuid: u128) {
        assert_eq!(uuid, self.uuid);
        self.left = self.window.take();
        // The game puts back what the hand held.
        if let Some(stack) = self.world.hand.take()
            && let Some(rest) = self.give(stack)
        {
            self.world.ground.push(rest);
        }
    }
    fn menu_set_items(
        &mut self,
        uuid: u128,
        window: i32,
        items: Vec<Option<ItemStack>>,
    ) -> Result<(), MenuItemsRefusal> {
        assert_eq!((uuid, Some(window)), (self.uuid, self.window));
        self.shown = items;
        Ok(())
    }
}
impl_server_host_areas!(Game, except(menus, mod_state));

impl Backend for Game {}
impl KeysBackend for Game {
    fn item_key_id(&self, key: ItemKey) -> String {
        self.world.fake.item_key_id(key)
    }
}
impl RecipesBackend for Game {
    fn recipe_ingredient_test(&self, ingredient: &Ingredient, stack: &ItemStack) -> bool {
        ingredient
            .items
            .contains(&stack.item().id(self).to_string())
    }
    fn recipe_ingredient_item_keys(
        &self,
        ingredient: &Ingredient,
    ) -> Result<Arc<[ItemKey]>, IngredientKeysError> {
        let key = |id: &String| item_key(self, id).ok_or(IngredientKeysError::UnknownItem);
        ingredient.order.iter().map(key).collect()
    }
}
impl PlayersBackend for Game {
    fn player_selected_slot(&self, _player: PlayerRef) -> Option<usize> {
        Some(self.selected)
    }
    fn player_has_infinite_materials(&self, _player: PlayerRef) -> Option<bool> {
        Some(self.creative)
    }
    fn player_inventory_slots(&self, _player: PlayerRef) -> Option<Vec<(u32, ItemStack)>> {
        let slots = self.world.slots.iter();
        Some(slots.map(|(n, stack)| (*n, stack.clone())).collect())
    }
}
impl_backend_areas!(Game, except(keys, players, recipes));
impl PlayersClientBackend for Game {}

impl BackendMut for Game {}
impl ItemsBackendMut for Game {
    fn game_stack(&mut self, place: &ItemPlace) -> Option<ItemStack> {
        let ItemPlace::PlayerCursor { .. } = place else {
            panic!("only the hand is asked for, not {place:?}");
        };
        self.window.and(self.world.hand.clone())
    }
    /// What doesn't go in the hand goes in the inventory, or on the ground: it always "went".
    fn game_insert(
        &mut self,
        place: &ItemPlace,
        resource: &ItemResource,
        amount: u32,
        tx: &Transaction,
    ) -> Result<u32, StackWriteError> {
        assert!(matches!(place, ItemPlace::PlayerCursor { .. }) && self.journal.holds(tx));
        if self.window.is_none() || amount == 0 {
            return Ok(0);
        }
        let most = self.max_stack_size(resource.item()).unwrap();
        let have = match &self.world.hand {
            Some(held) if !resource.matches(held) => most,
            held => held.as_ref().map_or(0, ItemStack::count),
        };
        let put = amount.min(most.saturating_sub(have));
        if put > 0 {
            self.world.hand = resource.to_stack(have + put);
        }
        if let Some(rest) = resource.to_stack(amount - put)
            && let Some(rest) = self.give(rest)
        {
            self.world.ground.push(rest);
        }
        Ok(amount)
    }
    fn game_extract(
        &mut self,
        place: &ItemPlace,
        resource: &ItemResource,
        amount: u32,
        tx: &Transaction,
    ) -> Result<u32, StackWriteError> {
        assert!(matches!(place, ItemPlace::PlayerCursor { .. }) && self.journal.holds(tx));
        let Some(held) = self
            .world
            .hand
            .clone()
            .filter(|held| resource.matches(held))
        else {
            return Ok(0);
        };
        let out = held.count().min(amount);
        self.world.hand = resource.to_stack(held.count() - out);
        Ok(out)
    }
    fn notice_place_write(&mut self, _place: &ItemPlace, _tx: &Transaction) {}
}
impl PlayersBackendMut for Game {
    fn player_set_inventory_slot(
        &mut self,
        _player: PlayerRef,
        slot: u32,
        stack: Option<ItemStack>,
    ) -> Result<(), PlayerDataRefusal> {
        if let Some(left) = &mut self.writes {
            *left = left.checked_sub(1).ok_or(PlayerDataRefusal::Stale)?;
        }
        assert!(slot < 41, "there is no slot {slot}");
        if let Some(stack) = &stack {
            assert!(stack.count() <= self.max_stack_size(stack.item()).unwrap());
        }
        self.put(slot as usize, stack);
        Ok(())
    }
    fn player_drop_stack(
        &mut self,
        _player: PlayerRef,
        stack: ItemStack,
        _thrown_by_player: bool,
    ) -> Result<Option<ItemStack>, StackWriteError> {
        self.world.ground.push(stack);
        Ok(None)
    }
    fn player_tell(&mut self, _player: PlayerRef, line: Text) -> Result<bool, TextFormError> {
        self.told.push(format!("{line:?}"));
        Ok(true)
    }
}
impl_backend_mut_areas!(Game, except(items, players));

/// The left button's drag shares the stack, the right one's puts one in each slot.
fn dice_kind(dice: &mut Dice) -> i32 {
    dice.one_of(&[0, 4])
}

/// Numbers that look drawn at random, the same at each run.
pub struct Dice(pub u32);

impl Dice {
    pub fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (self.0 >> 16) as usize % n
    }
    pub fn one_of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }

    /// What a player may do next, click after click: a click of any kind on one of `slots`, or on
    /// one of their own, which come after the menu's `places`; or a drag, now and then cut short.
    pub fn clicks(&mut self, game: &Game, slots: &[usize], places: usize) -> Vec<MenuClickedEvent> {
        let on = |dice: &mut Self| match dice.below(2) {
            0 => dice.one_of(slots) as i32,
            _ => (places + dice.below(36)) as i32,
        };
        if self.below(5) == 0 {
            let kind = dice_kind(self);
            let mut drag = vec![game.click(-999, kind, 5)];
            for _ in 0..self.below(5) {
                drag.push(game.click(on(self), kind | 1, 5));
            }
            if self.below(8) > 0 {
                drag.push(game.click(-999, kind | 2, 5));
            }
            return drag;
        }
        let mode = self.one_of(&[0, 0, 0, 1, 2, 3, 4, 6]);
        let button = match mode {
            2 => self.one_of(&[0, 1, 2, 7, 8, 40]),
            3 => 2,
            _ => self.below(2) as i32,
        };
        let slot = if mode == 0 && self.below(12) == 0 {
            -999
        } else {
            on(self)
        };
        vec![game.click(slot, button, mode)]
    }
}
