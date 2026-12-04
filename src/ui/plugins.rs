#[derive(Debug, Clone, PartialEq)]
pub enum PluginRequest {
    Toast {
        text: String,
        seconds: f64,
    },
    ActionShow {
        label: String,
        command: String,
        seconds: f64,
    },
    ActionHide,
    MenuAdd {
        id: String,
        title: String,
        command: String,
    },
    MenuRemove {
        id: String,
    },
    ButtonAdd {
        id: String,
        symbol: String,
        tooltip: String,
        command: String,
    },
    ButtonRemove {
        id: String,
    },
    Controls {
        visible: bool,
    },
    /// Opens Settings at a tab: `general`, `subtitles`, `translation` or
    /// `extensions`, which takes an extension id to show.
    Settings {
        tab: String,
        extension: String,
    },
}

pub const NAMESPACE: &str = "vega";

pub fn parse(args: &[String]) -> Option<PluginRequest> {
    let (ns, rest) = args.split_first()?;
    if ns != NAMESPACE {
        return None;
    }
    let arg = |i: usize| rest.get(i).cloned().unwrap_or_default();
    let secs = |i: usize, default: f64| rest.get(i).and_then(|s| s.parse::<f64>().ok()).unwrap_or(default);
    let req = match rest.first()?.as_str() {
        "toast" => PluginRequest::Toast { text: arg(1), seconds: secs(2, 2.5) },
        "action-show" => PluginRequest::ActionShow { label: arg(1), command: arg(2), seconds: secs(3, 0.0) },
        "action-hide" => PluginRequest::ActionHide,
        "menu-add" => PluginRequest::MenuAdd { id: arg(1), title: arg(2), command: arg(3) },
        "menu-remove" => PluginRequest::MenuRemove { id: arg(1) },
        "button-add" => PluginRequest::ButtonAdd { id: arg(1), symbol: arg(2), tooltip: arg(3), command: arg(4) },
        "button-remove" => PluginRequest::ButtonRemove { id: arg(1) },
        "controls" => PluginRequest::Controls { visible: arg(1) != "hide" },
        "settings" => PluginRequest::Settings { tab: arg(1), extension: arg(2) },
        _ => return None,
    };
    Some(req)
}
