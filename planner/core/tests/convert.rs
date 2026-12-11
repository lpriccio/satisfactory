//! Converting resources by hand: fixed rates the solver works around.

mod common;

use common::{factory, imported, real, target};
use planner_core::convert::*;
use planner_core::edits::*;
use planner_core::*;

fn solve(d: &GameData, f: &Factory) -> Plan {
    planner_core::solve::solve_factory(d, f, &GameSettings::default())
}

fn cooling(d: &GameData) -> Factory {
    let mut f = factory(d);
    f.targets = vec![target("CoolingSystem", 12.0)];
    set_all_clocks(&f, 2.5)
}

fn quartz_to_nitrogen(d: &GameData) -> Route {
    routes(d, "NitrogenGas")
        .into_iter()
        .find(|r| r.source.as_deref() == Some("RawQuartz"))
        .expect("a route from quartz")
}

#[test]
fn routes_go_through_one_other_resource() {
    let d = real("satisfactory");
    let r = quartz_to_nitrogen(&d);
    assert_eq!(r.steps, ["Nitrogen_Caterium", "Caterium_Quartz"]);
    assert_eq!(r.label(&d), "Raw Quartz, via Caterium Ore");
    assert_close!(r.ratio, 1.0);
    let all = routes(&d, "NitrogenGas");
    assert_eq!(all[0].via.len(), 0);
    // Caterium makes it directly, so not by way of bauxite as well.
    let gold = |r: &&Route| r.source.as_deref() == Some("OreGold");
    assert_eq!(all.iter().filter(gold).count(), 1);
    assert!(
        all.iter()
            .all(|r| r.source.as_deref() != Some("NitrogenGas"))
    );
    assert!(is_conversion(&d, "Nitrogen_Caterium"));
    assert!(!is_conversion(&d, "TimeCrystal"));
    assert!(routes(&d, "IronPlate").is_empty());
}

#[test]
fn a_conversion_comes_off_the_import_at_the_rate_you_set() {
    let d = real("satisfactory");
    let f = cooling(&d);
    let before = solve(&d, &f);
    let nitrogen = imported(&before, "NitrogenGas");
    let gold = imported(&before, "OreGold");
    assert!(nitrogen > 200.0);

    let g = add_conversion(&f, &quartz_to_nitrogen(&d).steps, 100.0);
    let p = solve(&d, &g);
    assert_close!(imported(&p, "NitrogenGas"), nitrogen - 100.0);
    assert_close!(
        imported(&p, "RawQuartz") - imported(&before, "RawQuartz"),
        100.0
    );
    assert_close!(imported(&p, "OreGold"), gold);
    // Reanimated SAM is made for it: one for every twelve, at both steps.
    assert_close!(
        p.item("SAMIngot").produced - before.item("SAMIngot").produced,
        200.0 / 12.0
    );

    // Change the rate: the earlier step follows.
    let (n2, cat) = (g.lines[0].id.clone(), g.lines[1].id.clone());
    let more = set_conversion_rate(&g, &n2, 150.0);
    let p = solve(&d, &more);
    assert_close!(p.line(&cat).unwrap().rate("OreGold"), 150.0);
    assert_close!(
        imported(&p, "RawQuartz") - imported(&before, "RawQuartz"),
        150.0
    );

    // Until it's given a rate of its own; the rest is imported.
    let p = solve(&d, &set_conversion_rate(&more, &cat, 60.0));
    assert_close!(p.line(&n2).unwrap().rate("NitrogenGas"), 150.0);
    assert_close!(imported(&p, "OreGold"), gold + 90.0);

    // More than is needed is left over, not trimmed.
    let p = solve(&d, &set_conversion_rate(&g, &n2, nitrogen + 50.0));
    assert_close!(p.item("NitrogenGas").surplus, 50.0);
}

#[test]
fn conversions_survive_everything_but_removal() {
    let d = real("satisfactory");
    let f = cooling(&d);
    let g = add_conversion(&f, &quartz_to_nitrogen(&d).steps, 100.0);
    let p = solve(&d, &g);
    assert_eq!(unlock_all(&g), g);
    assert_eq!(unlock_all(&lock_all(&g, &p)).lines, g.lines);
    // A new speed changes the machines, not the rate.
    let slow = solve(&d, &set_all_clocks(&g, 1.0));
    let id = &g.lines[0].id;
    assert_close!(slow.line(id).unwrap().rate("NitrogenGas"), 100.0);
    assert_close!(
        slow.line(id).unwrap().machines,
        p.line(id).unwrap().machines * 2.5
    );
    let manual = set_mode(&g, &p, Mode::Manual);
    let mp = solve(&d, &manual);
    assert_close!(mp.line(id).unwrap().rate("NitrogenGas"), 100.0);
    // Saved and loaded.
    let json = serde_json::to_string(&g).unwrap();
    assert_eq!(serde_json::from_str::<Factory>(&json).unwrap(), g);

    // A different recipe no longer needs the caterium; removing takes both.
    let swapped = change_recipe(&d, &g, id, "Nitrogen_Bauxite");
    assert_eq!(swapped.lines.len(), 1);
    assert_eq!(remove_line(&g, id).lines, []);
}

#[test]
fn resources_are_never_balanced_into() {
    let d = real("satisfactory");
    let f = cooling(&d);
    let p = solve(&d, &f);
    for item in ["NitrogenGas", "RawQuartz", "OreGold", "Coal"] {
        assert!(import_locked_reason(&d, &f, item).is_some(), "{item}");
    }
    assert_eq!(toggle_item_import(&d, &f, "NitrogenGas"), f);
    let line = p
        .lines
        .iter()
        .find(|l| l.recipe == "CoolingSystem")
        .unwrap();
    assert_eq!(toggle_import(&d, &f, &p, "NitrogenGas", &line.id, false), f);
    // A factory saved with it turned off can still turn it back on.
    let mut old = f.clone();
    old.imports.exclude = vec!["NitrogenGas".into()];
    assert_eq!(toggle_item_import(&d, &old, "NitrogenGas"), f);
}
