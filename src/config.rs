//! Sophisticated Backpacks configuration (`config/sophisticatedbackpacks-common.toml`).

use std::sync::Mutex;

pub const DEFAULT_TEXT: &str = r#"# Sophisticated Backpacks configuration
# Radius (blocks) pickup / magnet upgrades search for ground items.
pickup_radius = 4.0
magnet_radius = 6.0
# Hunger threshold (0..20) below which feeding upgrades feed the player.
feeding_threshold = 14
# Multiplier applied to real cooking recipe time in ticks (1.0 = vanilla cooking time).
smelt_time_scale = 1.0
# Maximum stack multiplier applied to backpack storage slots (stack upgrades).
stack_multiplier_cap = 1024
# Render the best backpack found in the player's inventory on their back.
render_back_on_back = true
# Chance for a backpack to be added to vanilla chest loot tables.
chest_loot_chance = 0.08
# Play upgrade feedback sounds.
enable_sounds = true
# Maximum Emissive/fluid tank capacity in mB.
tank_capacity_mb = 8000
"#;

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub pickup_radius: f64,
    pub magnet_radius: f64,
    pub feeding_threshold: i32,
    pub smelt_time_scale: f64,
    pub stack_multiplier_cap: u32,
    pub render_back_on_back: bool,
    pub chest_loot_chance: f64,
    pub enable_sounds: bool,
    pub tank_capacity_mb: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pickup_radius: 4.0,
            magnet_radius: 6.0,
            feeding_threshold: 14,
            smelt_time_scale: 1.0,
            stack_multiplier_cap: 1024,
            render_back_on_back: true,
            chest_loot_chance: 0.08,
            enable_sounds: true,
            tank_capacity_mb: 8000,
        }
    }
}

static CONFIG: Mutex<Config> = Mutex::new(Config {
    pickup_radius: 4.0,
    magnet_radius: 6.0,
    feeding_threshold: 14,
    smelt_time_scale: 1.0,
    stack_multiplier_cap: 1024,
    render_back_on_back: true,
    chest_loot_chance: 0.08,
    enable_sounds: true,
    tank_capacity_mb: 8000,
});

pub fn get() -> Config {
    CONFIG.lock().map(|c| *c).unwrap_or_default()
}

pub fn apply_text(text: &str) {
    let mut c = Config::default();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim().trim_matches('"'));
        match k {
            "pickup_radius" => if let Ok(x) = v.parse::<f64>() { c.pickup_radius = (x as f64).clamp(1.0, 16.0); },
            "magnet_radius" => if let Ok(x) = v.parse::<f64>() { c.magnet_radius = (x as f64).clamp(1.0, 24.0); },
            "feeding_threshold" => if let Ok(x) = v.parse::<i32>() { c.feeding_threshold = (x as i32).clamp(1, 20); },
            "smelt_time_scale" => if let Ok(x) = v.parse::<f64>() { c.smelt_time_scale = x.clamp(0.05, 20.0); },
            "stack_multiplier_cap" => if let Ok(x) = v.parse::<u32>() { c.stack_multiplier_cap = x.clamp(1, 1_000_000); },
            "render_back_on_back" => if let Ok(x) = v.parse::<bool>() { c.render_back_on_back = x; },
            "chest_loot_chance" => if let Ok(x) = v.parse::<f64>() { c.chest_loot_chance = x.clamp(0.0, 1.0); },
            "enable_sounds" => if let Ok(x) = v.parse::<bool>() { c.enable_sounds = x; },
            "tank_capacity_mb" => if let Ok(x) = v.parse::<u32>() { c.tank_capacity_mb = x.clamp(1000, 1_000_000); },
            _ => {}
        }
    }
    if let Ok(mut slot) = CONFIG.lock() {
        *slot = c;
    }
}
