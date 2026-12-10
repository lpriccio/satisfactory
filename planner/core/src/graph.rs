//! Layered layout for the flow graph: sources on the left, targets on the
//! right. Loops are cut, nodes get columns by longest path to a target, long
//! edges run through reserved slots so they never pass behind a node, and
//! columns are ordered to keep crossings low.

use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    /// Edges leaving one node with the same group share a trunk.
    pub group: String,
}

#[derive(Debug, Clone, Copy)]
pub struct Spacing {
    /// Between columns.
    pub column: f32,
    /// Between neighbours in a column.
    pub row: f32,
    /// Between passing edges.
    pub lane: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    /// Node centres.
    pub pos: Vec<[f32; 2]>,
    /// Per edge, pairs of points: each pair is the start and end of one gap
    /// to curve across; between pairs the edge runs straight.
    pub routes: Vec<Vec<[f32; 2]>>,
    pub size: [f32; 2],
}

/// A column slot: a real node, or an edge passing through.
struct Slot {
    node: Option<usize>,
    layer: usize,
    h: f32,
    y: f32,
}

const PORT_GAP: f32 = 12.0;

pub fn layout(sizes: &[[f32; 2]], edges: &[Edge], sp: Spacing) -> Layout {
    let n = sizes.len();
    if n == 0 {
        return Layout {
            routes: vec![vec![]; edges.len()],
            ..Default::default()
        };
    }
    let back = back_edges(n, edges);
    // Every edge as (left, right), with loop edges turned around.
    let span = |i: usize| {
        let e = &edges[i];
        if back[i] {
            (e.to, e.from)
        } else {
            (e.from, e.to)
        }
    };
    let live: Vec<usize> = (0..edges.len())
        .filter(|&i| edges[i].from != edges[i].to)
        .collect();
    let layer = layers(n, &live.iter().map(|&i| span(i)).collect::<Vec<_>>());

    // Slots, and the links between neighbouring columns.
    let mut slots: Vec<Slot> = (0..n)
        .map(|i| Slot {
            node: Some(i),
            layer: layer[i],
            h: sizes[i][1],
            y: 0.0,
        })
        .collect();
    let mut trunks: HashMap<(usize, String, usize), usize> = HashMap::new();
    let mut links: Vec<(usize, usize)> = vec![];
    let mut chains: Vec<Vec<usize>> = vec![vec![]; edges.len()];
    for &i in &live {
        let (a, b) = span(i);
        let mut chain = vec![a];
        for l in (layer[b] + 1..layer[a]).rev() {
            // A turned-around edge gets its own trunk: it shares an end with
            // others, but not a direction.
            let group = if back[i] {
                format!("\0{i}")
            } else {
                edges[i].group.clone()
            };
            let s = *trunks.entry((a, group, l)).or_insert_with(|| {
                slots.push(Slot {
                    node: None,
                    layer: l,
                    h: 0.0,
                    y: 0.0,
                });
                slots.len() - 1
            });
            chain.push(s);
        }
        chain.push(b);
        for w in chain.windows(2) {
            links.push((w[0], w[1]));
        }
        chains[i] = chain;
    }
    links.sort_unstable();
    links.dedup();
    let mut left: Vec<Vec<usize>> = vec![vec![]; slots.len()];
    let mut right: Vec<Vec<usize>> = vec![vec![]; slots.len()];
    for &(a, b) in &links {
        right[a].push(b);
        left[b].push(a);
    }

    let columns = order(&slots, &left, &right);
    place(&mut slots, &columns, &left, &right, sp);

    // Columns left to right: the highest layer is furthest from the targets.
    let mut x = 0.0;
    let mut col_x = vec![(0.0, 0.0); columns.len()];
    for l in (0..columns.len()).rev() {
        let w = columns[l]
            .iter()
            .filter_map(|&s| slots[s].node)
            .map(|i| sizes[i][0])
            .fold(0.0, f32::max);
        col_x[l] = (x, x + w);
        x += w + sp.column;
    }
    let top = slots
        .iter()
        .map(|s| s.y - s.h / 2.0)
        .fold(f32::INFINITY, f32::min);
    let bottom = slots
        .iter()
        .map(|s| s.y + s.h / 2.0)
        .fold(f32::NEG_INFINITY, f32::max);
    for s in &mut slots {
        s.y -= top;
    }
    // Nodes hug the right of their column, so short ones sit by what they feed.
    let node_x = |i: usize| {
        let (_, r) = col_x[layer[i]];
        (r - sizes[i][0], r)
    };

    // Where edges meet each node: spread along the side, in the order of what
    // they connect to. Edges sharing a trunk share a spot.
    let port = |s: usize, others: &[usize], other: usize| -> f32 {
        let slot = &slots[s];
        if slot.node.is_none() || others.len() < 2 {
            return slot.y;
        }
        let mut sorted: Vec<usize> = others.to_vec();
        sorted.sort_by(|&a, &b| slots[a].y.total_cmp(&slots[b].y).then(a.cmp(&b)));
        let k = sorted.iter().position(|&o| o == other).unwrap_or(0) as f32;
        let m = (sorted.len() - 1) as f32;
        let gap = PORT_GAP.min((slot.h - 16.0).max(0.0) / m);
        slot.y + (k - m / 2.0) * gap
    };
    let side = |s: usize| match slots[s].node {
        Some(i) => node_x(i),
        None => col_x[slots[s].layer],
    };
    let routes = chains
        .iter()
        .enumerate()
        .map(|(i, chain)| {
            let mut pts = vec![];
            for w in chain.windows(2) {
                let (a, b) = (w[0], w[1]);
                pts.push([side(a).1, port(a, &right[a], b)]);
                pts.push([side(b).0, port(b, &left[b], a)]);
            }
            if back[i] {
                pts.reverse();
            }
            pts
        })
        .collect();
    Layout {
        pos: (0..n)
            .map(|i| {
                let (a, b) = node_x(i);
                [(a + b) / 2.0, slots[i].y]
            })
            .collect(),
        routes,
        size: [x - sp.column, bottom - top],
    }
}

/// Edges that close a loop, walking from the final products back to their
/// sources, so it's the recycled byproduct that runs backwards.
fn back_edges(n: usize, edges: &[Edge]) -> Vec<bool> {
    let mut into: Vec<Vec<usize>> = vec![vec![]; n];
    let mut feeds = vec![false; n];
    for (i, e) in edges.iter().enumerate() {
        into[e.to].push(i);
        feeds[e.from] = true;
    }
    let mut back = vec![false; edges.len()];
    // 0 = new, 1 = on the current path, 2 = done.
    let mut state = vec![0u8; n];
    let roots = (0..n).filter(|&i| !feeds[i]).chain(0..n);
    for root in roots.collect::<Vec<_>>() {
        if state[root] != 0 {
            continue;
        }
        state[root] = 1;
        let mut stack = vec![(root, 0)];
        while let Some((v, k)) = stack.last_mut() {
            let Some(&e) = into[*v].get(*k) else {
                state[*v] = 2;
                stack.pop();
                continue;
            };
            *k += 1;
            let u = edges[e].from;
            match state[u] {
                0 => {
                    state[u] = 1;
                    stack.push((u, 0));
                }
                1 => back[e] = true,
                _ => {}
            }
        }
    }
    back
}

/// Columns, counted from the targets. `spans` has no loops.
fn layers(n: usize, spans: &[(usize, usize)]) -> Vec<usize> {
    let mut layer = vec![0usize; n];
    for _ in 0..n {
        let mut changed = false;
        for &(a, b) in spans {
            if layer[a] < layer[b] + 1 {
                layer[a] = layer[b] + 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // Dead ends (a surplus, a target met halfway) sit beside their source.
    for i in 0..n {
        if !spans.iter().any(|&(a, _)| a == i)
            && let Some(l) = spans.iter().filter(|s| s.1 == i).map(|s| layer[s.0]).min()
        {
            layer[i] = l - 1;
        }
    }
    layer
}

/// Order each column by the average position of its neighbours, sweeping back
/// and forth, and keep the arrangement with the fewest crossings.
fn order(slots: &[Slot], left: &[Vec<usize>], right: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let depth = slots.iter().map(|s| s.layer).max().unwrap_or(0) + 1;
    let mut cols: Vec<Vec<usize>> = vec![vec![]; depth];
    // Start in depth-first order from the targets, which keeps chains together.
    let mut seen = vec![false; slots.len()];
    let mut starts: Vec<usize> = (0..slots.len()).collect();
    starts.sort_by_key(|&s| (slots[s].layer, s));
    for s in starts {
        let mut stack = vec![s];
        while let Some(v) = stack.pop() {
            if !std::mem::replace(&mut seen[v], true) {
                cols[slots[v].layer].push(v);
                stack.extend(left[v].iter().rev());
            }
        }
    }
    let mut at = vec![0.0f32; slots.len()];
    let index = |cols: &[Vec<usize>], at: &mut [f32]| {
        for c in cols {
            for (k, &s) in c.iter().enumerate() {
                at[s] = k as f32;
            }
        }
    };
    index(&cols, &mut at);
    let mut best = (crossings(&cols, left, &at), cols.clone());
    for sweep in 0..24 {
        let outward = sweep % 2 == 0;
        for step in 0..depth {
            let l = if outward { step } else { depth - 1 - step };
            let near = if outward { right } else { left };
            let mut keyed: Vec<(f32, usize)> = cols[l]
                .iter()
                .map(|&s| {
                    let ns = &near[s];
                    let key = if ns.is_empty() {
                        at[s]
                    } else {
                        ns.iter().map(|&o| at[o]).sum::<f32>() / ns.len() as f32
                    };
                    (key, s)
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            cols[l] = keyed.into_iter().map(|(_, s)| s).collect();
            for (k, &s) in cols[l].iter().enumerate() {
                at[s] = k as f32;
            }
        }
        let c = crossings(&cols, left, &at);
        if c < best.0 {
            best = (c, cols.clone());
        }
    }
    best.1
}

fn crossings(cols: &[Vec<usize>], left: &[Vec<usize>], at: &[f32]) -> usize {
    let mut total = 0;
    for c in cols {
        let mut ends: Vec<(f32, f32)> = c
            .iter()
            .flat_map(|&s| left[s].iter().map(move |&o| (at[s], at[o])))
            .collect();
        ends.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        for (i, a) in ends.iter().enumerate() {
            total += ends[i + 1..].iter().filter(|b| b.1 < a.1).count();
        }
    }
    total
}

/// Pull every slot towards its neighbours, keeping column order and gaps.
fn place(
    slots: &mut [Slot],
    cols: &[Vec<usize>],
    left: &[Vec<usize>],
    right: &[Vec<usize>],
    sp: Spacing,
) {
    // Distance between the centres of column neighbours.
    let apart = |slots: &[Slot], a: usize, b: usize| {
        let gap = match (slots[a].node, slots[b].node) {
            (Some(_), Some(_)) => sp.row,
            (None, None) => sp.lane,
            _ => sp.lane.max(sp.row * 0.75),
        };
        slots[a].h / 2.0 + gap + slots[b].h / 2.0
    };
    for c in cols {
        let mut y = 0.0;
        for k in 0..c.len() {
            if k > 0 {
                y += apart(slots, c[k - 1], c[k]);
            }
            slots[c[k]].y = y;
        }
        let mid = y / 2.0;
        for &s in c {
            slots[s].y -= mid;
        }
    }
    for pass in 0..30 {
        for step in 0..cols.len() {
            let c = if pass % 2 == 0 {
                &cols[step]
            } else {
                &cols[cols.len() - 1 - step]
            };
            // Least squares with minimum gaps: take out the gaps, then merge
            // runs that would overlap into blocks at their average.
            let mut offset = 0.0;
            let mut offsets = vec![];
            let mut blocks: Vec<(f32, f32, usize)> = vec![]; // weight, mean, length
            for k in 0..c.len() {
                if k > 0 {
                    offset += apart(slots, c[k - 1], c[k]);
                }
                offsets.push(offset);
                let s = c[k];
                let (mut sum, mut count) = (0.0, 0.0);
                for &o in left[s].iter().chain(&right[s]) {
                    sum += slots[o].y;
                    count += 1.0;
                }
                let want = if count > 0.0 { sum / count } else { slots[s].y };
                // Passing edges pull harder, which keeps them straight.
                let weight = if slots[s].node.is_none() { 3.0 } else { 1.0 };
                blocks.push((weight, want - offset, 1));
                while let [.., a, b] = blocks[..]
                    && a.1 > b.1
                {
                    blocks.pop();
                    let w = a.0 + b.0;
                    *blocks.last_mut().unwrap() = (w, (a.0 * a.1 + b.0 * b.1) / w, a.2 + b.2);
                }
            }
            let mut k = 0;
            for (_, mean, len) in blocks {
                for _ in 0..len {
                    slots[c[k]].y = mean + offsets[k];
                    k += 1;
                }
            }
        }
    }
}

/// Everything reachable from `starts`, following edges up to the sources or
/// down to the consumers.
pub fn reach(n: usize, edges: &[Edge], starts: &[usize], upstream: bool) -> Vec<bool> {
    let mut next: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for e in edges {
        let (a, b) = if upstream {
            (e.to, e.from)
        } else {
            (e.from, e.to)
        };
        next.entry(a).or_default().push(b);
    }
    let mut seen = vec![false; n];
    let mut stack = starts.to_vec();
    while let Some(v) = stack.pop() {
        if !std::mem::replace(&mut seen[v], true) {
            stack.extend(next.get(&v).into_iter().flatten());
        }
    }
    seen
}
