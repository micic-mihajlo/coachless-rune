//! Coachless Pro session. Credentials are masked, checked before use, and never written to disk.

use rune::{Color, El, TextEdit, col, row, text, text_input};

use super::parts::Ctx;
use super::picker::dialog;
use super::theme::{Palette, button, icon_button, primary_button, ty};
use super::{Session, State, check_session, end_session};
use crate::assets::{icons, ui_icon_el};

pub fn view(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let signed_in = matches!(s.session, Session::Active | Session::FromEnv);
    let checking = s.session == Session::Checking;
    let header = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(text("Coachless Pro").font(ty::TITLE).color(p.text))
        .child(icon_button("close-settings", &icons::CLOSE, "Close", p, |s: &mut State| s.settings_open = false));
    let mut content = col()
        .padding(26.0)
        .gap(18.0)
        .child(header)
        .child(
            text("Use your own Pro subscription for matchup stats, skill orders and combined patches.")
                .font(ty::BODY)
                .color(p.muted)
                .wrap(),
        );
    let status = match &s.session {
        Session::Active => Some((&icons::CHECK, p.good, "Your session is active until you close the app.")),
        Session::FromEnv => Some((&icons::CHECK, p.good, "Using the session from your environment or .env file.")),
        Session::Rejected(why) => Some((&icons::ALERT, p.bad, why.as_str())),
        Session::None | Session::Checking => None,
    };
    if !signed_in {
        content = content
            .child(field("cookie", "Session cookie", &s.cookie_edit, "Cookie header from coachless.gg", p, |s| &mut s.cookie_edit))
            .child(field("auth-header", "Authorization header", &s.header_edit, "Bearer token, if you use one", p, |s| &mut s.header_edit));
    }
    if let Some((icon, color, message)) = status {
        content = content.child(
            row()
                .role("status")
                .w_full()
                .gap(9.0)
                .items_center()
                .child(ui_icon_el(icon, 15.0, color))
                .child(text(message).font(ty::BODY).color(p.text).wrap().shrink()),
        );
    }
    let actions = row().gap(8.0).child(if signed_in {
        button("end-session", None, "Forget session", p, end_session)
    } else {
        primary_button("use-session", None, if checking { "Checking" } else { "Use this session" }, p, check_session)
            .disabled(checking)
    });
    content = content.child(
        row()
            .w_full()
            .pt(4.0)
            .gap(20.0)
            .items_center()
            .justify_between()
            .child(
                text("Kept in memory only. Closing the app forgets it.")
                    .font(ty::LABEL)
                    .color(p.faint)
                    .wrap()
                    .shrink(),
            )
            .child(actions),
    );
    dialog("settings", 500.0, p, |s| s.settings_open = false, content)
}

fn field(
    key: &str,
    label: &str,
    edit: &TextEdit,
    placeholder: &str,
    p: &Palette,
    lens: fn(&mut State) -> &mut TextEdit,
) -> El {
    col()
        .w_full()
        .gap(7.0)
        .child(text(label).font(ty::LABEL_STRONG).color(p.text))
        .child(
            row()
                .w_full()
                .h(42.0)
                .px(13.0)
                .items_center()
                .radius(12.0)
                .fill(Color::srgba(0xFFFFFF0D))
                .border(1.0, p.line)
                .child(
                    text_input(edit, ty::BODY)
                        .key(key)
                        .label(label)
                        .placeholder(placeholder, p.faint)
                        .color(p.text)
                        .grow(1.0)
                        .shrink()
                        .secure()
                        .on_edit(lens)
                        .on_submit(|s: &mut State, _| check_session(s)),
                ),
        )
}
