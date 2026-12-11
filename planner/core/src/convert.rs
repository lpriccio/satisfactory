//! Converting one resource into another by hand. Resources are imported, and
//! the solver never decides to make one; a conversion is a line with an output
//! rate you set, which then takes that much off the import.

use crate::edits::add_line;
use crate::linemath::machine_rates;
use crate::model::*;
use crate::solve::{is_default_kind, item_name, producers, recipe_name};
use std::collections::BTreeMap;

/// A way to make a resource.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    /// Recipes from the resource back: the first makes it, each next one makes
    /// what the one before is fed.
    pub steps: Vec<String>,
    /// The resource it starts from, when it's one resource.
    pub source: Option<String>,
    /// Resources in between.
    pub via: Vec<String>,
    /// How much of `source` makes one of the item.
    pub ratio: f64,
}

impl Route {
    pub fn label(&self, data: &GameData) -> String {
        match &self.source {
            None => recipe_name(data, &self.steps[0]),
            Some(s) if self.via.is_empty() => item_name(data, s),
            Some(s) => {
                let via: Vec<String> = self.via.iter().map(|i| item_name(data, i)).collect();
                format!("{}, via {}", item_name(data, s), via.join(", "))
            }
        }
    }
}

/// Is this recipe for making a resource that's normally imported?
pub fn is_conversion(data: &GameData, recipe: &str) -> bool {
    data.recipes
        .get(recipe)
        .and_then(|r| r.outputs.first())
        .is_some_and(|o| o.item != POWER && is_default_kind(data, &o.item))
}

/// Satisfactory's ores and gases turn into each other in circles, so letting
/// the solver make one just moves the shortage around. Those stay imports, and
/// conversions are added by hand.
pub fn by_hand_only(data: &GameData, item: &str) -> bool {
    data.game == GameId::Satisfactory
        && item != POWER
        && is_default_kind(data, item)
        && producers(data).get(item).is_some_and(|ids| {
            ids.iter()
                .map(|id| &data.recipes[id])
                .any(|r| r.outputs[0].item == item && resource_in(data, r).is_some())
        })
}

/// The single resource a recipe turns into its product, and how much per unit.
fn resource_in(data: &GameData, r: &Recipe) -> Option<(String, f64)> {
    let mut raws = r.inputs.iter().filter(|s| is_default_kind(data, &s.item));
    match (raws.next(), raws.next()) {
        (Some(s), None) => Some((s.item.clone(), s.amount / r.outputs[0].amount)),
        _ => None,
    }
}

/// Ways to make a resource, in one step or through one other resource.
pub fn routes(data: &GameData, item: &str) -> Vec<Route> {
    if item == POWER || !is_default_kind(data, item) {
        return vec![];
    }
    let direct = |item: &str| -> Vec<Route> {
        producers(data)
            .get(item)
            .into_iter()
            .flatten()
            .map(|id| &data.recipes[id])
            .filter(|r| r.outputs[0].item == item)
            .map(|r| {
                let source = resource_in(data, r);
                Route {
                    steps: vec![r.id.clone()],
                    ratio: source.as_ref().map_or(0.0, |s| s.1),
                    source: source.map(|s| s.0),
                    via: vec![],
                }
            })
            .collect()
    };
    let first = direct(item);
    let mut out = first.clone();
    for a in &first {
        let Some(mid) = &a.source else { continue };
        for b in direct(mid) {
            // No detours: skip it if the source makes the item directly.
            if b.source
                .as_ref()
                .is_none_or(|s| s == item || first.iter().any(|f| f.source.as_ref() == Some(s)))
            {
                continue;
            }
            out.push(Route {
                steps: vec![a.steps[0].clone(), b.steps[0].clone()],
                source: b.source,
                via: vec![mid.clone()],
                ratio: a.ratio * b.ratio,
            });
        }
    }
    out.sort_by_key(|r| (r.via.len(), r.source.is_none(), r.label(data)));
    out
}

/// What one machine makes of a recipe's product, at the factory's speed.
pub fn one_machine(data: &GameData, f: &Factory, recipe: &str) -> f64 {
    let r = &data.recipes[recipe];
    let settings = LineSettings {
        clock: f.clock,
        ..Default::default()
    };
    let per = machine_rates(data, r, &settings, &BTreeMap::new());
    per.rates.get(&r.outputs[0].item).copied().unwrap_or(0.0)
}

/// Make `rate`/min by these steps. Later steps follow the first one's needs.
pub fn add_conversion(f: &Factory, steps: &[String], rate: f64) -> Factory {
    let mut g = f.clone();
    let mut parent: Option<String> = None;
    for s in steps {
        g = add_line(&g, s, None);
        let line = g.lines.last_mut().expect("just added");
        match &parent {
            None => line.rate = Some(rate),
            Some(p) => line.feeds = Some(p.clone()),
        }
        parent = Some(line.id.clone());
    }
    g
}

/// Set a conversion's output. A step that was following another stops.
pub fn set_conversion_rate(f: &Factory, line_id: &str, rate: f64) -> Factory {
    crate::edits::update_line(f, line_id, |l| {
        l.rate = Some(rate);
        l.feeds = None;
    })
}

/// Switch a typed line's recipe, dropping conversions that only fed the old one.
pub fn change_recipe(data: &GameData, f: &Factory, line_id: &str, recipe: &str) -> Factory {
    let mut g = crate::edits::update_line(f, line_id, |l| {
        if l.recipe != recipe {
            l.settings.built = None; // a different build
        }
        l.recipe = recipe.to_string();
    });
    let stale: Vec<String> = g
        .lines
        .iter()
        .filter(|l| l.feeds.as_deref() == Some(line_id))
        .filter(|l| {
            let makes = data.recipes.get(&l.recipe).and_then(|r| r.outputs.first());
            let eats = data.recipes.get(recipe).map(|r| &r.inputs);
            !makes
                .zip(eats)
                .is_some_and(|(m, e)| e.iter().any(|s| s.item == m.item))
        })
        .map(|l| l.id.clone())
        .collect();
    for id in stale {
        g = crate::edits::remove_line(&g, &id);
    }
    g
}
