//! "Convert…" on an import: make it from another resource, or use it to make
//! one. Adds lines with a rate you set; the solver leaves them alone.

use crate::app::Action;
use crate::editor::Editor;
use crate::fmt;
use crate::pages::factory::edit;
use crate::widgets::heading_small;
use eframe::egui::{RichText, Ui};
use planner_core::convert::{Route, add_conversion, one_machine, routes};
use planner_core::solve::item_name;

pub fn convert_menu(ui: &mut Ui, ed: &Editor, item: &str, actions: &mut Vec<Action>) {
    let data = &ed.data;
    let from = routes(data, item);
    // Only into resources this factory is bringing in.
    let into: Vec<(String, Route)> = ed
        .plan
        .items
        .values()
        .filter(|p| p.item != item && p.imported > 1e-6)
        .flat_map(|p| {
            routes(data, &p.item)
                .into_iter()
                .filter(|r| r.source.as_deref() == Some(item))
                .map(|r| (p.item.clone(), r))
        })
        .collect();
    if from.is_empty() && into.is_empty() {
        return;
    }
    let name = item_name(data, item);
    let r = ui.menu_button(RichText::new("Convert…").small(), |ui| {
        let tip = |r: &Route| {
            let mut t = "Starts at one machine's worth; then set the rate you want.".to_string();
            if r.source.is_some() {
                t = format!("{} in for each 1 out. {t}", fmt::num(r.ratio));
            }
            t
        };
        if !into.is_empty() {
            heading_small(ui, &format!("Use {name} to make"));
            for (to, r) in &into {
                let mut label = item_name(data, to);
                if !r.via.is_empty() {
                    let via: Vec<String> = r.via.iter().map(|i| item_name(data, i)).collect();
                    label += &format!(", via {}", via.join(", "));
                }
                if ui.button(label).on_hover_text(tip(r)).clicked() {
                    add(ed, to, r, actions);
                    ui.close();
                }
            }
        }
        if !from.is_empty() {
            heading_small(ui, &format!("Make {name} from"));
            for r in &from {
                if ui.button(r.label(data)).on_hover_text(tip(r)).clicked() {
                    add(ed, item, r, actions);
                    ui.close();
                }
            }
        }
    });
    r.response
        .on_hover_text("Turn one resource into another, at a rate you set");
}

fn add(ed: &Editor, item: &str, route: &Route, actions: &mut Vec<Action>) {
    // One machine's worth, but no more than there's a use for.
    let mut rate = one_machine(&ed.data, &ed.factory, &route.steps[0]);
    let need = ed.plan.item(item).imported;
    if need > 1e-6 {
        rate = rate.min(need);
    }
    let steps = route.steps.clone();
    edit(actions, None, move |f, _| add_conversion(f, &steps, rate));
}
