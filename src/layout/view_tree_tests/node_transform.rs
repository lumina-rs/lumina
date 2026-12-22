use super::*;

// ==========================================================================
// NodeTransform Substrate Tests
//
// Validate the per-view render-transform substrate BEFORE the presence/layout
// animation primitive is built on it (AGENTS.md: "validate assumptions with
// unit tests first"). The load-bearing assumption is that `NodeTransform`'s
// offset/scale/opacity apply in the render path, cascade to descendants, are
// mirrored by hit-testing at the rendered position, and survive a keyed
// rebuild — while bounds stay in layout space (the FLIP invariant).
// ==========================================================================

#[test]
fn node_transform_offset_shifts_rendered_quad() {
    let root = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let q0 = nt_quad(&gen_scene(&mut tree), is_red);
    assert_eq!([q0.position[0], q0.position[1]], [0.0, 0.0]);

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            offset: (40.0, 60.0),
            ..Default::default()
        },
    ));

    let q1 = nt_quad(&gen_scene(&mut tree), is_red);
    assert_eq!([q1.position[0], q1.position[1]], [40.0, 60.0]);
    assert_eq!(q1.size, q0.size, "offset must not change size");
}

#[test]
fn node_transform_scale_scales_rendered_quad() {
    let root = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            scale: 2.0,
            ..Default::default()
        },
    ));

    let q = nt_quad(&gen_scene(&mut tree), is_red);
    assert_eq!(q.size, [200.0, 200.0], "scale compounds into quad size");
    assert_eq!(
        [q.position[0], q.position[1]],
        [0.0, 0.0],
        "origin-relative scale leaves a zero-offset origin fixed"
    );
}

#[test]
fn node_transform_opacity_renders_subtree_in_a_fade_region() {
    // A fading node renders its subtree into a fade region for group
    // opacity: the content keeps full alpha and the fade rides the layer's
    // composite. (The premultiply fallback survives for subtrees that can't
    // be one layer — see node_transform_opacity_cascades_to_keyed_child.)
    let root = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let base_a = nt_quad(&gen_scene(&mut tree), is_red)
        .style
        .background
        .alpha();
    assert!(base_a > 0.0);

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            opacity: 0.5,
            ..Default::default()
        },
    ));

    let scene = gen_scene(&mut tree);
    let (region, quad) = faded_quad(&scene, is_red).expect("the box renders in a fade region");
    assert!((region.opacity - 0.5).abs() < 1e-6);
    assert_eq!(
        quad.style.background.alpha(),
        base_a,
        "the layer's content keeps full alpha"
    );
}

#[test]
fn fade_opacity_max_renders_inline_while_below_captures_layer() {
    use crate::layout::types::FADE_OPACITY_MAX;

    let root = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(800.0, 600.0).expect("layout");

    // At FADE_OPACITY_MAX (0.999), the subtree renders inline with no fade layer.
    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            opacity: FADE_OPACITY_MAX,
            ..Default::default()
        },
    ));
    let inline_scene = gen_scene(&mut tree);
    assert!(
        faded_quad(&inline_scene, is_red).is_none(),
        "opacity >= FADE_OPACITY_MAX must render inline without allocating a fade layer"
    );

    // Just below FADE_OPACITY_MAX, the subtree captures a group-opacity fade layer.
    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            opacity: FADE_OPACITY_MAX - 0.01,
            ..Default::default()
        },
    ));
    let layered_scene = gen_scene(&mut tree);
    let (region, _) = faded_quad(&layered_scene, is_red)
        .expect("opacity < FADE_OPACITY_MAX must capture a fade layer");
    assert!((region.opacity - (FADE_OPACITY_MAX - 0.01)).abs() < 1e-6);
}

#[test]
fn node_transform_opacity_cascades_to_keyed_child() {
    // A faded ancestor dims its whole subtree, INCLUDING separately-keyed
    // children (which otherwise replay their own scene-cache fragment). The
    // card clips its children, so its subtree carries two clips and can't be
    // one layer: the premultiply fallback applies, and must produce exactly
    // what the fold cascade always did. (A subtree that can be one layer
    // renders into a fade region — node_transform_opacity_renders_subtree_in_a_fade_region.)
    let root = View::new()
        .with_style(|mut s| {
            s.width = 400.0.into();
            s.height = 300.0.into();
            s
        })
        .child(
            View::new()
                .key("card")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(100.0)
                        .background(Color::RED)
                        .overflow(Overflow::Hidden),
                )
                .child(
                    View::new().key("label").style(
                        Style::new()
                            .width(100.0)
                            .height(50.0)
                            .background(Color::BLUE),
                    ),
                ),
        );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let s0 = gen_scene(&mut tree);
    let card_a0 = nt_quad(&s0, is_red).style.opacity;
    let label_a0 = nt_quad(&s0, is_blue).style.opacity;

    assert!(tree.set_node_transform_by_key(
        "card",
        NodeTransform {
            opacity: 0.5,
            ..Default::default()
        },
    ));

    let s1 = gen_scene(&mut tree);
    let card_a1 = nt_quad(&s1, is_red).style.opacity;
    let label_a1 = nt_quad(&s1, is_blue).style.opacity;

    assert!(
        (card_a1 - card_a0 * 0.5).abs() < 1e-4,
        "parent fades: {card_a0} -> {card_a1}"
    );
    assert!(
        (label_a1 - label_a0 * 0.5).abs() < 1e-4,
        "keyed child inherits parent opacity through the cache: {label_a0} -> {label_a1}"
    );
}

#[test]
fn node_transform_opacity_multiplies_through_nesting() {
    // Nested fades: the outermost becomes the fade region (its 0.5 is the
    // layer's opacity), the inner premultiplies within the layer's content —
    // the effective product is still 0.25.
    let root = View::new()
        .key("card")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::RED),
        )
        .child(
            View::new().key("label").style(
                Style::new()
                    .width(100.0)
                    .height(50.0)
                    .background(Color::BLUE),
            ),
        );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let label_a0 = nt_quad(&gen_scene(&mut tree), is_blue)
        .style
        .background
        .alpha();

    assert!(tree.set_node_transform_by_key(
        "card",
        NodeTransform {
            opacity: 0.5,
            ..Default::default()
        },
    ));
    assert!(tree.set_node_transform_by_key(
        "label",
        NodeTransform {
            opacity: 0.5,
            ..Default::default()
        },
    ));

    let scene = gen_scene(&mut tree);
    let (layer, label) =
        faded_quad(&scene, is_blue).expect("the label renders in the outer region");
    assert!((layer.opacity - 0.5).abs() < 1e-6);
    let label_a1 = label.style.opacity;
    assert!(
        (label_a1 - label_a0 * 0.5).abs() < 1e-4,
        "inner fade lands on the quad opacity within the layer: {label_a0} -> {label_a1}"
    );
    assert!(
        (layer.opacity * label_a1 - label_a0 * 0.25).abs() < 1e-4,
        "effective nested product is still 0.25"
    );
}

#[test]
fn node_transform_opacity_cascades_to_child_text() {
    // Toasts are mostly text — prove text alpha fades with the subtree too.
    let root = View::new()
        .key("card")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::RED),
        )
        .child(
            View::new()
                .key("label")
                .text("Hi")
                .style(Style::new().width(100.0).height(50.0)),
        );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    fn effective_text_alpha(scene: &crate::layout::SceneOutput) -> f32 {
        composited_text_alpha(scene, scene.text.first().expect("expected one text item"))
    }
    let text_a0 = effective_text_alpha(&gen_scene(&mut tree));

    assert!(tree.set_node_transform_by_key(
        "card",
        NodeTransform {
            opacity: 0.4,
            ..Default::default()
        },
    ));

    let text_a1 = effective_text_alpha(&gen_scene(&mut tree));

    assert!(
        (text_a1 - text_a0 * 0.4).abs() < 1e-4,
        "child text inherits parent opacity: {text_a0} -> {text_a1}"
    );
}

#[test]
fn node_transform_opacity_does_not_gate_hit_test() {
    // CSS parity: opacity:0 is still hittable (≠ pointer-events:none).
    let root = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(100.0));
    let box_id = root.id();
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert_eq!(tree.node_at(50.0, 50.0), Some(box_id));

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            opacity: 0.0,
            ..Default::default()
        },
    ));

    assert_eq!(
        tree.node_at(50.0, 50.0),
        Some(box_id),
        "a fully transparent view is still hittable"
    );
}

#[test]
fn node_transform_offset_moves_hit_region() {
    let root = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(100.0));
    let box_id = root.id();
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert_eq!(tree.node_at(50.0, 50.0), Some(box_id));
    assert_eq!(tree.node_at(150.0, 150.0), None);

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            offset: (100.0, 100.0),
            ..Default::default()
        },
    ));

    assert_eq!(
        tree.node_at(50.0, 50.0),
        None,
        "the view moved out from under (50, 50)"
    );
    assert_eq!(
        tree.node_at(150.0, 150.0),
        Some(box_id),
        "hit lands at the rendered (offset) position"
    );
}

#[test]
fn node_transform_scale_scales_hit_region() {
    let root = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(100.0));
    let box_id = root.id();
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert_eq!(tree.node_at(150.0, 150.0), None);

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            scale: 2.0,
            ..Default::default()
        },
    ));

    assert_eq!(
        tree.node_at(150.0, 150.0),
        Some(box_id),
        "scaled-up view now covers (150, 150)"
    );
}

#[test]
fn get_bounds_ignores_node_transform() {
    // The FLIP invariant: bounds stay in layout space, so an in-flight glide's
    // transient offset never feeds back into move detection.
    let root = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let box_id = root.id();
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            offset: (50.0, 50.0),
            scale: 2.0,
            opacity: 0.5,
        },
    ));

    let b = tree.get_bounds(box_id).expect("bounds");
    assert_eq!(
        (b.x, b.y, b.width, b.height),
        (0.0, 0.0, 100.0, 100.0),
        "get_bounds is layout-space, unaffected by NodeTransform"
    );
}

#[test]
fn node_transform_persists_across_set_root() {
    let root = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            offset: (30.0, 40.0),
            ..Default::default()
        },
    ));

    // Rebuild with a fresh view (new ViewId) under the same key.
    let root2 = View::new().key("box").style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    tree.set_root(root2).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let new_id = tree.find_view_by_key("box").expect("key resolves");
    let nt = tree
        .get_node_transform(new_id)
        .expect("transform persisted by key across rebuild");
    assert_eq!(nt.offset, (30.0, 40.0));

    let q = nt_quad(&gen_scene(&mut tree), is_red);
    assert_eq!(
        [q.position[0], q.position[1]],
        [30.0, 40.0],
        "persisted transform still renders at the offset"
    );
}

#[test]
fn node_transform_dropped_when_key_absent_after_set_root() {
    let root = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.set_node_transform_by_key("box", NodeTransform::default()));
    assert!(!tree.node_transforms.is_empty());

    // Rebuild without the "box" key.
    tree.set_root(View::new().key("other")).unwrap();

    assert!(tree.find_view_by_key("box").is_none());
    assert!(
        tree.node_transforms.is_empty(),
        "a transform for a vanished key must not leak onto another node"
    );
}

#[test]
fn clear_node_transform_by_key_removes_it() {
    let root = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(100.0));
    let box_id = root.id();
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.set_node_transform_by_key(
        "box",
        NodeTransform {
            offset: (10.0, 10.0),
            ..Default::default()
        },
    ));
    assert!(tree.get_node_transform(box_id).is_some());

    assert!(tree.clear_node_transform_by_key("box"));
    assert!(tree.get_node_transform(box_id).is_none());
}

#[test]
fn node_transform_by_key_returns_false_for_unknown_key() {
    let root = View::new()
        .key("box")
        .style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(!tree.set_node_transform_by_key("nope", NodeTransform::default()));
    assert!(!tree.clear_node_transform_by_key("nope"));
}
