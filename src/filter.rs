//! Advanced upgrade filter matching: item ids, item tags, mod ids, components/NBT and durability.
//!
//! Filter upgrade component layout (`sophisticatedbackpacks:filter`): `Items` list (up to 27
//! pattern stacks in the filter's own storage), `Mode` int (0 = whitelist, 1 = blacklist),
//! `MatchTags` bool, `MatchMod` bool, `MatchComponents` bool, `MinDurability` / `MaxDurability`
//! (0..100 percent), `TagList` and `ModList` string lists.

use mod_api::*;

pub const FILTER_SLOTS: usize = 27;

#[derive(Clone, Debug)]
pub struct FilterPattern {
    pub id: String,
    pub mod_id: String,
    pub components: Option<Compound>,
    pub damage: Option<u32>,
    pub max_damage: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct FilterSpec {
    pub patterns: Vec<FilterPattern>,
    pub blacklist: bool,
    pub match_tags: bool,
    pub match_mod: bool,
    pub match_components: bool,
    pub min_durability: f32,
    pub max_durability: f32,
    pub extra_tags: Vec<String>,
    pub extra_mods: Vec<String>,
}

impl FilterSpec {
    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty() && self.extra_tags.is_empty() && self.extra_mods.is_empty()
    }
}

fn components_of(host: &dyn Host, stack: &ItemStack) -> Option<Compound> {
    let map = stack.to_nbt(host)?;
    for (k, v) in map.iter() {
        if k.to_string().map(|s| s == "components").unwrap_or(false) {
            if let Tag::Compound(c) = v {
                return Some(c.clone());
            }
        }
    }
    None
}

/// Build the matching pattern for one concrete item stack (its id, components, damage).
pub fn pattern_of(host: &dyn Host, stack: &ItemStack) -> FilterPattern {
    let id = stack.item().id(host);
    let mod_id = id.split(':').next().unwrap_or("minecraft").to_owned();
    let max_damage = host.max_damage(stack.item());
    let mut components = components_of(host, stack);
    if let Some(c) = components.as_mut() {
        if let Some(k) = c.keys().find(|k| k.to_string().ok().as_deref() == Some("minecraft:damage")).cloned() { c.remove(&k); }
    }
    let damage = if max_damage.is_some() {
        let mut d = 0u32;
        if let Some(map) = stack.to_nbt(host) {
            if let Some((_, Tag::Compound(c))) = map.iter().find(|(k, _)| k.to_string().map(|s| s == "components").unwrap_or(false)) {
                if let Some(Tag::Int(v)) = c.get(&"minecraft:damage".into()) {
                    d = (*v).max(0) as u32;
                }
            }
        }
        Some(d)
    } else { None };
    FilterPattern { id, mod_id, components, damage, max_damage }
}

pub fn load_filter(host: &dyn Host, stack: &ItemStack) -> FilterSpec {
    let mut spec = FilterSpec {
        max_durability: 1.0,
        ..Default::default()
    };
    let Some(comp) = stack.get(&crate::FILTER_COMPONENT) else { return spec };
    let get_bool = |k: &str| match comp.get(&k.into()) {
        Some(Tag::Byte(v)) => *v != 0,
        Some(Tag::Int(v)) => *v != 0,
        _ => false,
    };
    let get_int = |k: &str| match comp.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        Some(Tag::Short(v)) => *v as i32,
        Some(Tag::Byte(v)) => *v as i32,
        _ => 0,
    };
    spec.blacklist = get_int("Mode") == 1;
    spec.match_tags = get_bool("MatchTags");
    spec.match_mod = get_bool("MatchMod");
    spec.match_components = get_bool("MatchComponents");
    spec.min_durability = (get_int("MinDurability") as f32 / 100.0).clamp(0.0, 1.0);
    let max = get_int("MaxDurability");
    spec.max_durability = if max <= 0 { 1.0 } else { (max as f32 / 100.0).clamp(0.0, 1.0) };
    for (k, target) in [("TagList", &mut spec.extra_tags), ("ModList", &mut spec.extra_mods)] {
        if let Some(Tag::List(list)) = comp.get(&k.into()) {
            for t in list {
                if let Tag::String(s) = t {
                    let Ok(s) = s.to_string() else { continue };
                    if !s.is_empty() {
                        target.push(s);
                    }
                }
            }
        }
    }
    let stored = crate::load_with(host, stack, &crate::FILTER_COMPONENT, FILTER_SLOTS);
    for stack in stored.into_iter().flatten() {
        spec.patterns.push(pattern_of(host, &stack));
    }
    spec
}

fn has_tag(host: &dyn Host, item: ItemKey, tag: &str) -> bool {
    let tags = host.tags();
    let full = if tag.contains(':') { tag.to_owned() } else { format!("minecraft:{tag}") };
    let Ok(ident) = Identifier::parse(&full) else { return false };
    let Some(key) = tags.key(&ident) else { return false };
    tags.is_in_tag(item, key).unwrap_or(false)
}

fn tags_overlap(host: &dyn Host, a: ItemKey, b: ItemKey) -> bool {
    let tags = host.tags();
    let (Some(ta), Some(tb)) = (tags.item_tags(a), tags.item_tags(b)) else { return false };
    ta.iter().any(|x| tb.contains(x))
}

fn pattern_matches(host: &dyn Host, spec: &FilterSpec, p: &FilterPattern, cand: &FilterPattern, cand_stack: &ItemStack) -> bool {
    let mut ok = if let Some(tag) = p.id.strip_prefix('#') {
        has_tag(host, cand_stack.item(), tag)
    } else if spec.match_tags {
        if cand.id == p.id {
            true
        } else if let (Ok(a), Ok(b)) = (Identifier::parse(&p.id), Identifier::parse(&cand.id)) {
            match (host.item_key(&a), host.item_key(&b)) {
                (Some(ka), Some(kb)) => tags_overlap(host, ka, kb),
                _ => false,
            }
        } else { false }
    } else {
        cand.id == p.id
    };
    if spec.match_mod && !spec.patterns.is_empty() {
        ok = cand.mod_id == p.mod_id && (ok || spec.match_mod);
    }
    if spec.match_components && p.components.is_some() && cand.components != p.components {
        ok = false;
    }
    if spec.min_durability > 0.0 || spec.max_durability < 1.0 {
        if let (Some(cd), Some(cm)) = (cand.damage, cand.max_damage) {
            let frac = 1.0 - (cd as f32 / cm.max(1) as f32);
            if frac + 1e-4 < spec.min_durability || frac - 1e-4 > spec.max_durability {
                ok = false;
            }
        }
    }
    ok
}

/// Whether `candidate` passes one filter spec (whitelist/blacklist applied).
pub fn spec_allows(host: &dyn Host, spec: &FilterSpec, candidate: &ItemStack) -> bool {
    if spec.is_empty() {
        return true;
    }
    let cand = pattern_of(host, candidate);
    let mut matched = spec.patterns.iter().any(|p| pattern_matches(host, spec, p, &cand, candidate));
    if !matched {
        matched = spec.extra_tags.iter().any(|tag| has_tag(host, candidate.item(), tag));
    }
    if !matched {
        matched = spec.extra_mods.iter().any(|m| *m == cand.mod_id);
    }
    if spec.blacklist { !matched } else { matched }
}

/// Collect the filter specs attached to the listed upgrades in `slots[inv..]`.
pub fn specs_for(host: &dyn Host, slots: &[Option<ItemStack>], inv: usize, names: &[&str]) -> Vec<FilterSpec> {
    let mut out = Vec::new();
    for stack in slots[inv..].iter().flatten() {
        let id = stack.item().id(host);
        let Some(short) = id.strip_prefix("sophisticatedbackpacks:") else { continue };
        if !names.iter().any(|n| *n == short) { continue; }
        let spec = load_filter(host, stack);
        if !spec.is_empty() {
            out.push(spec);
        }
    }
    out
}

/// Every configured filter must allow the candidate (AND across upgrades, as original).
pub fn specs_allow(host: &dyn Host, specs: &[FilterSpec], candidate: &ItemStack) -> bool {
    specs.iter().all(|spec| spec_allows(host, spec, candidate))
}
