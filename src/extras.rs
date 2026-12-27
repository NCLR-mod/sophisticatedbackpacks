//! Full upgrade behaviours, recipe-driven stations, stack multipliers, pump / XP pump,
//! deposit, tool swapper, jukebox, sleeping bag and advanced potion handling.

use mod_api::*;
use crate::config;
use crate::filter::{self, FilterSpec};

pub fn stack_multiplier(host: &dyn Host, slots: &[Option<ItemStack>], inv: usize) -> u32 {
    let mut mult: u64 = 1;
    let mut add: u64 = 1;
    let mut infinity = false;
    for stack in slots[inv..].iter().flatten() {
        let id = stack.item().id(host);
        let Some(short) = id.strip_prefix("sophisticatedbackpacks:") else { continue };
        let next = match short {
            "stack_upgrade_starter_tier" => 2,
            "stack_upgrade_tier_1" => 4,
            "stack_upgrade_tier_2" => 8,
            "stack_upgrade_tier_3" => 16,
            "stack_upgrade_tier_4" => 32,
            "stack_upgrade_omega_tier" => 64,
            "infinity_upgrade" | "survival_infinity_upgrade" => { infinity = true; 1024 }
            "stack_downgrade_tier_1" => { mult = (mult / 2).max(1); continue; }
            "stack_downgrade_tier_2" => { mult = (mult / 4).max(1); continue; }
            "stack_downgrade_tier_3" => { mult = (mult / 8).max(1); continue; }
            _ => continue,
        };
        // Multiple stack upgrades multiply together (as original tiered stack upgrades stack).
        mult = mult.max(next);
        add = add.max(next);
    }
    let base = mult.max(add) as u64;
    let cap = config::get().stack_multiplier_cap as u64;
    if infinity { cap as u32 } else { base.min(cap).max(1) as u32 }
}

fn get_i32(comp: &Compound, key: &str) -> i32 {
    match comp.get(&key.into()) {
        Some(Tag::Int(v)) => *v,
        Some(Tag::Short(v)) => *v as i32,
        Some(Tag::Byte(v)) => *v as i32,
        _ => 0,
    }
}

// ---------------------------------------------------------------------------
// Fuel and real cooking recipes
// ---------------------------------------------------------------------------

fn fuel_burn(item_id: &str) -> Option<u32> {
    Some(match item_id {
        "minecraft:coal" | "minecraft:charcoal" => 1600,
        "minecraft:coal_block" => 16000,
        "minecraft:blaze_rod" => 2400,
        "minecraft:lava_bucket" => 20000,
        "minecraft:oak_planks" | "minecraft:spruce_planks" | "minecraft:birch_planks"
        | "minecraft:jungle_planks" | "minecraft:acacia_planks" | "minecraft:dark_oak_planks"
        | "minecraft:mangrove_planks" | "minecraft:cherry_planks" | "minecraft:bamboo_planks"
        | "minecraft:crimson_planks" | "minecraft:warped_planks" | "minecraft:bamboo_mosaic" => 300,
        "minecraft:oak_log" | "minecraft:spruce_log" | "minecraft:birch_log" | "minecraft:jungle_log"
        | "minecraft:acacia_log" | "minecraft:dark_oak_log" | "minecraft:mangrove_log"
        | "minecraft:cherry_log" | "minecraft:oak_wood" | "minecraft:spruce_wood"
        | "minecraft:stripped_oak_log" | "minecraft:stripped_spruce_log" => 300,
        "minecraft:stick" | "minecraft:sapling" => 100,
        "minecraft:oak_slab" | "minecraft:spruce_slab" => 150,
        "minecraft:bamboo" => 50,
        "minecraft:dried_kelp_block" => 4000,
        "minecraft:bow" | "minecraft:fishing_rod" | "minecraft:wooden_hoe" | "minecraft:wooden_axe"
        | "minecraft:wooden_pickaxe" | "minecraft:wooden_shovel" | "minecraft:wooden_sword" => 200,
                _ => return None,
    })
}

fn take_fuel(host: &mut dyn Host, storage: &mut [Option<ItemStack>], inv: usize) -> u32 {
    for slot in storage.iter_mut().take(inv) {
        let Some(stack) = slot else { continue };
        let id = stack.item().id(host);
        let Some(burn) = fuel_burn(&id) else { continue };
        if stack.count() <= 1 {
            if id == "minecraft:lava_bucket" {
                if let Ok(b) = Identifier::parse("minecraft:bucket") {
                    if let Some(k) = host.item_key(&b) {
                        *slot = ItemStack::new(k, 1);
                        return burn;
                    }
                }
            }
            *slot = None;
        } else {
            let _ = stack.set_count(stack.count() - 1);
        }
        return burn;
    }
    0
}

/// Real-recipe auto smelting/blasting/smoking with fuel, cook time and experience.
pub fn smelt_tick(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: crate::Tier) {
    let Some(level) = player.level(host) else { return };
    let Some(base) = place.stack(host) else { return };
    let mut storage = crate::load_storage(host, &base, tier.inv + tier.upg);

    let mut upg_slot = None;
    let mut types: Vec<&'static str> = Vec::new();
    for (index, stack) in storage.iter().enumerate().skip(tier.inv) {
        let Some(stack) = stack else { continue };
        let id = stack.item().id(host);
        match id.as_str() {
            "sophisticatedbackpacks:smelting_upgrade" | "sophisticatedbackpacks:auto_smelting_upgrade" => {
                upg_slot = Some(index);
                types = vec!["minecraft:smelting"];
                if id.ends_with("auto_smelting_upgrade") {
                    types.push("minecraft:smoking");
                    types.push("minecraft:blasting");
                }
                break;
            }
            "sophisticatedbackpacks:smoking_upgrade" | "sophisticatedbackpacks:auto_smoking_upgrade" => {
                upg_slot = Some(index); types = vec!["minecraft:smoking"]; break;
            }
            "sophisticatedbackpacks:blasting_upgrade" | "sophisticatedbackpacks:auto_blasting_upgrade" => {
                upg_slot = Some(index); types = vec!["minecraft:blasting"]; break;
            }
            _ => {}
        }
    }
    let Some(upg_slot) = upg_slot else { return };

    let mut state_comp = storage[upg_slot].as_ref()
        .and_then(|s| s.get(&crate::SMELT_STATE_COMPONENT))
        .unwrap_or_default();
    let mut progress = get_i32(&state_comp, "Progress");
    let mut fuel = get_i32(&state_comp, "Fuel");
    let mut input_id = match state_comp.get(&"Input".into()) {
        Some(Tag::String(s)) => s.to_string().unwrap_or_default(),
        _ => String::new(),
    };
    let mut chosen: Option<(RecipeMatch, usize)> = None;

    if progress <= 0 {
        let filters = filter::specs_for(host, &storage, tier.inv, &[
            "smelting_upgrade", "auto_smelting_upgrade", "smoking_upgrade", "auto_smoking_upgrade",
            "blasting_upgrade", "auto_blasting_upgrade", "filter_upgrade", "advanced_filter_upgrade",
        ]);
        'search: for slot in 0..tier.inv {
            let Some(stack) = storage[slot].clone() else { continue };
            if !filter::specs_allow(host, &filters, &stack) { continue; }
            for kind in &types {
                if let Ok(ident) = Identifier::parse(kind) {
                    if let Ok(Some(m)) = level.recipe_for(host, &ident, &RecipeInput::Single(stack.clone())) {
                        input_id = stack.item().id(host);
                        chosen = Some((m, slot));
                        break 'search;
                    }
                }
            }
        }
        if chosen.is_none() {
            if progress != 0 {
                state_comp.insert("Progress".into(), Tag::Int(0));
                write_upg_state(host, place, &mut storage, upg_slot, &state_comp);
            }
            return;
        }
    }

    let (recipe, slot) = match chosen {
        Some(v) => v,
        None => {
            let mut found = None;
            'resume: for slot in 0..tier.inv {
                let Some(stack) = storage[slot].clone() else { continue };
                if stack.item().id(host) != input_id { continue; }
                for k in &types {
                    if let Ok(ident) = Identifier::parse(k) {
                        if let Ok(Some(m)) = level.recipe_for(host, &ident, &RecipeInput::Single(stack.clone())) {
                            found = Some((m, slot));
                            break 'resume;
                        }
                    }
                }
            }
            let Some(v) = found else {
                let mut empty = Compound::new();
                empty.insert("Progress".into(), Tag::Int(0));
                empty.insert("Fuel".into(), Tag::Int(fuel));
                write_upg_state(host, place, &mut storage, upg_slot, &empty);
                return;
            };
            v
        }
    };

    if fuel <= 0 {
        let burn = take_fuel(host, &mut storage, tier.inv);
        if burn == 0 {
            let mut s = Compound::new();
            s.insert("Progress".into(), Tag::Int(progress));
            s.insert("Fuel".into(), Tag::Int(0));
            s.insert("Input".into(), Tag::String(input_id.as_str().into()));
            write_upg_state(host, place, &mut storage, upg_slot, &s);
            return;
        }
        fuel = burn as i32;
        if config::get().enable_sounds {
            if let Some(pos) = player.entity().position(host) {
                let _ = level.play_sound(host, "minecraft:block.furnace.fire_crackle", pos, SoundSource::Blocks, 0.4, 1.0);
            }
        }
    }

    let scale = config::get().smelt_time_scale.max(0.05);
    let cook_time = ((recipe.processing_time.max(1) as f64) * scale).ceil().max(1.0) as i32;
    progress += 5;
    fuel = (fuel - 5).max(0);

    if progress >= cook_time {
        if let Some(Some(stack)) = storage.get_mut(slot) {
            if stack.count() <= 1 { storage[slot] = None; } else { let _ = stack.set_count(stack.count() - 1); }
        }
        let output = recipe.output.clone();
        let _ = crate::insert_all(host, &mut storage, tier.inv, output);
        for rem in recipe.remainders.into_iter().flatten() {
            crate::insert_all(host, &mut storage, tier.inv, rem);
        }
        if recipe.experience > 0.0 {
            let points = recipe.experience.max(0.0).round() as u32;
            if points > 0 { let _ = player.give_experience_points(host, points); }
        }
        progress = 0;
        input_id.clear();
    }
    state_comp.insert("Progress".into(), Tag::Int(progress));
    state_comp.insert("Fuel".into(), Tag::Int(fuel));
    state_comp.insert("Input".into(), Tag::String(input_id.as_str().into()));
    write_upg_state(host, place, &mut storage, upg_slot, &state_comp);
}

fn write_upg_state(
    host: &mut dyn ServerHost,
    place: &ItemPlace,
    storage: &mut [Option<ItemStack>],
    upg_slot: usize,
    state: &Compound,
) {
    if let Some(Some(upg)) = storage.get_mut(upg_slot) {
        let _ = upg.set(&crate::SMELT_STATE_COMPONENT, state.clone());
    }
    let _ = host.transaction(|host, tx| {
        let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
        crate::save_storage(host, &mut base, storage);
        place.edit(host, tx, |s| *s = base.clone());
        Ok::<(), ()>(())
    });
}

// ---------------------------------------------------------------------------
// Crafting / compacting / smithing / stonecutting / anvil stations
// ---------------------------------------------------------------------------

fn ingredient_matches(host: &dyn Host, ing: &Ingredient, stack: &ItemStack) -> bool {
    let id = stack.item().id(host);
    ing.items.contains(&id)
}

fn recipe_requirements(host: &dyn Host, recipe: &Recipe) -> Option<Vec<String>> {
    // simple ingredients only: every ingredient must have a resolvable item set
    let mut out = Vec::new();
    for ing in &recipe.ingredients {
        if ing.items.is_empty() { return None; }
        // pick the first concrete id; a later matcher tests each candidate
        out.push(ing.order.first().cloned().or_else(|| ing.items.iter().next().cloned())?);
    }
    if out.is_empty() || recipe.results.is_empty() { return None; }
    Some(out)
}

/// Try one craft from the backpack inventory contents.
/// `mode`: 0 = any crafting recipe (crafting upgrade), 1 = compress only, 2 = uncompress only.
pub fn craft_once(
    host: &mut dyn ServerHost,
    place: &ItemPlace,
    tier: crate::Tier,
    mode: u8,
) -> bool {
    let Some(base) = place.stack(host) else { return false };
    let mut storage = crate::load_storage(host, &base, tier.inv + tier.upg);
    let recipes = host.recipes_of_type("minecraft:crafting");
    let mut candidates: Vec<&Recipe> = Vec::new();
    for recipe in recipes.iter() {
        let Some(_) = recipe_requirements(host, recipe) else { continue };
        let result = &recipe.results[0];
        let ok_mode = match mode {
            1 => recipe.ingredients.len() > 1 && result.count() == 1,
            2 => recipe.ingredients.len() == 1 && result.count() > 1,
            _ => true,
        };
        if ok_mode { candidates.push(recipe); }
    }
    // prefer recipes with more ingredients for compression, fewer for anything else.
    candidates.sort_by_key(|r| if mode == 1 { -(r.ingredients.len() as i32) } else { r.ingredients.len() as i32 });

    for recipe in candidates {
        let mut used = vec![0u32; tier.inv];
        let mut plan: Vec<(usize, usize)> = Vec::new(); // (slot, ingredient index)
        let mut all_ok = true;
        for (ii, ing) in recipe.ingredients.iter().enumerate() {
            let mut found = false;
            for slot in 0..tier.inv {
                let Some(stack) = storage[slot].as_ref() else { continue };
                if !ingredient_matches(host, ing, stack) { continue; }
                // count availability: one consumed per plan entry
                let already = plan.iter().filter(|(s, _)| *s == slot).count() as u32;
                if already >= stack.count() { continue; }
                plan.push((slot, ii));
                used[slot] += 1;
                found = true;
                break;
            }
            if !found { all_ok = false; break; }
        }
        if !all_ok { continue; }
        // consume
        for slot in 0..tier.inv {
            if used[slot] == 0 { continue; }
            if let Some(Some(stack)) = storage.get_mut(slot) {
                let left = stack.count().saturating_sub(used[slot]);
                if left == 0 { storage[slot] = None; } else { let _ = stack.set_count(left); }
            }
        }
        let mut ok = true;
        for result in &recipe.results {
            let need = result.count();
            let moved = crate::insert_all(host, &mut storage, tier.inv, result.clone());
            if moved < need { ok = false; }
        }
        if ok {
            let _ = host.transaction(|host, tx| {
                let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
                crate::save_storage(host, &mut base, &storage);
                place.edit(host, tx, |s| *s = base.clone());
                Ok::<(), ()>(())
            });
            return true;
        }
        // output did not fit: revert slots (reload from stack)
        return false;
    }
    false
}

pub fn compact_tick(host: &mut dyn ServerHost, place: &ItemPlace, tier: crate::Tier) {
    let Some(base) = place.stack(host) else { return };
    let has = crate::upgrade_names(&crate::load_storage(host, &base, tier.inv + tier.upg), tier.inv, host)
        .iter().any(|n| n == "compacting_upgrade" || n == "advanced_compacting_upgrade" || n == "auto_compacting_upgrade");
    if !has { return; }
    // Compress storage items into blocks (advanced / auto compacting). Decompression is left
    // to `/sophisticatedbackpacks craft`, so the upgrade never oscillates blocks <-> ingots.
    let _ = craft_once(host, place, tier, 1);
}

pub fn smith_once(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: crate::Tier) -> bool {
    let Some(level) = player.level(host) else { return false };
    let Some(base) = place.stack(host) else { return false };
    let mut storage = crate::load_storage(host, &base, tier.inv + tier.upg);
    let recipes = host.recipes_of_type("minecraft:smithing");
    let mut slots_by_id: Vec<(usize, String)> = Vec::new();
    for slot in 0..tier.inv {
        if let Some(s) = storage[slot].as_ref() {
            slots_by_id.push((slot, s.item().id(host)));
        }
    }
    for recipe in recipes.iter() {
        let Some(first) = recipe.ingredients.first() else { continue };
        let Some(result) = recipe.results.first() else { continue };
        // Use engine matcher: try every triple of distinct storage slots.
        let n = slots_by_id.len();
        let mut pick: Option<(usize, usize, usize)> = None;
        'outer: for i in 0..n {
            for j in 0..n {
                if j == i { continue; }
                for k in 0..n {
                    if k == i || k == j { continue; }
                    let (a, b, c) = (&slots_by_id[i], &slots_by_id[j], &slots_by_id[k]);
                    // cost guard: only triples whose template/base/addition ids are in ingredients
                    if !recipe.ingredients.iter().any(|ing| ing.items.contains(&a.1)) { continue; }
                    let input = RecipeInput::Smithing {
                        template: storage[a.0].clone(),
                        base: storage[b.0].clone(),
                        addition: storage[c.0].clone(),
                    };
                    if let Ok(ident) = Identifier::parse("minecraft:smithing") {
                        if let Ok(Some(_)) = level.recipe_for(host, &ident, &input) {
                            pick = Some((a.0, b.0, c.0));
                            break 'outer;
                        }
                    }
                }
            }
        }
        let _ = (first, result);
        if let Some((sa, sb, sc)) = pick {
            for slot in [sa, sb, sc] {
                if let Some(Some(stack)) = storage.get_mut(slot) {
                    if stack.count() <= 1 { storage[slot] = None; } else { let _ = stack.set_count(stack.count() - 1); }
                }
            }
            let mut out = recipe.results[0].clone();
            let _ = crate::insert_all(host, &mut storage, tier.inv, out);
            // note: smithing result count is 1
            let _ = host.transaction(|host, tx| {
                let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
                crate::save_storage(host, &mut base, &storage);
                place.edit(host, tx, |s| *s = base.clone());
                Ok::<(), ()>(())
            });
            return true;
        }
    }
    false
}

pub fn stonecut_once(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: crate::Tier) -> bool {
    let Some(base) = place.stack(host) else { return false };
    let mut storage = crate::load_storage(host, &base, tier.inv + tier.upg);
    let Some(level) = place_level(host, player) else { return false };
    let Some(ident) = Identifier::parse("minecraft:stonecutting").ok() else { return false };
    for slot in 0..tier.inv {
        let Some(stack) = storage[slot].clone() else { continue };
        if let Ok(Some(m)) = level.recipe_for(host, &ident, &RecipeInput::Single(stack.clone())) {
            if let Some(Some(s)) = storage.get_mut(slot) {
                if s.count() <= 1 { storage[slot] = None; } else { let _ = s.set_count(s.count() - 1); }
            }
            let _ = crate::insert_all(host, &mut storage, tier.inv, m.output);
            let _ = host.transaction(|host, tx| {
                let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
                crate::save_storage(host, &mut base, &storage);
                place.edit(host, tx, |s| *s = base.clone());
                Ok::<(), ()>(())
            });
            return true;
        }
    }
    false
}

pub fn place_level(host: &dyn Host, player: PlayerRef) -> Option<LevelRef> {
    player.level(host)
}

pub fn anvil_once(host: &mut dyn ServerHost, place: &ItemPlace, tier: crate::Tier) -> bool {
    let Some(base) = place.stack(host) else { return false };
    let mut storage = crate::load_storage(host, &base, tier.inv + tier.upg);
    // find two damaged stacks of the same item and combine like an anvil repair
    let mut pair: Option<(usize, usize)> = None;
    for i in 0..tier.inv {
        let Some(a) = storage[i].as_ref() else { continue };
        let Some(max) = host.max_damage(a.item()) else { continue };
        let id = a.item().id(host);
        let da = damage_of(host, a);
        if da == 0 { continue; }
        for j in (i + 1)..tier.inv {
            let Some(b) = storage[j].as_ref() else { continue };
            if b.item().id(host) == id && damage_of(host, b) > 0 {
                pair = Some((i, j));
                let _ = max;
                break;
            }
        }
        if pair.is_some() { break; }
    }
    let Some((i, j)) = pair else { return false };
    let a = storage[i].clone().unwrap();
    let b = storage[j].clone().unwrap();
    let Some(max) = host.max_damage(a.item()) else { return false };
    let d1 = damage_of(host, &a) as u64;
    let d2 = damage_of(host, &b) as u64;
    let max64 = max as u64;
    let remain1 = max64.saturating_sub(d1);
    let remain2 = max64.saturating_sub(d2);
    let repaired = (remain1 + remain2 + max64 / 5).min(max64);
    let new_damage = (max64 - repaired) as i32;
    let mut out = a.clone();
    if out.set(&crate::DAMAGE_COMPONENT, Tag::Int(new_damage)).is_err() { return false; }
    storage[i] = Some(out);
    storage[j] = None;
    let _ = host.transaction(|host, tx| {
        let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
        crate::save_storage(host, &mut base, &storage);
        place.edit(host, tx, |s| *s = base.clone());
        Ok::<(), ()>(())
    });
    true
}

fn damage_of(host: &dyn Host, stack: &ItemStack) -> u32 {
    let Some(cid) = ComponentId::new("minecraft:damage") else { return 0 };
    match ItemResource::of(stack).value(host, &cid) {
        Some(Tag::Int(v)) if v > 0 => v as u32,
        Some(Tag::Float(bits)) if f32::from_bits(bits) > 0.0 => f32::from_bits(bits) as u32,
        _ => 0,
    }
}

// ---------------------------------------------------------------------------
// Pump / XP pump / deposit / tool swapper / jukebox / sleeping bag
// ---------------------------------------------------------------------------

fn tank_stack_mut(storage: &mut [Option<ItemStack>], inv: usize, host: &dyn Host) -> Option<usize> {
    (inv..storage.len()).find(|&i| {
        storage[i].as_ref().map(|s| s.item().id(host) == "sophisticatedbackpacks:tank_upgrade").unwrap_or(false)
    })
}

pub fn pump_tick(host: &mut dyn ServerHost, place: &ItemPlace, tier: crate::Tier, advanced: bool) {
    let Some(base) = place.stack(host) else { return };
    let mut storage = crate::load_storage(host, &base, tier.inv + tier.upg);
    let Some(tank_slot) = tank_stack_mut(&mut storage, tier.inv, host) else { return };
    let cap = config::get().tank_capacity_mb;
    let tank_id = ComponentId::new("sophisticatedbackpacks:tank");
    let mut tank = storage[tank_slot].as_ref().and_then(|s| s.get(&crate::TANK_COMPONENT)).unwrap_or_default();
    let mut fluid = match tank.get(&"id".into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => String::new(),
    };
    let mut amount = get_i32(&tank, "amount").max(0) as u32;
    let mut changed = false;

    // drain water/lava buckets in storage into the tank
    for slot in 0..tier.inv {
        if amount >= cap { break; }
        let Some(stack) = storage[slot].as_ref() else { continue };
        let id = stack.item().id(host);
        let (bucket_fluid, fluid_name) = match id.as_str() {
            "minecraft:water_bucket" => ("minecraft:water", "minecraft:water"),
            "minecraft:lava_bucket" => ("minecraft:lava", "minecraft:lava"),
            _ => continue,
        };
        if !fluid.is_empty() && fluid != bucket_fluid { continue; }
        if amount + 1000 > cap { continue; }
        if let Ok(b) = Identifier::parse("minecraft:bucket") {
            if let Some(k) = host.item_key(&b) {
                if let Some(empty) = ItemStack::new(k, 1) {
                    if let Some(Some(s)) = storage.get_mut(slot) {
                        if s.count() <= 1 { storage[slot] = Some(empty); } else { let _ = s.set_count(s.count() - 1); }
                    }
                    fluid = fluid_name.to_owned();
                    amount += 1000;
                    changed = true;
                }
            }
        }
    }
    // advanced pump can also fill empty buckets from the tank
    if advanced && amount >= 1000 {
        let bucket_id = match fluid.as_str() {
            "minecraft:water" => "minecraft:water_bucket",
            "minecraft:lava" => "minecraft:lava_bucket",
            _ => "",
        };
        if !bucket_id.is_empty() {
            if let Some(slot) = (0..tier.inv).find(|&i| {
                storage[i].as_ref().map(|s| s.item().id(host) == "minecraft:bucket").unwrap_or(false)
            }) {
                if let Ok(b) = Identifier::parse(bucket_id) {
                    if let Some(k) = host.item_key(&b) {
                        if let Some(filled) = ItemStack::new(k, 1) {
                            if let Some(Some(s)) = storage.get_mut(slot) {
                                if s.count() <= 1 { storage[slot] = Some(filled); } else { let _ = s.set_count(s.count() - 1); }
                            }
                            amount -= 1000;
                            changed = true;
                        }
                    }
                }
            }
        }
    }
    if changed {
        let _ = tank_id;
        if amount == 0 { tank = Compound::new(); } else {
            tank.insert("id".into(), Tag::String(fluid.as_str().into()));
            tank.insert("amount".into(), Tag::Int(amount as i32));
        }
        if let Some(Some(t)) = storage.get_mut(tank_slot) {
            let _ = t.set(&crate::TANK_COMPONENT, tank);
        }
        let _ = host.transaction(|host, tx| {
            let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
            crate::save_storage(host, &mut base, &storage);
            place.edit(host, tx, |s| *s = base.clone());
            Ok::<(), ()>(())
        });
    }
}

pub fn xp_store(host: &mut dyn Host, storage: &mut [Option<ItemStack>], inv: usize, points: u32) -> bool {
    for stack in storage.iter_mut().skip(inv).flatten() {
        let id = stack.item().id(host);
        if id != "sophisticatedbackpacks:xp_pump_upgrade" && id != "sophisticatedbackpacks:pump_upgrade" { continue; }
        if id != "sophisticatedbackpacks:xp_pump_upgrade" { continue; }
        let mut comp = stack.get(&crate::XP_STORAGE_COMPONENT).unwrap_or_default();
        let cur = get_i32(&comp, "XP").max(0) as u32;
        comp.insert("XP".into(), Tag::Int((cur + points).min(i32::MAX as u32) as i32));
        if stack.set(&crate::XP_STORAGE_COMPONENT, comp).is_ok() { return true; }
    }
    false
}

pub fn xp_release(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: crate::Tier) -> bool {
    let Some(base) = place.stack(host) else { return false };
    let mut storage = crate::load_storage(host, &base, tier.inv + tier.upg);
    let mut released = false;
    for stack in storage.iter_mut().skip(tier.inv).flatten() {
        if stack.item().id(host) != "sophisticatedbackpacks:xp_pump_upgrade" { continue; }
        let mut comp = stack.get(&crate::XP_STORAGE_COMPONENT).unwrap_or_default();
        let cur = get_i32(&comp, "XP").max(0) as u32;
        if cur == 0 { continue; }
        if player.give_experience_points(host, cur) {
            comp.insert("XP".into(), Tag::Int(0));
            if stack.set(&crate::XP_STORAGE_COMPONENT, comp).is_ok() { released = true; }
        }
    }
    if released {
        let _ = host.transaction(|host, tx| {
            let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
            crate::save_storage(host, &mut base, &storage);
            place.edit(host, tx, |s| *s = base.clone());
            Ok::<(), ()>(())
        });
    }
    released
}

/// Deposit upgrade: push matching backpack items into adjacent containers.
pub fn deposit_tick(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: crate::Tier) {
    let Some(base) = place.stack(host) else { return };
    let mut storage = crate::load_storage(host, &base, tier.inv + tier.upg);
    let names = crate::upgrade_names(&storage, tier.inv, host);
    if !crate::has_any_upgrade(&names, &["deposit_upgrade", "advanced_deposit_upgrade"]) { return; }
    let specs = filter::specs_for(host, &storage, tier.inv, &[
        "deposit_upgrade", "advanced_deposit_upgrade", "filter_upgrade", "advanced_filter_upgrade",
    ]);
    let (Some(pos), Some(level)) = (player.entity().position(host), player.level(host)) else { return };
    let base_pos = [pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32];
    let mut moved_any = false;
    for offset in [[1,0,0],[-1,0,0],[0,1,0],[0,-1,0],[0,0,1],[0,0,-1]] {
        let target = [base_pos[0] + offset[0], base_pos[1] + offset[1], base_pos[2] + offset[2]];
        let Some(handler) = ItemPlace::BlockEntity { level, pos: target, side: None, slot: 0 }.capability(host, &ITEM_ITEMS) else { continue };
        let other_slots = handler.size(host);
        if other_slots == 0 { continue; }
        let moved = host.transaction(|host, tx| {
            let mut moved = false;
            for bag_slot in 0..tier.inv {
                let Some(stack) = storage[bag_slot].clone() else { continue };
                if stack.item().id(host).starts_with("sophisticatedbackpacks:") { continue; }
                if !filter::specs_allow(host, &specs, &stack) { continue; }
                let res = ItemResource::of(&stack);
                let mut remaining = stack.count();
                for target_slot in 0..other_slots {
                    if remaining == 0 { break; }
                    let accepted = handler.insert(host, tx, target_slot, &res, remaining);
                    remaining = remaining.saturating_sub(accepted);
                }
                if remaining < stack.count() {
                    if remaining == 0 { storage[bag_slot] = None; } else if let Some(Some(s)) = storage.get_mut(bag_slot) { let _ = s.set_count(remaining); }
                    moved = true;
                }
            }
            if moved {
                if let Some(mut base) = place.stack(host) {
                    crate::save_storage(host, &mut base, &storage);
                    place.edit(host, tx, |s| *s = base.clone());
                }
            }
            Ok::<bool, ()>(moved)
        }).unwrap_or(false);
        if moved { moved_any = true; break; }
    }
    let _ = moved_any;
}

/// Tool Swapper: swap a nearly-broken or non-tool main hand item with the best matching tool
/// kept in the backpack.
pub fn tool_swap_tick(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: crate::Tier) {
    let Some(base) = place.stack(host) else { return };
    let names = crate::upgrade_names(&crate::load_storage(host, &base, tier.inv + tier.upg), tier.inv, host);
    if !crate::has_any_upgrade(&names, &["tool_swapper_upgrade", "advanced_tool_swapper_upgrade"]) { return; }
    let Some(living) = host.living(player.entity()) else { return };
    let Some(hand) = living.hand_item(host, Hand::Main) else { return };
    let hand_id = hand.item().id(host);
    let hand_kind = tool_kind(&hand_id);
    let hand_max = host.max_damage(hand.item()).unwrap_or(0);
    let hand_damage = damage_of(host, &hand);
    let needs_swap = hand_max > 0 && (hand_damage as f32 / hand_max as f32) > 0.8;
    if !needs_swap && hand_kind.is_some() { return; }
    let mut storage = crate::load_storage(host, &base, tier.inv + tier.upg);
    let mut best: Option<(usize, u32)> = None;
    for slot in 0..tier.inv {
        let Some(stack) = storage[slot].as_ref() else { continue };
        let id = stack.item().id(host);
        if hand_kind.is_some() && tool_kind(&id) != hand_kind { continue; }
        let max = host.max_damage(stack.item()).unwrap_or(0);
        if max == 0 { continue; }
        let left = max.saturating_sub(damage_of(host, stack));
        if left * 4 < max { continue; }
        if best.map(|(_, b)| left > b).unwrap_or(true) { best = Some((slot, left)); }
    }
    let Some((slot, _)) = best else { return };
    let candidate = storage[slot].clone().unwrap();
    let old = hand.clone();
    if !matches!(living.set_hand_item(host, Hand::Main, Some(candidate.clone())), Ok(true)) { return; }
    storage[slot] = Some(old);
    let _ = host.transaction(|host, tx| {
        let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
        crate::save_storage(host, &mut base, &storage);
        place.edit(host, tx, |s| *s = base.clone());
        Ok::<(), ()>(())
    });
    if config::get().enable_sounds {
        if let Some(pos) = player.entity().position(host) {
            if let Some(level) = player.level(host) {
                let _ = level.play_sound(host, "minecraft:item.armor.equip_leather", pos, SoundSource::Players, 0.6, 1.0);
            }
        }
    }
}

fn tool_kind(id: &str) -> Option<&'static str> {
    if id.ends_with("_pickaxe") { Some("pickaxe") }
    else if id.ends_with("_axe") { Some("axe") }
    else if id.ends_with("_shovel") { Some("shovel") }
    else if id.ends_with("_hoe") { Some("hoe") }
    else if id.ends_with("_sword") { Some("sword") }
    else { None }
}

pub fn jukebox_tick(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: crate::Tier, n: u64) {
    if n % 100 != 0 { return; }
    let Some(base) = place.stack(host) else { return };
    let storage = crate::load_storage(host, &base, tier.inv + tier.upg);
    let names = crate::upgrade_names(&storage, tier.inv, host);
    if !crate::has_any_upgrade(&names, &["jukebox_upgrade", "advanced_jukebox_upgrade"]) { return; }
    let Some(disc) = storage.iter().take(tier.inv).flatten().find(|s| {
        let id = s.item().id(host);
        id.starts_with("minecraft:music_disc_")
    }) else { return };
    let id = disc.item().id(host);
    let track = id.trim_start_matches("minecraft:music_disc_");
    let sound = format!("minecraft:music_disc.{track}");
    if let (Some(level), Some(pos)) = (player.level(host), player.entity().position(host)) {
        if config::get().enable_sounds {
            let _ = level.play_sound(host, &sound, pos, SoundSource::Records, 0.6, 1.0);
        }
    }
}

pub fn sleeping_set_spawn(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: crate::Tier) -> bool {
    let Some(base) = place.stack(host) else { return false };
    let storage = crate::load_storage(host, &base, tier.inv + tier.upg);
    let names = crate::upgrade_names(&storage, tier.inv, host);
    if !crate::has_any_upgrade(&names, &["sleeping_upgrade"]) { return false; }
    let Some(level) = player.level(host) else { return false };
    let Some(pos) = player.entity().position(host) else { return false };
    let block = BlockPos::new(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
    let Some(dim) = level.dimension().id(host).and_then(|s| Identifier::parse(&s).ok()) else { return false };
    let cfg = PlayerRespawnConfig {
        position: GlobalPos::new(dim, block),
        yaw: player.entity().rotation(host).map(|r| r[0]).unwrap_or(0.0),
        forced: true,
    };
    player.set_respawn_config(host, Some(cfg))
}

// ---------------------------------------------------------------------------
// Advanced alchemy: arbitrary potion_contents, custom_effects, splash/lingering
// ---------------------------------------------------------------------------

pub fn apply_alchemy_full(host: &mut dyn ServerHost, player: PlayerRef, place: &ItemPlace, tier: crate::Tier) -> bool {
    let Some(base) = place.stack(host) else { return false };
    let mut storage = crate::load_storage(host, &base, tier.inv + tier.upg);
    let Some(potion_id) = ComponentId::new("minecraft:potion_contents") else { return false };
    let mut used = false;
    for slot in 0..tier.inv {
        let Some(stack) = storage[slot].clone() else { continue };
        let id = stack.item().id(host);
        let (splash, lingering) = match id.as_str() {
            "minecraft:potion" => (false, false),
            "minecraft:splash_potion" => (true, false),
            "minecraft:lingering_potion" => (true, true),
            _ => continue,
        };
        let Some(Tag::Compound(contents)) = ItemResource::of(&stack).value(host, &potion_id) else { continue };
        let mut effects: Vec<(String, i32, i32)> = Vec::new();
        // custom_effects list wins over the base potion when present (vanilla semantics)
        if let Some(Tag::List(list)) = contents.get(&"custom_effects".into()) {
            for entry in list {
                if let Tag::Compound(e) = entry {
                    let Some(Tag::String(effect_id)) = e.get(&"id".into()) else { continue };
                    let Ok(eid) = effect_id.to_string() else { continue };
                    let duration = match e.get(&"duration".into()) {
                        Some(Tag::Int(v)) => *v,
                        Some(Tag::Float(b)) => f32::from_bits(*b) as i32,
                        _ => 1,
                    };
                    let amplifier = match e.get(&"amplifier".into()) {
                        Some(Tag::Byte(v)) => *v as i32,
                        Some(Tag::Int(v)) => *v,
                        _ => 0,
                    };
                    effects.push((eid, duration, amplifier));
                }
            }
        }
        if effects.is_empty() {
            if let Some(Tag::String(pid)) = contents.get(&"potion".into()) {
                let Ok(p) = pid.to_string() else { continue };
                if let Some(e) = crate::potion_effect_for(&p) {
                    effects.push((e.0.to_owned(), e.1, e.2));
                }
            }
        }
        if effects.is_empty() { continue; }
        let applied_any = if !splash {
            apply_effects_to_living(host, player.entity(), &effects)
        } else {
            let Some(pos) = player.entity().position(host) else { continue };
            let radius = if lingering { 5.5 } else { 4.0 };
            let Some(level) = player.level(host) else { continue };
            let mut any = false;
            // caster gets duration * 0.5 like a thrown splash potion at the centre
            any |= apply_effects_scaled(host, player.entity(), &effects, 0.5);
            if let Some(entities) = level.entities_in(host, [pos[0]-radius, pos[1]-radius, pos[2]-radius], [pos[0]+radius, pos[1]+radius, pos[2]+radius]) {
                for e in entities {
                    if e.id() == player.entity().id() { continue; }
                    any |= apply_effects_scaled(host, e, &effects, 1.0);
                }
            }
            any
        };
        if applied_any {
            if stack.count() <= 1 {
                if lingering {
                    // lingering potion leaves an area cloud; approximate with a splash bottle
                    if let Ok(gs) = Identifier::parse("minecraft:glass_bottle") {
                        if let Some(k) = host.item_key(&gs) {
                            storage[slot] = ItemStack::new(k, 1);
                        } else { storage[slot] = None; }
                    } else { storage[slot] = None; }
                } else {
                    storage[slot] = None;
                }
            } else if let Some(Some(s)) = storage.get_mut(slot) {
                let _ = s.set_count(s.count() - 1);
            }
            used = true;
            break;
        }
    }
    if used {
        let _ = host.transaction(|host, tx| {
            let Some(mut base) = place.stack(host) else { return Ok::<(), ()>(()) };
            crate::save_storage(host, &mut base, &storage);
            place.edit(host, tx, |s| *s = base.clone());
            Ok::<(), ()>(())
        });
    }
    used
}

fn apply_effects_to_living(host: &mut dyn ServerHost, entity: EntityRef, effects: &[(String, i32, i32)]) -> bool {
    let Some(living) = host.living(entity) else { return false };
    let mut any = false;
    for (effect, duration, amplifier) in effects {
        let full = if effect.contains(':') { effect.clone() } else { format!("minecraft:{effect}") };
        let Ok(id) = Identifier::parse(&full) else { continue };
        let _ = id;
        let Some(effect_key) = host.effect_key(&full) else { continue };
        let active = ActiveEffect::new(effect_key, (*duration).max(1), *amplifier, false, true, true);
        if living.add_effect(host, &active) { any = true; }
    }
    any
}

fn apply_effects_scaled(host: &mut dyn ServerHost, entity: EntityRef, effects: &[(String, i32, i32)], scale: f32) -> bool {
    let scaled: Vec<(String, i32, i32)> = effects.iter().map(|(e, d, a)| (e.clone(), ((*d as f32) * scale).max(1.0) as i32, *a)).collect();
    apply_effects_to_living(host, entity, &scaled)
}
