//! Drive the real app headlessly with egui_kittest: click by label, type,
//! and check what the plan and the files say afterwards.

use crate::app::{PlannerApp, Route};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use planner_core::store::Store;
use planner_core::{GameId, PlanStatus};
use std::path::{Path, PathBuf};

/// A scratch planner folder: the real game data plus a few saved factories.
fn scratch(name: &str) -> PathBuf {
    let src = crate::root();
    let dir = std::env::temp_dir().join(format!("planner-ui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::create_dir_all(dir.join("factories/satisfactory")).unwrap();
    for g in ["satisfactory", "factorio", "dsp"] {
        std::fs::copy(
            src.join(format!("data/{g}.json")),
            dir.join(format!("data/{g}.json")),
        )
        .unwrap();
    }
    std::fs::copy(
        src.join("factories/satisfactory/t9-pasta.json"),
        dir.join("factories/satisfactory/t9-pasta.json"),
    )
    .unwrap();
    dir
}

/// A logistics file: one drone hub whose plastic Kidney draws on, and a to-do.
fn with_logistics(root: &Path) {
    use planner_core::logistics::*;
    let mut l = new_logistics(GameId::Satisfactory);
    let mut hub = new_station(Transport::Drone, "Coal Hole");
    hub.ports[0].item = "Plastic".into();
    hub.ports[0].rate = 600.0;
    let mut kidney = new_station(Transport::Drone, "Kidney");
    kidney.ports[0] = Port {
        item: "Plastic".into(),
        rate: 273.0,
        from: Some(hub.ports[0].id.clone()),
        ..new_port(Dir::In)
    };
    l.stations = vec![hub, kidney];
    l.todos = vec![new_todo("Drain the swamp")];
    Store::new(root).save_logistics(&l).unwrap();
}

fn harness(root: &Path) -> Harness<'static, PlannerApp> {
    let store = Store::new(root);
    Harness::builder()
        .with_size([1400.0, 1000.0])
        .with_max_steps(40)
        .build_eframe(move |cc| PlannerApp::new(cc, store))
}

#[test]
fn opens_a_t9_tab_with_the_workbook_numbers() {
    let root = scratch("pasta");
    let mut h = harness(&root);
    h.run();
    h.get_by_label("pasta").click();
    h.run();
    assert_eq!(h.state().route, Route::Factory);
    let plan = &h.state().editor.as_ref().unwrap().plan;
    assert!((plan.foundations.unwrap() - 1335.0).abs() < 1e-6);
    h.get_by_label("1,335");
    h.get_by_label("7,440 MW");
}

#[test]
fn new_factory_from_the_target_picker() {
    let root = scratch("new");
    let mut h = harness(&root);
    h.run();
    h.get_by_label("New factory").click();
    h.run();
    h.get_by_label("What do you want to make?").click();
    h.run();
    // The picker's search field (the factory name is the other text input).
    h.get_all_by_role(egui::accesskit::Role::TextInput)
        .last()
        .unwrap()
        .type_text("Alclad Aluminum Sheet");
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    let ed = h.state().editor.as_ref().unwrap();
    assert_eq!(ed.factory.targets[0].item, "AluminumPlate");
    assert!((ed.plan.item("OreBauxite").imported - 10.0).abs() < 1e-6);
    // Autosave lands within the debounce delay.
    std::thread::sleep(std::time::Duration::from_millis(450));
    h.run();
    let id = ed_id(&h);
    let saved = Store::new(&root)
        .load_factory(GameId::Satisfactory, &id)
        .unwrap();
    assert_eq!(saved.targets[0].item, "AluminumPlate");
}

fn ed_id(h: &Harness<'static, PlannerApp>) -> String {
    h.state().editor.as_ref().unwrap().factory.id.clone()
}

/// The case from real use: Plastic AI Limiter chosen, crude oil import off.
fn stuck(h: &mut Harness<'static, PlannerApp>) {
    h.get_by_label("New factory").click();
    h.run();
    let ed = h.state_mut().editor.as_mut().unwrap();
    ed.apply(
        Box::new(|f, _| {
            let mut g = f.clone();
            g.targets = vec![planner_core::Target {
                item: "CircuitBoardHighSpeed".into(),
                rate: 24.0,
            }];
            g.recipe_choice.insert(
                "CircuitBoardHighSpeed".into(),
                "Alternate_AILimiter_Plastic".into(),
            );
            g.imports.exclude = vec!["LiquidOil".into()];
            g
        }),
        None,
    );
    h.run();
    assert_eq!(
        h.state().editor.as_ref().unwrap().plan.status,
        PlanStatus::Unbalanced
    );
}

#[test]
fn regenerate_fixes_a_stuck_plan() {
    let root = scratch("regen");
    let mut h = harness(&root);
    h.run();
    stuck(&mut h);
    h.get_by_label_contains("Can't balance Crude Oil");
    // Both the banner and the flow panel offer it; either works.
    h.get_all_by_label("Regenerate with standard recipes")
        .next()
        .unwrap()
        .click();
    h.run();
    let ed = h.state().editor.as_ref().unwrap();
    assert_eq!(ed.plan.status, PlanStatus::Ok);
    assert!(ed.factory.recipe_choice.is_empty());
}

#[test]
fn reset_starts_over_and_undo_brings_it_back() {
    let root = scratch("reset");
    let mut h = harness(&root);
    h.run();
    stuck(&mut h);
    h.get_all_by_label("Reset").next().unwrap().click();
    h.run();
    {
        let ed = h.state().editor.as_ref().unwrap();
        assert_eq!(ed.plan.status, PlanStatus::Ok);
        assert!(ed.factory.imports.exclude.is_empty());
        assert_eq!(ed.factory.targets.len(), 1);
    }
    h.get_by_label("Undo").click();
    h.run();
    assert_eq!(
        h.state().editor.as_ref().unwrap().plan.status,
        PlanStatus::Unbalanced
    );
}

#[test]
fn views_switch_and_render() {
    let root = scratch("views");
    let mut h = harness(&root);
    h.run();
    h.get_by_label("pasta").click();
    h.run();
    for (tab, expect) in [
        ("Lines", "Add a recipe line…"),
        ("Balance", "Hide items with no flow"),
        ("Buildings", "Total"),
        ("Flow", "Imports"),
    ] {
        h.get_by_label(tab).click();
        h.run();
        assert!(
            h.query_by_label(expect).is_some()
                || h.query_all_by_label_contains(expect).next().is_some(),
            "{tab} view missing {expect:?}"
        );
    }
}

#[test]
fn one_speed_sets_every_line() {
    let root = scratch("speed");
    let mut h = harness(&root);
    h.run();
    h.get_by_label("pasta").click();
    h.run();
    h.get_by_label("Lines").click();
    h.run();
    let clocks = |h: &Harness<'static, PlannerApp>| -> Vec<f64> {
        let plan = &h.state().editor.as_ref().unwrap().plan;
        plan.lines
            .iter()
            .map(|l| l.settings.clock.unwrap_or(1.0))
            .collect()
    };
    let type_into = |h: &mut Harness<'static, PlannerApp>, label: &str, text: &str| {
        h.get_all_by_role_and_label(egui::accesskit::Role::SpinButton, label)
            .next()
            .unwrap()
            .click();
        h.run();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text(text.into()));
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
    };
    type_into(&mut h, "Speed, all lines", "250");
    assert_eq!(clocks(&h), [2.5, 2.5, 2.5]);
    assert!(h.query_by_label("Set all to 250%").is_none());

    type_into(&mut h, "Clock speed", "100");
    assert_eq!(clocks(&h).iter().filter(|c| **c == 1.0).count(), 1);
    h.get_by_label("1 line differs");
    h.get_by_label("Set all to 250%").click();
    h.run();
    assert_eq!(clocks(&h), [2.5, 2.5, 2.5]);
}

#[test]
fn lock_all_and_unlock_all() {
    let root = scratch("locks");
    let mut h = harness(&root);
    h.run();
    stuck(&mut h);
    h.get_all_by_label("Reset").next().unwrap().click();
    h.run();
    h.get_by_label("Lock all").click();
    h.run();
    {
        let ed = h.state().editor.as_ref().unwrap();
        assert!(!ed.factory.lines.is_empty());
        assert!(ed.factory.lines.iter().all(|l| l.machines.is_some()));
    }
    h.get_by_label("Unlock all").click();
    h.run();
    assert!(h.state().editor.as_ref().unwrap().factory.lines.is_empty());
}

#[test]
fn graph_edits_the_plan() {
    use crate::pages::graph::Node;
    let root = scratch("graph");
    let mut h = harness(&root);
    h.run();
    h.get_by_label("New factory").click();
    h.run();
    h.state_mut().editor.as_mut().unwrap().apply(
        Box::new(|f, _| {
            let mut g = f.clone();
            g.targets = vec![planner_core::Target {
                item: "IronPlateReinforced".into(),
                rate: 5.0,
            }];
            g
        }),
        None,
    );
    h.run();
    h.get_by_label("Graph").click();
    h.run();
    // Lines, imports and targets are all nodes.
    h.get_by_label("Iron Plate");
    h.get_by_label("Import Iron Ore");
    h.get_by_label("Target Reinforced Iron Plate");

    // Change a recipe from the node itself. Its id changes with it, and the
    // selection follows.
    h.get_by_label("Screws").click();
    h.run();
    h.get_by_label("Change recipe: Screws").click();
    h.run();
    h.get_by_label("Alternate: Cast Screws  (alternate)")
        .click();
    h.run();
    let plan = |h: &Harness<'static, PlannerApp>| h.state().editor.as_ref().unwrap().plan.clone();
    let cast = plan(&h)
        .lines
        .iter()
        .find(|l| l.recipe.contains("Screw"))
        .unwrap()
        .clone();
    assert!(cast.recipe.starts_with("Alternate"), "{}", cast.recipe);
    let selected = |h: &Harness<'static, PlannerApp>| h.state().factory_ui.graph.selected.clone();
    assert_eq!(selected(&h), Some(Node::Line(cast.id.clone())));

    // The panel has the list's other controls: lock it, and it's still selected.
    h.get_by_label("Lock").click();
    h.run();
    let locked = plan(&h).lines.iter().find(|l| l.locked).unwrap().clone();
    assert_eq!(locked.recipe, cast.recipe);
    assert_eq!(selected(&h), Some(Node::Line(locked.id)));

    // One item's own graph, then the whole factory again.
    h.get_by_label("Show only this").click();
    h.run();
    h.get_by_label("Import Iron Ore");
    assert!(h.query_by_label("Iron Plate").is_none());
    h.get_by_label("Where it goes").click();
    h.run();
    assert!(h.query_by_label("Import Iron Ore").is_none());
    h.get_by_label("Target Reinforced Iron Plate");
    h.get_by_label("Show whole factory").click();
    h.run();

    // Esc closes the panel, then leaves full window.
    h.get_by_label("Full window").click();
    h.run();
    assert!(h.query_by_label("Notes").is_none());
    h.key_press(egui::Key::Escape);
    h.run();
    assert_eq!(selected(&h), None);
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(!h.state().factory_ui.graph.full);
}

#[test]
fn convert_quartz_to_nitrogen() {
    let root = scratch("convert");
    let mut h = harness(&root);
    h.run();
    h.get_by_label("New factory").click();
    h.run();
    h.state_mut().editor.as_mut().unwrap().apply(
        Box::new(|f, _| {
            let mut g = f.clone();
            g.targets = vec![planner_core::Target {
                item: "CoolingSystem".into(),
                rate: 12.0,
            }];
            g
        }),
        None,
    );
    h.run();
    h.get_by_label("Graph").click();
    h.run();
    let before = h.state().editor.as_ref().unwrap().plan.clone();
    h.get_by_label("Import Nitrogen Gas").click();
    h.run();
    h.get_by_label("Convert…").click();
    h.run();
    h.get_by_label("Raw Quartz, via Caterium Ore").click();
    h.run();
    let plan = h.state().editor.as_ref().unwrap().plan.clone();
    assert_eq!(plan.lines.iter().filter(|l| l.by_rate).count(), 2);
    let more = |i: &str| plan.item(i).imported - before.item(i).imported;
    assert!((more("RawQuartz") - 120.0).abs() < 1e-6);
    assert!((more("NitrogenGas") + 120.0).abs() < 1e-6);
    // Both are nodes, and the import's panel has the rate.
    h.get_all_by_label("Caterium Ore (Quartz)").next().unwrap();
    h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Output rate");
    h.get_by_label("Remove").click();
    h.run();
    assert!(h.state().editor.as_ref().unwrap().factory.lines.is_empty());

    // The Flow list has it too.
    h.get_by_label("Flow").click();
    h.run();
    assert!(h.get_all_by_label("Convert…").count() > 1);
}

#[test]
fn mark_lines_done() {
    let root = scratch("done");
    let mut h = harness(&root);
    h.run();
    h.get_by_label("pasta").click();
    h.run();
    let done = |h: &Harness<'static, PlannerApp>| {
        let plan = &h.state().editor.as_ref().unwrap().plan;
        let built = |l: &&planner_core::PlanLine| l.built() == planner_core::Built::Done;
        plan.lines.iter().filter(built).count()
    };
    h.get_all_by_label("Done").next().unwrap().click();
    h.run();
    assert_eq!(done(&h), 1);
    h.get_by_label("1 of 3 lines done");
    h.get_by_label("Lines").click();
    h.run();
    assert_eq!(h.get_all_by_label("Done").count(), 3);
    // Right-click does it on the graph, both ways.
    h.get_by_label("Graph").click();
    h.run();
    h.get_by_label("Nuclear Pasta").click_secondary();
    h.run();
    let after = done(&h);
    h.get_by_label("Nuclear Pasta").click_secondary();
    h.run();
    assert_eq!(done(&h).abs_diff(after), 1);
}

#[test]
fn notes_on_graph_nodes() {
    let root = scratch("notes");
    let mut h = harness(&root);
    h.run();
    h.get_by_label("pasta").click();
    h.run();
    h.get_by_label("Graph").click();
    h.run();
    for node in ["Nuclear Pasta", "Import Copper Ore"] {
        h.get_by_label(node).click();
        h.run();
        h.get_by_label("Note").click();
        h.run();
        h.get_by_label("Note").type_text("by the lift");
        h.run();
        h.key_press(egui::Key::Escape);
        h.run();
    }
    let ed = h.state().editor.as_ref().unwrap();
    let line = ed
        .plan
        .lines
        .iter()
        .find(|l| l.recipe == "SpaceElevatorPart_9")
        .unwrap();
    assert_eq!(line.settings.note.as_deref(), Some("by the lift"));
    assert_eq!(ed.factory.notes_by_node["import:OreCopper"], "by the lift");
}

#[test]
fn delete_asks_first() {
    let root = scratch("delete");
    let mut h = harness(&root);
    h.run();
    h.get_by_label("Delete").click();
    h.run();
    h.get_by_label_contains("This removes its file");
    h.get_by_label("Cancel").click();
    h.run();
    assert!(root.join("factories/satisfactory/t9-pasta.json").exists());
    h.get_by_label("Delete").click();
    h.run();
    h.get_all_by_label("Delete").last().unwrap().click();
    h.run();
    assert!(!root.join("factories/satisfactory/t9-pasta.json").exists());
}

#[test]
fn other_games_load() {
    let root = scratch("games");
    let mut h = harness(&root);
    h.run();
    h.get_by_label("Factorio").click();
    h.run();
    h.get_by_label_contains("366 recipes");
    h.get_by_label("Dyson Sphere Program").click();
    h.run();
    h.get_by_label_contains("78 recipes");
}

#[test]
fn logistics_shows_what_is_free() {
    let root = scratch("logistics");
    with_logistics(&root);
    let mut h = harness(&root);
    h.run();
    h.get_by_label("Logistics").click();
    h.run();
    h.get_by_label("Drones").click();
    h.run();
    assert_eq!(h.state().route, Route::Logistics);
    // 600 out, 273 used by Kidney: 327 free.
    h.get_by_label("327");
    h.get_by_label("Kidney 273");
    // Each drone port's full name, as the sheet's column M built it.
    h.get_by_label("O Plastic Coal Hole 600 ");
    h.get_by_label("I Plastic Kidney 273 ");
    h.get_by_label("Item totals").click();
    h.run();
    h.get_by_label("+327");
}

#[test]
fn todo_add_and_tick_saves() {
    let root = scratch("todo");
    with_logistics(&root);
    let mut h = harness(&root);
    h.run();
    h.get_by_label("To-do").click();
    h.run();
    h.get_by_label("New task").click();
    h.run();
    h.get_by_label("New task").type_text("Find the somersloops");
    h.run();
    h.get_by_label("Add").click();
    h.run();
    h.get_by_label("Drain the swamp").click();
    h.run();
    std::thread::sleep(std::time::Duration::from_millis(450));
    h.run();
    let l = Store::new(&root)
        .load_logistics(GameId::Satisfactory)
        .unwrap();
    assert_eq!(l.todos.len(), 2);
    assert!(l.todos[0].done);
    assert_eq!(l.todos[1].text, "Find the somersloops");
    // Undo brings the tick back off.
    h.get_by_label("Undo").click();
    h.run();
    let lg = h.state().logistics.as_ref().unwrap();
    assert!(!lg.doc.todos[0].done);
}

#[test]
fn logistics_is_satisfactory_only() {
    let root = scratch("only");
    let mut h = harness(&root);
    h.run();
    assert!(h.query_by_label("Logistics").is_some());
    h.get_by_label("Factorio").click();
    h.run();
    assert!(h.query_by_label("Logistics").is_none());
    assert!(h.query_by_label("To-do").is_none());
}

#[test]
fn every_symbol_we_use_has_a_glyph() {
    let mut h = Harness::new_ui(|ui| {
        ui.label("x");
    });
    crate::fonts::install(&h.ctx);
    h.run();
    let missing: String = "·×÷–—“”…−²→"
        .chars()
        .filter(|&c| {
            !h.ctx
                .fonts_mut(|f| f.has_glyph(&egui::FontId::proportional(14.0), c))
        })
        .collect();
    assert!(missing.is_empty(), "missing glyphs: {missing}");
}
