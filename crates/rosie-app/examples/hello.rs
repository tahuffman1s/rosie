//! A counter: - / + buttons, a label, Close. Run on the computer:
//! `ROSIE_PLATFORM=sim ROSIE_SIM_OUT=/tmp/hello.png ROSIE_SIM_SCRIPT=script.txt cargo run -p rosie-app --example hello`

use rosie_app::rosie_ui::icons::Icon;
use rosie_app::rosie_ui::refresh::Change;
use rosie_app::rosie_ui::theme::*;
use rosie_app::rosie_ui::widget::*;
use rosie_app::{app_frame, run, Ctx, Flow, RosieApp};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    Inc,
    Dec,
    Close,
}

#[derive(Default)]
pub struct Hello {
    pub count: i32,
}

impl RosieApp for Hello {
    type Msg = Msg;

    fn view(&mut self, cx: &Ctx) -> El<Msg> {
        let body = column(vec![
            label(format!("Count: {}", self.count), HEADLINE).center().el(),
            row(vec![]).gap(L)
                .flex(1, secondary("", Msg::Dec).icon(Icon::Minus).el())
                .flex(1, primary("", Msg::Inc).icon(Icon::Plus).el())
                .el(),
            quiet("Close", Msg::Close).el(),
        ])
        .gap(XL)
        .padding(Insets::xy(MARGIN, XXL));
        app_frame(cx, "Hello", Msg::Close, body.el())
    }

    fn update(&mut self, msg: Msg, _cx: &mut Ctx) -> Flow {
        match msg {
            Msg::Inc => self.count += 1,
            Msg::Dec => self.count -= 1,
            Msg::Close => return Flow::Exit(0),
        }
        Flow::Redraw(Change::Content)
    }
}

fn main() {
    run(Hello::default())
}
