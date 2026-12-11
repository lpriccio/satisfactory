//! Graph view: the same flow as the Flow list, drawn as a directed graph.
//! Every line is a node, every item moving between lines is an arrow. Change
//! a recipe right on its node, or click the node for the rest of its settings.

use crate::app::Action;
use crate::editor::Editor;
use crate::fmt;
use crate::pages::convert::convert_menu;
use crate::pages::factory::{FactoryUi, done_count, edit, line_controls, main_item};
use crate::pages::flow::{can_pick_recipe, import_toggle, recipe_combo, recipe_list};
use crate::widgets::{Opt, Palette, chip, heading_small, picker};
use eframe::egui::{
    self, Align2, Color32, DragValue, FontId, Key, Popup, Pos2, Rect, RichText, Role, Sense,
    Stroke, StrokeKind, Ui, Vec2, WidgetInfo, epaint::CubicBezierShape, pos2, text::LayoutJob,
    text::TextWrapping, vec2,
};
use planner_core::convert::by_hand_only;
use planner_core::edits::*;
use planner_core::graph::{Edge, Layout, Spacing, layout, reach};
use planner_core::linemath::whole_machines;
use planner_core::solve::{item_name, recipe_name};
use planner_core::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const LINE_SIZE: [f32; 2] = [196.0, 62.0];
const PILL_SIZE: [f32; 2] = [160.0, 42.0];
const SPACING: Spacing = Spacing {
    column: 92.0,
    row: 18.0,
    lane: 12.0,
};
const ZOOM: std::ops::RangeInclusive<f32> = 0.1..=2.0;
/// Smallest zoom the graph opens at, so names are readable.
const READABLE: f32 = 0.72;
const PANEL_WIDTH: f32 = 372.0;

/// What a node stands for. Everything but `Line` holds an item id.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Node {
    Line(String),
    Import(String),
    Target(String),
    Surplus(String),
    Short(String),
}

/// How to frame the graph on the next frame.
#[derive(Clone, Copy, PartialEq)]
enum Frame {
    /// Leave it where it is.
    Keep,
    /// Everything if it's readable, else the end that matters.
    Open,
    /// Everything, however small.
    All,
}

#[derive(Clone, PartialEq)]
struct Link {
    from: usize,
    to: usize,
    item: String,
    rate: f64,
}

struct Graph {
    nodes: Vec<Node>,
    links: Vec<Link>,
}

struct Placed {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    layout: Layout,
}

pub struct GraphUi {
    /// Fill the window with the graph.
    pub full: bool,
    pub selected: Option<Node>,
    /// What the selected line makes, to find it again when its id changes
    /// (a new recipe, locking).
    selected_item: String,
    /// Show one item's part of the graph.
    pub scope: Option<String>,
    /// With `scope`: where the item goes, rather than what goes into it.
    downstream: bool,
    show_imports: bool,
    pan: Vec2,
    zoom: f32,
    frame: Frame,
    placed: Option<Placed>,
    /// Where the selected node was laid out last frame.
    anchor: Option<[f32; 2]>,
    last_size: Vec2,
    last_full: bool,
}

impl Default for GraphUi {
    fn default() -> GraphUi {
        GraphUi {
            full: false,
            selected: None,
            selected_item: String::new(),
            scope: None,
            downstream: false,
            show_imports: true,
            pan: Vec2::ZERO,
            zoom: 1.0,
            frame: Frame::Open,
            placed: None,
            anchor: None,
            last_size: Vec2::ZERO,
            last_full: false,
        }
    }
}

impl GraphUi {
    pub fn select(&mut self, node: Node, ed: &Editor) {
        self.selected_item = match &node {
            Node::Line(id) => ed
                .plan
                .line(id)
                .map(|l| main_item(&ed.data, l))
                .unwrap_or_default(),
            Node::Import(i) | Node::Target(i) | Node::Surplus(i) | Node::Short(i) => i.clone(),
        };
        self.selected = Some(node);
    }

    fn set_scope(&mut self, scope: Option<String>) {
        self.scope = scope;
        self.frame = Frame::Open;
    }
}

fn makers<'a>(ed: &'a Editor, item: &str) -> Vec<&'a PlanLine> {
    let mut out: Vec<&PlanLine> = ed
        .plan
        .lines
        .iter()
        .filter(|l| l.rate(item) > 1e-9)
        .collect();
    // Lines meant for this item before ones that only give it off.
    out.sort_by_key(|l| main_item(&ed.data, l) != item);
    out
}

/// The whole plan as nodes and links.
fn build(ed: &Editor, show_imports: bool) -> Graph {
    let plan = &ed.plan;
    let mut g = Graph {
        nodes: vec![],
        links: vec![],
    };
    let mut index: HashMap<Node, usize> = HashMap::new();
    let mut node = |g: &mut Graph, n: Node| {
        *index.entry(n.clone()).or_insert_with(|| {
            g.nodes.push(n);
            g.nodes.len() - 1
        })
    };
    for l in &plan.lines {
        node(&mut g, Node::Line(l.id.clone()));
    }
    for e in plan.edges.iter().filter(|e| e.item != POWER) {
        if e.from == "import" && !show_imports {
            continue;
        }
        let from = match e.from.as_str() {
            "import" => Node::Import(e.item.clone()),
            id => Node::Line(id.into()),
        };
        let to = match e.to.as_str() {
            "target" => Node::Target(e.item.clone()),
            "surplus" => Node::Surplus(e.item.clone()),
            id => Node::Line(id.into()),
        };
        let (from, to) = (node(&mut g, from), node(&mut g, to));
        g.links.push(Link {
            from,
            to,
            item: e.item.clone(),
            rate: e.rate,
        });
    }
    // Shortfalls aren't edges in the plan: nothing supplies them.
    for p in plan.items.values() {
        if p.unbalanced > 1e-6 && p.item != POWER {
            let from = node(&mut g, Node::Short(p.item.clone()));
            for l in plan.lines.iter().filter(|l| l.rate(&p.item) < -1e-9) {
                if occurrence_imported(&ed.data, &ed.factory, &p.item, &l.id) {
                    continue;
                }
                let to = node(&mut g, Node::Line(l.id.clone()));
                g.links.push(Link {
                    from,
                    to,
                    item: p.item.clone(),
                    rate: -l.rate(&p.item),
                });
            }
        }
    }
    g
}

fn layout_edges(links: &[Link]) -> Vec<Edge> {
    links
        .iter()
        .map(|l| Edge {
            from: l.from,
            to: l.to,
            group: l.item.clone(),
        })
        .collect()
}

/// Keep what goes into `item`, or where it goes.
fn narrow(g: Graph, ed: &Editor, item: &str, downstream: bool) -> Graph {
    let sources: BTreeSet<usize> = (0..g.nodes.len())
        .filter(|&i| match &g.nodes[i] {
            Node::Line(id) => ed.plan.line(id).is_some_and(|l| l.rate(item) > 1e-9),
            Node::Import(it) | Node::Short(it) => it == item,
            _ => false,
        })
        .collect();
    let mut links = g.links;
    if downstream {
        // Not where the maker's other products go.
        links.retain(|l| l.item == item || !sources.contains(&l.from));
    }
    let keep = reach(
        g.nodes.len(),
        &layout_edges(&links),
        &sources.into_iter().collect::<Vec<_>>(),
        !downstream,
    );
    let mut new = vec![0; g.nodes.len()];
    let mut nodes = vec![];
    for (i, n) in g.nodes.into_iter().enumerate() {
        if keep[i] {
            new[i] = nodes.len();
            nodes.push(n);
        }
    }
    links.retain(|l| keep[l.from] && keep[l.to]);
    for l in &mut links {
        (l.from, l.to) = (new[l.from], new[l.to]);
    }
    Graph { nodes, links }
}

/// Find the selected node after an edit: the same one, else whatever now
/// supplies the item.
fn follow(st: &mut GraphUi, ed: &Editor, nodes: &[Node]) {
    let Some(sel) = &st.selected else { return };
    if nodes.contains(sel) {
        return;
    }
    let item = &st.selected_item;
    let supply = makers(ed, item)
        .into_iter()
        .map(|l| Node::Line(l.id.clone()))
        .chain([Node::Import(item.clone()), Node::Short(item.clone())]);
    st.selected = match sel {
        Node::Target(_) | Node::Surplus(_) => None,
        _ => supply.into_iter().find(|n| nodes.contains(n)),
    };
}

pub fn show(
    ui: &mut Ui,
    ed: &Editor,
    page: &mut FactoryUi,
    pal: &Palette,
    actions: &mut Vec<Action>,
) {
    let st = &mut page.graph;
    let full = st.full; // before the toolbar can change it
    toolbar(ui, ed, st);
    crate::pages::flow::unbalanced_panel(ui, ed, pal, actions);

    let mut g = build(ed, st.show_imports);
    if let Some(item) = &st.scope {
        g = narrow(g, ed, item, st.downstream);
        if g.nodes.is_empty() {
            // The plan no longer has it (or has nothing to show for it).
            st.set_scope(None);
            g = build(ed, st.show_imports);
        }
    }
    follow(st, ed, &g.nodes);

    let size = vec2(ui.available_width(), ui.available_height().max(120.0));
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect(
        area,
        4.0,
        ui.visuals().extreme_bg_color,
        ui.visuals().widgets.noninteractive.bg_stroke,
        StrokeKind::Inside,
    );
    if g.nodes.is_empty() {
        ui.painter().text(
            area.center(),
            Align2::CENTER_CENTER,
            if ed.factory.mode == Mode::Target {
                "Add a target above and the plan appears here."
            } else {
                "No lines yet. Add them in the Lines view."
            },
            FontId::proportional(14.0),
            ui.visuals().weak_text_color(),
        );
        return;
    }
    let mut canvas = area.shrink(1.0);
    let panel = st.selected.is_some().then(|| {
        let w = PANEL_WIDTH.min(canvas.width() * 0.6);
        let split = canvas.right() - w;
        let panel = Rect::from_min_max(pos2(split, canvas.top()), canvas.max);
        canvas.max.x = split;
        panel
    });

    place(st, &g, canvas, full);
    draw(ui, ed, st, &g, canvas, pal, actions);
    if let Some(rect) = panel {
        side_panel(ui, ed, st, &g, rect, pal, actions);
    }

    // Esc backs out one step at a time.
    if ui.input(|i| i.key_pressed(Key::Escape))
        && !Popup::is_any_open(ui.ctx())
        && ui.memory(|m| m.focused().is_none())
    {
        if st.selected.is_some() {
            st.selected = None;
        } else {
            st.full = false;
        }
    }
}

fn toolbar(ui: &mut Ui, ed: &Editor, st: &mut GraphUi) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Show");
        let targets: BTreeSet<&str> = ed.factory.targets.iter().map(|t| t.item.as_str()).collect();
        let mut options: Vec<Opt> = ed
            .plan
            .items
            .values()
            .filter(|p| p.item != POWER && (p.produced > 1e-6 || p.imported > 1e-6))
            .map(|p| {
                let hint = if targets.contains(p.item.as_str()) {
                    "target"
                } else if p.produced <= 1e-6 {
                    "import"
                } else {
                    ""
                };
                Opt::new(&p.item, item_name(&ed.data, &p.item), hint)
            })
            .collect();
        options.sort_by(|a, b| (a.hint != "target", &a.label).cmp(&(b.hint != "target", &b.label)));
        let current = st.scope.clone().unwrap_or_default();
        if let Some(item) = picker(
            ui,
            "graph-scope",
            &options,
            &current,
            "Whole factory",
            230.0,
        ) {
            st.set_scope(Some(item));
        }
        if st.scope.is_some() {
            for (down, label, tip) in [
                (
                    false,
                    "What goes into it",
                    "Every line and import behind this item",
                ),
                (true, "Where it goes", "Every line this item ends up in"),
            ] {
                if ui
                    .selectable_label(st.downstream == down, label)
                    .on_hover_text(tip)
                    .clicked()
                {
                    st.downstream = down;
                    st.frame = Frame::Open;
                }
            }
            if ui.button("Show whole factory").clicked() {
                st.set_scope(None);
            }
        }
        ui.separator();
        if ui
            .checkbox(&mut st.show_imports, "Imports")
            .on_hover_text("Draw imported items as nodes")
            .changed()
        {
            st.frame = Frame::Open;
        }
        ui.separator();
        if ui
            .button("Fit")
            .on_hover_text("Show everything. Drag to move around, scroll to zoom.")
            .clicked()
        {
            st.frame = Frame::All;
        }
        let label = if st.full {
            "Exit full window"
        } else {
            "Full window"
        };
        if ui.button(label).clicked() {
            st.full = !st.full;
        }
        ui.label(
            RichText::new(if st.scope.is_some() {
                "Rates and machine counts are still for the whole factory."
            } else {
                "Click a node to edit it, or its arrow to change the recipe. Right-click to mark it done. A folded corner means a note."
            })
            .small()
            .weak(),
        );
    });
}

fn node_size(n: &Node) -> [f32; 2] {
    match n {
        Node::Line(_) => LINE_SIZE,
        _ => PILL_SIZE,
    }
}

/// Lay out when the shape changed, and keep the view steady when it did: the
/// selected node stays where it is on screen while the rest moves around it.
fn place(st: &mut GraphUi, g: &Graph, canvas: Rect, full: bool) {
    let edges = layout_edges(&g.links);
    let same = st
        .placed
        .as_ref()
        .is_some_and(|p| p.nodes == g.nodes && p.edges == edges);
    if !same {
        let sizes: Vec<[f32; 2]> = g.nodes.iter().map(node_size).collect();
        let new = layout(&sizes, &edges, SPACING);
        if let Some(a) = st.anchor
            && let Some(sel) = &st.selected
            && let Some(b) = g.nodes.iter().position(|n| n == sel)
        {
            let b = new.pos[b];
            st.pan += vec2(a[0] - b[0], a[1] - b[1]) * st.zoom;
        }
        st.placed = Some(Placed {
            nodes: g.nodes.clone(),
            edges,
            layout: new,
        });
    }
    let size = {
        let s = st.placed.as_ref().map_or([1.0, 1.0], |p| p.layout.size);
        vec2(s[0], s[1])
    };
    let resized = st.last_full != full;
    st.last_full = full;
    if st.frame != Frame::Keep || resized {
        let all = std::mem::replace(&mut st.frame, Frame::Keep) == Frame::All;
        let room = canvas.size() - Vec2::splat(32.0);
        st.zoom = (room.x / size.x)
            .min(room.y / size.y)
            .clamp(*ZOOM.start(), 1.0);
        if !all {
            st.zoom = st.zoom.max(READABLE);
        }
        st.pan = (canvas.size() - size * st.zoom) / 2.0;
        let over = size * st.zoom - room;
        if over.x > 0.0 || over.y > 0.0 {
            // Too big to show: start at the targets, or at the item itself
            // when looking at where it goes.
            let left = st.scope.is_some() && st.downstream;
            let ends: Vec<f32> = st.placed.as_ref().map_or(vec![], |p| {
                let xs = p.layout.pos.iter().map(|c| c[0]);
                let edge = if left {
                    xs.fold(f32::INFINITY, f32::min)
                } else {
                    xs.fold(f32::NEG_INFINITY, f32::max)
                };
                let at_end = p.layout.pos.iter().filter(|c| (c[0] - edge).abs() < 40.0);
                at_end.map(|c| c[1]).collect()
            });
            if over.x > 0.0 {
                st.pan.x = if left { 16.0 } else { 16.0 - over.x };
            }
            if over.y > 0.0 {
                let y = ends.iter().sum::<f32>() / ends.len().max(1) as f32 * st.zoom;
                st.pan.y = (canvas.height() / 2.0 - y).clamp(16.0 - over.y, 16.0);
            }
        }
    } else if canvas.size() != st.last_size || !same {
        // The side panel opened, or things moved: keep the selection in view.
        if let Some(i) = st
            .selected
            .as_ref()
            .and_then(|s| g.nodes.iter().position(|n| n == s))
            && let Some(p) = &st.placed
        {
            let c = p.layout.pos[i];
            let at = st.pan + vec2(c[0], c[1]) * st.zoom;
            let half = vec2(LINE_SIZE[0], LINE_SIZE[1]) / 2.0 * st.zoom + Vec2::splat(16.0);
            let lo = half.min(canvas.size() / 2.0);
            st.pan += at.clamp(lo, (canvas.size() - half).max(lo)) - at;
        }
    }
    st.last_size = canvas.size();
    st.anchor = st.selected.as_ref().and_then(|sel| {
        let i = g.nodes.iter().position(|n| n == sel)?;
        Some(st.placed.as_ref()?.layout.pos[i])
    });
    // Never lose the graph off the edge.
    let margin = 60.0;
    st.pan = st.pan.clamp(
        Vec2::splat(margin) - size * st.zoom,
        canvas.size() - Vec2::splat(margin),
    );
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t)
}

/// One line of text, cut off with "…" at `width`.
fn line_text(ui: &Ui, at: Pos2, text: &str, size: f32, color: Color32, width: f32) {
    // Half-point steps, so zooming doesn't fill the font atlas.
    let font = FontId::proportional((size * 2.0).round() / 2.0);
    let mut job = LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width);
    let galley = ui.painter().layout_job(job);
    ui.painter()
        .galley(at - vec2(0.0, galley.size().y / 2.0), galley, color);
}

fn curve(a: Pos2, b: Pos2) -> [Pos2; 4] {
    let dx = (b.x - a.x) * 0.5;
    [a, pos2(a.x + dx, a.y), pos2(b.x - dx, b.y), b]
}

fn draw(
    ui: &mut Ui,
    ed: &Editor,
    st: &mut GraphUi,
    g: &Graph,
    canvas: Rect,
    pal: &Palette,
    actions: &mut Vec<Action>,
) {
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("graph").max_rect(canvas));
    let ui = &mut child;
    ui.set_clip_rect(canvas.intersect(ui.clip_rect()));
    let bg = ui.interact(canvas, ui.scope_id().with("bg"), Sense::click_and_drag());
    let nothing_open = !Popup::is_any_open(ui.ctx());
    if bg.dragged() {
        st.pan += bg.drag_delta();
    }
    if bg.clicked() {
        st.selected = None;
    }
    if nothing_open
        && ui.rect_contains_pointer(canvas)
        && let Some(mouse) = ui.input(|i| i.pointer.latest_pos())
    {
        // The wheel zooms here; it mustn't scroll the page as well.
        let (scroll, pinch) = ui.input_mut(|i| {
            let d = std::mem::take(&mut i.smooth_scroll_delta);
            (d.x + d.y, i.zoom_delta())
        });
        let speed = ui.ctx().options(|o| o.input_options.scroll_zoom_speed);
        let z = (st.zoom * pinch * (scroll * speed).exp()).clamp(*ZOOM.start(), *ZOOM.end());
        if z != st.zoom {
            let at = mouse - canvas.min;
            st.pan = at - (at - st.pan) * (z / st.zoom);
            st.zoom = z;
        }
    }

    let Some(placed) = st.placed.take() else {
        return;
    };
    let (zoom, origin) = (st.zoom, canvas.min + st.pan);
    let screen = |p: [f32; 2]| origin + vec2(p[0], p[1]) * zoom;
    let rects: Vec<Rect> = placed
        .layout
        .pos
        .iter()
        .zip(&g.nodes)
        .map(|(p, n)| Rect::from_center_size(screen(*p), Vec2::from(node_size(n)) * zoom))
        .collect();

    // Interact first, so edges can react to the hovered node.
    let mut hits = vec![];
    for (i, n) in g.nodes.iter().enumerate() {
        if !rects[i].intersects(canvas) {
            hits.push(None);
            continue;
        }
        let name = node_name(ed, n);
        let r = ui.interact(rects[i], ui.scope_id().with(n), Sense::click());
        r.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
        hits.push(Some(r));
    }
    let hovered = hits
        .iter()
        .position(|r| r.as_ref().is_some_and(|r| r.hovered() || r.has_focus()));
    let selected = st
        .selected
        .as_ref()
        .and_then(|s| g.nodes.iter().position(|n| n == s));
    let focus = hovered.or(selected);

    // --- edges ---
    let visuals = ui.visuals().clone();
    let back = visuals.extreme_bg_color;
    let ink = visuals.text_color();
    let plain = mix(back, ink, 0.42);
    let faint = mix(back, ink, 0.16);
    let paths: Vec<Vec<Pos2>> = placed
        .layout
        .routes
        .iter()
        .map(|r| r.iter().map(|p| screen(*p)).collect())
        .collect();
    let mouse = ui
        .input(|i| i.pointer.hover_pos())
        .filter(|_| bg.hovered() && hovered.is_none());
    let near: BTreeSet<usize> = mouse.map_or_else(BTreeSet::new, |m| {
        (0..paths.len())
            .filter(|&i| distance(&paths[i], m) < 5.0)
            .collect()
    });
    let lit = |i: usize| {
        let l = &g.links[i];
        if near.is_empty() {
            focus.is_some_and(|f| l.from == f || l.to == f)
        } else {
            near.contains(&i)
        }
    };
    let any_lit = focus.is_some() || !near.is_empty();
    let kind_color = |i: usize| match (&g.nodes[g.links[i].from], &g.nodes[g.links[i].to]) {
        (Node::Short(_), _) => Some(pal.bad),
        (Node::Import(_), _) => Some(pal.import),
        (_, Node::Target(_)) => Some(pal.accent),
        (_, Node::Surplus(_)) => Some(pal.warn),
        _ => None,
    };
    for pass in [false, true] {
        for (i, path) in paths.iter().enumerate().filter(|(i, _)| lit(*i) == pass) {
            let (color, width) = match (pass, any_lit) {
                (true, _) => (kind_color(i).unwrap_or(visuals.strong_text_color()), 2.5),
                (false, true) => (faint, 1.0),
                (false, false) => (kind_color(i).map_or(plain, |c| mix(back, c, 0.6)), 1.5),
            };
            draw_edge(ui, path, Stroke::new(width, color), zoom);
        }
    }

    // --- nodes ---
    let mut clicked = None;
    for (i, n) in g.nodes.iter().enumerate() {
        let Some(hit) = &hits[i] else { continue };
        let touches = focus.is_none_or(|f| {
            f == i
                || g.links
                    .iter()
                    .any(|l| (l.from == f && l.to == i) || (l.to == f && l.from == i))
        });
        draw_node(
            ui,
            ed,
            n,
            rects[i],
            zoom,
            NodeLook {
                selected: selected == Some(i),
                hovered: hovered == Some(i),
                dim: hovered.is_some() && !touches,
            },
            pal,
            actions,
        );
        // Quick way to fill in the graph while building.
        if hit.secondary_clicked()
            && let Node::Line(id) = n
            && let Some(l) = ed.plan.line(id)
        {
            let (l, on) = (l.clone(), l.built() != Built::Done);
            edit(actions, None, move |f, _| set_built(f, &l, on));
        }
        if hit.clicked() {
            clicked = Some(n.clone());
        }
        // Zoomed out too far to read, or there's a note: show it all.
        let note = note_of(ed, n);
        if zoom < 0.75 || note.is_some() {
            hit.clone().on_hover_ui(|ui| {
                ui.set_max_width(320.0);
                ui.label(RichText::new(node_name(ed, n)).strong());
                for t in node_details(ed, n) {
                    ui.label(t);
                }
                if let Some(note) = &note {
                    ui.separator();
                    ui.label(note);
                }
            });
        }
    }
    if let Some(n) = clicked {
        if st.selected.as_ref() == Some(&n) {
            st.selected = None;
        } else {
            st.select(n, ed);
        }
    }

    // --- what flows along the lit edges, at the far end of each ---
    if let Some(f) = focus.filter(|_| near.is_empty() && zoom >= 0.45) {
        let mut ends: BTreeMap<(usize, bool), Vec<usize>> = BTreeMap::new();
        for (i, l) in g.links.iter().enumerate() {
            if l.to == f {
                ends.entry((l.from, true)).or_default().push(i);
            } else if l.from == f {
                ends.entry((l.to, false)).or_default().push(i);
            }
        }
        for ((node, incoming), links) in ends {
            let end = |i: usize| {
                let p = &paths[i];
                if incoming { p.first() } else { p.last() }
            };
            let Some(at) = end(links[0]).copied() else {
                continue;
            };
            // Loop edges leave from the left and arrive on the right.
            let rightward = at.x > rects[node].center().x;
            let text: Vec<String> = links
                .iter()
                .map(|&i| {
                    let l = &g.links[i];
                    // Name the item only when its maker doesn't already.
                    let obvious = match &g.nodes[l.from] {
                        Node::Line(id) => ed
                            .plan
                            .line(id)
                            .is_some_and(|m| main_item(&ed.data, m) == l.item),
                        _ => true,
                    };
                    if obvious {
                        fmt::rate(l.rate)
                    } else {
                        format!("{} {}", fmt::num(l.rate), item_name(&ed.data, &l.item))
                    }
                })
                .collect();
            edge_label(ui, at, rightward, &text.join("\n"));
        }
    }
    if !near.is_empty() {
        bg.on_hover_ui_at_pointer(|ui| {
            for &i in near.iter().take(8) {
                let l = &g.links[i];
                ui.label(
                    RichText::new(format!(
                        "{} {}",
                        fmt::rate(l.rate),
                        item_name(&ed.data, &l.item)
                    ))
                    .strong(),
                );
                ui.label(
                    RichText::new(format!(
                        "{} → {}",
                        node_name(ed, &g.nodes[l.from]),
                        node_name(ed, &g.nodes[l.to])
                    ))
                    .small()
                    .weak(),
                );
            }
            if near.len() > 8 {
                ui.label(RichText::new(format!("…{} more", near.len() - 8)).weak());
            }
        });
    }
    st.placed = Some(placed);
}

fn distance(path: &[Pos2], m: Pos2) -> f32 {
    let mut best = f32::INFINITY;
    for (k, w) in path.windows(2).enumerate() {
        if !Rect::from_two_pos(w[0], w[1]).expand(6.0).contains(m) {
            continue;
        }
        let steps = if k % 2 == 0 { 16 } else { 1 };
        let c = CubicBezierShape::from_points_stroke(
            curve(w[0], w[1]),
            false,
            Color32::TRANSPARENT,
            Stroke::NONE,
        );
        let mut a = w[0];
        for s in 1..=steps {
            let b = if steps == 1 {
                w[1]
            } else {
                c.sample(s as f32 / steps as f32)
            };
            let ab = b - a;
            let t = ((m - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
            best = best.min((a + ab * t).distance(m));
            a = b;
        }
    }
    best
}

fn draw_edge(ui: &Ui, path: &[Pos2], stroke: Stroke, zoom: f32) {
    for (k, w) in path.windows(2).enumerate() {
        if k % 2 == 1 {
            ui.painter().line_segment([w[0], w[1]], stroke);
        } else {
            ui.painter().add(CubicBezierShape::from_points_stroke(
                curve(w[0], w[1]),
                false,
                Color32::TRANSPARENT,
                stroke,
            ));
        }
    }
    if let [.., a, b] = path {
        // Arrows arrive level, so the head only needs the direction.
        let d = if b.x >= a.x { 1.0 } else { -1.0 };
        let s = (8.0 * zoom).clamp(4.0, 10.0) + stroke.width;
        ui.painter().add(egui::Shape::convex_polygon(
            vec![*b, *b - vec2(d * s, s * 0.5), *b - vec2(d * s, -s * 0.5)],
            stroke.color,
            Stroke::NONE,
        ));
    }
}

fn edge_label(ui: &Ui, at: Pos2, rightward: bool, text: &str) {
    let v = ui.visuals();
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::proportional(11.0),
        v.strong_text_color(),
    );
    let size = galley.size() + vec2(8.0, 4.0);
    let x = if rightward {
        at.x + 6.0
    } else {
        at.x - 14.0 - size.x
    };
    let rect = Rect::from_min_size(pos2(x, at.y - size.y / 2.0), size);
    ui.painter().rect(
        rect,
        3.0,
        v.extreme_bg_color,
        v.widgets.noninteractive.bg_stroke,
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.min + vec2(4.0, 2.0), galley, v.strong_text_color());
}

/// Where a node's note is kept, for nodes that aren't lines.
fn note_key(n: &Node) -> Option<String> {
    match n {
        Node::Line(_) => None,
        Node::Import(i) => Some(format!("import:{i}")),
        Node::Target(i) => Some(format!("target:{i}")),
        Node::Surplus(i) => Some(format!("surplus:{i}")),
        Node::Short(i) => Some(format!("short:{i}")),
    }
}

pub fn note_of(ed: &Editor, n: &Node) -> Option<String> {
    match n {
        Node::Line(id) => ed.plan.line(id).and_then(|l| l.settings.note.clone()),
        _ => note_key(n).and_then(|k| ed.factory.notes_by_node.get(&k).cloned()),
    }
}

/// The note box at the top of the side panel.
fn note_box(ui: &mut Ui, ed: &Editor, n: &Node, actions: &mut Vec<Action>) {
    let mut text = note_of(ed, n).unwrap_or_default();
    let r = ui
        .add(
            egui::TextEdit::multiline(&mut text)
                .hint_text("Add a note…")
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        )
        .accessible_name("Note");
    if r.changed() {
        let merge = Some(format!("note-{n:?}"));
        match n {
            Node::Line(id) => {
                let Some(l) = ed.plan.line(id) else { return };
                let (id, recipe) = (id.clone(), l.recipe.clone());
                edit(actions, merge, move |f, _| {
                    set_line_note(f, &id, &recipe, &text)
                });
            }
            _ => {
                let Some(key) = note_key(n) else { return };
                edit(actions, merge, move |f, _| set_node_note(f, &key, &text));
            }
        }
    }
}

fn node_name(ed: &Editor, n: &Node) -> String {
    let item = |i: &str| item_name(&ed.data, i);
    match n {
        Node::Line(id) => ed
            .plan
            .line(id)
            .map_or_else(|| id.clone(), |l| recipe_name(&ed.data, &l.recipe)),
        Node::Import(i) => format!("Import {}", item(i)),
        Node::Target(i) => format!("Target {}", item(i)),
        Node::Surplus(i) => format!("Surplus {}", item(i)),
        Node::Short(i) => format!("Short of {}", item(i)),
    }
}

/// The quieter lines under a node's name.
fn node_details(ed: &Editor, n: &Node) -> Vec<String> {
    let item = |i: &str| ed.plan.item(i);
    match n {
        Node::Line(id) => {
            let Some(l) = ed.plan.line(id) else {
                return vec![];
            };
            let building = ed
                .data
                .buildings
                .get(&l.building)
                .map_or(l.building.as_str(), |b| b.name.as_str());
            let mut first = format!("{} × {building}", fmt::num(l.machines));
            if ed.data.features.clock {
                first += &format!(" · {}", fmt::pct(l.settings.clock));
            }
            if ed.data.recipes.get(&l.recipe).is_some_and(|r| r.alternate) {
                first += " · alt";
            }
            if l.by_rate {
                first += " · manual";
            }
            if let Built::Short(b) = l.built() {
                let whole = whole_machines(l.machines);
                first = format!("{} of {whole} built · {building}", fmt::num(b));
            }
            let main = main_item(&ed.data, l);
            let mut second = if main == POWER {
                fmt::mw(-l.power_mw)
            } else {
                format!(
                    "{} {}",
                    fmt::rate(l.rate(&main)),
                    item_name(&ed.data, &main)
                )
            };
            if let Some(s) = l.settings.sloops.filter(|s| *s > 0) {
                second = format!("{s} sloop{} · {second}", if s == 1 { "" } else { "s" });
            }
            vec![first, second]
        }
        Node::Import(i) => vec![format!("import · {}", fmt::rate(item(i).imported))],
        Node::Target(i) => vec![format!("target · {}", fmt::rate(item(i).target))],
        Node::Surplus(i) => vec![format!("surplus · {}", fmt::rate(item(i).surplus))],
        Node::Short(i) => vec![format!("short · {}", fmt::rate(item(i).unbalanced))],
    }
}

struct NodeLook {
    selected: bool,
    hovered: bool,
    dim: bool,
}

#[allow(clippy::too_many_arguments)]
fn draw_node(
    ui: &mut Ui,
    ed: &Editor,
    n: &Node,
    rect: Rect,
    zoom: f32,
    look: NodeLook,
    pal: &Palette,
    actions: &mut Vec<Action>,
) {
    let v = ui.visuals().clone();
    let back = v.extreme_bg_color;
    let fade = |c: Color32| if look.dim { mix(back, c, 0.35) } else { c };
    let tint = match n {
        Node::Line(_) => None,
        Node::Import(_) => Some(pal.import),
        Node::Target(_) => Some(pal.accent),
        Node::Surplus(_) => Some(pal.warn),
        Node::Short(_) => Some(pal.bad),
    };
    let built = match n {
        Node::Line(id) => ed.plan.line(id).map_or(Built::No, |l| l.built()),
        _ => Built::No,
    };
    let fill = if look.hovered {
        v.widgets.hovered.bg_fill
    } else {
        v.widgets.inactive.bg_fill
    };
    let fill = match built {
        Built::Done => mix(fill, pal.done, 0.4),
        _ => fill,
    };
    let outline = if look.selected {
        Stroke::new(2.5, pal.accent)
    } else if built != Built::No {
        // Thick enough to read from far out; filled in when it's all there.
        let c = if built == Built::Done {
            pal.done
        } else {
            pal.warn
        };
        Stroke::new(2.5, fade(c))
    } else {
        Stroke::new(1.0, fade(tint.unwrap_or(mix(back, v.text_color(), 0.35))))
    };
    let radius = if tint.is_some() {
        rect.height() / 2.0
    } else {
        5.0 * zoom
    };
    ui.painter()
        .rect(rect, radius, fade(fill), outline, StrokeKind::Inside);
    if note_of(ed, n).is_some() {
        // A folded corner, inside the border: there's a note.
        let s = (14.0 * zoom).max(5.0);
        let inset = outline.width + if tint.is_some() { radius * 0.3 } else { 1.0 };
        let at = rect.right_bottom() - vec2(inset, inset);
        ui.painter().add(egui::Shape::convex_polygon(
            vec![at, at - vec2(0.0, s), at - vec2(s, 0.0)],
            fade(v.strong_text_color()),
            Stroke::NONE,
        ));
    }
    if zoom < 0.22 {
        return;
    }
    // Far out there's only room for a name, so let it fill the node.
    let far = zoom < 0.5;
    let pad = if tint.is_some() { 18.0 } else { 10.0 } * if far { zoom * 0.4 } else { zoom };
    let line = match n {
        Node::Line(id) => ed.plan.line(id),
        _ => None,
    };
    let pick = line.filter(|l| !far && can_pick_recipe(ed, l));
    let mut width = rect.width() - 2.0 * pad;
    if let Some(l) = pick {
        // Its own button, so changing a recipe is one click from the graph.
        let w = 26.0 * zoom;
        width -= w - 2.0 * zoom;
        let b = Rect::from_min_max(pos2(rect.right() - w, rect.top()), rect.max).shrink(2.0 * zoom);
        let name = format!("Change recipe: {}", node_name(ed, n));
        let r = ui
            .interact(b, ui.scope_id().with(("recipe", n)), Sense::click())
            .on_hover_text("Change recipe");
        r.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
        if r.hovered() {
            ui.painter()
                .rect_filled(b, 3.0 * zoom, v.widgets.active.bg_fill);
        }
        let (c, s) = (b.center(), 4.5 * zoom);
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                c + vec2(-s, -s * 0.6),
                c + vec2(s, -s * 0.6),
                c + vec2(0.0, s * 0.7),
            ],
            fade(v.text_color()),
            Stroke::NONE,
        ));
        Popup::menu(&r).show(|ui| recipe_list(ui, ed, l, actions));
    }

    let name = match n {
        // The second row says it's an alternate; the name needs the room.
        Node::Line(_) => {
            let name = node_name(ed, n);
            name.strip_prefix("Alternate: ")
                .unwrap_or(&name)
                .to_string()
        }
        Node::Import(i) | Node::Target(i) | Node::Surplus(i) | Node::Short(i) => {
            item_name(&ed.data, i)
        }
    };
    let x = rect.left() + pad;
    let y = |f: f32| rect.top() + rect.height() * f;
    let details = if far { vec![] } else { node_details(ed, n) };
    let (strong, weak) = (
        fade(v.strong_text_color()),
        fade(mix(v.text_color(), v.strong_text_color(), 0.35)),
    );
    let title = if far {
        (19.0 * zoom).max(7.5)
    } else {
        13.5 * zoom
    };
    let step = 1.0 / (details.len() as f32 + 1.0);
    // Pull the rows in a little from the edges.
    let row = |k: f32| 0.5 + (step * (k + 0.5) - 0.5) * 0.88;
    line_text(ui, pos2(x, y(row(0.0))), &name, title, strong, width);
    for (k, t) in details.iter().enumerate() {
        line_text(
            ui,
            pos2(x, y(row(k as f32 + 1.0))),
            t,
            11.5 * zoom,
            weak,
            width,
        );
    }
    if let Some(l) = line
        && l.locked
        && !l.by_rate
        && !far
    {
        // A small padlock in the corner.
        let c = rect.right_top() + vec2(-13.0, 12.0) * zoom;
        let color = fade(pal.accent);
        let body = Rect::from_center_size(c + vec2(0.0, 2.0) * zoom, vec2(8.0, 6.0) * zoom);
        ui.painter().rect_filled(body, 1.0, color);
        ui.painter().rect_stroke(
            Rect::from_center_size(c - vec2(0.0, 2.0) * zoom, vec2(5.0, 6.0) * zoom),
            2.5 * zoom,
            Stroke::new(1.2 * zoom, color),
            StrokeKind::Middle,
        );
    }
}

/// The selected node's settings: what its card in the Flow list has.
fn side_panel(
    ui: &mut Ui,
    ed: &Editor,
    st: &mut GraphUi,
    g: &Graph,
    rect: Rect,
    pal: &Palette,
    actions: &mut Vec<Action>,
) {
    let Some(sel) = st.selected.clone() else {
        return;
    };
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.painter().rect_filled(rect, 0.0, ui.visuals().panel_fill);
    ui.painter().vline(rect.left(), rect.y_range(), stroke);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("graph-panel")
            .max_rect(rect.shrink(10.0))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    let mut go: Option<Node> = None;
    egui::ScrollArea::vertical()
        .id_salt("graph-panel")
        .auto_shrink(false)
        .show(&mut child, |ui| {
            ui.horizontal(|ui| {
                heading_small(
                    ui,
                    match &sel {
                        Node::Line(_) => "Line",
                        Node::Import(_) => "Import",
                        Node::Target(_) => "Target",
                        Node::Surplus(_) => "Surplus",
                        Node::Short(_) => "Short",
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text("Close (Esc)").clicked() {
                        st.selected = None;
                    }
                    if st.scope.as_ref() != Some(&st.selected_item)
                        && ui
                            .small_button("Show only this")
                            .on_hover_text("Narrow the graph to this item")
                            .clicked()
                    {
                        let item = st.selected_item.clone();
                        // An import has nothing going into it.
                        st.downstream = matches!(sel, Node::Import(_));
                        st.set_scope(Some(item));
                    }
                });
            });
            ui.label(RichText::new(node_name(ed, &sel)).strong());
            note_box(ui, ed, &sel, actions);
            ui.add_space(4.0);
            match &sel {
                Node::Line(id) => {
                    if let Some(line) = ed.plan.line(id) {
                        line_panel(ui, ed, line, pal, actions, &mut go);
                    }
                }
                Node::Import(item) | Node::Short(item) => {
                    supply_panel(ui, ed, item, pal, actions, &mut go)
                }
                Node::Target(item) => target_panel(ui, ed, item, actions, &mut go),
                Node::Surplus(item) => {
                    ui.label(format!(
                        "{} left over",
                        fmt::rate(ed.plan.item(item).surplus)
                    ));
                    made_by(ui, ed, item, &mut go);
                }
            }
        });
    if let Some(n) = go.filter(|n| g.nodes.contains(n)) {
        st.select(n, ed);
        // Bring it on screen if it isn't.
        st.last_size = Vec2::ZERO;
    }
}

fn line_panel(
    ui: &mut Ui,
    ed: &Editor,
    line: &PlanLine,
    pal: &Palette,
    actions: &mut Vec<Action>,
    go: &mut Option<Node>,
) {
    recipe_combo(ui, ed, line, actions, ui.available_width() - 16.0);
    ui.horizontal_wrapped(|ui| line_controls(ui, ed, line, actions, false));
    ui.add_space(8.0);
    for (title, sign) in [("In", -1.0), ("Out", 1.0)] {
        heading_small(ui, title);
        for (item, rate) in line
            .rates
            .iter()
            .filter(|(i, r)| i.as_str() != POWER && **r * sign > 1e-9)
        {
            ui.horizontal_wrapped(|ui| {
                ui.label(item_name(&ed.data, item));
                ui.label(RichText::new(fmt::rate(rate.abs())).monospace());
                if sign < 0.0 {
                    import_toggle(ui, ed, item, &line.id, pal, actions);
                }
            });
            ui.horizontal_wrapped(|ui| {
                for e in ed.plan.edges.iter().filter(|e| &e.item == item) {
                    let (end, other) = if sign < 0.0 {
                        (&e.to, &e.from)
                    } else {
                        (&e.from, &e.to)
                    };
                    if end != &line.id {
                        continue;
                    }
                    // The toggle above already says it's imported.
                    if other == "import"
                        && occurrence_imported(&ed.data, &ed.factory, item, &line.id)
                    {
                        continue;
                    }
                    // The toggle above already says it's imported.
                    if other == "import"
                        && occurrence_imported(&ed.data, &ed.factory, item, &line.id)
                    {
                        continue;
                    }
                    let (node, color) = match other.as_str() {
                        "import" => (Node::Import(item.clone()), Some(pal.import)),
                        "target" => (Node::Target(item.clone()), Some(pal.accent)),
                        "surplus" => (Node::Surplus(item.clone()), Some(pal.warn)),
                        id => (Node::Line(id.into()), None),
                    };
                    let label = match &node {
                        Node::Line(_) => node_name(ed, &node),
                        _ => other.clone(),
                    };
                    let tip = format!("{}. Click to go there.", fmt::rate(e.rate));
                    if chip(ui, &label, color, &tip).clicked() {
                        *go = Some(node);
                    }
                }
            });
            ui.add_space(4.0);
        }
    }
}

fn made_by(ui: &mut Ui, ed: &Editor, item: &str, go: &mut Option<Node>) {
    ui.add_space(6.0);
    heading_small(ui, "Made by");
    for l in makers(ed, item) {
        ui.horizontal(|ui| {
            let node = Node::Line(l.id.clone());
            if chip(ui, &node_name(ed, &node), None, "Click to go there").clicked() {
                *go = Some(node);
            }
            ui.label(RichText::new(fmt::rate(l.rate(item))).monospace().weak());
        });
    }
}

/// An imported (or missing) item: who uses it, and whether each imports it.
fn supply_panel(
    ui: &mut Ui,
    ed: &Editor,
    item: &str,
    pal: &Palette,
    actions: &mut Vec<Action>,
    go: &mut Option<Node>,
) {
    let p = ed.plan.item(item);
    if p.imported > 1e-6 {
        ui.label(format!("{} imported", fmt::rate(p.imported)));
    }
    if p.unbalanced > 1e-6 {
        ui.colored_label(pal.bad, format!("{} short", fmt::rate(p.unbalanced)));
    }
    let on = item_imported(&ed.data, &ed.factory, item);
    let why = import_locked_reason(&ed.data, &ed.factory, item);
    // The solver never makes a resource; Convert, below, is the way.
    if !(on && by_hand_only(&ed.data, item)) {
        let r = ui.add_enabled(
            why.is_none(),
            egui::Button::new(if on {
                "Make it here instead"
            } else {
                "Import it everywhere"
            }),
        );
        let r = match why {
            Some(why) => r.on_disabled_hover_text(why),
            None => r,
        };
        if r.clicked() {
            let (d, item) = (ed.data.clone(), item.to_string());
            edit(actions, None, move |f, _| toggle_item_import(&d, f, &item));
        }
    }
    convert_menu(ui, ed, item, actions);
    for l in makers(ed, item).into_iter().filter(|l| l.by_rate) {
        ui.add_space(6.0);
        ui.label(node_name(ed, &Node::Line(l.id.clone())));
        ui.horizontal_wrapped(|ui| line_controls(ui, ed, l, actions, false));
    }
    if p.produced > 1e-6 {
        made_by(ui, ed, item, go);
    }
    ui.add_space(6.0);
    heading_small(ui, "Used by");
    for l in ed.plan.lines.iter().filter(|l| l.rate(item) < -1e-9) {
        ui.horizontal_wrapped(|ui| {
            let node = Node::Line(l.id.clone());
            if chip(ui, &node_name(ed, &node), None, "Click to go there").clicked() {
                *go = Some(node);
            }
            ui.label(RichText::new(fmt::rate(-l.rate(item))).monospace().weak());
            import_toggle(ui, ed, item, &l.id, pal, actions);
        });
    }
}

fn target_panel(
    ui: &mut Ui,
    ed: &Editor,
    item: &str,
    actions: &mut Vec<Action>,
    go: &mut Option<Node>,
) {
    for (i, t) in ed.factory.targets.iter().enumerate() {
        if t.item != item {
            continue;
        }
        ui.horizontal(|ui| {
            let mut rate = t.rate;
            if ui
                .add(
                    DragValue::new(&mut rate)
                        .range(0.0..=1e9)
                        .speed(0.5)
                        .max_decimals(4),
                )
                .accessible_name("Target rate")
                .changed()
            {
                edit(actions, Some(format!("target-{i}")), move |f, _| {
                    let mut g = f.clone();
                    g.targets[i].rate = rate;
                    g
                });
            }
            ui.label("/min");
        });
    }
    made_by(ui, ed, item, go);
}

/// Machines as whole buildings, for the graph's summary line.
pub fn summary(ed: &Editor) -> String {
    let whole: f64 = ed
        .plan
        .lines
        .iter()
        .map(|l| whole_machines(l.machines))
        .sum();
    let mut s = format!("{} machines", fmt::num(whole));
    if ed.data.features.power {
        s += &format!(" · {}", fmt::mw(ed.plan.power_mw));
    }
    if let Some(t) = done_count(&ed.plan) {
        s += &format!(" · {t}");
    }
    if let Some(f) = ed.plan.foundations {
        s += &format!(" · {} foundations", fmt::num(f));
    }
    s
}
