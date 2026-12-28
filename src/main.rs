#![forbid(unsafe_code)]

mod coachless;
mod lcu;

use coachless::{
    BuildReport, DDragonData, FunBuildEntry, RankBracket, RecommendedBuild, Role, SpellDuo,
    TierEntry, WpaRune, fetch_builds, fetch_fun_builds, fetch_tier_list, load_metadata,
};
use lcu::{LcuState, poll_lcu};
use rune::tok::type_;
use rune::{
    App, AppSpec, Color, Cursor, Cx, El, Latest, ScrollSpec, TextEdit, Tx, col, el, row, text,
    text_input,
};
use rune_kit::{Button, ButtonVariant, ControlSize};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Builds,
    OffMeta,
    TierList,
    ChampSelect,
}

enum WorkerResult {
    Meta(Result<DDragonData, String>),
    Builds(Result<BuildReport, String>),
    TierList(Result<Vec<TierEntry>, String>),
    FunBuilds(Result<Vec<FunBuildEntry>, String>),
    Lcu(LcuState, Option<BuildReport>),
}

struct State {
    tab: Tab,
    rank: RankBracket,
    role: Role,
    fun_role: Role,
    tl_role: Role,
    off_meta_only: bool,
    champ_input: TextEdit,
    vs_input: TextEdit,
    dd: Option<DDragonData>,
    loading: bool,
    error: Option<String>,
    builds: Option<BuildReport>,
    tier_list: Vec<TierEntry>,
    fun_builds: Vec<FunBuildEntry>,
    roulette_idx: usize,
    roulette_pick: Option<usize>,
    lcu: LcuState,
    worker: Latest<WorkerResult>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            tab: Tab::Builds,
            rank: RankBracket::EmeraldPlus,
            role: Role::Bot,
            fun_role: Role::All,
            tl_role: Role::All,
            off_meta_only: false,
            champ_input: TextEdit::new("Kog'Maw"),
            vs_input: TextEdit::new("Draven"),
            dd: None,
            loading: true,
            error: None,
            builds: None,
            tier_list: Vec::new(),
            fun_builds: Vec::new(),
            roulette_idx: 0,
            roulette_pick: None,
            lcu: LcuState::default(),
            worker: Latest::default(),
        }
    }
}

// Linear-inspired obsidian palette (21ar/open-ui ref 2317348407)
struct Theme {
    bg: Color,
    surface1: Color,
    surface2: Color,
    surface3: Color,
    border: Color,
    border_strong: Color,
    text: Color,
    text_muted: Color,
    text_faint: Color,
    positive: Color,
    negative: Color,
    gold: Color,
    blue: Color,
}

fn palette() -> Theme {
    Theme {
        bg: Color::srgb(0x0A0A0C),
        surface1: Color::srgb(0x111114),
        surface2: Color::srgb(0x16161A),
        surface3: Color::srgb(0x1E1E24),
        border: Color::srgba(0xFFFFFF14),
        border_strong: Color::srgba(0xFFFFFF26),
        text: Color::srgb(0xF4F4F5),
        text_muted: Color::srgb(0xA1A1AA),
        text_faint: Color::srgb(0x71717A),
        positive: Color::srgb(0x34D399),
        negative: Color::srgb(0xF87171),
        gold: Color::srgb(0xFBBF24),
        blue: Color::srgb(0x60A5FA),
    }
}

fn request_meta(s: &mut State) {
    s.loading = true;
    s.error = None;
    s.worker.request((), |_| WorkerResult::Meta(load_metadata()));
}

fn request_builds(s: &mut State) {
    let Some(dd) = s.dd.clone() else {
        request_meta(s);
        return;
    };
    let champ = s.champ_input.text.trim().to_string();
    if champ.is_empty() {
        return;
    }
    let vs = s.vs_input.text.trim().to_string();
    let role = s.role;
    let rank = s.rank;
    s.loading = true;
    s.error = None;
    s.worker.request((dd, champ, role, rank, vs), |(dd, c, r, rk, v)| {
        WorkerResult::Builds(fetch_builds(&dd, &c, r, rk, &v))
    });
}

fn request_tier_list(s: &mut State) {
    let Some(dd) = s.dd.clone() else {
        request_meta(s);
        return;
    };
    let role = s.tl_role;
    let rank = s.rank;
    let off_meta = s.off_meta_only;
    s.loading = true;
    s.error = None;
    s.worker.request((dd, role, rank, off_meta), |(dd, r, rk, om)| {
        WorkerResult::TierList(fetch_tier_list(&dd, r, rk, om))
    });
}

fn request_fun_builds(s: &mut State) {
    let Some(dd) = s.dd.clone() else {
        request_meta(s);
        return;
    };
    let role = s.fun_role;
    let rank = s.rank;
    s.loading = true;
    s.error = None;
    s.worker.request((dd, role, rank), |(dd, r, rk)| {
        WorkerResult::FunBuilds(fetch_fun_builds(&dd, r, rk))
    });
}

fn request_lcu(s: &mut State) {
    let Some(dd) = s.dd.clone() else {
        request_meta(s);
        return;
    };
    let rank = s.rank;
    s.loading = true;
    s.worker.request((dd, rank), |(dd, rk)| {
        let lcu = poll_lcu(&dd);
        let auto_build = if lcu.in_champ_select
            && let Some(ref champ) = lcu.local_champion
        {
            fetch_builds(
                &dd,
                champ,
                lcu.local_role.unwrap_or(Role::Top),
                rk,
                lcu.lane_opponent.as_deref().unwrap_or(""),
            )
            .ok()
        } else {
            None
        };
        WorkerResult::Lcu(lcu, auto_build)
    });
}

fn open_build_for(s: &mut State, champion: String, role: Role) {
    s.champ_input = TextEdit::new(&champion);
    s.vs_input = TextEdit::new("");
    s.role = if role == Role::All { Role::Top } else { role };
    s.tab = Tab::Builds;
    request_builds(s);
}

fn badge_el(label: &str, fg: Color, bg: Color, border: Color) -> El {
    el().px(8.0)
        .py(3.0)
        .radius(6.0)
        .fill(bg)
        .border(1.0, border)
        .child(text(label).font(type_::LABEL).color(fg))
}

fn tier_badge(tier: &str, th: &Theme) -> El {
    let (fg, bg) = match tier {
        "S+" => (th.gold, Color::srgba(0xFBBF241F)),
        "S" => (Color::srgb(0xFCD34D), Color::srgba(0xFCD34D18)),
        "A" => (th.blue, Color::srgba(0x60A5FA1A)),
        _ => (th.text_muted, th.surface3),
    };
    badge_el(tier, fg, bg, th.border)
}

fn nav_button(
    key: &str,
    label: &str,
    active: bool,
    th: &Theme,
    on_click: impl Fn(&mut State) + 'static,
) -> El {
    el().key(key)
        .w_full()
        .px(10.0)
        .py(9.0)
        .radius(8.0)
        .fill(if active { th.surface3 } else { Color::TRANSPARENT })
        .cursor(Cursor::Pointer)
        .on_press(on_click)
        .child(
            text(label)
                .font(type_::LABEL)
                .color(if active { th.text } else { th.text_muted }),
        )
}

fn seg_pill(
    key: String,
    label: &str,
    active: bool,
    th: &Theme,
    on_click: impl Fn(&mut State) + 'static,
) -> El {
    el().key(key)
        .px(11.0)
        .py(6.0)
        .radius(6.0)
        .fill(if active { th.surface3 } else { Color::TRANSPARENT })
        .cursor(Cursor::Pointer)
        .on_press(on_click)
        .child(
            text(label)
                .font(type_::LABEL)
                .color(if active { th.text } else { th.text_muted }),
        )
}

fn view_sidebar(s: &State, th: &Theme) -> El {
    let patch_str = s
        .dd
        .as_ref()
        .map(|d| format!("Patch {}", d.patch_label))
        .unwrap_or_else(|| "Loading...".into());

    let lcu_color = if s.lcu.in_champ_select {
        th.gold
    } else if s.lcu.connected {
        th.positive
    } else {
        th.text_faint
    };
    let lcu_text = if s.lcu.in_champ_select {
        "In Champ Select"
    } else if s.lcu.connected {
        "League Connected"
    } else {
        "League Offline"
    };

    let mut rank_row = row()
        .w_full()
        .gap(4.0)
        .padding(3.0)
        .radius(8.0)
        .fill(th.surface2)
        .border(1.0, th.border);
    for rk in RankBracket::ALL_OPTS {
        let active = s.rank == rk;
        rank_row = rank_row.child(
            el().key(format!("rk-{}", rk.label()))
                .grow(1.0)
                .py(5.0)
                .center()
                .radius(6.0)
                .fill(if active { th.surface3 } else { Color::TRANSPARENT })
                .cursor(Cursor::Pointer)
                .on_press(move |st: &mut State| {
                    st.rank = rk;
                    match st.tab {
                        Tab::Builds => request_builds(st),
                        Tab::TierList => request_tier_list(st),
                        Tab::OffMeta => request_fun_builds(st),
                        Tab::ChampSelect => request_lcu(st),
                    }
                })
                .child(
                    text(match rk {
                        RankBracket::EmeraldPlus => "Em+",
                        RankBracket::DiamondPlus => "Dia+",
                        RankBracket::All => "All",
                    })
                    .font(type_::LABEL)
                    .color(if active { th.text } else { th.text_muted }),
                ),
        );
    }

    col()
        .w(232.0)
        .h_full()
        .px(14.0)
        .py(18.0)
        .gap(16.0)
        .fill(th.surface1)
        .border_sides([0.0, 1.0, 0.0, 0.0], th.border)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .px(4.0)
                .child(
                    row()
                        .items_center()
                        .gap(9.0)
                        .child(
                            el().size(24.0, 24.0)
                                .radius(6.0)
                                .fill(th.text)
                                .center()
                                .child(text("C").font(type_::LABEL).color(th.bg)),
                        )
                        .child(text("Coachless").font(type_::BODY).color(th.text)),
                )
                .child(badge_el(&patch_str, th.text_muted, th.surface2, th.border)),
        )
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(nav_button("nav-builds", "Builds & Matchups", s.tab == Tab::Builds, th, |st| {
                    st.tab = Tab::Builds;
                    if st.builds.is_none() {
                        request_builds(st);
                    }
                }))
                .child(nav_button("nav-fun", "Off-Meta Roulette", s.tab == Tab::OffMeta, th, |st| {
                    st.tab = Tab::OffMeta;
                    if st.fun_builds.is_empty() {
                        request_fun_builds(st);
                    }
                }))
                .child(nav_button("nav-tl", "Tier List", s.tab == Tab::TierList, th, |st| {
                    st.tab = Tab::TierList;
                    if st.tier_list.is_empty() {
                        request_tier_list(st);
                    }
                }))
                .child(nav_button("nav-lcu", "Live Champ Select", s.tab == Tab::ChampSelect, th, |st| {
                    st.tab = Tab::ChampSelect;
                    request_lcu(st);
                })),
        )
        .child(el().grow(1.0))
        .child(
            col()
                .w_full()
                .gap(10.0)
                .pt(12.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], th.border)
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .px(4.0)
                        .child(el().size(7.0, 7.0).radius(4.0).fill(lcu_color))
                        .child(text(lcu_text).font(type_::LABEL).color(th.text_muted)),
                )
                .child(text("RANK BRACKET").font(type_::LABEL).color(th.text_faint))
                .child(rank_row),
        )
}

fn render_build_report(report: &BuildReport, th: &Theme) -> El {
    let mut stack = col().w_full().gap(14.0);

    // Hero banner
    let mut title_row = row()
        .items_center()
        .gap(10.0)
        .child(text(&report.champion).font(type_::TITLE).color(th.text))
        .child(badge_el(report.role.label(), th.blue, Color::srgba(0x60A5FA1A), th.border));
    if let Some(ref enemy) = report.vs {
        title_row = title_row.child(badge_el(
            &format!("vs {enemy}"),
            th.negative,
            Color::srgba(0xF871711A),
            th.border,
        ));
    }

    stack = stack.child(
        row()
            .w_full()
            .items_center()
            .justify_between()
            .px(20.0)
            .py(18.0)
            .radius(12.0)
            .fill(th.surface1)
            .border(1.0, th.border_strong)
            .child(
                col()
                    .gap(4.0)
                    .child(title_row)
                    .child(
                        text(format!("Patch {}  •  {}", report.patch, report.rank))
                            .font(type_::LABEL)
                            .color(th.text_muted),
                    ),
            )
            .child(badge_el("Coachless WPA", th.positive, Color::srgba(0x34D3991A), th.border)),
    );

    if let Some(ref note) = report.note {
        stack = stack.child(
            el().w_full()
                .px(14.0)
                .py(10.0)
                .radius(8.0)
                .fill(th.surface2)
                .border(1.0, th.border_strong)
                .child(text(note).font(type_::LABEL).color(th.text_muted)),
        );
    }

    // Spell duos strip
    if !report.spell_duos.is_empty() {
        let mut spells_row = row().gap(8.0).items_center();
        for sd in &report.spell_duos {
            let pair = sd.spells.join(" + ");
            let wpa_txt = sd
                .wpa
                .map(|w| format!(" {:+.2} WPA ({}g)", w, sd.games))
                .unwrap_or_default();
            let wpa_col = match sd.wpa {
                Some(w) if w >= 0.0 => th.positive,
                Some(_) => th.negative,
                None => th.text_muted,
            };
            spells_row = spells_row.child(
                row()
                    .gap(6.0)
                    .px(10.0)
                    .py(6.0)
                    .radius(8.0)
                    .fill(th.surface2)
                    .border(1.0, th.border)
                    .child(text(pair).font(type_::LABEL).color(th.text))
                    .child(text(wpa_txt).font(type_::LABEL).color(wpa_col)),
            );
        }
        stack = stack.child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .px(16.0)
                .py(12.0)
                .radius(10.0)
                .fill(th.surface1)
                .border(1.0, th.border)
                .child(text("SUMMONER SPELLS").font(type_::LABEL).color(th.text_faint))
                .child(spells_row),
        );
    }

    if report.builds.is_empty() {
        return stack.child(
            col()
                .w_full()
                .padding(28.0)
                .center()
                .gap(8.0)
                .radius(12.0)
                .fill(th.surface1)
                .border(1.0, th.border)
                .child(
                    text(format!(
                        "No single-patch builds for {} {}",
                        report.champion,
                        report.role.label()
                    ))
                    .font(type_::BODY)
                    .color(th.text),
                )
                .child(
                    text("Try switching Role or clearing the Matchup filter.")
                        .font(type_::LABEL)
                        .color(th.text_muted),
                ),
        );
    }

    for b in &report.builds {
        let mut head_left = row()
            .items_center()
            .gap(10.0)
            .child(text(&b.keystone).font(type_::BODY).color(th.text))
            .child(tier_badge(&b.tier, th));
        if b.most_popular {
            head_left = head_left.child(badge_el("Popular", th.text_muted, th.surface3, th.border));
        }

        let wr_color = if b.winrate >= 50.0 {
            th.positive
        } else {
            th.negative
        };

        let starters_str = if b.starters.is_empty() {
            "—".into()
        } else {
            b.starters.join("  /  ")
        };
        let runes_str = b.selected_runes.join("  •  ");
        let shards_str = b.selected_shards.join("  •  ");

        let mut wpa_col = col().w_full().gap(6.0);
        let max_wpa = b
            .top_wpa_runes
            .iter()
            .map(|r| r.wpa.abs())
            .fold(1.0_f64, f64::max);

        for rs in b.top_wpa_runes.iter().take(4) {
            let frac = ((rs.wpa.max(0.0) / max_wpa) as f32).clamp(0.06, 1.0);
            let bar_w = 180.0 * frac;
            wpa_col = wpa_col.child(
                row()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .px(10.0)
                    .py(6.0)
                    .radius(6.0)
                    .fill(th.surface2)
                    .child(text(&rs.name).font(type_::LABEL).color(th.text))
                    .child(
                        row()
                            .items_center()
                            .gap(10.0)
                            .child(
                                el().w(180.0)
                                    .h(4.0)
                                    .radius(2.0)
                                    .fill(th.surface3)
                                    .child(el().w(bar_w).h(4.0).radius(2.0).fill(th.positive)),
                            )
                            .child(
                                text(format!("{:+.2} WPA  ({}g)", rs.wpa, rs.games))
                                    .font(type_::LABEL.mono())
                                    .color(if rs.wpa >= 0.0 {
                                        th.positive
                                    } else {
                                        th.negative
                                    }),
                            ),
                    ),
            );
        }

        stack = stack.child(
            col()
                .w_full()
                .gap(14.0)
                .px(20.0)
                .py(18.0)
                .radius(12.0)
                .fill(th.surface1)
                .border(1.0, th.border)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .pb(12.0)
                        .border_sides([0.0, 0.0, 1.0, 0.0], th.border)
                        .child(head_left)
                        .child(
                            row()
                                .items_center()
                                .gap(12.0)
                                .child(
                                    text(format!("{:.2}% WR", b.winrate))
                                        .font(type_::BODY.mono())
                                        .color(wr_color),
                                )
                                .child(
                                    text(format!("{} games", b.games))
                                        .font(type_::LABEL.mono())
                                        .color(th.text_muted),
                                ),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(20.0)
                        .child(
                            col()
                                .grow(1.0)
                                .gap(8.0)
                                .child(text("CORE BUILD").font(type_::LABEL).color(th.text_faint))
                                .child(
                                    row()
                                        .items_center()
                                        .gap(8.0)
                                        .child(badge_el(
                                            &b.first_item,
                                            th.text,
                                            th.surface2,
                                            th.border_strong,
                                        ))
                                        .child(text("→").font(type_::LABEL).color(th.text_faint))
                                        .child(badge_el(
                                            &b.second_item,
                                            th.text,
                                            th.surface2,
                                            th.border_strong,
                                        )),
                                )
                                .child(
                                    text(format!("Starters: {starters_str}"))
                                        .font(type_::LABEL)
                                        .color(th.text_muted),
                                ),
                        )
                        .child(
                            col()
                                .grow(1.0)
                                .gap(6.0)
                                .child(
                                    text(format!(
                                        "RUNES • {} / {}",
                                        b.primary_tree, b.secondary_tree
                                    ))
                                    .font(type_::LABEL)
                                    .color(th.text_faint),
                                )
                                .child(text(runes_str).font(type_::LABEL).color(th.text))
                                .child(
                                    text(format!("Shards: {shards_str}"))
                                        .font(type_::LABEL)
                                        .color(th.text_muted),
                                ),
                        ),
                )
                .child(
                    col()
                        .w_full()
                        .gap(6.0)
                        .pt(8.0)
                        .border_sides([1.0, 0.0, 0.0, 0.0], th.border)
                        .child(text("HIGHEST WPA RUNES").font(type_::LABEL).color(th.text_faint))
                        .child(wpa_col),
                ),
        );
    }

    stack
}

fn view_builds_tab(s: &State, th: &Theme, kit: &rune_kit::Kit) -> El {
    let mut roles = row()
        .gap(3.0)
        .padding(3.0)
        .radius(8.0)
        .fill(th.surface1)
        .border(1.0, th.border);
    for r in Role::ALL_PLAYABLE {
        roles = roles.child(seg_pill(
            format!("brole-{}", r.label()),
            r.label(),
            s.role == r,
            th,
            move |st| {
                st.role = r;
                request_builds(st);
            },
        ));
    }

    let champ_field = text_input(&s.champ_input, type_::BODY)
        .key("champ-input")
        .label("Champion")
        .placeholder("Champion (e.g. Kog, Cho, Jax)...", th.text_faint)
        .color(th.text)
        .w(210.0)
        .h(34.0)
        .px(10.0)
        .py(7.0)
        .radius(8.0)
        .fill(th.surface2)
        .border(1.0, th.border)
        .on_edit(|st: &mut State| &mut st.champ_input)
        .on_submit(|st: &mut State, _| request_builds(st));

    let vs_field = text_input(&s.vs_input, type_::BODY)
        .key("vs-input")
        .label("Matchup")
        .placeholder("vs enemy (optional)...", th.text_faint)
        .color(th.text)
        .w(180.0)
        .h(34.0)
        .px(10.0)
        .py(7.0)
        .radius(8.0)
        .fill(th.surface2)
        .border(1.0, th.border)
        .on_edit(|st: &mut State| &mut st.vs_input)
        .on_submit(|st: &mut State, _| request_builds(st));

    let load_btn = Button::new(if s.loading { "Loading..." } else { "Load Builds" })
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Regular)
        .on_press(|st: &mut State| request_builds(st))
        .build(kit);

    let body = if let Some(ref err) = s.error {
        el().w_full()
            .padding(16.0)
            .radius(10.0)
            .fill(Color::srgba(0xF8717118))
            .border(1.0, th.negative)
            .child(text(err).font(type_::BODY).color(th.negative))
    } else if let Some(ref rep) = s.builds {
        render_build_report(rep, th)
    } else {
        col()
            .w_full()
            .padding(40.0)
            .center()
            .child(
                text(if s.loading {
                    "Fetching live Coachless WPA data..."
                } else {
                    "Enter a champion above to load Coachless builds."
                })
                .font(type_::BODY)
                .color(th.text_muted),
            )
    };

    col()
        .w_full()
        .gap(16.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(12.0)
                .child(roles)
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(champ_field)
                        .child(text("vs").font(type_::LABEL).color(th.text_faint))
                        .child(vs_field)
                        .child(load_btn),
                ),
        )
        .child(body)
}

fn view_offmeta_tab(s: &State, th: &Theme, kit: &rune_kit::Kit) -> El {
    let mut roles = row()
        .gap(3.0)
        .padding(3.0)
        .radius(8.0)
        .fill(th.surface1)
        .border(1.0, th.border);
    for r in Role::ALL_WITH_ANY {
        roles = roles.child(seg_pill(
            format!("frole-{}", r.label()),
            r.label(),
            s.fun_role == r,
            th,
            move |st| {
                st.fun_role = r;
                request_fun_builds(st);
            },
        ));
    }

    let spin_btn = Button::new("Random Pick")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Regular)
        .on_press(|st: &mut State| {
            if !st.fun_builds.is_empty() {
                st.roulette_idx = (st.roulette_idx * 7 + 3) % st.fun_builds.len();
                st.roulette_pick = Some(st.roulette_idx);
            }
        })
        .build(kit);

    let mut content = col().w_full().gap(12.0);

    if let Some(idx) = s.roulette_pick
        && let Some(pick) = s.fun_builds.get(idx)
    {
        let c_name = pick.champion.clone();
        let c_role = pick.role;
        content = content.child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .px(20.0)
                .py(16.0)
                .radius(12.0)
                .fill(th.surface2)
                .border(1.0, th.gold)
                .child(
                    col()
                        .gap(4.0)
                        .child(text("ROULETTE PICK").font(type_::LABEL).color(th.gold))
                        .child(
                            row()
                                .items_center()
                                .gap(10.0)
                                .child(text(&pick.champion).font(type_::TITLE).color(th.text))
                                .child(badge_el(pick.role.label(), th.blue, Color::srgba(0x60A5FA1A), th.border))
                                .child(
                                    text(format!("{:.2}% WR", pick.winrate))
                                        .font(type_::BODY.mono())
                                        .color(th.positive),
                                ),
                        )
                        .child(
                            text(format!(
                                "{:.2}% PR • {} games • {} + {}",
                                pick.pick_rate, pick.games, pick.keystone, pick.first_item
                            ))
                            .font(type_::LABEL)
                            .color(th.text_muted),
                        ),
                )
                .child(
                    Button::new("Open Build")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Regular)
                        .on_press(move |st: &mut State| open_build_for(st, c_name.clone(), c_role))
                        .build(kit),
                ),
        );
    }

    for (i, item) in s.fun_builds.iter().enumerate() {
        let cname = item.champion.clone();
        let crole = item.role;
        content = content.child(
            row()
                .key(format!("fun-{i}"))
                .w_full()
                .items_center()
                .justify_between()
                .px(16.0)
                .py(12.0)
                .radius(10.0)
                .fill(th.surface1)
                .border(1.0, th.border)
                .cursor(Cursor::Pointer)
                .on_press(move |st: &mut State| open_build_for(st, cname.clone(), crole))
                .child(
                    row()
                        .items_center()
                        .gap(12.0)
                        .child(text(&item.champion).font(type_::BODY).color(th.text))
                        .child(badge_el(item.role.label(), th.text_muted, th.surface2, th.border))
                        .child(
                            text(format!("{} • {}", item.keystone, item.first_item))
                                .font(type_::LABEL)
                                .color(th.text_muted),
                        ),
                )
                .child(
                    row()
                        .items_center()
                        .gap(16.0)
                        .child(
                            text(format!("{:.2}% WR", item.winrate))
                                .font(type_::BODY.mono())
                                .color(th.positive),
                        )
                        .child(
                            text(format!("{:.2}% PR", item.pick_rate))
                                .font(type_::LABEL.mono())
                                .color(th.text_muted),
                        )
                        .child(
                            text(format!("{}g", item.games))
                                .font(type_::LABEL.mono())
                                .color(th.text_faint),
                        ),
                ),
        );
    }

    col()
        .w_full()
        .gap(16.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    col()
                        .gap(2.0)
                        .child(text("Off-Meta Roulette").font(type_::TITLE).color(th.text))
                        .child(
                            text("High-winrate, low-pickrate picks (≥51% WR, ≤2.5% PR)")
                                .font(type_::LABEL)
                                .color(th.text_muted),
                        ),
                )
                .child(spin_btn),
        )
        .child(roles)
        .child(content)
}

fn view_tierlist_tab(s: &State, th: &Theme, kit: &rune_kit::Kit) -> El {
    let mut roles = row()
        .gap(3.0)
        .padding(3.0)
        .radius(8.0)
        .fill(th.surface1)
        .border(1.0, th.border);
    for r in Role::ALL_WITH_ANY {
        roles = roles.child(seg_pill(
            format!("tlrole-{}", r.label()),
            r.label(),
            s.tl_role == r,
            th,
            move |st| {
                st.tl_role = r;
                request_tier_list(st);
            },
        ));
    }

    let toggle_btn = Button::new(if s.off_meta_only {
        "Off-Meta Only: ON"
    } else {
        "Off-Meta Only: OFF"
    })
    .variant(if s.off_meta_only {
        ButtonVariant::Contrast
    } else {
        ButtonVariant::Neutral
    })
    .control_size(ControlSize::Regular)
    .on_press(|st: &mut State| {
        st.off_meta_only = !st.off_meta_only;
        request_tier_list(st);
    })
    .build(kit);

    let mut table = col()
        .w_full()
        .radius(12.0)
        .fill(th.surface1)
        .border(1.0, th.border);

    table = table.child(
        row()
            .w_full()
            .px(16.0)
            .py(10.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], th.border)
            .child(el().w(36.0).child(text("#").font(type_::LABEL).color(th.text_faint)))
            .child(el().grow(1.0).child(text("CHAMPION").font(type_::LABEL).color(th.text_faint)))
            .child(el().w(80.0).child(text("ROLE").font(type_::LABEL).color(th.text_faint)))
            .child(el().w(64.0).child(text("TIER").font(type_::LABEL).color(th.text_faint)))
            .child(el().w(84.0).child(text("WIN RATE").font(type_::LABEL).color(th.text_faint)))
            .child(el().w(76.0).child(text("PICK").font(type_::LABEL).color(th.text_faint)))
            .child(el().w(76.0).child(text("BAN").font(type_::LABEL).color(th.text_faint)))
            .child(el().w(84.0).child(text("GAMES").font(type_::LABEL).color(th.text_faint))),
    );

    for (i, entry) in s.tier_list.iter().enumerate() {
        let cname = entry.champion.clone();
        let crole = entry.role;
        table = table.child(
            row()
                .key(format!("tl-{i}"))
                .w_full()
                .items_center()
                .px(16.0)
                .py(10.0)
                .border_sides([0.0, 0.0, 1.0, 0.0], th.border)
                .cursor(Cursor::Pointer)
                .on_press(move |st: &mut State| open_build_for(st, cname.clone(), crole))
                .child(
                    el().w(36.0)
                        .child(text(format!("{}", i + 1)).font(type_::LABEL.mono()).color(th.text_faint)),
                )
                .child(
                    el().grow(1.0)
                        .child(text(&entry.champion).font(type_::BODY).color(th.text)),
                )
                .child(
                    el().w(80.0)
                        .child(text(entry.role.label()).font(type_::LABEL).color(th.text_muted)),
                )
                .child(el().w(64.0).child(tier_badge(&entry.tier, th)))
                .child(
                    el().w(84.0).child(
                        text(format!("{:.2}%", entry.winrate))
                            .font(type_::BODY.mono())
                            .color(if entry.winrate >= 50.0 {
                                th.positive
                            } else {
                                th.negative
                            }),
                    ),
                )
                .child(
                    el().w(76.0).child(
                        text(format!("{:.2}%", entry.pick_rate))
                            .font(type_::LABEL.mono())
                            .color(th.text_muted),
                    ),
                )
                .child(
                    el().w(76.0).child(
                        text(format!("{:.2}%", entry.ban_rate))
                            .font(type_::LABEL.mono())
                            .color(th.text_muted),
                    ),
                )
                .child(
                    el().w(84.0).child(
                        text(format!("{}", entry.games))
                            .font(type_::LABEL.mono())
                            .color(th.text_faint),
                    ),
                ),
        );
    }

    col()
        .w_full()
        .gap(16.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    col()
                        .gap(2.0)
                        .child(text("Champion Tier List").font(type_::TITLE).color(th.text))
                        .child(
                            text("Click any champion row to open its full Coachless build")
                                .font(type_::LABEL)
                                .color(th.text_muted),
                        ),
                )
                .child(toggle_btn),
        )
        .child(roles)
        .child(table)
}

fn view_lcu_tab(s: &State, th: &Theme, kit: &rune_kit::Kit) -> El {
    let refresh_btn = Button::new("Refresh LCU")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Regular)
        .on_press(|st: &mut State| request_lcu(st))
        .build(kit);

    let body = if !s.lcu.in_champ_select {
        col()
            .w_full()
            .padding(44.0)
            .center()
            .gap(10.0)
            .radius(14.0)
            .fill(th.surface1)
            .border(1.0, th.border)
            .child(text(&s.lcu.status_message).font(type_::BODY).color(th.text))
            .child(
                text("Reads C:\\Riot Games\\League of Legends\\lockfile locally (read-only).")
                    .font(type_::LABEL)
                    .color(th.text_muted),
            )
    } else {
        let mut allies_col = col()
            .grow(1.0)
            .gap(6.0)
            .padding(14.0)
            .radius(10.0)
            .fill(th.surface1)
            .border(1.0, th.border)
            .child(text("ALLIES").font(type_::LABEL).color(th.text_faint));
        for a in &s.lcu.allies {
            allies_col = allies_col.child(
                row()
                    .w_full()
                    .justify_between()
                    .px(10.0)
                    .py(8.0)
                    .radius(6.0)
                    .fill(if a.is_local { th.surface3 } else { th.surface2 })
                    .child(text(&a.champion_name).font(type_::BODY).color(th.text))
                    .child(
                        text(a.role.map(Role::label).unwrap_or("Flex"))
                            .font(type_::LABEL)
                            .color(th.text_muted),
                    ),
            );
        }

        let mut enemies_col = col()
            .grow(1.0)
            .gap(6.0)
            .padding(14.0)
            .radius(10.0)
            .fill(th.surface1)
            .border(1.0, th.border)
            .child(text("ENEMIES").font(type_::LABEL).color(th.text_faint));
        for e in &s.lcu.enemies {
            enemies_col = enemies_col.child(
                row()
                    .w_full()
                    .justify_between()
                    .px(10.0)
                    .py(8.0)
                    .radius(6.0)
                    .fill(th.surface2)
                    .child(text(&e.champion_name).font(type_::BODY).color(th.text))
                    .child(
                        text(e.role.map(Role::label).unwrap_or("Flex"))
                            .font(type_::LABEL)
                            .color(th.text_muted),
                    ),
            );
        }

        let mut out = col()
            .w_full()
            .gap(16.0)
            .child(row().w_full().gap(14.0).child(allies_col).child(enemies_col));
        if let Some(ref rep) = s.builds {
            out = out.child(render_build_report(rep, th));
        }
        out
    };

    col()
        .w_full()
        .gap(16.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    col()
                        .gap(2.0)
                        .child(text("Live Champ Select").font(type_::TITLE).color(th.text))
                        .child(
                            text("Auto-syncs with your local League Client")
                                .font(type_::LABEL)
                                .color(th.text_muted),
                        ),
                )
                .child(refresh_btn),
        )
        .child(body)
}

fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let th = palette();
    let kit = rune_theme_opencode::kit(true);

    let stage_content = match s.tab {
        Tab::Builds => view_builds_tab(s, &th, kit),
        Tab::OffMeta => view_offmeta_tab(s, &th, kit),
        Tab::TierList => view_tierlist_tab(s, &th, kit),
        Tab::ChampSelect => view_lcu_tab(s, &th, kit),
    };

    row()
        .w_full()
        .h_full()
        .fill(th.bg)
        .child(view_sidebar(s, &th))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .h_full()
                .px(28.0)
                .py(24.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(stage_content),
        )
}

fn demo_scene(s: &mut State) {
    s.loading = false;
    s.dd = Some(DDragonData {
        patch_major: 16,
        patch_minor: 24,
        patch_label: "16.24".into(),
        ..Default::default()
    });
    s.builds = Some(BuildReport {
        champion: "Kog'Maw".into(),
        role: Role::Bot,
        vs: Some("Draven".into()),
        patch: "16.24".into(),
        rank: "Emerald+".into(),
        note: None,
        spell_duos: vec![
            SpellDuo {
                spells: vec!["Flash".into(), "Cleanse".into()],
                wpa: Some(1.96),
                games: 2687,
            },
            SpellDuo {
                spells: vec!["Flash".into(), "Ghost".into()],
                wpa: Some(0.81),
                games: 11452,
            },
            SpellDuo {
                spells: vec!["Flash".into(), "Exhaust".into()],
                wpa: Some(0.76),
                games: 4842,
            },
        ],
        builds: vec![RecommendedBuild {
            tier: "A".into(),
            most_popular: true,
            winrate: 53.16,
            games: 42148,
            keystone: "Lethal Tempo".into(),
            starters: vec!["Doran's Bow".into(), "Doran's Blade".into()],
            first_item: "Guinsoo's Rageblade".into(),
            second_item: "Navori Flickerblade".into(),
            primary_tree: "Precision".into(),
            secondary_tree: "Resolve".into(),
            selected_runes: vec![
                "Lethal Tempo".into(),
                "Triumph".into(),
                "Legend: Bloodline".into(),
                "Last Stand".into(),
                "Overgrowth".into(),
                "Conditioning".into(),
            ],
            selected_shards: vec![
                "Attack Speed".into(),
                "Adaptive Force".into(),
                "Health Scaling".into(),
            ],
            top_wpa_runes: vec![
                WpaRune {
                    name: "First Strike".into(),
                    wpa: 3.61,
                    games: 277,
                },
                WpaRune {
                    name: "Stormraider's Surge".into(),
                    wpa: 1.70,
                    games: 4891,
                },
                WpaRune {
                    name: "Press the Attack".into(),
                    wpa: 1.43,
                    games: 3052,
                },
                WpaRune {
                    name: "Triumph".into(),
                    wpa: 0.13,
                    games: 47803,
                },
            ],
        }],
    });
}

fn main() {
    let mut spec = AppSpec::new("Coachless", (1220.0, 800.0), State::default, view);
    spec.scenes = &[("demo", demo_scene)];
    spec.setup = Some(|s: &mut State, waker| s.worker.set_waker(waker));
    spec.poll = Some(|s: &mut State, _, tx: &mut Tx| {
        let Some(res) = s.worker.take() else {
            return false;
        };
        s.loading = false;
        match res {
            WorkerResult::Meta(Ok(dd)) => {
                s.dd = Some(dd);
                tx.instant();
                request_builds(s);
            }
            WorkerResult::Meta(Err(e)) => s.error = Some(e),
            WorkerResult::Builds(Ok(rep)) => s.builds = Some(rep),
            WorkerResult::Builds(Err(e)) => s.error = Some(e),
            WorkerResult::TierList(Ok(rows)) => s.tier_list = rows,
            WorkerResult::TierList(Err(e)) => s.error = Some(e),
            WorkerResult::FunBuilds(Ok(rows)) => s.fun_builds = rows,
            WorkerResult::FunBuilds(Err(e)) => s.error = Some(e),
            WorkerResult::Lcu(lcu, auto_build) => {
                s.lcu = lcu;
                if let Some(b) = auto_build {
                    s.builds = Some(b);
                }
            }
        }
        true
    });

    let app = App::new(spec);
    let handle = app.handle();
    app.on_ready(move |_| {
        handle.update(|s, tx| {
            tx.instant();
            if s.dd.is_none() {
                request_meta(s);
            }
        });
    })
    .run();
}
