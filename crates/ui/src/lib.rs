//! GPUI interface for unis.

use gpui_kit::base::StyledExt;
use gpui_kit::component::label::Label;
use gpui_kit::*;

struct Root;

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .child(Label::new("unis"))
    }
}

/// Start the GUI event loop.
pub fn run() {
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Root))
            .detach_and_log_err(cx);
    });
}
