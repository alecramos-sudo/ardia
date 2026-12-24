use std::{cell::Cell, rc::Rc};

use crate::{
    Context, CursorStyle, ExternalPaths, FileDropEvent, Hsla, InteractiveElement as _, IntoElement,
    Modifiers, MouseButton, ParentElement as _, Pixels, Point, Render,
    StatefulInteractiveElement as _, Styled as _, TestAppContext, VisualTestContext, Window, blue,
    div, green, point, px, red,
};

const PRESSED_SCALE: f32 = 0.5;
const TILE: f32 = 100.;

struct PressTargets {
    clicks: Rc<Cell<usize>>,
}

impl Render for PressTargets {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let clicks = self.clicks.clone();
        div().size_full().child(
            div()
                .id("press-parent")
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .w(px(TILE * 2.))
                .h(px(TILE))
                .group("press-group")
                .cursor_pointer()
                .on_click(move |_, _, _| clicks.set(clicks.get() + 1))
                .child(
                    div()
                        .id("active-only")
                        .absolute()
                        .left(px(0.))
                        .top(px(0.))
                        .size(px(TILE))
                        .bg(red())
                        .active(|style| style.scale(PRESSED_SCALE)),
                )
                .child(
                    div()
                        .id("group-active-only")
                        .absolute()
                        .left(px(TILE))
                        .top(px(0.))
                        .size(px(TILE))
                        .bg(blue())
                        .group_active("press-group", |style| style.scale(PRESSED_SCALE)),
                ),
        )
    }
}

fn painted_width(cx: &mut VisualTestContext, color: Hsla) -> f32 {
    cx.update(|window, _| {
        let scale_factor = window.scale_factor();
        let quads = window.painted_quads();
        let quad = quads
            .iter()
            .find(|quad| quad.background.as_solid() == Some(color))
            .unwrap_or_else(|| panic!("no quad painted in {color:?}"));
        quad.bounds.size.width.0 / scale_factor
    })
}

fn widths(cx: &mut VisualTestContext) -> (f32, f32) {
    (painted_width(cx, red()), painted_width(cx, blue()))
}

fn press(cx: &mut VisualTestContext, position: Point<Pixels>) {
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

fn release(cx: &mut VisualTestContext, position: Point<Pixels>) {
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

#[crate::test]
fn a_child_styled_only_by_active_or_group_active_shows_its_press(cx: &mut TestAppContext) {
    let clicks = Rc::new(Cell::new(0));
    let (_, cx) = cx.add_window_view({
        let clicks = clicks.clone();
        move |_, _| PressTargets { clicks }
    });
    cx.run_until_parked();
    let pressed = TILE * PRESSED_SCALE;
    assert_eq!(widths(cx), (TILE, TILE), "both tiles rest at full size");

    let on_active_only = point(px(TILE / 2.), px(TILE / 2.));
    press(cx, on_active_only);
    assert_eq!(
        widths(cx),
        (pressed, pressed),
        "the held tile takes its active style and the group press reaches its sibling"
    );
    assert_eq!(
        cx.update(|window, _| window.rendered_frame.cursor_style(window)),
        Some(CursorStyle::PointingHand),
        "a press-only child keeps its parent's cursor"
    );
    release(cx, on_active_only);
    assert_eq!(widths(cx), (TILE, TILE), "both tiles return on release");
    assert_eq!(
        clicks.get(),
        1,
        "a press-only child does not block its parent's click"
    );

    let on_group_active_only = point(px(TILE * 1.5), px(TILE / 2.));
    press(cx, on_group_active_only);
    assert_eq!(
        widths(cx),
        (TILE, pressed),
        "a tile's own active style waits for a press on that tile"
    );
    release(cx, on_group_active_only);
    assert_eq!(widths(cx), (TILE, TILE));
    assert_eq!(clicks.get(), 2);
}

struct DropZone;

impl Render for DropZone {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            div()
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .size(px(TILE))
                .group("drop-group")
                .on_drop(|_: &ExternalPaths, _, _| {})
                .child(
                    div()
                        .size_full()
                        .bg(red())
                        .group_drag_over::<ExternalPaths>("drop-group", |style| style.bg(green())),
                ),
        )
    }
}

fn painted_colors(cx: &mut VisualTestContext) -> Vec<Option<Hsla>> {
    cx.update(|window, _| {
        window
            .painted_quads()
            .iter()
            .map(|quad| quad.background.as_solid())
            .collect()
    })
}

#[crate::test]
fn a_child_styled_only_by_group_drag_over_shows_the_drag(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| DropZone);
    cx.run_until_parked();
    assert_eq!(painted_colors(cx), vec![Some(red())]);

    let inside = point(px(TILE / 2.), px(TILE / 2.));
    cx.simulate_event(FileDropEvent::Entered {
        position: inside,
        paths: ExternalPaths(
            [std::path::PathBuf::from("/tmp/dropped")]
                .into_iter()
                .collect(),
        ),
    });
    cx.run_until_parked();
    cx.simulate_event(FileDropEvent::Pending { position: inside });
    cx.run_until_parked();
    assert_eq!(
        painted_colors(cx),
        vec![Some(green())],
        "the group drag over reaches a child with no listener of its own"
    );

    cx.simulate_event(FileDropEvent::Exited);
    cx.run_until_parked();
    assert_eq!(painted_colors(cx), vec![Some(red())]);
}
