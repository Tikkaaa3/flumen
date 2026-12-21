use super::*;

/// What a person would object to in a laid-out diagram.
#[derive(Debug, Default, PartialEq)]
struct Faults {
    /// Pairs of boxes that overlap.
    overlaps: Vec<(String, String)>,
    /// Lines that run through a box that isn't at either end.
    through: Vec<(usize, String)>,
    /// Pairs of lines with no box in common that cross.
    crossings: Vec<(usize, usize)>,
}

fn rects_of(req: &LayoutRequest, out: &LayoutResult) -> Vec<Rect> {
    req.nodes
        .iter()
        .zip(&out.positions)
        .map(|(n, (_, x, y))| Rect::new(*x, *y, clean_size(n.width), clean_size(n.height)))
        .collect()
}

fn index_of(req: &LayoutRequest, key: &str) -> usize {
    req.nodes.iter().position(|n| n.key == key).unwrap()
}

/// The result's lines as wires for a `Scene`, which draws them as the
/// editor does.
fn wires_of(req: &LayoutRequest, out: &LayoutResult) -> Vec<routes::Wire> {
    out.sides
        .iter()
        .map(|&(e, out_side, back_side)| {
            let edge = &req.edges[e];
            routes::Wire {
                a: index_of(req, &edge.from),
                b: index_of(req, &edge.to),
                out: out_side,
                back: back_side,
                label: edge.label.map(|(w, h)| [w, h]),
                preferred: (out_side, back_side),
                kept: (false, false),
                back_line: false,
            }
        })
        .collect()
}

/// Every line as the editor draws it: its ends spread along the sides they
/// share, a curve between them, and its label's place.
#[allow(clippy::type_complexity)]
fn lines(
    req: &LayoutRequest,
    out: &LayoutResult,
) -> Vec<(usize, usize, usize, Vec<[f32; 2]>, Option<Rect>)> {
    let rects = rects_of(req, out);
    let scene = routes::Scene::new(&rects, wires_of(req, out));
    out.sides
        .iter()
        .enumerate()
        .map(|(w, &(e, ..))| {
            let wire = scene.wires[w];
            (
                e,
                wire.a,
                wire.b,
                scene.points(w).to_vec(),
                scene.label_rect(w),
            )
        })
        .collect()
}

/// What the layout's own check finds wrong with a result.
fn checked(req: &LayoutRequest, out: &LayoutResult) -> routes::Faults {
    let rects = rects_of(req, out);
    routes::Scene::new(&rects, wires_of(req, out)).faults()
}

fn cross(p: [f32; 2], q: [f32; 2], r: [f32; 2], s: [f32; 2]) -> bool {
    let orient = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let (d1, d2) = (orient(r, s, p), orient(r, s, q));
    let (d3, d4) = (orient(p, q, r), orient(p, q, s));
    d1 * d2 < 0. && d3 * d4 < 0.
}

fn faults(req: &LayoutRequest, out: &LayoutResult) -> Faults {
    let rects = rects_of(req, out);
    let mut f = Faults::default();
    for i in 0..rects.len() {
        for j in i + 1..rects.len() {
            if rects[i].near(&rects[j], 0.) {
                f.overlaps
                    .push((req.nodes[i].key.clone(), req.nodes[j].key.clone()));
            }
        }
    }
    let drawn = lines(req, out);
    for (e, a, b, points, _) in &drawn {
        if a == b {
            continue;
        }
        for (i, r) in rects.iter().enumerate() {
            if i != *a && i != *b && points.windows(2).any(|p| segment_hits(p[0], p[1], r)) {
                f.through.push((*e, req.nodes[i].key.clone()));
            }
        }
    }
    for (x, (e1, a1, b1, p1, _)) in drawn.iter().enumerate() {
        for (e2, a2, b2, p2, _) in drawn.iter().skip(x + 1) {
            if a1 == b1 || a2 == b2 {
                continue;
            }
            let meets = p1
                .windows(2)
                .any(|s| p2.windows(2).any(|t| cross(s[0], s[1], t[0], t[1])));
            if meets {
                f.crossings.push((*e1, *e2));
            }
        }
    }
    f
}

/// Writes the laid-out diagram to `<temp>/flumen-layout/<name>.svg` when
/// `FLUMEN_LAYOUT_SVG` is set, to look at by eye.
fn svg(name: &str, req: &LayoutRequest, out: &LayoutResult) {
    if std::env::var_os("FLUMEN_LAYOUT_SVG").is_none() {
        return;
    }
    let rects = rects_of(req, out);
    // Room for the lines that loop out past the boxes, too.
    let reach = lines(req, out).into_iter().flat_map(|line| {
        line.3
            .into_iter()
            .map(|p| Rect::new(p[0], p[1], 0., 0.))
            .collect::<Vec<_>>()
    });
    let all = bounds(rects.iter().copied().chain(reach))
        .unwrap_or_default()
        .grow(60.);
    let mut s = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='{} {} {} {}' width='{}' height='{}'>\n<rect x='{}' y='{}' width='{}' height='{}' fill='white'/>\n",
        all.x, all.y, all.w, all.h, all.w, all.h, all.x, all.y, all.w, all.h
    );
    let f = faults(req, out);
    let mut labels = String::new();
    for (e, _, _, points, label) in lines(req, out) {
        let bad =
            f.through.iter().any(|t| t.0 == e) || f.crossings.iter().any(|c| c.0 == e || c.1 == e);
        let path: Vec<String> = points
            .iter()
            .map(|p| format!("{},{}", p[0], p[1]))
            .collect();
        s += &format!(
            "<polyline points='{}' fill='none' stroke='{}' stroke-width='2'/>\n",
            path.join(" "),
            if bad { "#d33" } else { "#456" }
        );
        if let Some(end) = points.last() {
            s += &format!(
                "<circle cx='{}' cy='{}' r='5' fill='#456'/>\n",
                end[0], end[1]
            );
        }
        if let Some(r) = label {
            labels += &format!(
                "<rect x='{}' y='{}' width='{}' height='{}' fill='#fff7c2' stroke='#a80' stroke-width='1'/>\n<text x='{}' y='{}' font-family='sans-serif' font-size='13' text-anchor='middle'>{}</text>\n",
                r.x,
                r.y,
                r.w,
                r.h,
                r.x + r.w / 2.,
                r.y + r.h / 2. + 4.,
                e
            );
        }
    }
    for (node, r) in req.nodes.iter().zip(&rects) {
        let fill = if node.pinned.is_some() {
            "#fde8c8"
        } else {
            "#e6eef8"
        };
        s += &format!(
            "<rect x='{}' y='{}' width='{}' height='{}' rx='8' fill='{}' fill-opacity='0.85' stroke='#345' stroke-width='1.5'/>\n<text x='{}' y='{}' font-family='sans-serif' font-size='18' text-anchor='middle'>{}</text>\n",
            r.x,
            r.y,
            r.w,
            r.h,
            fill,
            r.x + r.w / 2.,
            r.y + r.h / 2. + 6.,
            node.key
        );
    }
    s += &labels;
    s += "</svg>\n";
    let dir = std::env::temp_dir().join("flumen-layout");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.svg")), s).unwrap();
}

fn graph(
    nodes: &[(&str, f32, f32)],
    edges: &[(&str, &str)],
    direction: Direction,
) -> LayoutRequest {
    LayoutRequest::new(
        nodes
            .iter()
            .map(|&(k, w, h)| LayoutNode::new(k, w, h))
            .collect(),
        edges.iter().map(|&(a, b)| LayoutEdge::new(a, b)).collect(),
        direction,
    )
}

fn boxes(keys: &[&'static str]) -> Vec<(&'static str, f32, f32)> {
    keys.iter().map(|&k| (k, 280., 80.)).collect()
}

/// Lays out, writes the picture, and checks there is no overlap and no line
/// through a box; gives the crossings.
fn check(name: &str, req: &LayoutRequest) -> (LayoutResult, Faults) {
    let out = lay_out(req);
    svg(name, req, &out);
    let f = faults(req, &out);
    assert!(f.overlaps.is_empty(), "{name}: overlaps {:?}", f.overlaps);
    assert!(
        f.through.is_empty(),
        "{name}: lines through boxes {:?}",
        f.through
    );
    assert_eq!(out.positions.len(), req.nodes.len());
    (out, f)
}

fn pos(out: &LayoutResult, key: &str) -> (f32, f32) {
    let (_, x, y) = out.positions.iter().find(|p| p.0 == key).unwrap();
    (*x, *y)
}

const ARCH: [&str; 12] = [
    "web", "mobile", "gateway", "auth", "users", "orders", "payments", "queue", "worker", "db",
    "cache", "email",
];

const ARCH_EDGES: [(&str, &str); 15] = [
    ("web", "gateway"),
    ("mobile", "gateway"),
    ("gateway", "auth"),
    ("gateway", "users"),
    ("gateway", "orders"),
    ("gateway", "payments"),
    ("auth", "cache"),
    ("users", "db"),
    ("orders", "db"),
    ("orders", "queue"),
    ("queue", "worker"),
    // The cycle: the worker writes back to orders.
    ("worker", "orders"),
    ("worker", "email"),
    ("payments", "queue"),
    ("auth", "users"),
];

fn arch(direction: Direction) -> LayoutRequest {
    graph(&boxes(&ARCH), &ARCH_EDGES, direction)
}

#[test]
fn a_twelve_box_architecture_with_a_cycle_has_no_overlap_and_no_crossings() {
    let (out, f) = check("arch-down", &arch(Direction::Down));
    assert_eq!(f.crossings, vec![]);
    // Clients over the gateway over the services.
    assert!(pos(&out, "web").1 < pos(&out, "gateway").1);
    assert!(pos(&out, "gateway").1 < pos(&out, "orders").1);
    assert_eq!(out.sides.len(), ARCH_EDGES.len());
}

#[test]
fn every_direction_runs_the_flow_its_way() {
    for (dir, name) in [
        (Direction::Down, "arch-down"),
        (Direction::Right, "arch-right"),
        (Direction::Up, "arch-up"),
        (Direction::Left, "arch-left"),
    ] {
        let (out, f) = check(name, &arch(dir));
        assert_eq!(f.crossings, vec![], "{name}");
        let (gx, gy) = pos(&out, "gateway");
        let (ox, oy) = pos(&out, "orders");
        match dir {
            Direction::Down => assert!(oy > gy),
            Direction::Up => assert!(oy < gy),
            Direction::Right => assert!(ox > gx),
            Direction::Left => assert!(ox < gx),
        }
        // The line from the gateway to orders runs with the flow.
        let e = ARCH_EDGES
            .iter()
            .position(|&e| e == ("gateway", "orders"))
            .unwrap();
        let (_, out_side, in_side) = out.sides.iter().find(|s| s.0 == e).copied().unwrap();
        assert_eq!((out_side, in_side), dir.flow_sides(), "{name}");
    }
}

#[test]
fn a_tree_is_drawn_without_crossings() {
    let keys = [
        "root", "a", "b", "c", "a1", "a2", "a3", "b1", "b2", "c1", "c2", "c3", "c4",
    ];
    let edges = [
        ("root", "a"),
        ("root", "b"),
        ("root", "c"),
        ("a", "a1"),
        ("a", "a2"),
        ("a", "a3"),
        ("b", "b1"),
        ("b", "b2"),
        ("c", "c1"),
        ("c", "c2"),
        ("c", "c3"),
        ("c", "c4"),
    ];
    let req = graph(&boxes(&keys), &edges, Direction::Down);
    let (out, f) = check("tree", &req);
    assert_eq!(f.crossings, vec![]);
    // A parent sits over the middle of its children.
    let centre = |k: &str| pos(&out, k).0 + 140.;
    let mid = (centre("a1") + centre("a3")) / 2.;
    assert!((centre("a") - mid).abs() < 1., "{} vs {mid}", centre("a"));
}

#[test]
fn a_pipeline_with_side_branches_stays_straight() {
    let keys = [
        "ingest",
        "parse",
        "validate",
        "transform",
        "store",
        "report",
        "errors",
        "rejects",
        "metrics",
    ];
    let edges = [
        ("ingest", "parse"),
        ("parse", "validate"),
        ("validate", "transform"),
        ("transform", "store"),
        ("store", "report"),
        ("parse", "errors"),
        ("validate", "rejects"),
        ("transform", "metrics"),
    ];
    let req = graph(&boxes(&keys), &edges, Direction::Right);
    let (out, f) = check("pipeline", &req);
    assert_eq!(f.crossings, vec![]);
    // The main line runs level.
    let ys: Vec<f32> = [
        "ingest",
        "parse",
        "validate",
        "transform",
        "store",
        "report",
    ]
    .iter()
    .map(|k| pos(&out, k).1)
    .collect();
    let spread =
        ys.iter().fold(f32::MIN, |a, &b| a.max(b)) - ys.iter().fold(f32::MAX, |a, &b| a.min(b));
    assert!(spread <= 200., "main line drifts {spread}: {ys:?}");
}

#[test]
fn a_fan_in_and_fan_out_meet_at_the_hub() {
    let keys = ["s1", "s2", "s3", "s4", "hub", "t1", "t2", "t3", "t4"];
    let edges = [
        ("s1", "hub"),
        ("s2", "hub"),
        ("s3", "hub"),
        ("s4", "hub"),
        ("hub", "t1"),
        ("hub", "t2"),
        ("hub", "t3"),
        ("hub", "t4"),
    ];
    let req = graph(&boxes(&keys), &edges, Direction::Down);
    let (out, f) = check("fan", &req);
    assert_eq!(f.crossings, vec![]);
    let centre = |k: &str| pos(&out, k).0 + 140.;
    let mid = (centre("t1") + centre("t4")) / 2.;
    assert!((centre("hub") - mid).abs() < 1.);
}

#[test]
fn two_parts_sit_side_by_side() {
    let keys = ["a", "b", "c", "x", "y", "z"];
    let edges = [("a", "b"), ("b", "c"), ("x", "y"), ("x", "z")];
    let req = graph(&boxes(&keys), &edges, Direction::Down);
    let (out, f) = check("two-parts", &req);
    assert_eq!(f.crossings, vec![]);
    // The second part starts to the right of the first, at the same top.
    assert!(pos(&out, "x").0 > pos(&out, "a").0 + 280.);
    assert_eq!(pos(&out, "a").1, pos(&out, "x").1);
}

#[test]
fn boxes_of_very_different_heights_keep_clear() {
    let nodes = [
        ("title", 300., 40.),
        ("spec", 320., 420.),
        ("note", 200., 60.),
        ("api", 280., 120.),
        ("db", 240., 300.),
        ("ui", 260., 50.),
        ("tests", 280., 260.),
    ];
    let edges = [
        ("title", "spec"),
        ("title", "note"),
        ("title", "ui"),
        ("spec", "api"),
        ("note", "api"),
        ("ui", "api"),
        ("api", "db"),
        ("api", "tests"),
        ("ui", "tests"),
    ];
    for dir in [Direction::Down, Direction::Right] {
        let req = graph(&nodes, &edges, dir);
        let (_, f) = check(&format!("heights-{dir:?}"), &req);
        assert_eq!(f.crossings, vec![], "{dir:?}");
    }
}

#[test]
fn a_planar_dag_gets_no_crossings() {
    // A lattice that has a drawing with none, given in a scrambled order.
    let keys = ["g", "c", "a", "e", "i", "b", "h", "d", "f"];
    let edges = [
        ("a", "b"),
        ("a", "c"),
        ("b", "d"),
        ("b", "e"),
        ("c", "e"),
        ("c", "f"),
        ("d", "g"),
        ("e", "g"),
        ("e", "h"),
        ("f", "h"),
        ("g", "i"),
        ("h", "i"),
    ];
    let req = graph(&boxes(&keys), &edges, Direction::Down);
    let (_, f) = check("lattice", &req);
    assert_eq!(f.crossings, vec![]);
}

#[test]
fn a_long_line_does_not_run_through_the_boxes_it_skips() {
    let keys = ["start", "one", "two", "three", "end", "side"];
    let edges = [
        ("start", "one"),
        ("one", "two"),
        ("two", "three"),
        ("three", "end"),
        ("start", "end"),
        ("one", "side"),
        ("side", "end"),
    ];
    let req = graph(&boxes(&keys), &edges, Direction::Down);
    check("long-line", &req);
}

#[test]
fn pinned_boxes_stay_and_the_rest_goes_around_them() {
    let first = lay_out(&arch(Direction::Down));
    // Keep the first eight where they were, add three new boxes joined to
    // them, and lay out only the new ones.
    let mut req = arch(Direction::Down);
    for (node, (_, x, y)) in req.nodes.iter_mut().zip(&first.positions).take(8) {
        node.pinned = Some((*x + 1000., *y + 500.));
    }
    for k in ["audit", "search", "billing"] {
        req.nodes.push(LayoutNode::new(k, 280., 80.));
    }
    req.edges.extend([
        LayoutEdge::new("orders", "audit"),
        LayoutEdge::new("users", "search"),
        LayoutEdge::new("payments", "billing"),
        LayoutEdge::new("billing", "audit"),
    ]);
    let out = lay_out(&req);
    svg("pinned", &req, &out);
    for (node, (_, x, y)) in req.nodes.iter().zip(&out.positions) {
        if let Some((px, py)) = node.pinned {
            assert_eq!((*x, *y), (px, py), "{} moved", node.key);
        }
    }
    let f = faults(&req, &out);
    assert!(f.overlaps.is_empty(), "{:?}", f.overlaps);
    // A box fed by a pinned box sits after it along the flow.
    assert!(pos(&out, "search").1 > pos(&out, "users").1 + 80.);
}

#[test]
fn a_part_with_no_line_to_the_pinned_boxes_goes_beside_them() {
    let mut req = graph(
        &boxes(&["a", "b", "c", "d"]),
        &[("a", "b"), ("c", "d")],
        Direction::Down,
    );
    req.nodes[0].pinned = Some((0., 0.));
    req.nodes[1].pinned = Some((0., 300.));
    let (out, _) = check("pinned-beside", &req);
    assert!(pos(&out, "c").0 >= 280. + 100.);
}

#[test]
fn a_free_box_never_lands_on_a_pinned_one() {
    // A pinned wall right where the new box wants to go.
    let mut nodes = vec![LayoutNode::new("parent", 200., 80.)];
    nodes[0].pinned = Some((0., 0.));
    for i in 0..6 {
        let mut wall = LayoutNode::new(format!("wall{i}"), 200., 80.);
        wall.pinned = Some((-600. + 220. * i as f32, 260.));
        nodes.push(wall);
    }
    nodes.push(LayoutNode::new("child", 200., 80.));
    let req = LayoutRequest::new(
        nodes,
        vec![LayoutEdge::new("parent", "child")],
        Direction::Down,
    );
    let out = lay_out(&req);
    svg("pinned-wall", &req, &out);
    let f = faults(&req, &out);
    assert!(f.overlaps.is_empty(), "{:?}", f.overlaps);
    assert!(f.through.is_empty(), "{:?}", f.through);
    assert_eq!(pos(&out, "parent"), (0., 0.));
    // Not above its parent, against the flow.
    assert!(pos(&out, "child").1 >= 0., "{:?}", pos(&out, "child"));
}

#[test]
fn boxes_placed_beside_another_sit_where_they_were_asked() {
    let mut req = graph(
        &boxes(&["api", "db", "note", "note2", "side"]),
        &[("api", "db")],
        Direction::Down,
    );
    let rel = |beside, of: &str, gap| {
        Some(Relative {
            beside,
            of: of.into(),
            gap,
        })
    };
    req.nodes[2].relative = rel(Beside::RightOf, "api", Some(40.));
    // Two beside the same side stack outward.
    req.nodes[3].relative = rel(Beside::RightOf, "api", Some(40.));
    req.nodes[4].relative = rel(Beside::Below, "db", None);
    let (out, _) = check("relative", &req);
    let (ax, ay) = pos(&out, "api");
    assert_eq!(pos(&out, "note"), (ax + 280. + 40., ay));
    assert_eq!(pos(&out, "note2"), (ax + 2. * (280. + 40.), ay));
    let (dx, dy) = pos(&out, "db");
    assert_eq!(pos(&out, "side"), (dx, dy + 80. + RELATIVE_GAP));
    // The line from the api to the db runs straight down from the api, not
    // from the middle of the api and the notes beside it.
    assert!((dx - ax).abs() < 1., "db at {dx}, api at {ax}");
}

#[test]
fn a_box_beside_a_pinned_box_is_placed_from_it() {
    let mut req = graph(&boxes(&["api", "note", "other"]), &[], Direction::Down);
    req.nodes[0].pinned = Some((500., 500.));
    req.nodes[1].relative = Some(Relative {
        beside: Beside::Above,
        of: "api".into(),
        gap: Some(20.),
    });
    let (out, _) = check("relative-pinned", &req);
    assert_eq!(pos(&out, "note"), (500., 500. - 20. - 80.));
}

#[test]
fn anchors_in_a_circle_or_missing_are_ignored() {
    let mut req = graph(&boxes(&["a", "b", "c"]), &[("a", "c")], Direction::Down);
    let rel = |of: &str| {
        Some(Relative {
            beside: Beside::Below,
            of: of.into(),
            gap: None,
        })
    };
    req.nodes[0].relative = rel("b");
    req.nodes[1].relative = rel("a");
    req.nodes[2].relative = rel("nowhere");
    let (out, _) = check("relative-circle", &req);
    // The circle is broken at its first box, so b sits below a.
    let (ax, ay) = pos(&out, "a");
    assert_eq!(pos(&out, "b"), (ax, ay + 80. + RELATIVE_GAP));
}

#[test]
fn a_long_chain_of_boxes_beside_each_other_is_quick() {
    let mut nodes = vec![LayoutNode::new("n0", 100., 40.)];
    for i in 1..3000 {
        let mut node = LayoutNode::new(format!("n{i}"), 100., 40.);
        node.relative = Some(Relative {
            beside: if i % 2 == 0 {
                Beside::Below
            } else {
                Beside::RightOf
            },
            of: format!("n{}", i - 1),
            gap: Some(10.),
        });
        nodes.push(node);
    }
    let req = LayoutRequest::new(nodes, vec![], Direction::Down);
    let out = lay_out(&req);
    assert_eq!(out.positions.len(), 3000);
    assert_eq!(pos(&out, "n1").0 - pos(&out, "n0").0, 110.);
    assert_eq!(pos(&out, "n2").1 - pos(&out, "n1").1, 50.);
}

#[test]
fn the_same_input_gives_the_same_output() {
    let req = arch(Direction::Right);
    let a = lay_out(&req);
    for _ in 0..3 {
        assert_eq!(lay_out(&req), a);
    }
}

#[test]
fn an_empty_graph_and_one_box() {
    let empty = lay_out(&LayoutRequest::new(vec![], vec![], Direction::Down));
    assert_eq!(empty, LayoutResult::default());
    let one = lay_out(&graph(&boxes(&["solo"]), &[], Direction::Left));
    assert_eq!(one.positions, vec![("solo".to_owned(), 0., 0.)]);
    assert!(one.sides.is_empty());
}

#[test]
fn odd_input_never_panics() {
    let mut req = graph(
        &[
            ("a", f32::NAN, 0.),
            ("a", 100., 100.),
            ("b", -5., f32::INFINITY),
            ("c", 1e30, 1e-9),
        ],
        &[
            ("a", "a"),
            ("a", "b"),
            ("a", "b"),
            ("b", "a"),
            ("b", "missing"),
            ("nowhere", "c"),
        ],
        Direction::Up,
    );
    req.gap_x = f32::NAN;
    req.gap_y = -3.;
    req.nodes[3].pinned = Some((f32::NAN, 2.));
    let out = lay_out(&req);
    assert_eq!(out.positions.len(), 4);
    assert!(
        out.positions
            .iter()
            .all(|p| p.1.is_finite() && p.2.is_finite())
    );
    // Edges to keys that don't exist get no sides.
    let edges: Vec<usize> = out.sides.iter().map(|s| s.0).collect();
    assert_eq!(edges, vec![0, 1, 2, 3]);
    let f = faults(&req, &out);
    assert!(f.overlaps.is_empty(), "{:?}", f.overlaps);
}

#[test]
fn five_hundred_boxes_lay_out_quickly_without_overlap() {
    let mut rng = fastrand::Rng::with_seed(31);
    let nodes: Vec<LayoutNode> = (0..500)
        .map(|i| {
            LayoutNode::new(
                format!("n{i}"),
                rng.f32() * 300. + 40.,
                rng.f32() * 200. + 30.,
            )
        })
        .collect();
    let mut edges: Vec<LayoutEdge> = (1..500)
        .map(|i| LayoutEdge::new(format!("n{}", rng.usize(0..i)), format!("n{i}")))
        .collect();
    for _ in 0..300 {
        edges.push(LayoutEdge::new(
            format!("n{}", rng.usize(0..500)),
            format!("n{}", rng.usize(0..500)),
        ));
    }
    let req = LayoutRequest::new(nodes, edges, Direction::Down);
    let started = std::time::Instant::now();
    let out = lay_out(&req);
    let took = started.elapsed();
    assert!(took.as_secs() < 20, "took {took:?}");
    let rects = rects_of(&req, &out);
    for i in 0..rects.len() {
        for j in i + 1..rects.len() {
            assert!(!rects[i].near(&rects[j], 0.), "n{i} overlaps n{j}");
        }
    }
}

#[test]
fn boxes_beside_one_anchor_never_overlap_after_rounding() {
    // Found in review: the second box read as touching the anchor by a hair
    // and never moved past the first.
    let rel = |of: &str, gap| {
        Some(Relative {
            beside: Beside::LeftOf,
            of: of.into(),
            gap: Some(gap),
        })
    };
    for gap in [30., 40., 50.] {
        let mut req = graph(
            &[("a", 100., 100.), ("b", 150., 40.), ("c", 100.4, 60.)],
            &[],
            Direction::Down,
        );
        req.nodes[1].relative = rel("a", gap);
        req.nodes[2].relative = rel("a", gap);
        let (out, _) = check(&format!("beside-rounding-{gap}"), &req);
        let (bx, _) = pos(&out, "b");
        let (cx, _) = pos(&out, "c");
        assert!(cx + 100.4 + gap <= bx + 0.01, "c at {cx}, b at {bx}");
    }
}

#[test]
fn a_box_beside_a_pinned_box_keeps_clear_of_other_pinned_boxes() {
    let mut req = graph(
        &[("k0", 120.5, 50.3), ("k1", 90.7, 70.1), ("k4", 110.3, 40.9)],
        &[],
        Direction::Right,
    );
    req.nodes[0].pinned = Some((400., 100.));
    // Right where k4 would go, left of k0.
    req.nodes[1].pinned = Some((230., 95.));
    req.nodes[2].relative = Some(Relative {
        beside: Beside::LeftOf,
        of: "k0".into(),
        gap: Some(81.89),
    });
    check("beside-pinned-clash", &req);
}

#[test]
fn a_pinned_box_comes_back_exactly_at_its_pin() {
    // Found in review: a box placed left of a pinned box moved the pinned
    // box by a hair through its unit's corner.
    for dir in [
        Direction::Down,
        Direction::Right,
        Direction::Up,
        Direction::Left,
    ] {
        let mut req = graph(&[("p", 192.116, 30.98), ("q", 249.516, 74.81)], &[], dir);
        req.nodes[0].pinned = Some((200., 650.));
        req.nodes[1].relative = Some(Relative {
            beside: Beside::LeftOf,
            of: "p".into(),
            gap: None,
        });
        let out = lay_out(&req);
        assert_eq!(pos(&out, "p"), (200., 650.), "{dir:?}");
    }
}

/// A graph whose every line has a label of `label` (width, height).
fn labelled(
    nodes: &[(&str, f32, f32)],
    edges: &[(&str, &str)],
    direction: Direction,
    label: (f32, f32),
) -> LayoutRequest {
    let mut req = graph(nodes, edges, direction);
    for edge in &mut req.edges {
        edge.label = Some(label);
    }
    req
}

const DIRECTIONS: [Direction; 4] = [
    Direction::Down,
    Direction::Right,
    Direction::Up,
    Direction::Left,
];

const STATES: [(&str, &str); 9] = [
    ("idle", "loading"),
    ("loading", "ready"),
    ("loading", "failed"),
    ("failed", "loading"),
    ("ready", "editing"),
    ("editing", "saving"),
    ("saving", "ready"),
    ("saving", "failed"),
    ("ready", "idle"),
];

#[test]
fn a_state_machine_with_lines_both_ways_keeps_its_labels_apart() {
    let keys = ["idle", "loading", "ready", "failed", "editing", "saving"];
    let nodes: Vec<(&str, f32, f32)> = keys.iter().map(|&k| (k, 328., 62.)).collect();
    for dir in DIRECTIONS {
        let req = labelled(&nodes, &STATES, dir, (56., 26.));
        let (out, _) = check(&format!("states-{dir:?}"), &req);
        let found = checked(&req, &out);
        assert_eq!(found.major, 0, "{dir:?}: {found:?} {:?}", out.sides);
    }
}

const LONG_LINE: [(&str, &str); 7] = [
    ("start", "one"),
    ("one", "two"),
    ("two", "three"),
    ("three", "end"),
    ("start", "end"),
    ("one", "side"),
    ("side", "end"),
];

/// The diagrams above, each line with a label as wide as a word or two,
/// in each direction: what the editor's check would call a fault is none.
#[test]
fn labelled_diagrams_have_no_fault_in_any_direction() {
    let steps = ["start", "one", "two", "three", "end", "side"];
    type Diagram = (
        &'static str,
        Vec<(&'static str, f32, f32)>,
        &'static [(&'static str, &'static str)],
    );
    let diagrams: [Diagram; 3] = [
        ("arch", boxes(&ARCH), &ARCH_EDGES),
        ("long-line", boxes(&steps), &LONG_LINE),
        (
            "tall",
            vec![
                ("title", 300., 40.),
                ("spec", 320., 420.),
                ("note", 200., 60.),
                ("api", 280., 120.),
                ("db", 240., 300.),
                ("ui", 260., 50.),
                ("tests", 280., 260.),
            ],
            &[
                ("title", "spec"),
                ("title", "note"),
                ("title", "ui"),
                ("spec", "api"),
                ("note", "api"),
                ("ui", "api"),
                ("api", "db"),
                ("api", "tests"),
                ("ui", "tests"),
            ],
        ),
    ];
    for (name, nodes, edges) in &diagrams {
        for dir in DIRECTIONS {
            for label in [(48., 26.), (110., 26.)] {
                let req = labelled(nodes, edges, dir, label);
                let (out, _) = check(&format!("labelled-{name}-{dir:?}-{}", label.0), &req);
                let found = checked(&req, &out);
                assert_eq!(found.major, 0, "{name} {dir:?} {label:?}: {found:?}");
            }
        }
    }
}

#[test]
fn a_fan_of_labelled_lines_gets_room_for_its_labels() {
    // Lines from one box to a row of boxes pass each other's middles, where
    // the labels sit: with labels the layers move apart until they clear.
    let keys = ["hub", "t1", "t2", "t3", "t4", "t5"];
    let edges = [
        ("hub", "t1"),
        ("hub", "t2"),
        ("hub", "t3"),
        ("hub", "t4"),
        ("hub", "t5"),
    ];
    let plain = lay_out(&graph(&boxes(&keys), &edges, Direction::Down));
    let req = labelled(&boxes(&keys), &edges, Direction::Down, (70., 26.));
    let (out, f) = check("labelled-fan", &req);
    assert_eq!(f.crossings, vec![]);
    assert_eq!(checked(&req, &out).major, 0);
    assert!(
        pos(&out, "t1").1 > pos(&plain, "t1").1,
        "the gap didn't grow"
    );
}

#[test]
fn a_pair_of_labelled_lines_both_ways_sends_the_one_back_around() {
    for dir in DIRECTIONS {
        let req = labelled(
            &boxes(&["a", "b", "c"]),
            &[("a", "b"), ("b", "a"), ("b", "c")],
            dir,
            (80., 26.),
        );
        let (out, f) = check(&format!("labelled-pair-{dir:?}"), &req);
        assert_eq!(f.crossings, vec![], "{dir:?}");
        assert_eq!(checked(&req, &out).rank(), [0, 0, 0], "{dir:?}");
        // The line with the flow keeps its sides; the one back moved.
        assert_eq!(
            (out.sides[0].1, out.sides[0].2),
            dir.flow_sides(),
            "{dir:?}"
        );
        let (back_out, back_in) = (out.sides[1].1, out.sides[1].2);
        let (flow_out, flow_in) = dir.flow_sides();
        assert_ne!((back_out, back_in), (flow_in, flow_out), "{dir:?}");
    }
}

#[test]
fn a_side_the_caller_gave_is_kept_and_worked_around() {
    let mut req = labelled(
        &boxes(&["a", "b", "c"]),
        &[("a", "b"), ("b", "a"), ("a", "c")],
        Direction::Down,
        (80., 26.),
    );
    req.edges[1].from_side = Some(Side::Top);
    req.edges[1].to_side = Some(Side::Bottom);
    req.edges[2].from_side = Some(Side::Left);
    let out = lay_out(&req);
    svg("kept-sides", &req, &out);
    assert_eq!((out.sides[1].1, out.sides[1].2), (Side::Top, Side::Bottom));
    assert_eq!(out.sides[2].1, Side::Left);
    assert_eq!(checked(&req, &out).major, 0, "{:?}", out.sides);
}

#[test]
fn labels_change_nothing_about_pinned_and_beside() {
    let first = lay_out(&arch(Direction::Down));
    let mut req = labelled(&boxes(&ARCH), &ARCH_EDGES, Direction::Down, (90., 26.));
    for (node, (_, x, y)) in req.nodes.iter_mut().zip(&first.positions).take(8) {
        node.pinned = Some((*x + 333.25, *y - 77.5));
    }
    req.nodes.push(LayoutNode::new("note", 200., 60.));
    req.nodes[12].relative = Some(Relative {
        beside: Beside::RightOf,
        of: "email".into(),
        gap: Some(40.),
    });
    let out = lay_out(&req);
    svg("labelled-pinned", &req, &out);
    for (node, (_, x, y)) in req.nodes.iter().zip(&out.positions) {
        if let Some((px, py)) = node.pinned {
            assert_eq!((*x, *y), (px, py), "{} moved", node.key);
        }
    }
    let (ex, ey) = pos(&out, "email");
    let (nx, ny) = pos(&out, "note");
    assert!((nx - (ex + 280. + 40.)).abs() < 0.01, "{nx} vs {ex}");
    assert!((ny - (ey + 10.)).abs() < 0.01, "{ny} vs {ey}");
    assert!(faults(&req, &out).overlaps.is_empty());
    assert_eq!(lay_out(&req), out);
}

#[test]
fn the_same_labelled_input_gives_the_same_output() {
    for dir in DIRECTIONS {
        let req = labelled(&boxes(&ARCH), &ARCH_EDGES, dir, (64., 26.));
        let a = lay_out(&req);
        for _ in 0..3 {
            assert_eq!(lay_out(&req), a);
        }
    }
}

#[test]
fn odd_labels_and_sides_never_panic() {
    let mut req = graph(
        &boxes(&["a", "b", "c"]),
        &[
            ("a", "b"),
            ("b", "c"),
            ("c", "a"),
            ("a", "a"),
            ("b", "gone"),
        ],
        Direction::Left,
    );
    req.edges[0].label = Some((f32::NAN, 26.));
    req.edges[1].label = Some((-4., f32::INFINITY));
    req.edges[2].label = Some((1e30, 1e30));
    req.edges[3].label = Some((50., 26.));
    req.edges[4].label = Some((50., 26.));
    for (k, side) in Side::ALL.into_iter().enumerate() {
        req.edges[k].from_side = Some(side);
        req.edges[k].to_side = Some(side);
    }
    let out = lay_out(&req);
    assert!(
        out.positions
            .iter()
            .all(|p| p.1.is_finite() && p.2.is_finite())
    );
    for (k, side) in Side::ALL.into_iter().enumerate() {
        assert_eq!((out.sides[k].1, out.sides[k].2), (side, side));
    }
    assert!(faults(&req, &out).overlaps.is_empty());
}

/// Random graphs with labels, at the size where lines are still checked
/// against each other and well past it: no overlap, and quick.
#[test]
fn many_labelled_lines_lay_out_quickly_without_overlap() {
    for (count, extra, seed) in [
        (100usize, 95usize, 7u64),
        (600, 2400, 11),
        (40, 160, 13),
        (12, 180, 17),
    ] {
        let mut rng = fastrand::Rng::with_seed(seed);
        let nodes: Vec<LayoutNode> = (0..count)
            .map(|i| {
                LayoutNode::new(
                    format!("n{i}"),
                    rng.f32() * 300. + 40.,
                    rng.f32() * 200. + 30.,
                )
            })
            .collect();
        let mut edges: Vec<LayoutEdge> = (1..count)
            .map(|i| LayoutEdge::new(format!("n{}", rng.usize(0..i)), format!("n{i}")))
            .collect();
        for _ in 0..extra {
            edges.push(LayoutEdge::new(
                format!("n{}", rng.usize(0..count)),
                format!("n{}", rng.usize(0..count)),
            ));
        }
        for edge in &mut edges {
            edge.label = Some((rng.f32() * 120. + 20., 26.));
        }
        let req = LayoutRequest::new(nodes, edges, Direction::Right);
        let started = std::time::Instant::now();
        let out = lay_out(&req);
        let took = started.elapsed();
        assert!(took.as_secs() < 30, "{count} boxes took {took:?}");
        eprintln!("{count} boxes, {} lines: {took:?}", req.edges.len());
        let rects = rects_of(&req, &out);
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                assert!(!rects[i].near(&rects[j], 0.), "n{i} overlaps n{j}");
            }
        }
        assert_eq!(lay_out(&req), out);
    }
}

#[test]
fn a_hub_with_as_many_lines_as_are_checked_stays_quick() {
    // Found in review: every try of other sides for one line drew all the
    // lines on the hub's side again.
    let mut nodes = vec![LayoutNode::new("hub", 280., 80.)];
    let mut edges = Vec::new();
    for i in 0..CHECKED_LINES {
        nodes.push(LayoutNode::new(format!("n{i}"), 120., 50.));
        let mut edge = match i % 2 {
            0 => LayoutEdge::new("hub", format!("n{i}")),
            _ => LayoutEdge::new(format!("n{i}"), "hub"),
        };
        edge.label = Some((60., 26.));
        edges.push(edge);
    }
    let req = LayoutRequest::new(nodes, edges, Direction::Down);
    let started = std::time::Instant::now();
    let out = lay_out(&req);
    let took = started.elapsed();
    assert!(took.as_secs() < 10, "took {took:?}");
    assert_eq!(out.sides.len(), CHECKED_LINES);
    assert!(faults(&req, &out).overlaps.is_empty());
}

// A diagram AI apps drew in testing: an architecture three agents drew
// from the same words, sized as the tools measured it. The line from the
// API to the search index passes two layers, and ran through the auth
// service's box.

/// The lines, each with how wide its label showed.
const ORBIT_EDGES: [(&str, &str, f32); 14] = [
    ("cli", "sync", 90.),
    ("web", "api", 113.),
    ("api", "auth", 154.),
    ("api", "sync", 42.),
    ("api", "search", 63.),
    ("sync", "store", 110.),
    ("sync", "changelog", 135.),
    ("sync", "queue", 95.),
    ("sync", "bus", 102.),
    ("queue", "worker", 83.),
    ("worker", "store", 110.),
    ("worker", "queue", 133.),
    ("changelog", "search", 92.),
    ("bus", "metrics", 103.),
];

/// The boxes in the order each agent gave them.
const ORBIT_ORDERS: [[&str; 12]; 3] = [
    [
        "cli",
        "web",
        "api",
        "auth",
        "sync",
        "store",
        "changelog",
        "queue",
        "worker",
        "bus",
        "search",
        "metrics",
    ],
    [
        "cli",
        "web",
        "api",
        "auth",
        "sync",
        "store",
        "changelog",
        "queue",
        "bus",
        "worker",
        "search",
        "metrics",
    ],
    [
        "cli",
        "web",
        "api",
        "auth",
        "sync",
        "search",
        "store",
        "changelog",
        "queue",
        "bus",
        "worker",
        "metrics",
    ],
];

/// The Orbit architecture: `order` picks an agent's order of boxes,
/// `turned` draws the auth line from auth to the API, `labels` gives each
/// line its label, and `extra` adds a thirteenth box with two lines.
fn orbit(order: usize, turned: bool, labels: bool, extra: bool, dir: Direction) -> LayoutRequest {
    let mut nodes: Vec<LayoutNode> = ORBIT_ORDERS[order]
        .iter()
        .map(|&k| LayoutNode::new(k, 328., 74.))
        .collect();
    let mut lines: Vec<(&str, &str, f32)> = ORBIT_EDGES.to_vec();
    if extra {
        nodes.push(LayoutNode::new("cache", 328., 74.));
        lines.push(("api", "cache", 49.));
        lines.push(("cache", "store", 76.));
    }
    let edges = lines
        .into_iter()
        .map(|(a, b, width)| {
            let mut edge = match turned && b == "auth" {
                true => LayoutEdge::new(b, a),
                false => LayoutEdge::new(a, b),
            };
            edge.label = labels.then_some((width, 26.));
            edge
        })
        .collect();
    LayoutRequest::new(nodes, edges, dir)
}

#[test]
fn a_line_over_two_layers_keeps_clear_of_a_box_that_ends_beside_it() {
    for order in 0..ORBIT_ORDERS.len() {
        for turned in [false, true] {
            for labels in [true, false] {
                for extra in [false, true] {
                    // Every variant in the first order, and the call as
                    // made in the others.
                    let plain = !turned && labels && !extra;
                    if order > 0 && !plain {
                        continue;
                    }
                    for dir in DIRECTIONS {
                        let name = format!(
                            "orbit-{order}{}{}{}-{dir:?}",
                            if turned { "-turned" } else { "" },
                            if labels { "" } else { "-bare" },
                            if extra { "-cache" } else { "" },
                        );
                        let req = orbit(order, turned, labels, extra, dir);
                        let (out, _) = check(&name, &req);
                        let found = checked(&req, &out);
                        assert_eq!(found.major, 0, "{name}: {found:?} {:?}", out.sides);
                        if plain {
                            assert_eq!(lay_out(&req), out, "{name}");
                        }
                    }
                }
            }
        }
    }
}

/// Found in review: with the layers close together, a long line's lane is
/// as wide as the line runs across, which pushed the boxes beside it apart,
/// which made the lane wider, round after round, until the places were no
/// longer numbers.
#[test]
fn seating_never_sends_the_boxes_off_the_page() {
    type Placed = Option<(Beside, &'static str, Option<f32>)>;
    let boxes: [(&str, f32, f32, Placed); 28] = [
        ("n0", 191., 45., None),
        ("n2", 67., 77., None),
        ("n3", 135., 92., Some((Beside::RightOf, "n26", None))),
        ("n4", 49., 110., None),
        ("n6", 210., 46., None),
        ("n7", 1., 126., None),
        (
            "n8",
            265.,
            73.,
            Some((Beside::LeftOf, "n26", Some(f32::NAN))),
        ),
        ("n9", 1., 6054., None),
        ("n10", 46., 86., Some((Beside::LeftOf, "n23", None))),
        ("n11", 64., 142., None),
        (
            "n12",
            250.,
            68.,
            Some((Beside::Below, "n21", Some(f32::NAN))),
        ),
        ("n13", 105., 172., None),
        ("n14", 287., 185., None),
        ("n15", 338., 167., None),
        (
            "n16",
            56.,
            120.,
            Some((Beside::RightOf, "n23", Some(f32::NAN))),
        ),
        ("n17", 288., 50., None),
        ("n18", 80., 188., None),
        (
            "n19",
            338.,
            133.,
            Some((Beside::Below, "n28", Some(72.120605))),
        ),
        ("n20", 225., 35., None),
        ("n21", 1., 1., Some((Beside::LeftOf, "n9", Some(48.79963)))),
        ("n22", 250., 108., None),
        ("n23", 266., 147., None),
        ("n24", 317., 69., None),
        ("n25", 238., 120., None),
        ("n26", 203., 1., None),
        ("n27", 150., 50., None),
        ("n28", 261., 100., None),
        ("n29", 241., 98., None),
    ];
    let lines = [
        ("n3", "n23"),
        ("n6", "n17"),
        ("n8", "n0"),
        ("n11", "n29"),
        ("n3", "n20"),
        ("n10", "n18"),
        ("n28", "n14"),
        ("n22", "n7"),
        ("n15", "n29"),
        ("n14", "n29"),
        ("n9", "n14"),
        ("n25", "n3"),
        ("n4", "n11"),
        ("n22", "n29"),
        ("n25", "n11"),
        ("n27", "n29"),
        ("n19", "n24"),
        ("n8", "n12"),
        ("n16", "n18"),
        ("n4", "n18"),
        ("n22", "n24"),
        ("n21", "n29"),
        ("n6", "n7"),
        ("n0", "n27"),
        ("n13", "n29"),
        ("n18", "n26"),
        ("n2", "n19"),
        ("n2", "n29"),
        ("n15", "n18"),
        ("n25", "n29"),
        ("n17", "n8"),
        ("n16", "n19"),
        ("n0", "n20"),
        ("n19", "n27"),
        ("n12", "n29"),
        ("n23", "n25"),
        ("n9", "n18"),
        ("n26", "n10"),
        ("n11", "n2"),
        ("n11", "n22"),
        ("n25", "n29"),
        ("n13", "n12"),
        ("n9", "n0"),
        ("n13", "n16"),
        ("n9", "n27"),
        ("n19", "n8"),
        ("n16", "n15"),
        ("n3", "n20"),
        ("n12", "n29"),
        ("n19", "n29"),
        ("n12", "n22"),
        ("n22", "n29"),
    ];
    let nodes: Vec<LayoutNode> = boxes
        .iter()
        .map(|&(key, w, h, placed)| {
            let mut node = LayoutNode::new(key, w, h);
            node.relative = placed.map(|(beside, of, gap)| Relative {
                beside,
                of: of.into(),
                gap,
            });
            node
        })
        .collect();
    let edges: Vec<LayoutEdge> = lines.iter().map(|&(a, b)| LayoutEdge::new(a, b)).collect();
    for gap_y in [0., 1., 20., 180.] {
        let mut req = LayoutRequest::new(nodes.clone(), edges.clone(), Direction::Down);
        req.gap_y = gap_y;
        let out = lay_out(&req);
        assert_eq!(out.positions.len(), nodes.len());
        for (key, x, y) in &out.positions {
            assert!(
                x.abs() < 1_000_000. && y.abs() < 1_000_000.,
                "gap {gap_y}: {key} is at {x}, {y}"
            );
        }
        assert_eq!(lay_out(&req), out, "gap {gap_y}");
    }
}

#[test]
fn obstacles_are_kept_clear_of_like_pinned_boxes_and_given_no_place() {
    // A box joined to a pinned one, with a wall of obstacles right where it
    // would go, and a part joined to nothing, which goes past them all.
    let mut req = graph(
        &[("p", 200., 80.), ("q", 200., 80.), ("r", 200., 80.)],
        &[("p", "q")],
        Direction::Down,
    );
    req.nodes[0].pinned = Some((0., 0.));
    req.obstacles = (0..20)
        .map(|i| [-1000. + i as f32 * 110., 200., 100., 200.])
        .chain([[5000., -400., 50., 50.]])
        .collect();
    let out = lay_out(&req);
    assert_eq!(out.positions.len(), 3, "obstacles get no place");
    assert_eq!(pos(&out, "p"), (0., 0.));
    let rects = rects_of(&req, &out);
    for [x, y, w, h] in &req.obstacles {
        let o = Rect::new(*x, *y, *w, *h);
        for (i, r) in rects.iter().enumerate().skip(1) {
            assert!(!r.near(&o, 0.), "{} at {r:?} is on {o:?}", req.nodes[i].key);
        }
    }
    assert!(
        pos(&out, "r").0 >= 5050.,
        "past every obstacle: {:?}",
        pos(&out, "r")
    );
}

#[test]
fn boxes_piled_below_a_far_pinned_box_never_overlap() {
    // Found in testing: far out, a gap smaller than a step of f32 rounds away,
    // so a push left a box touching the one it was pushed past, and the
    // push used up its steps on it instead of passing the next one.
    let mut nodes = vec![LayoutNode::new("a", 100., 40.)];
    nodes[0].pinned = Some((9_000_000., 9_000_000.));
    for k in 0..6 {
        let mut node = LayoutNode::new(format!("b{k}"), 100., 40.);
        node.relative = Some(Relative {
            beside: Beside::Below,
            of: "a".into(),
            gap: Some(0.3),
        });
        nodes.push(node);
    }
    let req = LayoutRequest::new(nodes, vec![], Direction::Down);
    let out = lay_out(&req);
    let rects = rects_of(&req, &out);
    for i in 0..rects.len() {
        for j in i + 1..rects.len() {
            let (a, b) = (rects[i], rects[j]);
            let overlap = a.y < b.bottom() - 1. && b.y < a.bottom() - 1.;
            assert!(!overlap, "{i} {a:?} overlaps {j} {b:?}");
        }
    }
}

#[test]
fn a_box_beside_a_pinned_box_comes_back_exactly_where_it_was_placed() {
    // Found in testing: placed through its unit's corner, it came back about
    // 1e-5 off.
    for beside in [
        Beside::RightOf,
        Beside::LeftOf,
        Beside::Below,
        Beside::Above,
    ] {
        let mut req = graph(
            &[("p", 192.116, 30.98), ("q", 249.516, 74.81)],
            &[],
            Direction::Down,
        );
        req.nodes[0].pinned = Some((1234.567, 6543.21));
        req.nodes[1].relative = Some(Relative {
            beside,
            of: "p".into(),
            gap: None,
        });
        let out = lay_out(&req);
        let p = Rect::new(1234.567, 6543.21, 192.116, 30.98);
        let (w, h) = (249.516, 74.81);
        let [cx, cy] = p.centre();
        let (x, y) = match beside {
            Beside::RightOf => (p.right() + RELATIVE_GAP, cy - h / 2.),
            Beside::LeftOf => (p.x - RELATIVE_GAP - w, cy - h / 2.),
            Beside::Below => (cx - w / 2., p.bottom() + RELATIVE_GAP),
            Beside::Above => (cx - w / 2., p.y - RELATIVE_GAP - h),
        };
        assert_eq!(pos(&out, "q"), (x, y), "{beside:?}");
    }
}
