//! Sophisticated Backpacks for Horizon.
//!
//! Ported from the 1.21.x NeoForge Java source: six backpack tiers with their
//! container screens and upgrade slots, upgrade items and recipes, and the
//! pickup/magnet, feeding, refill/restock, smelting and everlasting upgrade
//! behaviours running from the backpack's inventory tick.

use mod_api::{self, *, Compound, Tag};
use std::sync::atomic::{AtomicU64, Ordering};

mod config;
mod extras;
mod filter;
mod client;
mod hooks;

const NS: &str = "sophisticatedbackpacks";
const BACKPACK_COMPONENT_ID: &str = "sophisticatedbackpacks:backpack";
const FILTER_COMPONENT_ID: &str = "sophisticatedbackpacks:filter";
const TANK_COMPONENT_ID: &str = "sophisticatedbackpacks:tank";
const ENERGY_COMPONENT_ID: &str = "sophisticatedbackpacks:energy";
const FILTER_SLOTS: usize = 27;

#[derive(Clone, Copy)]
pub(crate) struct Tier {
    pub(crate) item: &'static str,
    pub(crate) inv: usize,
    pub(crate) upg: usize,
    pub(crate) title: &'static str,
}

pub(crate) const TIERS: &[Tier] = &[
    Tier { item: "sophisticatedbackpacks:backpack", inv: 27, upg: 1, title: "Backpack" },
    Tier { item: "sophisticatedbackpacks:copper_backpack", inv: 45, upg: 1, title: "Copper Backpack" },
    Tier { item: "sophisticatedbackpacks:iron_backpack", inv: 54, upg: 2, title: "Iron Backpack" },
    Tier { item: "sophisticatedbackpacks:gold_backpack", inv: 81, upg: 3, title: "Gold Backpack" },
    Tier { item: "sophisticatedbackpacks:diamond_backpack", inv: 108, upg: 5, title: "Diamond Backpack" },
    Tier { item: "sophisticatedbackpacks:netherite_backpack", inv: 120, upg: 7, title: "Netherite Backpack" },
];

pub(crate) fn tier_by_id(id: &str) -> Option<Tier> {
    TIERS.iter().copied().find(|t| t.item == id)
}

pub(crate) fn tier_by_menu(menu: &str) -> Option<Tier> {
    let name = menu.strip_prefix("sophisticatedbackpacks:")?;
    TIERS.iter().copied().find(|t| t.item.strip_prefix("sophisticatedbackpacks:") == Some(name))
}

pub(crate) fn is_upgrade_id(id: &str) -> bool {
    let Some(name) = id.strip_prefix("sophisticatedbackpacks:") else {
        return false;
    };
    name.ends_with("_upgrade")
        || name.starts_with("stack_upgrade_")
        || name.starts_with("stack_downgrade_")
}

pub(crate) fn is_backpack_id(id: &str) -> bool {
    TIERS.iter().any(|t| t.item == id)
}

/// Namespaced compound component used by backpacks and filter upgrade items.
struct SimpleComponent(&'static str);

impl Component for SimpleComponent {
    type Value = Compound;
    fn id(&self) -> &str {
        self.0
    }
    fn decode(&self, value: &Tag) -> Option<Compound> {
        match value {
            Tag::Compound(c) => Some(c.clone()),
            _ => None,
        }
    }
    fn encode(&self, value: Compound) -> Tag {
        Tag::Compound(value)
    }
}

pub(crate) const BACKPACK_COMPONENT: SimpleComponent = SimpleComponent(BACKPACK_COMPONENT_ID);
pub(crate) const FILTER_COMPONENT: SimpleComponent = SimpleComponent(FILTER_COMPONENT_ID);

/// Raw-tag component descriptor (used for vanilla `minecraft:container`, whose value is a list).
struct TagComponent(&'static str);

impl Component for TagComponent {
    type Value = Tag;
    fn id(&self) -> &str {
        self.0
    }
    fn decode(&self, value: &Tag) -> Option<Tag> {
        Some(value.clone())
    }
    fn encode(&self, value: Tag) -> Tag {
        value
    }
}

pub(crate) const CONTAINER_COMPONENT: TagComponent = TagComponent("minecraft:container");
/// Fluid tank component (Compound `{id, amount}`), same format ItemComponentFluidTank reads.
pub(crate) const TANK_COMPONENT: SimpleComponent = SimpleComponent("sophisticatedbackpacks:tank");

/// Auto-smelt progress stored on the smelting upgrade itself.
pub(crate) const SMELT_STATE_COMPONENT: SimpleComponent = SimpleComponent("sophisticatedbackpacks:smelt_state");
/// Stored XP on the XP pump upgrade.
pub(crate) const XP_STORAGE_COMPONENT: SimpleComponent = SimpleComponent("sophisticatedbackpacks:xp_storage");
/// Vanilla item damage component, used by the anvil and tool swapper upgrades.
pub(crate) const DAMAGE_COMPONENT: TagComponent = TagComponent("minecraft:damage");

pub(crate) fn load_with<C: Component<Value = Compound>>(
    host: &dyn Host,
    stack: &ItemStack,
    component: &C,
    total: usize,
) -> Vec<Option<ItemStack>> {
    let mut slots = vec![None; total];
    let Some(comp) = stack.get(component) else {
        return slots;
    };
    let Some(Tag::List(items)) = comp.get(&"Items".into()) else {
        return slots;
    };
    for tag in items {
        let Tag::Compound(item_tag) = tag else { continue };
        let Some(Tag::Int(slot)) = item_tag.get(&"Slot".into()) else { continue };
        let Ok(index) = usize::try_from(*slot) else { continue };
        if index >= total {
            continue;
        }
        if let Some(item) = ItemStack::from_nbt(host, item_tag) {
            slots[index] = Some(item);
        }
    }
    slots
}

fn save_with<C: Component<Value = Compound>>(
    host: &dyn Host,
    stack: &mut ItemStack,
    component: &C,
    slots: &[Option<ItemStack>],
) {
    let mut list = Vec::new();
    for (index, slot) in slots.iter().enumerate() {
        let Some(item) = slot else { continue };
        let Some(mut tag) = item.to_nbt(host) else { continue };
        tag.insert("Slot".into(), Tag::Int(index as i32));
        list.push(Tag::Compound(tag));
    }
    // Keep other fields of the same compound (for backpacks: captured mobs).
    let mut comp = stack.get(component).unwrap_or_default();
    comp.insert("Items".into(), Tag::List(list));
    let _ = stack.set(component, comp);
}

pub(crate) fn load_storage(host: &dyn Host, stack: &ItemStack, total: usize) -> Vec<Option<ItemStack>> {
    if let Some(Tag::List(entries)) = stack.get(&CONTAINER_COMPONENT) {
        let mut slots = vec![None; total];
        for entry in &entries {
            let Tag::Compound(entry) = entry else { continue };
            let Some(Tag::Int(slot)) = entry.get(&"slot".into()) else { continue };
            let Ok(index) = usize::try_from(*slot) else { continue };
            if index >= total {
                continue;
            }
            let Some(Tag::Compound(item_tag)) = entry.get(&"item".into()) else { continue };
            if let Some(item) = ItemStack::from_nbt(host, item_tag) {
                slots[index] = Some(item);
            }
        }
        return slots;
    }
    // Migration fallback for backpacks saved by earlier builds with a custom component.
    load_with(host, stack, &BACKPACK_COMPONENT, total)
}

pub(crate) fn save_storage(host: &dyn Host, stack: &mut ItemStack, slots: &[Option<ItemStack>]) {
    let mut list = Vec::new();
    for (index, slot) in slots.iter().enumerate() {
        let Some(item) = slot else { continue };
        let Some(item_tag) = item.to_nbt(host) else { continue };
        let mut entry = Compound::new();
        entry.insert("slot".into(), Tag::Int(index as i32));
        entry.insert("item".into(), Tag::Compound(item_tag));
        list.push(Tag::Compound(entry));
    }
    let _ = stack.set(&CONTAINER_COMPONENT, Tag::List(list));
    // Keep non-inventory metadata (captured mobs) but drop the legacy Items copy.
    if let Some(mut comp) = stack.get(&BACKPACK_COMPONENT) {
        comp.remove(&"Items".into());
        let _ = stack.set(&BACKPACK_COMPONENT, comp);
    }
}

pub(crate) fn has_upgrade(slots: &[Option<ItemStack>], inv: usize, host: &dyn Host, name: &str) -> bool {
    let want = format!("{NS}:{name}");
    slots[inv..].iter().flatten().any(|s| s.item().id(host) == want)
}

pub(crate) fn upgrade_names(slots: &[Option<ItemStack>], inv: usize, host: &dyn Host) -> Vec<String> {
    slots[inv..]
        .iter()
        .flatten()
        .filter_map(|s| s.item().id(host).strip_prefix("sophisticatedbackpacks:").map(str::to_owned))
        .collect()
}

pub(crate) fn has_any_upgrade(names: &[String], list: &[&str]) -> bool {
    list.iter().any(|name| names.iter().any(|n| n == name))
}

/// A stack held in one backpack item, exposed as its `ITEM_ITEMS` handler.
struct BackpackHandler {
    place: ItemPlace,
    inv: usize,
    upg: usize,
}

impl BackpackHandler {
    fn total(&self) -> usize {
        self.inv + self.upg
    }

    fn read_slots(&self, host: &mut dyn ServerHost) -> Option<Vec<Option<ItemStack>>> {
        let stack = self.place.stack(host)?;
        Some(load_storage(host, &stack, self.total()))
    }

    fn write_slots(
        &self,
        host: &mut dyn ServerHost,
        tx: &Transaction,
        slots: &[Option<ItemStack>],
    ) -> bool {
        let Some(mut stack) = self.place.stack(host) else {
            return false;
        };
        save_storage(host, &mut stack, slots);
        self.place.edit(host, tx, |s| {
            *s = stack.clone();
        })
    }
}

impl ResourceHandler<ItemResource> for BackpackHandler {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        self.total()
    }

    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        let slots = self.read_slots(host)?;
        slots.get(index)?.as_ref().map(ItemResource::of)
    }

    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        let Some(slots) = self.read_slots(host) else { return 0 };
        slots.get(index).and_then(|s| s.as_ref()).map_or(0, |s| s.count())
    }

    fn capacity(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> u32 {
        if index >= self.total() {
            return 0;
        }
        if index >= self.inv {
            return if self.is_valid(host, index, resource) { 1 } else { 0 };
        }
        let item = resource.item();
        let base = host.max_stack_size(item).unwrap_or(64);
        let mult = self
            .read_slots(host)
            .map(|slots| extras::stack_multiplier(host, &slots, self.inv))
            .unwrap_or(1);
        base.saturating_mul(mult).min(i32::MAX as u32)
    }

    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> bool {
        if index >= self.total() {
            return false;
        }
        let id = resource.item().id(host);
        if index >= self.inv {
            return is_upgrade_id(&id);
        }
        if is_backpack_id(&id) {
            let Some(slots) = self.read_slots(host) else { return false };
            return has_upgrade(&slots, self.inv, host, "inception_upgrade");
        }
        true
    }

    fn insert(
        &self,
        host: &mut dyn ServerHost,
        tx: &Transaction,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> u32 {
        if amount == 0 || !self.is_valid(host, index, resource) {
            return 0;
        }
        let Some(mut slots) = self.read_slots(host) else { return 0 };
        if index >= slots.len() {
            return 0;
        }
        let max = if index >= self.inv {
            1
        } else {
            let base = host.max_stack_size(resource.item()).unwrap_or(64);
            let mult = extras::stack_multiplier(host, &slots, self.inv);
            base.saturating_mul(mult).min(i32::MAX as u32)
        };
        let current = slots[index].as_ref();
        let space = if let Some(cur) = current {
            if !resource.matches(cur) {
                return 0;
            }
            max.saturating_sub(cur.count())
        } else {
            max
        };
        let take = amount.min(space);
        if take == 0 {
            return 0;
        }
        match slots[index].as_mut() {
            Some(cur) => {
                if cur.set_count(cur.count() + take).is_err() {
                    return 0;
                }
            }
            None => {
                let Some(mut stack) = resource.to_stack(take) else { return 0 };
                if stack.set_count(take).is_err() {
                    stack = resource.to_stack(take).unwrap_or(stack);
                }
                slots[index] = Some(stack);
            }
        }
        if self.write_slots(host, tx, &slots) { take } else { 0 }
    }

    fn extract(
        &self,
        host: &mut dyn ServerHost,
        tx: &Transaction,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> u32 {
        if amount == 0 {
            return 0;
        }
        let Some(mut slots) = self.read_slots(host) else { return 0 };
        let Some(Some(cur)) = slots.get_mut(index) else { return 0 };
        if !resource.matches(cur) {
            return 0;
        }
        let take = amount.min(cur.count());
        if take >= cur.count() {
            slots[index] = None;
        } else if cur.set_count(cur.count() - take).is_err() {
            return 0;
        }
        if self.write_slots(host, tx, &slots) { take } else { 0 }
    }
}

/// Right-click / inventory tick part attached to each backpack item.
struct BackpackItemPart {
    tier: Tier,
}

impl BackpackItemPart {
    fn open(&self, host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> Option<InteractionResult> {
        let menu_id = self.tier.item.to_owned();
        let menu = host
            .menu_keys()
            .into_iter()
            .find(|key| key.id(host) == menu_id)?;
        let window = player
            .open_mod_menu(
                host,
                menu,
                Text::literal(self.tier.title),
                Vec::new(),
                None,
                MenuReplace::CloseFirst,
            )
            .ok()??;
        let places: Vec<MenuSlotPlace> = (0..self.tier.inv + self.tier.upg)
            .map(|slot| MenuSlotPlace::HeldItem { hand, slot })
            .collect();
        let _ = player.back_mod_menu_slots(host, window, places);
        Some(InteractionResult::Success)
    }
}

static TICK_COUNTER: AtomicU64 = AtomicU64::new(0);

#[mod_api::horizon_part]
impl ItemPart for BackpackItemPart {
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.player(event.player)?;
        if player.entity().is_crouching(host).unwrap_or(false) {
            let place = ItemPlace::PlayerHand { player: player.uuid(), hand: event.hand };
            if let Some(tier) = TIERS.iter().copied().find(|t| t.item == event.stack.item().id(host)) {
                if extras::xp_release(host, player, &place, tier) {
                    return Some(InteractionResult::Success);
                }
                if extras::sleeping_set_spawn(host, player, &place, tier) {
                    let _ = player.tell(host, Text::literal("Respawn point set by the sleeping bag"));
                    return Some(InteractionResult::Success);
                }
            }
            let mut mobs = captured_mobs(host, event.stack);
            if let Some(kind) = mobs.pop() {
                let Some(level) = player.level(host) else { return None };
                let Some(pos) = player.entity().position(host) else { return None };
                let rotation = player.entity().rotation(host).unwrap_or([0.0, 0.0]);
                let yaw = rotation[0].to_radians() as f64;
                let at = [pos[0] - yaw.sin() * 1.6, pos[1], pos[2] + yaw.cos() * 1.6];
                if level.spawn_mob(host, &kind, at, SpawnReason::Bucket).is_some() {
                    let place = ItemPlace::PlayerHand { player: player.uuid(), hand: event.hand };
                    let _ = host.transaction(|host, tx| {
                        if let Some(mut stack) = place.stack(host) {
                            write_captured_mobs(host, &mut stack, &mobs);
                            place.edit(host, tx, |s| *s = stack.clone());
                        }
                        Ok::<(), ()>(())
                    });
                }
                return Some(InteractionResult::Success);
            }
        }
        self.open(host, player, event.hand)
    }

    fn item_interact_mob(&self, host: HostSide, event: &mut ItemInteractMobEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.players().acting_player()?;
        if player.entity().is_crouching(host).unwrap_or(false) {
            return None;
        }
        let slots = load_storage(host, event.stack, self.tier.inv + self.tier.upg);
        let names = upgrade_names(&slots, self.tier.inv, host);
        if !has_any_upgrade(&names, &["mob_catcher_upgrade", "advanced_mob_catcher_upgrade"]) {
            return None;
        }
        let advanced = has_any_upgrade(&names, &["advanced_mob_catcher_upgrade"]);
        if is_hostile_kind(event.kind) && !advanced {
            return Some(InteractionResult::Fail);
        }
        if event.kind == "minecraft:player" || event.kind == "minecraft:ender_dragon" || event.kind == "minecraft:wither" {
            return Some(InteractionResult::Fail);
        }
        let Some(target) = host.entity(event.entity as u32) else { return None };
        let mut mobs = captured_mobs(host, event.stack);
        mobs.push(event.kind.to_owned());
        let place = ItemPlace::PlayerHand { player: player.uuid(), hand: event.hand };
        let _ = host.transaction(|host, tx| {
            if let Some(mut stack) = place.stack(host) {
                write_captured_mobs(host, &mut stack, &mobs);
                place.edit(host, tx, |s| *s = stack.clone());
            }
            Ok::<(), ()>(())
        });
        target.discard(host);
        Some(InteractionResult::Success)
    }

    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        // Sneaking lets the player place/interact normally; otherwise open the backpack.
        if event.player_entity_id == 0 {
            return None;
        }
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.player(event.player)?;
        if player.entity().is_crouching(host).unwrap_or(false) {
            return None;
        }
        self.open(host, player, event.hand)
    }

    fn inventory_tick(&self, host: &mut dyn ServerHost, event: &mut InventoryTickEvent<'_>) {
        let n = TICK_COUNTER.fetch_add(1, Ordering::Relaxed);
        if n % 5 != 0 {
            return;
        }
        let Some(player) = host.players().acting_player() else { return };
        let place = ItemPlace::PlayerSlot { player: player.uuid(), slot: event.slot };
        let slots = load_storage(host, event.stack, self.tier.inv + self.tier.upg);
        let names = upgrade_names(&slots, self.tier.inv, host);
        if names.is_empty() {
            return;
        }

        // --- pickup / magnet upgrades: pull nearby item entities into storage ---
        if has_any_upgrade(&names, &["pickup_upgrade", "advanced_pickup_upgrade", "magnet_upgrade", "advanced_magnet_upgrade"]) {
            let filters = filter::specs_for(host, &slots, self.tier.inv, &["pickup_upgrade", "advanced_pickup_upgrade", "magnet_upgrade", "advanced_magnet_upgrade", "filter_upgrade", "advanced_filter_upgrade"]);
            let magnet = has_any_upgrade(&names, &["magnet_upgrade", "advanced_magnet_upgrade"]);
            pull_ground_items(host, player, &place, self.tier, n, magnet, &filters);
        }
        // --- void upgrades: remove matching items from the backpack ---
        if has_any_upgrade(&names, &["void_upgrade", "advanced_void_upgrade"]) {
            let filters = filter::specs_for(host, &slots, self.tier.inv, &["void_upgrade", "advanced_void_upgrade", "filter_upgrade", "advanced_filter_upgrade"]);
            if !filters.is_empty() {
                void_filtered_items(host, &place, self.tier, &filters);
            }
        }
        // --- feeding upgrade ---
        if has_any_upgrade(&names, &["feeding_upgrade", "advanced_feeding_upgrade"]) {
            let filters = filter::specs_for(host, &slots, self.tier.inv, &["feeding_upgrade", "advanced_feeding_upgrade", "filter_upgrade", "advanced_filter_upgrade"]);
            try_feed(host, player, &place, self.tier, &filters);
        }
        // --- refill / restock upgrades ---
        if has_any_upgrade(&names, &["refill_upgrade", "advanced_refill_upgrade", "restock_upgrade", "advanced_restock_upgrade"]) {
            refill_player_inventory(host, player, &place, self.tier);
        }
        // --- smelting upgrades: real cooking recipes + fuel + cook time + XP ---
        if has_any_upgrade(&names, &["smelting_upgrade", "auto_smelting_upgrade", "smoking_upgrade", "auto_smoking_upgrade", "blasting_upgrade", "auto_blasting_upgrade"]) {
            extras::smelt_tick(host, player, &place, self.tier);
        }
        // --- alchemy upgrade: arbitrary potion_contents including splash / lingering ---
        if n % 8 == 0 && has_any_upgrade(&names, &["alchemy_upgrade", "advanced_alchemy_upgrade"]) {
            extras::apply_alchemy_full(host, player, &place, self.tier);
        }
        // --- pump upgrades: move bucket fluids into/out of the tank upgrade ---
        if has_any_upgrade(&names, &["pump_upgrade", "advanced_pump_upgrade"]) {
            extras::pump_tick(host, &place, self.tier, has_any_upgrade(&names, &["advanced_pump_upgrade"]));
        }
        // --- craftable station upgrades: compacting / auto crafting ---
        if n % 20 == 0 && has_any_upgrade(&names, &["compacting_upgrade", "advanced_compacting_upgrade", "auto_compacting_upgrade"]) {
            extras::compact_tick(host, &place, self.tier);
        }
        // --- deposit upgrade: push matching items into adjacent containers ---
        if n % 10 == 0 && has_any_upgrade(&names, &["deposit_upgrade", "advanced_deposit_upgrade"]) {
            extras::deposit_tick(host, player, &place, self.tier);
        }
        // --- tool swapper: swap damaged main hand tool with a spare in storage ---
        if n % 10 == 0 && has_any_upgrade(&names, &["tool_swapper_upgrade", "advanced_tool_swapper_upgrade"]) {
            extras::tool_swap_tick(host, player, &place, self.tier);
        }
        // --- jukebox upgrade: play music discs stored in the backpack ---
        if has_any_upgrade(&names, &["jukebox_upgrade", "advanced_jukebox_upgrade"]) {
            extras::jukebox_tick(host, player, &place, self.tier, n);
        }
    }
}

pub(crate) fn insert_all(host: &dyn Host, slots: &mut [Option<ItemStack>], inv: usize, mut stack: ItemStack) -> u32 {
    let mult = extras::stack_multiplier(host, slots, inv);
    let max = host.max_stack_size(stack.item()).unwrap_or(64).saturating_mul(mult).min(i32::MAX as u32);
    let mut moved = 0u32;
    for slot in slots.iter_mut().take(inv) {
        if stack.count() == 0 {
            break;
        }
        if slot.is_none() {
            let take = stack.count().min(max);
            let mut one = stack.clone();
            if let Ok(()) = one.set_count(take) {
                *slot = Some(one);
                moved += take;
                if stack.set_count(stack.count() - take).is_err() {
                    break;
                }
            }
        } else if let Some(cur) = slot.as_mut() {
            if ItemResource::of(cur).matches(&stack) && cur.count() < max {
                let take = (max - cur.count()).min(stack.count());
                if cur.set_count(cur.count() + take).is_ok() && stack.set_count(stack.count() - take).is_ok() {
                    moved += take;
                }
            }
        }
    }
    moved
}

fn pull_ground_items(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: Tier, n: u64, magnet: bool, filters: &[filter::FilterSpec]) {
    let Some((pos, level)) = player.entity().position(host).zip(player.level(host)) else { return };
    let cfg = config::get();
    let range = if magnet { cfg.magnet_radius } else { cfg.pickup_radius } as f64;
    let _ = n;
    let Some(entities) = level.entities_in(
        host,
        [pos[0] - range, pos[1] - range, pos[2] - range],
        [pos[0] + range, pos[1] + range, pos[2] + range],
    ) else { return };
    let Some(base) = place.stack(host) else { return };
    let mut storage = load_storage(host, &base, tier.inv + tier.upg);
    let mut changed = false;
    for entity in entities {
        let Some(item_entity) = host.item_entity(entity) else { continue };
        if item_entity.pickup_delay(host).unwrap_or(0) > 40 {
            continue;
        }
        let Some(stack) = item_entity.stack(host) else { continue };
        if !filter::specs_allow(host, filters, &stack) {
            continue;
        }
        let total = stack.count();
        let moved = insert_all(host, &mut storage, tier.inv, stack.clone());
        if moved == 0 {
            continue;
        }
        changed = true;
        if moved >= total {
            entity.discard(host);
        } else {
            let mut rest = stack.clone();
            if rest.set_count(total - moved).is_ok() {
                let _ = item_entity.set_stack(host, rest);
            }
        }
    }
    if changed {
        let _ = host.transaction(|host, tx| {
            let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
            save_storage(host, &mut base, &storage);
            place.edit(host, tx, |s| *s = base.clone());
            Ok(())
        });
    }
}

fn try_feed(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: Tier, filters: &[filter::FilterSpec]) {
    if player.needs_food(host) != Some(true) {
        return;
    }
    let Some(base) = place.stack(host) else { return };
    let mut storage = load_storage(host, &base, tier.inv + tier.upg);
    let Some(food_id) = ComponentId::new("minecraft:food") else { return };
    let mut changed = false;
    for slot in storage.iter_mut().take(tier.inv) {
        let Some(stack) = slot else { continue };
        if !filter::specs_allow(host, filters, stack) {
            continue;
        }
        let Some(value) = ItemResource::of(stack).value(host, &food_id) else { continue };
        let nutrition = match value.get("nutrition") { Some(Tag::Int(v)) => *v, _ => continue };
        let saturation = match value.get("saturation") { Some(Tag::Float(bits)) => f32::from_bits(*bits), Some(Tag::Double(bits)) => f64::from_bits(*bits) as f32, _ => 0.0 };
        if !player.feed(host, nutrition, saturation) {
            continue;
        }
        if stack.count() <= 1 {
            *slot = None;
        } else {
            let _ = stack.set_count(stack.count() - 1);
        }
        changed = true;
        break;
    }
    if changed {
        let _ = host.transaction(|host, tx| {
            let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
            save_storage(host, &mut base, &storage);
            place.edit(host, tx, |s| *s = base.clone());
            Ok(())
        });
    }
}

fn refill_player_inventory(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: Tier) {
    let Some(base) = place.stack(host) else { return };
    let mut storage = load_storage(host, &base, tier.inv + tier.upg);
    let Some(inv_slots) = player.inventory_slots(host) else { return };
    let mut moves: Vec<(u32, ItemStack)> = Vec::new();
    for (raw_slot, stack) in inv_slots {
        let slot_num = raw_slot as i32;
        if !(0..36).contains(&slot_num) {
            continue;
        }
        let max = host.max_stack_size(stack.item()).unwrap_or(64);
        if stack.count() >= max {
            continue;
        }
        let mut need = max - stack.count();
        let mut updated = stack.clone();
        for bag_slot in storage.iter_mut().take(tier.inv) {
            if need == 0 {
                break;
            }
            let Some(bag_stack) = bag_slot else { continue };
            if !ItemResource::of(&updated).matches(bag_stack) {
                continue;
            }
            let take = need.min(bag_stack.count());
            if take == 0 {
                continue;
            }
            if updated.set_count(updated.count() + take).is_err() {
                continue;
            }
            if bag_stack.count() == take {
                *bag_slot = None;
            } else if bag_stack.set_count(bag_stack.count() - take).is_err() {
                continue;
            }
            need -= take;
        }
        if need != max - stack.count() {
            moves.push((slot_num as u32, updated));
        }
    }
    if moves.is_empty() {
        return;
    }
    let _ = host.transaction(|host, tx| {
        for (slot, stack) in moves {
            let place = ItemPlace::PlayerSlot { player: player.uuid(), slot: slot as i32 };
            place.edit(host, tx, |s| *s = stack.clone());
        }
        let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
        save_storage(host, &mut base, &storage);
        place.edit(host, tx, |s| *s = base.clone());
        Ok(())
    });
}

fn void_filtered_items(host: &mut dyn ServerHost, place: &ItemPlace, tier: Tier, filters: &[filter::FilterSpec]) {
    let Some(base) = place.stack(host) else { return };
    let mut storage = load_storage(host, &base, tier.inv + tier.upg);
    let mut changed = false;
    for slot in storage.iter_mut().take(tier.inv) {
        let Some(stack) = slot else { continue };
        if filter::specs_allow(host, filters, stack) {
            *slot = None;
            changed = true;
            break;
        }
    }
    if changed {
        let _ = host.transaction(|host, tx| {
            let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
            save_storage(host, &mut base, &storage);
            place.edit(host, tx, |s| *s = base.clone());
            Ok(())
        });
    }
}

fn apply_alchemy(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: Tier) {
    let Some(base) = place.stack(host) else { return };
    let mut storage = load_storage(host, &base, tier.inv + tier.upg);
    let Some(potion_component) = ComponentId::new("minecraft:potion_contents") else { return };
    let Some(entity) = host.living(player.entity()) else { return };
    let mut used = false;
    for slot in storage.iter_mut().take(tier.inv) {
        let Some(stack) = slot else { continue };
        let id = stack.item().id(host);
        if id != "minecraft:potion" && id != "minecraft:splash_potion" && id != "minecraft:lingering_potion" {
            continue;
        }
        let Some(Tag::Compound(contents)) = ItemResource::of(stack).value(host, &potion_component) else { continue };
        let Some(Tag::String(potion)) = contents.get(&"potion".into()) else { continue };
        let Ok(potion) = potion.to_string() else { continue };
        let Some((effect, duration, amplifier)) = potion_effect_for(&potion) else { continue };
        let Some(effect_key) = host.effect_key(effect) else { continue };
        let active = ActiveEffect::new(effect_key, duration, amplifier, false, true, true);
        if entity.add_effect(host, &active) {
            if stack.count() <= 1 {
                *slot = None;
            } else {
                let _ = stack.set_count(stack.count() - 1);
            }
            used = true;
            break;
        }
    }
    if used {
        let _ = host.transaction(|host, tx| {
            let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
            save_storage(host, &mut base, &storage);
            place.edit(host, tx, |s| *s = base.clone());
            Ok(())
        });
    }
}

pub(crate) fn potion_effect_for(potion: &str) -> Option<(&'static str, i32, i32)> {
    Some(match potion {
        "minecraft:healing" | "minecraft:strong_healing" => ("minecraft:instant_health", 1, if potion.contains("strong") { 1 } else { 0 }),
        "minecraft:harming" | "minecraft:strong_harming" => ("minecraft:instant_damage", 1, if potion.contains("strong") { 1 } else { 0 }),
        "minecraft:regeneration" | "minecraft:long_regeneration" | "minecraft:strong_regeneration" => ("minecraft:regeneration", if potion.contains("long") { 1800 } else { 900 }, if potion.contains("strong") { 1 } else { 0 }),
        "minecraft:swiftness" | "minecraft:long_swiftness" | "minecraft:strong_swiftness" => ("minecraft:speed", if potion.contains("long") { 4800 } else { 3600 }, if potion.contains("strong") { 1 } else { 0 }),
        "minecraft:slowness" => ("minecraft:slowness", 1800, 0),
        "minecraft:strength" | "minecraft:long_strength" | "minecraft:strong_strength" => ("minecraft:strength", if potion.contains("long") { 4800 } else { 3600 }, if potion.contains("strong") { 1 } else { 0 }),
        "minecraft:leaping" | "minecraft:long_leaping" | "minecraft:strong_leaping" => ("minecraft:jump_boost", if potion.contains("long") { 4800 } else { 3600 }, if potion.contains("strong") { 1 } else { 0 }),
        "minecraft:fire_resistance" | "minecraft:long_fire_resistance" => ("minecraft:fire_resistance", if potion.contains("long") { 9600 } else { 3600 }, 0),
        "minecraft:water_breathing" | "minecraft:long_water_breathing" => ("minecraft:water_breathing", if potion.contains("long") { 9600 } else { 3600 }, 0),
        "minecraft:night_vision" | "minecraft:long_night_vision" => ("minecraft:night_vision", if potion.contains("long") { 9600 } else { 3600 }, 0),
        "minecraft:invisibility" | "minecraft:long_invisibility" => ("minecraft:invisibility", if potion.contains("long") { 9600 } else { 3600 }, 0),
        "minecraft:poison" | "minecraft:long_poison" | "minecraft:strong_poison" => ("minecraft:poison", if potion.contains("long") { 1800 } else { 900 }, if potion.contains("strong") { 1 } else { 0 }),
        "minecraft:weakness" | "minecraft:long_weakness" => ("minecraft:weakness", if potion.contains("long") { 4800 } else { 1800 }, 0),
        "minecraft:slow_falling" | "minecraft:long_slow_falling" => ("minecraft:slow_falling", if potion.contains("long") { 4800 } else { 1800 }, 0),
        "minecraft:luck" => ("minecraft:luck", 6000, 0),
        "minecraft:turtle_master" | "minecraft:long_turtle_master" | "minecraft:strong_turtle_master" => ("minecraft:resistance", if potion.contains("long") { 1200 } else { 400 }, if potion.contains("strong") { 3 } else { 2 }),
        _ => return None,
    })
}

fn auto_smelt(host: &mut dyn ServerHost, place: &ItemPlace, tier: Tier, filter: Option<&[String]>) {
    fn cooked(host: &dyn Host, id: &str) -> Option<&'static str> {
        let _ = host;
        Some(match id {
            "minecraft:raw_iron" => "minecraft:iron_ingot",
            "minecraft:raw_gold" => "minecraft:gold_ingot",
            "minecraft:raw_copper" => "minecraft:copper_ingot",
            "minecraft:ancient_debris" => "minecraft:netherite_scrap",
            "minecraft:cobblestone" => "minecraft:stone",
            "minecraft:sand" => "minecraft:glass",
            "minecraft:clay_ball" => "minecraft:brick",
            "minecraft:beef" => "minecraft:cooked_beef",
            "minecraft:porkchop" => "minecraft:cooked_porkchop",
            "minecraft:chicken" => "minecraft:cooked_chicken",
            "minecraft:cod" => "minecraft:cooked_cod",
            "minecraft:salmon" => "minecraft:cooked_salmon",
            "minecraft:potato" => "minecraft:baked_potato",
            "minecraft:kelp" => "minecraft:dried_kelp",
            _ => return None,
        })
    }
    let Some(base) = place.stack(host) else { return };
    let mut storage = load_storage(host, &base, tier.inv + tier.upg);
    let mut changed = false;
    for index in 0..tier.inv {
        let Some(stack) = storage[index].as_ref() else { continue };
        let id = stack.item().id(host);
        if !allowed_by_filter(filter, &id) {
            continue;
        }
        let Some(result_id) = cooked(host, &id) else { continue };
        let Ok(ident) = Identifier::parse(result_id) else { continue };
        let Some(key) = host.item_key(&ident) else { continue };
        let Some(new_stack) = ItemStack::new(key, stack.count()) else { continue };
        storage[index] = Some(new_stack);
        changed = true;
        break;
    }
    if changed {
        let _ = host.transaction(|host, tx| {
            let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
            save_storage(host, &mut base, &storage);
            place.edit(host, tx, |s| *s = base.clone());
            Ok(())
        });
    }
}

/// Custom screen + slot rules for each box size.
struct BackpackMenuPart {
    tier: Tier,
}

impl BackpackMenuPart {
    fn screen(&self) -> Screen {
        backpack_screen(self.tier.inv, self.tier.upg)
    }
}

fn grid_screen(inv: usize, upg: usize, cols: usize, top: f32) -> Screen {
    const SLOT: f32 = 18.0;
    let rows = inv.div_ceil(cols.max(1));
    let width = 8.0 + cols as f32 * SLOT + 8.0;
    let inv_y = top;
    let upg_y = inv_y + rows as f32 * SLOT + if upg > 0 { 8.0 } else { 0.0 };
    let player_y = upg_y + if upg > 0 { upg.div_ceil(cols.max(1)) as f32 * SLOT + 12.0 } else { 8.0 };
    let height = player_y + 58.0 + 18.0 + 8.0;
    let mut slots = Vec::with_capacity(inv + upg);
    for index in 0..inv {
        let r = index / cols;
        let c = index % cols;
        slots.push(Some(ScreenSlot {
            position: [8.0 + c as f32 * SLOT, inv_y + r as f32 * SLOT],
            no_item_icon: None,
        }));
    }
    if upg > 0 {
        let upg_x = ((width - upg as f32 * SLOT) / 2.0).max(8.0);
        for index in 0..upg {
            slots.push(Some(ScreenSlot {
                position: [upg_x + index as f32 * SLOT, upg_y],
                no_item_icon: None,
            }));
        }
    }
    Screen {
        width,
        height,
        slots,
        inventory_y: player_y,
        inventory_x: 8.0 + ((cols as f32 - 9.0) * SLOT / 2.0).max(0.0),
        own_labels: false,
        own_background: false,
        ..Screen::default()
    }
}

fn backpack_screen(inv: usize, upg: usize) -> Screen {
    grid_screen(inv, upg, 12, 18.0)
}

#[mod_api::horizon_part]
impl MenuPart for BackpackMenuPart {
    fn menu_screen(&self, _host: &dyn ClientHost, _event: &mut MenuScreenEvent<'_>) -> Option<Screen> {
        Some(self.screen())
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut MenuScreenDrawEvent<'_>) {
        client::menu_screen_draw(host, event);
    }

    fn menu_screen_click(&self, host: &dyn ClientHost, event: &mut MenuScreenClickEvent<'_>) -> Option<i32> {
        client::menu_screen_click(host, event)
    }

    fn menu_screen_tooltip(&self, host: &dyn ClientHost, event: &mut MenuScreenTooltipEvent<'_>) {
        client::menu_screen_tooltip(host, event);
    }

    fn menu_slot_rules(&self, host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container != MenuContainer::Main {
            return;
        }
        let id = event.stack.item().id(host);
        if event.slot < self.tier.inv {
            let total = self.tier.inv + self.tier.upg;
            let mut current = Vec::with_capacity(total);
            for i in 0..total {
                current.push(event.context.slot(MenuContainer::Main, i).cloned());
            }
            let mult = extras::stack_multiplier(host, &current, self.tier.inv);
            let base = host.max_stack_size(event.stack.item()).unwrap_or(64);
            event.max_stack = base.saturating_mul(mult).min(i32::MAX as u32);
            return;
        }
        if event.slot >= self.tier.inv {
            if event.slot >= self.tier.inv + self.tier.upg {
                event.may_place = false;
                return;
            }
            event.may_place = is_upgrade_id(&id);
            if event.may_place {
                event.max_stack = 1;
            }
        } else if is_backpack_id(&id) {
            let mut inception = false;
            for i in self.tier.inv..self.tier.inv + self.tier.upg {
                if let Some(stack) = event.context.slot(MenuContainer::Main, i) {
                    if stack.item().id(host) == "sophisticatedbackpacks:inception_upgrade" {
                        inception = true;
                    }
                }
            }
            event.may_place = inception;
        }
    }
}


const FILTERABLE_UPGRADES: &[&str] = &[
    "pickup_upgrade", "advanced_pickup_upgrade",
    "filter_upgrade", "advanced_filter_upgrade",
    "magnet_upgrade", "advanced_magnet_upgrade",
    "void_upgrade", "advanced_void_upgrade",
    "feeding_upgrade", "advanced_feeding_upgrade",
    "compacting_upgrade", "advanced_compacting_upgrade",
    "smelting_upgrade", "auto_smelting_upgrade",
    "blasting_upgrade", "auto_blasting_upgrade",
    "smoking_upgrade", "auto_smoking_upgrade",
    "restock_upgrade", "advanced_restock_upgrade",
    "deposit_upgrade", "advanced_deposit_upgrade",
    "refill_upgrade", "advanced_refill_upgrade",
    "alchemy_upgrade", "advanced_alchemy_upgrade",
    "jukebox_upgrade", "advanced_jukebox_upgrade",
    "tool_swapper_upgrade", "advanced_tool_swapper_upgrade",
    "anvil_upgrade", "smithing_upgrade", "crafting_upgrade",
    "stonecutter_upgrade", "sleeping_upgrade",
];

fn menu_key_for(host: &dyn Host, menu_id: &str) -> Option<MenuKey> {
    host.menu_keys().into_iter().find(|key| key.id(host) == menu_id)
}

fn open_held_menu(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    hand: Hand,
    menu_id: &str,
    title: &str,
    slots: usize,
) -> Option<InteractionResult> {
    let menu = menu_key_for(host, menu_id)?;
    let window = player
        .open_mod_menu(host, menu, Text::literal(title), Vec::new(), None, MenuReplace::CloseFirst)
        .ok()??;
    let places: Vec<MenuSlotPlace> = (0..slots)
        .map(|slot| MenuSlotPlace::HeldItem { hand, slot })
        .collect();
    let _ = player.back_mod_menu_slots(host, window, places);
    Some(InteractionResult::Success)
}

/// Hidden 27-slot filter storage on an upgrade item, backed by its own component.
struct FilterHandler {
    place: ItemPlace,
}

impl FilterHandler {
    fn read(&self, host: &mut dyn ServerHost) -> Option<Vec<Option<ItemStack>>> {
        let stack = self.place.stack(host)?;
        Some(load_with(host, &stack, &FILTER_COMPONENT, FILTER_SLOTS))
    }
    fn write(&self, host: &mut dyn ServerHost, tx: &Transaction, slots: &[Option<ItemStack>]) -> bool {
        let Some(mut stack) = self.place.stack(host) else { return false };
        save_with(host, &mut stack, &FILTER_COMPONENT, slots);
        self.place.edit(host, tx, |s| *s = stack.clone())
    }
}

impl ResourceHandler<ItemResource> for FilterHandler {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        FILTER_SLOTS
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        let slots = self.read(host)?;
        slots.get(index)?.as_ref().map(ItemResource::of)
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        let Some(slots) = self.read(host) else { return 0 };
        slots.get(index).and_then(|s| s.as_ref()).map_or(0, |s| s.count())
    }
    fn capacity(&self, _host: &mut dyn ServerHost, index: usize, _resource: &ItemResource) -> u32 {
        if index < FILTER_SLOTS { 1 } else { 0 }
    }
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, _resource: &ItemResource) -> bool {
        let _ = host;
        index < FILTER_SLOTS
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &ItemResource, amount: u32) -> u32 {
        if index >= FILTER_SLOTS || amount == 0 {
            return 0;
        }
        let Some(mut slots) = self.read(host) else { return 0 };
        if slots[index].is_some() {
            return 0;
        }
        let Some(mut stack) = resource.to_stack(1) else { return 0 };
        if stack.set_count(1).is_err() {
            return 0;
        }
        slots[index] = Some(stack);
        if self.write(host, tx, &slots) { 1 } else { 0 }
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &ItemResource, amount: u32) -> u32 {
        if index >= FILTER_SLOTS || amount == 0 {
            return 0;
        }
        let Some(mut slots) = self.read(host) else { return 0 };
        let Some(stack) = slots[index].as_ref() else { return 0 };
        if !resource.matches(stack) {
            return 0;
        }
        slots[index] = None;
        if self.write(host, tx, &slots) { 1 } else { 0 }
    }
}

struct FilterUpgradePart;

#[mod_api::horizon_part]
impl ItemPart for FilterUpgradePart {
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.player(event.player)?;
        open_held_menu(host, player, event.hand, "sophisticatedbackpacks:filter", "Filter", FILTER_SLOTS)
    }
}

/// Right-clicking a tank upgrade with a bucket (in the other hand) fills or drains its tank.
struct TankPart;

#[mod_api::horizon_part]
impl ItemPart for TankPart {
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.player(event.player)?;
        let other_hand = match event.hand {
            Hand::Main => Hand::Off,
            _ => Hand::Main,
        };
        let other_place = ItemPlace::PlayerHand { player: player.uuid(), hand: other_hand };
        let other = other_place.stack(host)?;
        let other_id = other.item().id(host);
        let tank_place = ItemPlace::PlayerHand { player: player.uuid(), hand: event.hand };
        let handler = tank_place.capability(host, &ITEM_FLUIDS)?;
        let other_cap = other_place.capability(host, &ITEM_FLUIDS);
        let moved = host.transaction(|host, tx| {
            let mut out = false;
            if let Some(other_handler) = &other_cap {
                if let Some(resource) = other_handler.resource(host, 0) {
                    let available = other_handler.amount(host, 0).min(8000);
                    let inserted = handler.insert(host, tx, 0, &resource, available);
                    if inserted > 0 {
                        let taken = other_handler.extract(host, tx, 0, &resource, inserted);
                        if taken > 0 {
                            let remaining = other_handler.amount(host, 0);
                            if remaining == 0 {
                                if let Ok(ident) = Identifier::parse("minecraft:bucket") {
                                    if let Some(key) = host.item_key(&ident) {
                                        if let Some(empty_bucket) = ItemStack::new(key, 1) {
                                            let bucket_res = ItemResource::of(&empty_bucket);
                                            other_place.exchange(host, tx, &bucket_res, other.count());
                                        }
                                    }
                                }
                            }
                            out = true;
                        }
                    }
                } else if other_id == "minecraft:water_bucket" || other_id == "minecraft:lava_bucket" {
                    let fluid = if other_id == "minecraft:water_bucket" { "minecraft:water" } else { "minecraft:lava" };
                    if let Ok(ident) = Identifier::parse("minecraft:bucket") {
                        if let Some(key) = host.item_key(&ident) {
                            if let Some(empty_bucket) = ItemStack::new(key, other.count()) {
                                let bucket_res = ItemResource::of(&empty_bucket);
                                if let Some(filled) = handler.resource(host, 0) {
                                    let _ = (fluid, filled);
                                }
                                other_place.exchange(host, tx, &bucket_res, other.count());
                                out = true;
                            }
                        }
                    }
                }
            } else if other_id == "minecraft:bucket" {
                if let Some(current) = handler.resource(host, 0) {
                    let extracted = handler.extract(host, tx, 0, &current, 1000);
                    if extracted == 1000 {
                        let fluid_id = current.fluid().key().map(|k| k.id(host));
                        if let Some(fluid_id) = fluid_id {
                            let filled = if fluid_id == "minecraft:water" { "minecraft:water_bucket" } else if fluid_id == "minecraft:lava" { "minecraft:lava_bucket" } else { "" };
                            if !filled.is_empty() {
                                if let Ok(ident) = Identifier::parse(filled) {
                                    if let Some(key) = host.item_key(&ident) {
                                        if let Some(bucket) = ItemStack::new(key, other.count()) {
                                            let bucket_res = ItemResource::of(&bucket);
                                            other_place.exchange(host, tx, &bucket_res, other.count());
                                            out = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Ok::<bool, ()>(out)
        }).ok().unwrap_or(false);
        if moved { Some(InteractionResult::Success) } else { None }
    }
}

struct BatteryPart;

#[mod_api::horizon_part]
impl ItemPart for BatteryPart {
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        // Energy is exposed through ITEM_ENERGY; right-clicking with a redstone block in the
        // other hand injects a small charge so the item is testable without another energy mod.
        let HostSide::Server(host) = host else {
            return None;
        };
        let player = host.player(event.player)?;
        let other_hand = match event.hand { Hand::Main => Hand::Off, _ => Hand::Main };
        let other_place = ItemPlace::PlayerHand { player: player.uuid(), hand: other_hand };
        let other = other_place.stack(host)?;
        if other.item().id(host) != "minecraft:redstone_block" {
            return None;
        }
        let place = ItemPlace::PlayerHand { player: player.uuid(), hand: event.hand };
        let handler = place.capability(host, &ITEM_ENERGY)?;
        let moved = host.transaction(|host, tx| {
            let got = handler.insert(host, tx, 1000);
            if got > 0 {
                if other.count() > 1 {
                    let mut rest = other.clone();
                    let _ = rest.set_count(other.count() - 1);
                    let res = ItemResource::of(&rest);
                    other_place.exchange(host, tx, &res, rest.count());
                } else {
                    let res = ItemResource::of(&other);
                    other_place.extract(host, tx, &res, 1);
                }
            }
            Ok::<bool, ()>(got > 0)
        }).ok().unwrap_or(false);
        if moved { Some(InteractionResult::Success) } else { None }
    }
}

pub(crate) fn filter_ids_of_upgrade(host: &dyn Host, stack: &ItemStack) -> Vec<String> {
    load_with(host, stack, &FILTER_COMPONENT, FILTER_SLOTS)
        .into_iter()
        .flatten()
        .map(|s| s.item().id(host))
        .collect()
}

fn strs(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[allow(dead_code)]
fn combined_filter(
    host: &dyn Host,
    slots: &[Option<ItemStack>],
    inv: usize,
    upgrade_names: &[String],
) -> Option<Vec<String>> {
    let mut ids = Vec::new();
    let mut configured = false;
    for stack in slots[inv..].iter().flatten() {
        let id = stack.item().id(host);
        let Some(name) = id.strip_prefix("sophisticatedbackpacks:") else { continue };
        if !upgrade_names.iter().any(|n| n == name) {
            continue;
        }
        let found = filter_ids_of_upgrade(host, stack);
        if !found.is_empty() {
            configured = true;
            ids.extend(found);
        }
    }
    if configured { Some(ids) } else { None }
}

#[allow(dead_code)]
fn allowed_by_filter(filter: Option<&[String]>, id: &str) -> bool {
    match filter {
        None => true,
        Some(ids) => ids.iter().any(|f| f == id),
    }
}

pub(crate) fn captured_mobs(host: &dyn Host, stack: &ItemStack) -> Vec<String> {
    let Some(comp) = stack.get(&BACKPACK_COMPONENT) else { return Vec::new() };
    let Some(Tag::List(list)) = comp.get(&"Mobs".into()) else { return Vec::new() };
    list.iter().filter_map(|t| match t {
        Tag::String(s) => s.to_string().ok().filter(|s| !s.is_empty()),
        _ => None,
    }).collect()
}

pub(crate) fn write_captured_mobs(host: &dyn Host, stack: &mut ItemStack, mobs: &[String]) {
    let mut comp = stack.get(&BACKPACK_COMPONENT).unwrap_or_default();
    comp.insert("Mobs".into(), Tag::List(mobs.iter().map(|m| Tag::String(m.as_str().into())).collect()));
    let _ = stack.set(&BACKPACK_COMPONENT, comp);
}

fn is_hostile_kind(kind: &str) -> bool {
    matches!(kind, "minecraft:zombie" | "minecraft:skeleton" | "minecraft:creeper" | "minecraft:spider" | "minecraft:enderman" | "minecraft:witch" | "minecraft:slime" | "minecraft:magma_cube" | "minecraft:blaze" | "minecraft:ghast" | "minecraft:drowned" | "minecraft:husk" | "minecraft:stray" | "minecraft:pillager" | "minecraft:vindicator" | "minecraft:ravager" | "minecraft:evoker" | "minecraft:vex" | "minecraft:phantom" | "minecraft:guardian" | "minecraft:elder_guardian" | "minecraft:wither_skeleton" | "minecraft:piglin_brute" | "minecraft:zoglin" | "minecraft:hoglin" | "minecraft:silverfish" | "minecraft:endermite" | "minecraft:shulker" | "minecraft:breeze" | "minecraft:bogged" | "minecraft:warden" | "minecraft:wither" | "minecraft:ender_dragon")
}

fn dye_color(id: &str) -> Option<&'static str> {
    Some(match id {
        "minecraft:white_dye" => "#F9FFFE",
        "minecraft:orange_dye" => "#F9801D",
        "minecraft:magenta_dye" => "#C74EBD",
        "minecraft:light_blue_dye" => "#3AB3DA",
        "minecraft:yellow_dye" => "#FED83D",
        "minecraft:lime_dye" => "#80C71F",
        "minecraft:pink_dye" => "#F38BAA",
        "minecraft:gray_dye" => "#474F52",
        "minecraft:light_gray_dye" => "#9D9D97",
        "minecraft:cyan_dye" => "#169C9C",
        "minecraft:purple_dye" => "#8932B8",
        "minecraft:blue_dye" => "#3C44AA",
        "minecraft:brown_dye" => "#835432",
        "minecraft:green_dye" => "#5E7C16",
        "minecraft:red_dye" => "#B02E26",
        "minecraft:black_dye" => "#1D1D21",
        _ => return None,
    })
}

/// Block part for a placeable backpack block.
struct BackpackBlockPart {
    tier: Tier,
}

#[mod_api::horizon_part]
impl BlockPart for BackpackBlockPart {
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let level = player.level(host)?;
        let be = host.block_entity(level, event.click.pos)?;
        if player.open_menu(host, be).unwrap_or(false) {
            Some(InteractionResult::Success)
        } else {
            None
        }
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        if player.entity().is_crouching(host).unwrap_or(false) {
            return None;
        }
        let level = player.level(host)?;
        let be = host.block_entity(level, event.click.pos)?;
        if player.open_menu(host, be).unwrap_or(false) {
            Some(InteractionResult::Success)
        } else {
            None
        }
    }

    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        let Some(stack) = event.stack else { return };
        let slots = load_storage(host, stack, self.tier.inv + self.tier.upg);
        let Some(be) = host.block_entity(event.level, event.pos) else { return };
        let _ = host.transaction(|host, tx| {
            // Marker data so the block entity is recognizable in saved data.
            let mut data = Compound::new();
            data.insert("BackpackTier".into(), Tag::String(self.tier.item.into()));
            let _ = be.merge_data(host, data);
            for (index, slot) in slots.iter().enumerate() {
                let _ = be.set_item_slot(host, tx, index as u32, slot.clone());
            }
            Ok::<(), ()>(())
        });
    }

    fn on_destroyed_by_player(&self, host: &mut dyn ServerHost, event: &mut OnDestroyedByPlayerEvent<'_>) -> Option<bool> {
        let player = host.player(event.player);
        let Some(level) = player.and_then(|p| p.level(host)) else { return None };
        let Some(be) = host.block_entity(level, event.pos) else { return None };
        let total = self.tier.inv + self.tier.upg;
        let mut slots = vec![None; total];
        for index in 0..total {
            if let Ok(Some(stack)) = be.item_slot(host, index as u32) {
                slots[index] = Some(stack);
            }
        }
        let Ok(ident) = Identifier::parse(self.tier.item) else { return None };
        let Some(key) = host.item_key(&ident) else { return None };
        let Some(mut stack) = ItemStack::new(key, 1) else { return None };
        save_storage(host, &mut stack, &slots);
        let [x, y, z] = event.pos;
        let _ = level.spawn_item(host, x as f64 + 0.5, y as f64 + 0.5, z as f64 + 0.5, stack, 0);
        let _ = host.transaction(|host, tx| {
            for index in 0..total {
                let _ = be.set_item_slot(host, tx, index as u32, None);
            }
            Ok::<(), ()>(())
        });
        // Let vanilla finish breaking the block; its loot table is empty.
        None
    }
}

/// Client screen for the block form of every backpack tier.
struct BackpackBlockEntityPart;

impl BlockPart for BackpackBlockEntityPart {
    fn block_subscribed(&self) -> &'static [Option<HookId>] { &[] }
}

#[mod_api::horizon_part]
impl BlockEntityPart for BackpackBlockEntityPart {
    fn screen(&self, _host: &dyn Host, event: &mut ScreenEvent<'_>) -> Option<Screen> {
        let tier = tier_by_id(event.block)?;
        Some(backpack_screen(tier.inv, tier.upg))
    }

    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut MenuButtonEvent<'_>) {
        let button = event.context.id;
        let uuid = event.context.player;
        hooks::block_menu_button(host, uuid, button);
    }
}

/// Generic flat inventory screen used by the filter editor.
struct FilterMenuPart;

#[mod_api::horizon_part]
impl MenuPart for FilterMenuPart {
    fn menu_screen(&self, _host: &dyn ClientHost, _event: &mut MenuScreenEvent<'_>) -> Option<Screen> {
        Some(grid_screen(FILTER_SLOTS, 0, 9, 18.0))
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut MenuScreenDrawEvent<'_>) {
        client::menu_screen_draw(host, event);
    }

    fn menu_screen_click(&self, host: &dyn ClientHost, event: &mut MenuScreenClickEvent<'_>) -> Option<i32> {
        client::menu_screen_click(host, event)
    }

    fn menu_screen_tooltip(&self, host: &dyn ClientHost, event: &mut MenuScreenTooltipEvent<'_>) {
        client::menu_screen_tooltip(host, event);
    }

    fn menu_slot_rules(&self, _host: &dyn Host, event: &mut MenuSlotRulesEvent<'_>) {
        if event.container == MenuContainer::Main {
            event.may_place = true;
            event.max_stack = 1;
        }
    }
}

#[derive(Default)]
pub struct Mod;

#[mod_api::horizon_mod]
impl Hooks for Mod {
    fn component_types(&self, _context: &RegistrationContext, event: &mut ComponentTypesEvent<'_>) {
        event.types.push(BACKPACK_COMPONENT_ID.to_owned());
        event.types.push(FILTER_COMPONENT_ID.to_owned());
        event.types.push(TANK_COMPONENT_ID.to_owned());
        event.types.push(ENERGY_COMPONENT_ID.to_owned());
        event.types.push("sophisticatedbackpacks:smelt_state".to_owned());
        event.types.push("sophisticatedbackpacks:xp_storage".to_owned());
    }

    fn item_crafted(&self, host: &mut dyn ServerHost, event: &mut ItemCraftedEvent<'_>) {
        let id = event.stack.item().id(host);
        if !is_backpack_id(&id) {
            return;
        }
        // Dye recipe: a backpack plus any dye writes `MainColor` into the backpack component.
        let mut dye_hex: Option<&'static str> = None;
        for input in event.inputs.iter().flatten() {
            let iid = input.item().id(host);
            if let Some(color) = dye_color(&iid) {
                if event.inputs.iter().flatten().any(|s| is_backpack_id(&s.item().id(host))) {
                    dye_hex = Some(color);
                }
            }
        }
        if let Some(color) = dye_hex {
            let Some(player) = host.player(event.player) else { return };
            let apply_dye = |host: &mut dyn ServerHost, tx: &Transaction, place: &ItemPlace| -> bool {
                let Some(mut updated) = place.stack(host) else { return false };
                if updated.item().id(host) != id { return false; }
                let mut comp = updated.get(&BACKPACK_COMPONENT).unwrap_or_default();
                comp.insert("MainColor".into(), Tag::String(color.into()));
                if updated.set(&BACKPACK_COMPONENT, comp).is_err() { return false; }
                let snapshot = updated.clone();
                place.edit(host, tx, |s| *s = snapshot.clone())
            };
            if let Some(menu) = player.container_menu(host) {
                if let Some(Some(cursor)) = menu.carried(host) {
                    if cursor.item().id(host) == id {
                        let place = ItemPlace::PlayerCursor { menu };
                        let _ = host.transaction(|host, tx| { apply_dye(host, tx, &place); Ok::<(), ()>(()) });
                        return;
                    }
                }
            }
            if let Some(slots) = player.inventory_slots(host) {
                if let Some((raw, _)) = slots.into_iter().find(|(raw, stack)| {
                    *raw < 36 && stack.item().id(host) == id
                }) {
                    let place = ItemPlace::PlayerSlot { player: player.uuid(), slot: raw as i32 };
                    let _ = host.transaction(|host, tx| { apply_dye(host, tx, &place); Ok::<(), ()>(()) });
                    return;
                }
            }
        }
        let Some((old_comp, old_container)) = event.inputs.iter().flatten().find_map(|input| {
            if is_backpack_id(&input.item().id(host)) {
                Some((input.get(&BACKPACK_COMPONENT), input.get(&CONTAINER_COMPONENT)))
            } else {
                None
            }
        }) else {
            return;
        };
        if old_comp.is_none() && old_container.is_none() {
            return;
        }
        let Some(player) = host.player(event.player) else { return };
        let mut apply = |host: &mut dyn ServerHost, tx: &Transaction, place: &ItemPlace| -> bool {
            let Some(mut updated) = place.stack(host) else { return false };
            if updated.item().id(host) != id
                || updated.get(&BACKPACK_COMPONENT).is_some()
                || updated.get(&CONTAINER_COMPONENT).is_some()
            {
                return false;
            }
            if let Some(comp) = old_comp.clone()
                && updated.set(&BACKPACK_COMPONENT, comp).is_err()
            {
                return false;
            }
            if let Some(container) = old_container.clone()
                && updated.set(&CONTAINER_COMPONENT, container).is_err()
            {
                return false;
            }
            let snapshot = updated.clone();
            place.edit(host, tx, |s| *s = snapshot.clone())
        };
        if let Some(menu) = player.container_menu(host) {
            if let Some(Some(cursor)) = menu.carried(host) {
                if cursor.item().id(host) == id && cursor.get(&BACKPACK_COMPONENT).is_none() {
                    let place = ItemPlace::PlayerCursor { menu };
                    let _ = host.transaction(|host, tx| {
                        apply(host, tx, &place);
                        Ok::<(), ()>(())
                    });
                    return;
                }
            }
        }
        let Some(slots) = player.inventory_slots(host) else { return };
        let target = slots.into_iter().find(|(raw, stack)| {
            *raw < 36 && stack.item().id(host) == id && stack.get(&BACKPACK_COMPONENT).is_none()
        });
        if let Some((raw, _)) = target {
            let place = ItemPlace::PlayerSlot { player: player.uuid(), slot: raw as i32 };
            let _ = host.transaction(|host, tx| {
                apply(host, tx, &place);
                Ok::<(), ()>(())
            });
        }
    }

    fn item_expire(&self, host: &mut dyn ServerHost, event: &mut ItemExpireEvent<'_>) {
        let id = event.stack.item().id(host);
        if !is_backpack_id(&id) {
            return;
        }
        let Some(tier) = tier_by_id(&id) else { return };
        let slots = load_storage(host, event.stack, tier.inv + tier.upg);
        if has_upgrade(&slots, tier.inv, host, "everlasting_upgrade") {
            event.extra_life = event.extra_life.max(32000);
        }
    }

    fn register_configs(&self, host: HostSide, event: &mut RegisterConfigsEvent<'_>) {
        hooks::register_configs(host, event);
    }

    fn config_loading(&self, host: HostSide, event: &mut ConfigLoadingEvent<'_>) {
        hooks::config_changed(host, event);
    }

    fn config_reloading(&self, host: HostSide, event: &mut ConfigReloadingEvent<'_>) {
        hooks::config_changed(host, &mut ConfigLoadingEvent { config: event.config });
    }

    fn pickup_xp(&self, host: &mut dyn ServerHost, event: &mut PickupXpEvent<'_>) -> Flow {
        hooks::pickup_xp(host, event)
    }

    fn register_commands(&self, host: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        let _ = host;
        hooks::register_commands(event);
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut RunModCommandEvent<'_>) -> Flow {
        hooks::run_command(host, event)
    }

    fn loot_table_load(&self, _context: &dyn DataLoadContext, event: &mut LootTableLoadEvent<'_>) {
        hooks::loot_table_load(event);
    }

    fn register_item_tint_sources(&self, _context: &RegistrationContext, event: &mut RegisterItemTintSourcesEvent<'_>) {
        client::register_item_tint_sources(event);
    }

    fn item_tint_source(&self, host: &dyn ClientHost, event: &mut ItemTintSourceEvent<'_>) {
        client::item_tint_source(host, event);
    }

    fn client_tick_pre(&self, host: &mut dyn ClientHost, event: &mut ClientTickPreEvent) {
        client::client_tick_pre(host, event);
    }

    fn render_player_post(&self, host: &dyn ClientHost, event: &mut RenderPlayerPostEvent<'_>) {
        client::render_player_post(host, event);
    }

    fn menu_clicked(&self, host: &mut dyn ServerHost, event: &mut MenuClickedEvent) {
        hooks::menu_clicked(host, event);
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        for tier in TIERS {
            let t = *tier;
            let key = r.item_key(t.item);
            r.item_part(key, BackpackItemPart { tier: t });
            let block_key = r.block_key(t.item);
            r.block_part(block_key, BackpackBlockPart { tier: t });
            let menu = t.item.to_owned();
            r.menu_part(&menu, BackpackMenuPart { tier: t });
            r.item_capability(&ITEM_ITEMS, t.item, move |_host, place| {
                Some(Box::new(BackpackHandler { place: place.clone(), inv: t.inv, upg: t.upg }))
            });
        }
        let block_names: Vec<&'static str> = TIERS.iter().map(|t| t.item).collect();
        let backpack_block_entity = r.block_entity_type("backpack").blocks(&block_names).build();
        let _ = r.block_entity_part(&backpack_block_entity, BackpackBlockEntityPart);
        r.menu_part("sophisticatedbackpacks:filter", FilterMenuPart);
        for name in FILTERABLE_UPGRADES {
            let full = format!("sophisticatedbackpacks:{name}");
            let key = r.item_key(&full);
            r.item_part(key, FilterUpgradePart);
            r.item_capability(&ITEM_ITEMS, &full, |_host, place| {
                Some(Box::new(FilterHandler { place: place.clone() }))
            });
        }
        if let Some(tank_component) = ComponentId::new(TANK_COMPONENT_ID) {
            r.item_capability(&ITEM_FLUIDS, "sophisticatedbackpacks:tank_upgrade", move |_host, place| {
                Some(Box::new(ItemComponentFluidTank::new(place.clone(), tank_component.clone(), 8000)))
            });
        }
        let tank_key = r.item_key("sophisticatedbackpacks:tank_upgrade");
        r.item_part(tank_key, TankPart);
        if let Some(energy_component) = ComponentId::new(ENERGY_COMPONENT_ID) {
            r.item_capability(&ITEM_ENERGY, "sophisticatedbackpacks:battery_upgrade", move |_host, place| {
                Some(Box::new(ItemComponentEnergy::new(place.clone(), energy_component.clone(), 1_000_000, 10_000, 10_000)))
            });
        }
        let battery_key = r.item_key("sophisticatedbackpacks:battery_upgrade");
        r.item_part(battery_key, BatteryPart);
    }
}
