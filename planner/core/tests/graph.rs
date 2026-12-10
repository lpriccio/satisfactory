//! The flow graph's layout: direction, loops, and nothing on top of anything.

use planner_core::graph::*;

const SP: Spacing = Spacing {
    column: 80.0,
    row: 20.0,
    lane: 10.0,
};

fn edges(list: &[(usize, usize)]) -> Vec<Edge> {
    list.iter()
        .map(|&(from, to)| Edge {
            from,
            to,
            group: "x".into(),
        })
        .collect()
}

fn run(n: usize, list: &[(usize, usize)]) -> Layout {
    layout(&vec![[100.0, 40.0]; n], &edges(list), SP)
}

/// No two nodes overlap, and no route's straight runs cross a node.
fn assert_clear(l: &Layout) {
    for (i, a) in l.pos.iter().enumerate() {
        assert!(a[0] >= 50.0 - 0.1 && a[0] <= l.size[0] - 49.9);
        assert!(a[1] >= 20.0 - 0.1 && a[1] <= l.size[1] - 19.9);
        for b in &l.pos[i + 1..] {
            assert!((a[0] - b[0]).abs() >= 100.0 || (a[1] - b[1]).abs() >= 40.0);
        }
        for r in &l.routes {
            for w in r.windows(2).skip(1).step_by(2) {
                let mid = (w[0][0] + w[1][0]) / 2.0;
                assert!((mid - a[0]).abs() > 50.0 || (w[0][1] - a[1]).abs() > 20.0);
            }
        }
    }
}

#[test]
fn runs_left_to_right() {
    // 0 → 1 → 2 → 3, with a shortcut 0 → 3 that has to pass two columns.
    let l = run(4, &[(0, 1), (1, 2), (2, 3), (0, 3)]);
    assert!(l.pos.windows(2).all(|w| w[0][0] < w[1][0]));
    assert_eq!(l.routes[0].len(), 2);
    assert_eq!(l.routes[3].len(), 6);
    assert_clear(&l);
}

#[test]
fn loops_run_backwards_and_everything_is_routed() {
    // Aluminum: 0 alumina → 1 scrap → 2 ingot → 3 target; scrap's water goes
    // back to alumina. A self-loop is ignored.
    let l = run(4, &[(0, 1), (1, 2), (2, 3), (1, 0), (2, 2)]);
    assert!(l.pos.windows(2).all(|w| w[0][0] < w[1][0]));
    let water = &l.routes[3];
    assert!(water[0][0] > water.last().unwrap()[0]);
    assert!(l.routes[4].is_empty());
}

#[test]
fn dead_ends_sit_beside_their_source() {
    // 0 feeds a long chain and has a surplus (4).
    let l = run(5, &[(0, 1), (1, 2), (2, 3), (0, 4)]);
    assert_eq!(l.pos[4][0], l.pos[1][0]);
}

#[test]
fn big_tangled_graphs_stay_clear() {
    // A deterministic scramble of 80 nodes, loops included.
    let mut x = 7usize;
    let mut next = |m: usize| {
        x = (x * 1103515245 + 12345) % 2147483648;
        (x >> 8) % m
    };
    let list: Vec<_> = (0..220).map(|_| (next(80), next(80))).collect();
    assert_clear(&run(80, &list));
    assert_eq!(run(80, &list), run(80, &list));
    assert!(run(0, &[]).pos.is_empty());
}

#[test]
fn reach_follows_either_direction() {
    let e = edges(&[(0, 1), (1, 2), (3, 2), (2, 4)]);
    assert_eq!(reach(5, &e, &[2], true), [true, true, true, true, false]);
    assert_eq!(reach(5, &e, &[2], false), [false, false, true, false, true]);
}
