//! Project icons (`project-icon`) in this app's palette: soft candy dome tiles.

use opencode_kit::model::Project;
use project_icon::{Finish, Look, Palette, Style};
use rune::{Color, Cx, El, Icon, TextStyle, el, icon, text};
use unicode_normalization::UnicodeNormalization;

use crate::App;
use crate::palette::Pal;

#[cfg(all(not(target_arch = "wasm32"), feature = "stories"))]
mod stories;

pub fn palette(p: &Pal) -> Palette {
    Palette {
        dark: p.dark,
        forced: p.forced,
        avatars: p.avatars,
        fg: p.avatar_fg,
        ink: p.text,
        bg: p.bg_base,
        tile: p.layer3,
        ring: if p.forced { p.q.border_strong } else { p.ring },
    }
}

/// Before a frame: images and SVGs rasterize for the screen and zoom, in soft candy.
pub fn prepare(s: &App, cx: &Cx<App>) {
    s.appearance_state.icons.set_scale(cx.env().scale);
    s.appearance_state.icons.set_look(Look::style(Style::Desktop));
    s.appearance_state.icons.set_finish(Finish::Dome);
}

/// A project's 16 pt icon, or its letter tile for `name` when the project isn't known.
pub fn badge(s: &App, p: &Pal, project: Option<&Project>, name: &str) -> El {
    badge_at(s, p, project, name, 16.0)
}

/// [`badge`] at `size` pt.
pub fn badge_at(s: &App, p: &Pal, project: Option<&Project>, name: &str, size: f32) -> El {
    if let Some(image) = project.and_then(|x| s.appearance_state.icons.image(&palette(p), x, size)) {
        return image;
    }
    let name = name.nfkc().collect::<String>();
    let name = name.trim();
    if name == "No project" {
        static CHAT: Icon = Icon { name: "chat-dashed", view: 24.0, body: r#"<path d="M8 21H3V6Q3 3 6 3H18Q21 3 21 6V15Q21 18 18 18H11Z" stroke="currentColor" stroke-width="2" stroke-dasharray="4 3" fill="none"/>"# };
        return icon(&CHAT, size).color(p.muted);
    }
    let mut words = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    let word = words.next().unwrap_or("PR");
    let mut letters = word.chars();
    let first = letters.next().unwrap_or('P');
    let second = letters.find(|c| c.is_numeric()).or_else(|| words.next_back()?.chars().next()).or_else(|| word.chars().next_back()).unwrap_or(first);
    let initials: String = [first, second].into_iter().flat_map(char::to_uppercase).take(2).collect();
    let colors = if p.dark {
        [0x9ca3af,0xf87171,0xfb923c,0xfbbf24,0xfacc15,0xa3e635,0x4ade80,0x34d399,0x2dd4bf,0x22d3ee,0x38bdf8,0x60a5fa,0x818cf8,0xa78bfa,0xc084fc,0xe879f9,0xf472b6,0xfb7185]
    } else {
        [0x4b5563,0xdc2626,0xea580c,0xd97706,0xca8a04,0x65a30d,0x16a34a,0x059669,0x0d9488,0x0891b2,0x0284c7,0x2563eb,0x4f46e5,0x7c3aed,0x9333ea,0xc026d3,0xdb2777,0xe11d48]
    };
    let seed = if name.is_empty() { "project" } else { name };
    let index = seed.to_lowercase().chars().fold(0, |i, c| (i * 31 + c as usize) % colors.len());
    let ink = if p.forced { p.text } else { Color::srgb(colors[index]) };
    el().size(size, size).center().radius(size * 0.25).fill(ink.alpha(0.14))
        .child(text(initials).font(TextStyle::new(size * 8.25 / 16.0, 700.0).mono().lh(size)).color(ink))
}

pub fn terminal() -> El {
    static TERMINASTE: Icon = Icon { name: "terminaste", view: 512.0, body: include_str!("terminaste.svg") };
    icon(&TERMINASTE, 20.0).label("Terminaste")
}

/// [`badge`] for a tab avatar, with an optional `1..=9` shortcut number revealed while Mod is held (#63089).
pub fn tab_badge(s: &App, p: &Pal, project: Option<&Project>, name: &str, shortcut: Option<usize>, show_hints: bool) -> El {
    if !show_hints || shortcut.is_none() {
        return badge(s, p, project, name);
    }
    let pal = palette(p);
    let label = shortcut.map(|n| n.to_string());
    match project {
        Some(x) => s.appearance_state.icons.view_with_label(&pal, x, 16.0, label.as_deref(), show_hints),
        None => s.appearance_state.icons.view_with_label(&pal, project_icon::Project::named(name), 16.0, label.as_deref(), show_hints),
    }
}

/// Crisp `1..=9` shortcut keycap for tabs without a project (such as unsent drafts) while Mod is held.
pub fn shortcut_badge(p: &Pal, shortcut: usize) -> El {
    project_icon::shortcut(&palette(p), &shortcut.to_string(), 16.0)
}

/// A session row's avatar (`SessionTabAvatarView`): the project's badge, the open-tab bar 6 before
/// it when `open`, and the unread dot on its corner when `unread`, cut clear of the badge.
pub fn session_avatar(s: &App, p: &Pal, project: Option<&Project>, name: &str, open: bool, unread: bool) -> El {
    let face = if unread {
        let project = project.map(Into::into).unwrap_or_else(|| project_icon::Project::named(name));
        s.appearance_state.icons.unread_face(&palette(p), project)
    } else { badge(s, p, project, name) };
    let mut avatar = el().key("badge").size(16.0, 16.0).a11y_hidden().child(face);
    if open {
        // `h-3 w-0.5 rounded-[2px] bg-v2-background-bg-layer-04`, 6 before the avatar, centred.
        avatar = avatar.child(el().key("open").absolute(-6.0, 2.0).size(2.0, 12.0).radius(2.0).fill(p.q.layer4));
    }
    if unread {
        // `project-avatar.css:122-133`: a 6 pt `bg-accent` dot centred on the corner.
        // The corner is the physical top right in either direction, as the cutout's.
        avatar = avatar.child(el().key("unread").absolute(13.0, -3.0).size(6.0, 6.0).radius(3.0).fill(p.bg_accent).unmirrored());
    }
    avatar
}
