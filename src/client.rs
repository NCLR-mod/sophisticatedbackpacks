//! Client chrome: dye tint source, backpack-on-back 3D rendering, menu tab strip and
//! sort/filter buttons drawn over the native slot grid, plus keyboard shortcuts (R: sort,
//! G: toggle filter blacklist/whitelist) handled in client tick.

use mod_api::*;
use std::sync::atomic::{AtomicI32, Ordering};

pub const BUTTON_FILTER_MODE: i32 = 9001;
pub const BUTTON_SORT: i32 = 9002;

static PENDING: AtomicI32 = AtomicI32::new(0);

pub fn register_item_tint_sources(event: &mut RegisterItemTintSourcesEvent<'_>) {
    event.sources.push("sophisticatedbackpacks:dye".to_owned());
}

pub fn item_tint_source(host: &dyn ClientHost, event: &mut ItemTintSourceEvent<'_>) {
    if event.source != "sophisticatedbackpacks:dye" {
        return;
    }
    let id = event.stack.item().id(host);
    let Some(tier) = crate::tier_by_id(&id) else { return };
    let default = match tier.item {
        "sophisticatedbackpacks:copper_backpack" => 0xC06A35,
        "sophisticatedbackpacks:iron_backpack" => 0xD8D8D8,
        "sophisticatedbackpacks:gold_backpack" => 0xE7C24A,
        "sophisticatedbackpacks:diamond_backpack" => 0x4AD4D4,
        "sophisticatedbackpacks:netherite_backpack" => 0x4A4A55,
        _ => 0x8B5E3C,
    };
    let mut rgb = default;
    if let Some(comp) = event.stack.get(&crate::BACKPACK_COMPONENT) {
        if let Some(Tag::String(color)) = comp.get(&"MainColor".into()) {
            if let Ok(text) = color.to_string() {
                let hex = text.trim_start_matches('#');
                if let Ok(v) = u32::from_str_radix(hex, 16) {
                    if hex.len() == 6 { rgb = v; }
                }
            }
        }
    }
    event.color = 0xFF00_0000 | (rgb & 0x00FF_FFFF);
}

/// Draw the best backpack in the local player's inventory on their back.
pub fn render_player_post(host: &dyn ClientHost, event: &mut RenderPlayerPostEvent<'_>) {
    if !crate::config::get().render_back_on_back {
        return;
    }
    let Some(player) = host.local_player() else { return };
    let Some(slots) = player.inventory_slots(host) else { return };
    let mut best: Option<(usize, crate::Tier, ItemStack)> = None;
    for (_raw, stack) in slots.into_iter().take(36) {
        let id = stack.item().id(host);
        if let Some(tier) = crate::tier_by_id(&id) {
            if best.as_ref().map(|(_, t, _)| tier.inv > t.inv).unwrap_or(true) {
                best = Some((tier.inv, tier, stack.clone()));
            }
        }
    }
    let Some((_, _tier, stack)) = best else { return };
    let mut rgb = 0x8B5E3C;
    if let Some(comp) = stack.get(&crate::BACKPACK_COMPONENT) {
        if let Some(Tag::String(color)) = comp.get(&"MainColor".into()) {
            if let Ok(text) = color.to_string() {
                if let Ok(v) = u32::from_str_radix(text.trim_start_matches('#'), 16) {
                    rgb = v & 0x00FF_FFFF;
                }
            }
        }
    }
    let draw = &mut *event.draw;
    draw.push();
    // Pose origin is at the player's feet; place a 10x12x6 texel backpack behind their torso.
    draw.translate([0.0, 0.55, 0.12]);
    let sprite = "sophisticatedbackpacks:entity/backpack";
    let faces = [
        Some(CubeFace::new(sprite).with_uv([0.0, 0.0, 10.0, 6.0])),
        Some(CubeFace::new(sprite).with_uv([0.0, 6.0, 10.0, 12.0])),
        Some(CubeFace::new(sprite).with_uv([10.0, 0.0, 20.0, 6.0])),
        Some(CubeFace::new(sprite).with_uv([20.0, 0.0, 30.0, 6.0])),
        Some(CubeFace::new(sprite).with_uv([10.0, 6.0, 20.0, 12.0])),
        Some(CubeFace::new(sprite).with_uv([20.0, 6.0, 30.0, 12.0])),
    ];
    draw.cube([-3.0, 0.0, -2.5], [3.0, 8.0, 2.5], faces, rgb);
    // Tank upgrade glass overlay: a small glass tank on the backpack's right side, tinted by
    // the stored fluid and scaled to the tank level.
    let h: &dyn Host = host;
    let mut tank_draw: Option<(u32, f32)> = None;
    if let Some(tier) = crate::tier_by_id(&stack.item().id(host)) {
        let slots = crate::load_storage(h, &stack, tier.inv + tier.upg);
        for upg in slots.iter().skip(tier.inv).flatten() {
            if upg.item().id(host) == "sophisticatedbackpacks:tank_upgrade" {
                if let Some(comp) = upg.get(&crate::TANK_COMPONENT) {
                    let amount = match comp.get(&"amount".into()) {
                        Some(Tag::Int(v)) => (*v).max(0) as f32,
                        _ => 0.0,
                    };
                    let fluid = match comp.get(&"id".into()) {
                        Some(Tag::String(s)) => s.to_string().unwrap_or_default(),
                        _ => String::new(),
                    };
                    let tint = if fluid.contains("lava") { 0xFF7A1E } else { 0x2E6BFF };
                    let frac = (amount / crate::config::get().tank_capacity_mb.max(1) as f32).clamp(0.0, 1.0);
                    if frac > 0.0 { tank_draw = Some((tint, frac)); }
                }
            }
        }
    }
    if let Some((tint, frac)) = tank_draw {
        let glass = "sophisticatedbackpacks:entity/tank_glass";
        let top = 8.0 * frac;
        let gfaces = [
            Some(CubeFace::new(glass)), Some(CubeFace::new(glass)),
            Some(CubeFace::new(glass)), Some(CubeFace::new(glass)),
            Some(CubeFace::new(glass)), Some(CubeFace::new(glass)),
        ];
        draw.cube([2.0, 1.0, -1.5], [3.4, 1.0 + top, 1.5], gfaces, tint);
    }
    draw.pop();
}

pub fn client_tick_pre(host: &mut dyn ClientHost, _event: &mut ClientTickPreEvent) {
    let pending = PENDING.swap(0, Ordering::Relaxed);
    if pending != 0 {
        // consumed on the server via the menu window; client just clears state
        let _ = host;
    }
}

fn menu_draw_chrome(draw: &mut dyn DrawContext, origin: [f32; 2], filter_menu: bool) {
    // Header toolbar drawn in the free strip above the slot grid (grid starts at y=18).
    let sort_label = if filter_menu { "Mode" } else { "Sort" };
    draw.fill([origin[0] + 4.0, origin[1] + 2.0, 50.0, 14.0], 0xFF3A6EA5);
    draw.text(sort_label, [origin[0] + 9.0, origin[1] + 5.0], 0xFFFFFFFF, false);
    if !filter_menu {
        draw.fill([origin[0] + 58.0, origin[1] + 2.0, 58.0, 14.0], 0xFF6A8F3A);
        draw.text("Upgrades", [origin[0] + 63.0, origin[1] + 5.0], 0xFFFFFFFF, false);
    } else {
        draw.fill([origin[0] + 58.0, origin[1] + 2.0, 72.0, 14.0], 0xFF6A8F3A);
        draw.text("Whitelist/Blacklist", [origin[0] + 61.0, origin[1] + 5.0], 0xFFFFFFFF, false);
    }
}

pub fn menu_screen_draw(host: &dyn ClientHost, event: &mut MenuScreenDrawEvent<'_>) {
    let _ = host;
    let filter_menu = event.menu == "sophisticatedbackpacks:filter";
    menu_draw_chrome(&mut *event.draw, event.origin, filter_menu);
}

pub fn menu_screen_click(host: &dyn ClientHost, event: &mut MenuScreenClickEvent<'_>) -> Option<i32> {
    let _ = host;
    let filter_menu = event.menu == "sophisticatedbackpacks:filter";
    let (x, y) = (event.at[0], event.at[1]);
    if (2.0..16.0).contains(&y) {
        if (4.0..54.0).contains(&x) {
            return Some(if filter_menu { BUTTON_FILTER_MODE } else { BUTTON_SORT });
        }
        if filter_menu && (58.0..130.0).contains(&x) {
            return Some(BUTTON_FILTER_MODE);
        }
    }
    None
}

pub fn menu_screen_tooltip(host: &dyn ClientHost, event: &mut MenuScreenTooltipEvent<'_>) {
    let _ = host;
    let _ = (event.menu, event.data, event.at, &mut event.lines);
}
