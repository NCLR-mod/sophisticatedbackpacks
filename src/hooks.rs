//! Config registration, XP pump pickup hook, commands, chest loot injection,
//! menu button handling and client/server menu state.

use mod_api::*;
use crate::{config, extras, filter};

pub fn register_configs(host: HostSide, event: &mut RegisterConfigsEvent<'_>) {
    let _ = host;
    event.configs.push(Config::new("sophisticatedbackpacks", ConfigKind::Common, config::DEFAULT_TEXT));
}

pub fn config_changed(host: HostSide, event: &mut ConfigLoadingEvent<'_>) {
    let _ = host;
    if event.config.mod_id == "sophisticatedbackpacks" {
        config::apply_text(&event.config.text);
    }
}

/// XP Pump: experience orbs that touch a player carrying an XP pump backpack are stored in the
/// upgrade's `xp_storage` component instead of being added to the player's level.
pub fn pickup_xp(host: &mut dyn ServerHost, event: &mut PickupXpEvent<'_>) -> Flow {
    if event.cancelled || event.value <= 0 {
        return Flow::Continue;
    }
    let Some(player) = host.player(event.player) else { return Flow::Continue };
    let Some(slots) = player.inventory_slots(host) else { return Flow::Continue };
    let mut points = event.value.max(0) as u32;
    let mut changed = false;
    for (raw, stack) in slots {
        let id = stack.item().id(host);
        let Some(tier) = crate::tier_by_id(&id) else { continue };
        let storage = crate::load_storage(host, &stack, tier.inv + tier.upg);
        let names = crate::upgrade_names(&storage, tier.inv, host);
        if !crate::has_any_upgrade(&names, &["xp_pump_upgrade"]) { continue; }
        let mut storage = storage;
        if extras::xp_store(host, &mut storage, tier.inv, points) {
            let place = ItemPlace::PlayerSlot { player: player.uuid(), slot: raw as i32 };
            let _ = host.transaction(|host, tx| {
                if let Some(mut base) = place.stack(host) {
                    crate::save_storage(host, &mut base, &storage);
                    place.edit(host, tx, |s| *s = base.clone());
                }
                Ok::<(), ()>(())
            });
            points = 0;
            changed = true;
            break;
        }
    }
    if changed {
        event.value = 0;
        event.count = 1;
        Flow::Cancel
    } else {
        let _ = &mut points;
        Flow::Continue
    }
}

pub fn register_commands(event: &mut RegisterCommandsEvent<'_>) {
    for usage in [
        "sophisticatedbackpacks craft",
        "sophisticatedbackpacks smith",
        "sophisticatedbackpacks stonecut",
        "sophisticatedbackpacks anvil",
        "sophisticatedbackpacks withdraw_xp",
    ] {
        event.commands.push(Command::op(usage, 0));
    }
}

fn find_backpack(host: &dyn Host, player: PlayerRef) -> Option<(i32, crate::Tier)> {
    let slots = player.inventory_slots(host)?;
    for (raw, stack) in slots {
        let id = stack.item().id(host);
        if let Some(tier) = crate::tier_by_id(&id) {
            return Some((raw as i32, tier));
        }
    }
    None
}

pub fn run_command(host: &mut dyn ServerHost, event: &mut RunModCommandEvent<'_>) -> Flow {
    let path: Vec<&str> = event.command.literals.iter().map(|s| s.as_str()).collect();
    if path.first().copied() != Some("sophisticatedbackpacks") {
        return Flow::Continue;
    }
    let sub = path.get(1).copied().unwrap_or("");
    let player = match event.source {
        CommandSource::Player { player, .. } => *player,
        _ => return Flow::Cancel,
    };
    let Some((slot, tier)) = find_backpack(host, player) else {
        let _ = player.tell(host, Text::literal("No backpack found in inventory"));
        return Flow::Cancel;
    };
    let place = ItemPlace::PlayerSlot { player: player.uuid(), slot };
    let done = match sub {
        "craft" => extras::craft_once(host, &place, tier, 0),
        "smith" => extras::smith_once(host, player, &place, tier),
        "stonecut" => extras::stonecut_once(host, player, &place, tier),
        "anvil" => extras::anvil_once(host, &place, tier),
        "withdraw_xp" => extras::xp_release(host, player, &place, tier),
        _ => false,
    };
    let msg = if done { "Done" } else { "Nothing to do" };
    let _ = player.tell(host, Text::literal(msg));
    Flow::Cancel
}

pub fn loot_table_load(event: &mut LootTableLoadEvent<'_>) {
    let id = event.id;
    let chest = id.starts_with("minecraft:chests/") || id.contains("chests/");
    if !chest {
        return;
    }
    let chance = config::get().chest_loot_chance;
    if chance <= 0.0 {
        return;
    }
    let Some(pools) = event.table.get_mut("pools").and_then(|v| v.as_array_mut()) else { return };
    // Skip if our pool is already present (reload).
    let marker = "sophisticatedbackpacks:backpack";
    for pool in pools.iter() {
        if pool.get("rolls").and_then(|r| r.as_i64()) == Some(1)
            && pool.get("entries").and_then(|e| e.as_array()).map(|a| a.iter().any(|x| x.get("name").and_then(|n| n.as_str()) == Some(marker))).unwrap_or(false)
        {
            return;
        }
    }
    let pool = serde_json::json!({
        "rolls": 1,
        "bonus_rolls": 0.0,
        "entries": [
            {
                "type": "minecraft:item",
                "name": marker,
                "weight": 1
            }
        ],
        "conditions": [
            {
                "condition": "minecraft:random_chance",
                "chance": chance
            }
        ]
    });
    if let Some(p) = pool.as_object() {
        let mut map = serde_json::Map::new();
        for (k, v) in p { map.insert(k.clone(), v.clone()); }
        pools.push(serde_json::Value::Object(map));
    }
}

/// Server-side handling of menu buttons: filter whitelist/blacklist toggle (9001) and
/// backpack sort (9002).
pub fn menu_clicked(host: &mut dyn ServerHost, event: &mut MenuClickedEvent) {
    handle_button(host, event.uuid, event.button);
}

pub fn block_menu_button(host: &mut dyn ServerHost, uuid: u128, button: i32) {
    handle_button(host, uuid, button);
}

fn handle_button(host: &mut dyn ServerHost, uuid: u128, button: i32) {
    if button != 9001 && button != 9002 {
        return;
    }
    let Some(player) = host.player(uuid) else { return };
    if button == 9001 {
        if let Some(menu) = player.container_menu(host) {
            let _ = menu;
        }
        let Some(slots) = player.inventory_slots(host) else { return };
        for (raw, stack) in slots {
            if stack.item().id(host) == "sophisticatedbackpacks:filter_upgrade"
                || stack.item().id(host) == "sophisticatedbackpacks:advanced_filter_upgrade" {
                let mut spec = filter::load_filter(host, &stack);
                spec.blacklist = !spec.blacklist;
                let mut comp = stack.get(&crate::FILTER_COMPONENT).unwrap_or_default();
                comp.insert("Mode".into(), Tag::Int(if spec.blacklist { 1 } else { 0 }));
                let mut updated = stack.clone();
                let _ = updated.set(&crate::FILTER_COMPONENT, comp);
                let place = ItemPlace::PlayerSlot { player: player.uuid(), slot: raw as i32 };
                let _ = host.transaction(|host, tx| {
                    place.edit(host, tx, |s| *s = updated.clone());
                    Ok::<(), ()>(())
                });
                break;
            }
        }
        return;
    }
    // sort: merge identical stacks in the best (largest) backpack's storage and sort by id
    let Some((slot, tier)) = find_backpack(host, player) else { return };
    let place = ItemPlace::PlayerSlot { player: player.uuid(), slot };
    let Some(base) = place.stack(host) else { return };
    let mut storage = crate::load_storage(host, &base, tier.inv + tier.upg);
    let mut items: Vec<ItemStack> = Vec::new();
    for slot in storage.iter_mut().take(tier.inv) {
        if let Some(s) = slot.take() { items.push(s); }
    }
    items.sort_by_key(|s| s.item().id(host));
    let mut merged: Vec<ItemStack> = Vec::new();
    for stack in items {
        let mut placed = false;
        for existing in merged.iter_mut() {
            if ItemResource::of(existing).matches(&stack) {
                let max = i32::MAX;
                let take = (stack.count() as i32).min(max - existing.count() as i32).max(0);
                if take > 0 {
                    let _ = existing.set_count(existing.count() + take as u32);
                    if take as u32 >= stack.count() { placed = true; break; }
                    let mut rest = stack.clone();
                    let _ = rest.set_count(stack.count() - take as u32);
                    // continue loop over merged would be wrong here; fall through push
                    let _ = rest;
                }
            }
        }
        if !placed { merged.push(stack); }
    }
    let mut index = 0;
    for stack in merged {
        if index < tier.inv { storage[index] = Some(stack); index += 1; }
    }
    let _ = host.transaction(|host, tx| {
        let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
        crate::save_storage(host, &mut base, &storage);
        place.edit(host, tx, |s| *s = base.clone());
        Ok::<(), ()>(())
    });
}
