//! The pointer held by a drag (`Pointer.Capture`): elements that hear the whole window's moves and releases while they
//! are drawn, where an element's own handlers only hear those over it.

use gpui::{canvas, Canvas, Context, DispatchPhase, MouseButton, MouseEvent, MouseMoveEvent, MouseUpEvent, Styled, Window};

/// Hears every pointer move in the window in `phase`. Draw it as a child of the view while the drag is on; a move with
/// the button up means that its release was heard nowhere.
pub fn on_move<V: 'static>(cx: &Context<V>, phase: DispatchPhase, handler: impl Fn(&mut V, &MouseMoveEvent, &mut Window, &mut Context<V>) + 'static) -> Canvas<()> {
    listener(cx, phase, handler)
}

/// Hears every release of the left button in the window in `phase`.
pub fn on_release<V: 'static>(cx: &Context<V>, phase: DispatchPhase, handler: impl Fn(&mut V, &MouseUpEvent, &mut Window, &mut Context<V>) + 'static) -> Canvas<()> {
    listener(cx, phase, move |v, e: &MouseUpEvent, window, cx| {
        if e.button == MouseButton::Left {
            handler(v, e, window, cx);
        }
    })
}

fn listener<V: 'static, E: MouseEvent>(cx: &Context<V>, phase: DispatchPhase, handler: impl Fn(&mut V, &E, &mut Window, &mut Context<V>) + 'static) -> Canvas<()> {
    let view = cx.entity().downgrade();
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            window.on_mouse_event(move |e: &E, now, window, cx| {
                if now == phase {
                    let _ = view.update(cx, |v, cx| handler(v, e, window, cx));
                }
            });
        },
    )
    .absolute()
    .size_0()
}
