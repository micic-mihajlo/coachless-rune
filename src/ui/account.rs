//! Signing in to Coachless, and the signed-in account.

use rune::{Color, El, Icon, TextEdit, Tx, col, el, row, text, text_input};

use super::parts::Ctx;
use super::picker::dialog;
use super::theme::{Palette, button, icon_button, pressable, primary_button, ty};
use super::{SignIn, State, close_account, sign_in, sign_out};
use crate::assets::{icons, ui_icon_el};

const SITE: &str = "https://coachless.gg";

pub fn view(c: &Ctx) -> El {
    let content = match c.s.account.email() {
        Some(email) => signed_in(c, email),
        None => form(c),
    };
    dialog("account", 420.0, &c.p, close_account, content.padding(26.0))
}

fn header(title: &str, p: &Palette) -> El {
    row()
        .w_full()
        .items_center()
        .justify_between()
        .child(text(title).font(ty::TITLE).color(p.text))
        .child(icon_button("close-account", &icons::CLOSE, "Close", p, close_account))
}

fn form(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let checking = s.sign_in == SignIn::Checking;
    let remember = pressable(row().key("remember").py(4.0).gap(9.0).items_center().radius(6.0), p, |s: &mut State| {
        s.remember = !s.remember;
    })
    .role("checkbox")
    .hover(Color::TRANSPARENT)
    .press_scale(1.0)
    .checked(s.remember)
    .child(
        el().size(18.0, 18.0)
            .radius(5.0)
            .center()
            .fill(if s.remember { p.text } else { Color::srgba(0xFFFFFF0D) })
            .border(1.0, if s.remember { p.text } else { p.faint })
            .children(s.remember.then(|| ui_icon_el(&icons::CHECK, 12.0, p.ink))),
    )
    .child(text("Keep me signed in").font(ty::LABEL).color(p.text));

    let mut out = col()
        .gap(18.0)
        .child(header("Sign in to Coachless", p))
        .child(
            text("With Coachless Pro you get matchup stats, skill orders and combined patches.")
                .font(ty::BODY)
                .color(p.muted)
                .wrap(),
        )
        .child(field("Email", input("email", &s.email_edit, p, |s| &mut s.email_edit).autofocus(), p))
        .child(field("Password", input("password", &s.password_edit, p, |s| &mut s.password_edit).secure(), p))
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(remember)
                .child(link("forgot", "Forgot password?", "/login-area/reset-password", p)),
        );
    if let SignIn::Failed(why) = &s.sign_in {
        out = out.child(status(&icons::ALERT, p.bad, why, p));
    }
    out.child(
        primary_button("sign-in", None, if checking { "Signing in" } else { "Sign in" }, p, sign_in)
            .w_full()
            .h(42.0)
            .disabled(checking),
    )
    .child(
        row()
            .w_full()
            .items_center()
            .justify_between()
            .child(text("Your password is never saved.").font(ty::LABEL).color(p.faint))
            .child(link("register", "Create account", "/login-area/register", p)),
    )
}

fn signed_in(c: &Ctx, email: &str) -> El {
    let p = &c.p;
    let pro = c.s.account.has_pro();
    let plan = if pro {
        status(&icons::CHECK, p.good, "Coachless Pro is on. Every stat is unlocked.", p)
    } else {
        status(&icons::ALERT, p.muted, "This account doesn't have Pro, so Pro stats stay locked.", p)
    };
    col()
        .gap(20.0)
        .child(header("Your account", p))
        .child(
            row()
                .w_full()
                .gap(13.0)
                .items_center()
                .child(avatar(email, 42.0, p))
                .child(text(email).font(ty::HEADING).color(p.text).truncate().shrink()),
        )
        .child(plan)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(button("sign-out", None, "Sign out", p, sign_out))
                .children((!pro).then(|| link("plans", "See Pro plans", "/premium", p))),
        )
}

/// The account's initial, here and in the titlebar.
pub fn avatar(email: &str, size: f32, p: &Palette) -> El {
    let initial: String = email.chars().next().into_iter().flat_map(char::to_uppercase).collect();
    el().size(size, size)
        .shrink_by(0.0)
        .radius(size / 2.0)
        .center()
        .fill(p.tint.alpha(0.24))
        .child(text(initial).font(if size > 32.0 { ty::HEADING } else { ty::LABEL_STRONG }).color(p.text))
}

fn status(icon: &'static Icon, color: Color, message: &str, p: &Palette) -> El {
    row()
        .role("status")
        .w_full()
        .gap(9.0)
        .items_center()
        .child(ui_icon_el(icon, 15.0, color))
        .child(text(message).font(ty::BODY).color(p.text).wrap().shrink())
}

fn link(key: &str, label: &str, path: &'static str, p: &Palette) -> El {
    pressable(row().key(key).h(28.0).px(6.0).items_center().radius(7.0), p, move |s: &mut State, tx: &mut Tx| {
        if tx.open_url(&format!("{SITE}{path}")).is_err() {
            s.say("Couldn't open your browser.", false);
        }
    })
    .role("link")
    .child(text(label).font(ty::LABEL_STRONG).color(p.muted))
}

fn input(key: &str, edit: &TextEdit, p: &Palette, lens: fn(&mut State) -> &mut TextEdit) -> El {
    text_input(edit, ty::BODY)
        .key(key)
        // Without this, Return adds a line break to a masked field instead of submitting.
        .single_line()
        .color(p.text)
        .grow(1.0)
        .shrink()
        .on_edit(lens)
        .on_submit(|s: &mut State, _| sign_in(s))
}

fn field(label: &str, input: El, p: &Palette) -> El {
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
                .child(input.label(label)),
        )
}
