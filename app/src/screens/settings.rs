//! Settings, Wi-Fi and About.
use super::*;
use rosie_ui::icons::Icon;

fn section(title: &str) -> E {
    padding((XL + 12, MARGIN, S, MARGIN), label(title, TITLE).el()).el()
}

fn slider_block(name: &str, value: u8, ic: Icon, mk: fn(u8) -> Msg) -> E {
    let head = row(vec![label(name, BODY).el()]).spacer().push(label(percent(value as f32 / 100.0), BODY.color(INK_2)).el());
    column(vec![head.el(), slider(value, 5, mk).icons(ic, ic).el()]).gap(S).padding((M, MARGIN, S, MARGIN)).el()
}

pub fn view(app: &mut App) -> E {
    let wifi_text = if !app.wifi_on {
        "Off".to_string()
    } else {
        app.connected.and_then(|i| app.networks.get(i)).map(|n| n.name.to_string()).unwrap_or_else(|| "On".to_string())
    };
    let wifi_trailing = row(vec![label(wifi_text, BODY.color(INK_2)).el(), icon(Icon::ChevronRight).size(32).grey(INK_2).el()]).gap(S);
    let refresh = match app.full_every() {
        0 => "never".to_string(),
        n => format!("{n} pages"),
    };

    let body = column(vec![
        header("Settings").el(),
        section("Frontlight"),
        list_row("Light").trailing(Trailing::Toggle(app.light_on)).on_tap(Msg::ToggleLight).el(),
        slider_block("Brightness", app.brightness, Icon::Sun, Msg::Brightness),
        slider_block("Warmth", app.warmth, Icon::Warmth, Msg::Warmth),
        section("Connections"),
        list_row("Wi-Fi").trailing(Trailing::El(wifi_trailing.el())).on_tap(Msg::OpenWifi).no_divider().el(),
        section("Display"),
        list_row("Full refresh every").trailing(Trailing::Text(refresh)).on_tap(Msg::CycleFull).no_divider().el(),
        section("Device"),
        list_row("About").trailing(Trailing::Chevron).on_tap(Msg::OpenAbout).no_divider().el(),
    ]);
    frame(app, body.el(), Some(Tab::Settings), false)
}

pub fn wifi_view(app: &mut App) -> E {
    let mut col = column(vec![
        header("Wi-Fi").back(Msg::Back).el(),
        gap(S as u32),
        list_row("Wi-Fi").trailing(Trailing::Toggle(app.wifi_on)).on_tap(Msg::ToggleWifi).el(),
    ]);
    if app.wifi_on {
        col = col.push(section("Networks"));
        let n = app.networks.len();
        for (i, net) in app.networks.iter().enumerate() {
            let sub = if app.connected == Some(i) {
                "Connected"
            } else if net.saved {
                "Saved"
            } else if net.secured {
                "Secured"
            } else {
                "Open"
            };
            let mut r = list_row(net.name).subtitle(sub).leading(icon(Icon::Wifi).el()).on_tap(Msg::Connect(i));
            if app.connected == Some(i) {
                r = r.trailing(Trailing::El(icon(Icon::Check).el()));
            }
            if i + 1 == n {
                r = r.no_divider();
            }
            col = col.push(r.el());
        }
    }
    frame(app, col.el(), None, false)
}

pub fn about_view(app: &mut App) -> E {
    let body = column(vec![
        header("About").back(Msg::Back).el(),
        gap(S as u32),
        list_row("Rosie").subtitle(format!("Version {}", env!("CARGO_PKG_VERSION"))).el(),
        list_row("System").subtitle("eros on PocketBook InkPad Lite").el(),
        list_row("Storage").subtitle("2.1 GB free of 7.4 GB").no_divider().el(),
        section("Licenses"),
        list_row("Rosie").subtitle("AGPL-3.0-or-later").el(),
        list_row("Inter and Literata").subtitle("SIL Open Font License 1.1").no_divider().el(),
    ]);
    frame(app, body.el(), None, false)
}
