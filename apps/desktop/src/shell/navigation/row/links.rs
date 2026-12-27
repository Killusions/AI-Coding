use crate::App;
use opencode_ui::{palette::Pal, style::{Dot, dot_color}};
use rune::{Color, El, Icon, Tx, icon, row, text};

macro_rules! glyph {
    ($id:ident, $path:literal) => {
        static $id: Icon = Icon { name: concat!("forge-", stringify!($id)), view: 24.0,
            body: concat!(r#"<path stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" d=""#, $path, r#""/>"#) };
    };
}
glyph!(
    ISSUE,
    "M22 12a10 10 0 1 1-20 0a10 10 0 1 1 20 0M13 12a1 1 0 1 1-2 0a1 1 0 1 1 2 0"
);
glyph!(
    COMPLETE,
    "M22 12a10 10 0 1 1-20 0a10 10 0 1 1 20 0M8 12l3 3 5-6"
);
glyph!(CLOSED, "M22 12a10 10 0 1 1-20 0a10 10 0 1 1 20 0M5 19L19 5");
glyph!(
    PULL,
    "M6 8v13M9 5a3 3 0 1 1-6 0a3 3 0 1 1 6 0M13 5h2q3 0 3 3v8M15 2l-3 3 3 3M21 19a3 3 0 1 1-6 0a3 3 0 1 1 6 0"
);
glyph!(
    DRAFT,
    "M6 8v13M9 5a3 3 0 1 1-6 0a3 3 0 1 1 6 0M18 3v1m0 4v1m0 4v1M21 19a3 3 0 1 1-6 0a3 3 0 1 1 6 0"
);
glyph!(
    MERGE,
    "M6 8v13M9 5a3 3 0 1 1-6 0a3 3 0 1 1 6 0M6 8q1 8 10 8M22 16a3 3 0 1 1-6 0a3 3 0 1 1 6 0"
);
glyph!(
    REJECT,
    "M6 8v13M9 5a3 3 0 1 1-6 0a3 3 0 1 1 6 0M14 3l7 7m-7 0 7-7M21 19a3 3 0 1 1-6 0a3 3 0 1 1 6 0"
);
glyph!(CLOCK, "M22 12a10 10 0 1 1-20 0a10 10 0 1 1 20 0M12 6v6l4 2");
glyph!(
    EYE,
    "M2 12Q12-3 22 12Q12 27 2 12M15 12a3 3 0 1 1-6 0a3 3 0 1 1 6 0"
);

pub(crate) fn local(server: &opencode_kit::servers::ServerKey) -> bool {
    server.is_sidecar()
        || crate::servers::runtime::with_runtime_listed(|listed, _| {
            listed.iter().any(|item| &item.key == server && item.server.is_local())
        })
}

pub(crate) fn version() -> u64 {
    use crate::plugin_host::services::store::store_version;
    store_version("forge", "links").wrapping_add(store_version("forge", "watches"))
        .wrapping_add(crate::servers::runtime::version())
}

#[derive(serde::Deserialize)]
struct Watch<'a> {
    sid: &'a str,
    phase: &'a str,
    until: Option<&'a str>,
    started: i64,
}

pub(crate) fn watching(p: &Pal, id: &str, now: i64, working: bool) -> Option<El> {
    let raw = crate::plugin_host::stores::text("forge", "plugin.forge", "watches")?;
    if !raw.contains(id) {
        return None;
    }
    let watches: Vec<Watch<'_>> = serde_json::from_str(&raw).ok()?;
    let w = watches
        .iter()
        .filter(|w| w.sid == id)
        .min_by_key(|w| match w.phase {
            "retrying" => 0,
            "CI pending" | "starting" => 1,
            _ if w.until == Some("merged") => 2,
            _ => 3,
        })?;
    let (label, ink) = match w.phase {
        _ if working => ("Working", p.accent),
        "retrying" => ("Retrying", p.warning),
        "CI pending" | "starting" | "awaiting reviewer" | "delivering" => ("Waiting", p.muted),
        "CI approval" => ("Approval", p.warning),
        _ if w.until == Some("merged") => ("Waiting", p.muted),
        _ => ("Watching", p.accent),
    };
    let elapsed = (now - w.started).max(0) / 60000;
    let title = if label == "Waiting" && elapsed > 0 {
        format!("Waiting {elapsed}m")
    } else {
        label.to_owned()
    };
    Some(
        row()
            .gap(4.0)
            .center_y()
            .help(format!(
                "Watching until {} · {}",
                w.until.unwrap_or("checks"),
                w.phase
            ))
            .child(icon(&EYE, 14.0).color(ink))
            .child(text(title).font(super::SUB_META).color(ink)),
    )
}

pub(super) fn activity(p: &Pal, sr: &super::SessionRow, manual: bool, now: i64) -> Option<El> {
    use super::Status;
    let info = &sr.session;
    let (label, ink, glyph) = match sr.status {
        Status::Approval => ("Approval", p.warning, None),
        Status::Question => ("Input", p.warning, None),
        Status::Failed => ("Failed", p.danger, None),
        Status::Working => {
            let watch = local(&info.server)
                .then(|| watching(p, &info.id, now, true))
                .flatten();
            ("Working", rune::Color::srgb(if p.dark { 0x5bb9ff } else { 0x006cb7 }), watch.map(|_| &EYE))
        }
        Status::Unread if manual => ("Unread", dot_color(p, Dot::Unread), None),
        _ if info.running_children > 0 => ("Waiting", p.muted, Some(&CLOCK)),
        _ => {
            if local(&info.server)
                && let Some(watch) = watching(p, &info.id, now, false)
            {
                return Some(watch);
            }
            if sr.status != Status::Unread {
                return None;
            }
            ("Done", rune::Color::srgb(if p.dark { 0xa9b7f3 } else { 0x4d579f }), Some(&COMPLETE))
        }
    };
    let elapsed = (now - info.run_since.unwrap_or(now)).max(0) / 60000;
    let title = if elapsed > 0 {
        format!("{label} {elapsed}m")
    } else {
        label.to_owned()
    };
    Some(
        row()
            .gap(3.0)
            .center_y()
            .children(glyph.map(|g| icon(g, 13.0).color(ink)))
            .child(text(title).font(super::SUB_META).color(ink)),
    )
}

#[derive(serde::Deserialize)]
struct Link<'a> {
    sid: &'a str,
    url: &'a str,
    phase: &'a str,
    issue: bool,
    ci: Option<&'a str>,
    reason: Option<&'a str>,
}

pub(crate) fn badges(p: &Pal, server: &opencode_kit::servers::ServerKey, id: &str) -> Option<El> {
    const BADGE_FONT: rune::TextStyle = rune::TextStyle::new(11.0, 500.0).lh(14.0).features("'tnum' 1");
    let pill = || row().h(16.0).px(4.0).center_y().radius(5.0).fill(p.muted.alpha(0.09)).hover(p.hover);
    let raw = crate::plugin_host::stores::text("forge", "plugin.forge", "links")?;
    if !raw.contains(id) {
        return None;
    }
    let links: Vec<Link<'_>> = serde_json::from_str(&raw).ok()?;
    let mut items = Vec::new();
    for link in links.iter().filter(|l| l.sid == id) {
        let Some((_, number)) = link.url.rsplit_once('/') else {
            continue;
        };
        if number.parse::<u64>().is_err() {
            continue;
        }
        let Some((host, _)) = link
            .url
            .strip_prefix("https://")
            .and_then(|url| url.split_once('/'))
        else {
            continue;
        };
        let Some(service) = crate::plugin_host::stores::forge_hosts().get(host) else {
            continue;
        };
        let prefix = if link.issue || service == "GitHub" {
            "#"
        } else {
            "!"
        };
        let violet = Color::srgb(if p.dark { 0xb2a0e9 } else { 0x694eb1 });
        let base = if link.issue { &ISSUE } else { &PULL };
        let (glyph, color) = match link.phase {
            "merged" => (&MERGE, violet),
            "closed" if link.issue && matches!(link.reason, Some("NOT_PLANNED" | "DUPLICATE")) => {
                (&CLOSED, p.muted)
            }
            "closed" if link.issue => (&COMPLETE, violet),
            "closed" => (&REJECT, p.danger),
            "open" => (base, p.success),
            "draft" => (&DRAFT, p.muted),
            "unavailable" => (base, p.faint),
            _ => (base, p.info),
        };
        let check = match (link.phase, link.ci) {
            ("open" | "draft", Some("failed" | "canceled")) => Some((&REJECT, p.danger)),
            ("open" | "draft", Some("passed")) => Some((&COMPLETE, p.success)),
            ("open" | "draft", Some("pending" | "approval")) => Some((&CLOCK, p.info)),
            _ => None,
        };
        let url = link.url.to_owned();
        let label = format!("{prefix}{number}");
        let mut help = format!("{url} · {}", link.phase);
        if let Some(ci) = link.ci {
            help.push_str(&format!(" · CI {ci}"));
        }
        items.push(
            pill()
                .key(url.clone())
                .gap(3.0)
                .role("link")
                .label(help.clone())
                .help(help)
                .child(icon(glyph, 12.0).color(color))
                .child(text(label).font(BADGE_FONT).color(p.muted))
                .children(check.map(|(g, ink)| icon(g, 11.0).color(ink)))
                .on_press(move |_: &mut App, tx: &mut Tx| {
                    crate::open_in::open_external(tx, &url);
                }),
        );
    }
    if items.is_empty() {
        return None;
    }
    if items.len() > 2 {
        let server = server.clone();
        let sid = id.to_owned();
        let extra = items.len() - 2;
        items.truncate(2);
        items.push(
            pill()
                .key("more-links")
                .role("button")
                .label(format!("Show {extra} more linked items"))
                .help("Linked items")
                .child(text(format!("+{extra}")).font(BADGE_FONT).color(p.muted))
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    use crate::session_menu::SessionMenuHost as _;
                    s.open_session(&server, &sid, tx);
                    let key = crate::panels::panel_key("forge", "linked-items");
                    crate::panels::PanelsHost::on_side_tab_selected(s, &key);
                    s.show_pane_tab(tx, |s| {
                        s.show_side_tab(&sid, &key, Some(crate::panels::SessionPane::Side));
                    });
                }),
        );
    }
    Some(
        row()
            .key("linked-items")
            .h(16.0)
            .center_y()
            .gap(4.0)
            .children(items),
    )
}
