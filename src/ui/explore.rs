//! Items, runes, spells and abilities by win probability added, for one champion or all of them.

use std::collections::HashMap;
use std::rc::Rc;

use rune::tok::{TextStyle, motion};
use rune::{
    Align, Color, El, GridTrack, Latest, ScrollSpec, Side, TextEdit, Transition, Tx, Vec2, Waker, col, el, row,
    text, text_input,
};

use super::builds::{WPA_HINT, share};
use super::chrome::{TITLEBAR_H, unlock_button};
use super::parts::Ctx;
use super::theme::{
    Palette, button, empty_state, games, heading, icon_button, notice, palette, panel, pressable, primary_button,
    quiet_button, segment, segments, ty, wpa, wpa_color,
};
use super::{PickerMode, Section, State, Tab, open_build_for, open_picker, request_meta};
use crate::api::ApiError;
use crate::assets::{icons, ui_icon_el};
use crate::coachless::{DDragonData, Role, RuneMeta, normalize_name, shard_icon};
use crate::explore::{
    self, After, Base, COMMON_GAMES, Category, Earlier, Highlight, Highlights, ItemQuery, ItemRow, Kind,
    MIN_GAMES, OrderRow, Pick, Position, RANKS, RunePage, RuneRow, SITUATIONS, Skills, SpellRow, Split, Splits,
    User, Users, UsersQuery,
};

/// Answers kept per kind of table, so going back to an earlier filter is instant.
const KEPT: usize = 40;
const ROW_H: f32 = 44.0;
const USERS_SHOWN: usize = 6;
const OPTIONS_SHOWN: usize = 12;
const SKILLS: [&str; 4] = ["Q", "W", "E", "R"];
const FAINT_FILL: u32 = 0xFFFFFF08;

// ---------------------------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Topic {
    #[default]
    Items,
    Runes,
    Spells,
    Abilities,
}

impl Topic {
    const ALL: [(Topic, &str); 4] = [
        (Topic::Items, "Items"),
        (Topic::Runes, "Runes"),
        (Topic::Spells, "Spells"),
        (Topic::Abilities, "Skills"),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Sort {
    #[default]
    Wpa,
    Winrate,
    Games,
}

enum Shown<'a, T> {
    Ready(&'a T),
    Failed(&'a ApiError),
    Loading,
}

/// Answers by the exact question that produced them, and the one question being asked now.
/// The screen looks answers up by its current question, so a late answer can never show under
/// the wrong filters.
struct Loader<K: Send + 'static, T: Send + 'static> {
    worker: Latest<(K, Result<T, ApiError>)>,
    asking: Option<K>,
    ready: Vec<(K, T)>,
    failed: Option<(K, ApiError)>,
}

impl<K: Send + 'static, T: Send + 'static> Default for Loader<K, T> {
    fn default() -> Self {
        Self { worker: Latest::default(), asking: None, ready: Vec::new(), failed: None }
    }
}

impl<K: Clone + PartialEq + Send + 'static, T: Send + 'static> Loader<K, T> {
    fn get(&self, key: &K) -> Shown<'_, T> {
        if let Some((_, answer)) = self.ready.iter().find(|(k, _)| k == key) {
            return Shown::Ready(answer);
        }
        match &self.failed {
            Some((k, e)) if k == key => Shown::Failed(e),
            _ => Shown::Loading,
        }
    }

    fn answer(&self, key: &K) -> Option<&T> {
        match self.get(key) {
            Shown::Ready(answer) => Some(answer),
            _ => None,
        }
    }

    /// Asks unless the answer is known or already on its way. Cheap enough for every poll.
    fn want(&mut self, key: K, work: impl FnOnce(&K) -> Result<T, ApiError> + Send + 'static) {
        if self.asking.as_ref() == Some(&key) {
            return;
        }
        if !matches!(self.get(&key), Shown::Loading) {
            if self.asking.take().is_some() {
                self.worker.cancel();
            }
            return;
        }
        self.asking = Some(key.clone());
        self.worker.request(key, move |key| {
            let answer = work(&key);
            (key, answer)
        });
    }

    fn keep(&mut self, key: K, answer: T) {
        if self.ready.len() == KEPT {
            self.ready.remove(0);
        }
        self.ready.push((key, answer));
    }

    fn take(&mut self) -> bool {
        let Some((key, answer)) = self.worker.take() else {
            return false;
        };
        self.asking = None;
        match answer {
            Ok(answer) => self.keep(key, answer),
            Err(e) => self.failed = Some((key, e)),
        }
        true
    }
}

/// What the player chose to look at. The Stats tab and the champion page each have their own.
#[derive(Default)]
struct Choices {
    category: Category,
    position: Position,
    after: After,
    sort: Sort,
    min_games: i64,
    search: TextEdit,
    /// The item whose details are open.
    item: Option<i64>,
    /// List the most common champions for an item instead of the best.
    common_users: bool,
    /// The "after" menu that is open.
    choosing: Option<Earlier>,
    /// `None` until chosen: the best keystone shows, with its most played secondary tree.
    keystone: Option<i64>,
    tree: Option<i64>,
    /// `None` until chosen: the most played spell shows.
    spell: Option<i64>,
    /// Abilities settled on, from level 1.
    picks: Vec<u8>,
}

pub struct Explore {
    topic: Topic,
    role: Role,
    all_highlights: bool,
    stats: Choices,
    champion: Choices,
    /// The champion key and role `champion` was chosen for.
    opened: (String, Role),

    items: Loader<ItemQuery, Vec<ItemRow>>,
    options: Loader<ItemQuery, Vec<ItemRow>>,
    splits: Loader<(ItemQuery, i64), Splits>,
    users: Loader<UsersQuery, Users>,
    keystones: Loader<Base, Vec<RuneRow>>,
    pages: Loader<(Base, i64), RunePage>,
    /// Secondary runes, by keystone and tree.
    trees: Loader<(Base, i64, i64), Vec<RuneRow>>,
    spells: Loader<Base, Vec<SpellRow>>,
    partners: Loader<(Base, i64), Vec<SpellRow>>,
    skills: Loader<(Base, Vec<u8>), Skills>,
    /// Coachless picks these itself, so no filter changes them.
    highlights: Loader<(), Highlights>,
}

impl Default for Explore {
    fn default() -> Self {
        Self {
            topic: Topic::default(),
            role: Role::All,
            all_highlights: false,
            stats: Choices { min_games: COMMON_GAMES, ..Default::default() },
            champion: Choices { min_games: MIN_GAMES, ..Default::default() },
            opened: (String::new(), Role::All),
            items: Loader::default(),
            options: Loader::default(),
            splits: Loader::default(),
            users: Loader::default(),
            keystones: Loader::default(),
            pages: Loader::default(),
            trees: Loader::default(),
            spells: Loader::default(),
            partners: Loader::default(),
            skills: Loader::default(),
            highlights: Loader::default(),
        }
    }
}

impl Explore {
    pub fn attach_waker(&mut self, waker: &Waker) {
        self.items.worker.set_waker(waker.clone());
        self.options.worker.set_waker(waker.clone());
        self.splits.worker.set_waker(waker.clone());
        self.users.worker.set_waker(waker.clone());
        self.keystones.worker.set_waker(waker.clone());
        self.pages.worker.set_waker(waker.clone());
        self.trees.worker.set_waker(waker.clone());
        self.spells.worker.set_waker(waker.clone());
        self.partners.worker.set_waker(waker.clone());
        self.skills.worker.set_waker(waker.clone());
        self.highlights.worker.set_waker(waker.clone());
    }

    /// Lets everything that failed be asked again.
    fn forget_failures(&mut self) {
        self.items.failed = None;
        self.options.failed = None;
        self.splits.failed = None;
        self.users.failed = None;
        self.keystones.failed = None;
        self.pages.failed = None;
        self.trees.failed = None;
        self.spells.failed = None;
        self.partners.failed = None;
        self.skills.failed = None;
        self.highlights.failed = None;
    }

    fn take_answers(&mut self) -> bool {
        [
            self.items.take(),
            self.options.take(),
            self.splits.take(),
            self.users.take(),
            self.keystones.take(),
            self.pages.take(),
            self.trees.take(),
            self.spells.take(),
            self.partners.take(),
            self.skills.take(),
            self.highlights.take(),
        ]
        .contains(&true)
    }

    /// The chosen keystone if people take it here, otherwise the first one listed.
    fn keystone(&self, base: &Base, choices: &Choices) -> Option<i64> {
        let rows = self.keystones.answer(base)?;
        choices
            .keystone
            .filter(|id| rows.iter().any(|r| r.id == *id))
            .or_else(|| rows.first().map(|r| r.id))
    }

    fn spell(&self, base: &Base, choices: &Choices) -> Option<i64> {
        let rows = self.spells.answer(base)?;
        choices
            .spell
            .filter(|id| rows.iter().any(|r| r.id == *id))
            .or_else(|| rows.iter().max_by_key(|r| r.games).map(|r| r.id))
    }

    fn main_role(&self, champion: i64) -> Option<Role> {
        self.highlights.answer(&())?.roles.iter().find(|r| r.0 == champion).map(|r| r.1)
    }
}

/// The chosen secondary tree if it fits this keystone, otherwise the most played one.
fn secondary_tree(page: &RunePage, choices: &Choices) -> Option<i64> {
    choices
        .tree
        .filter(|id| page.trees.iter().any(|t| t.0 == *id))
        .or_else(|| page.trees.first().map(|t| t.0))
}

fn choices(s: &State) -> &Choices {
    if s.tab == Tab::Stats { &s.explore.stats } else { &s.explore.champion }
}

fn choices_mut(s: &mut State) -> &mut Choices {
    if s.tab == Tab::Stats { &mut s.explore.stats } else { &mut s.explore.champion }
}

/// Changes what is shown and loads it.
fn change(s: &mut State, f: impl FnOnce(&mut Choices)) {
    f(choices_mut(s));
    load(s);
}

/// Whose games the screen counts: everyone's on the Stats tab, else the open champion's.
fn base(s: &State) -> Option<Base> {
    let dd = s.dd.as_ref()?;
    if s.tab == Tab::Stats {
        return Some(Base { champion: None, vs: None, role: s.explore.role, rank: s.rank, scope: s.scope });
    }
    Some(Base {
        champion: Some(dd.resolve_champion(&s.champ_key)?.0),
        vs: dd.resolve_champion(&s.vs_name).map(|c| c.0).filter(|_| s.account.has_pro()),
        role: s.role,
        rank: s.rank,
        scope: s.scope,
    })
}

fn item_query(base: Base, ch: &Choices) -> ItemQuery {
    ItemQuery::new(base, ch.category, ch.position, ch.after)
}

/// Asks for whatever the screen shows and doesn't have yet.
fn load(s: &mut State) {
    if s.is_scene {
        return;
    }
    let topic = match (s.tab, s.section) {
        (Tab::Stats, _) => s.explore.topic,
        (Tab::Builds, Section::Topic(topic)) => topic,
        _ => return,
    };
    let (Some(dd), Some(base)) = (s.dd.clone(), base(s)) else {
        return;
    };
    let on_stats = s.tab == Tab::Stats;
    let (auth, rank, scope) = (s.account.clone(), s.rank, s.scope);
    let x = &mut s.explore;
    let ch = if on_stats { &x.stats } else { &x.champion };
    if on_stats && matches!(topic, Topic::Items | Topic::Runes) {
        let (dd, auth) = (dd.clone(), auth.clone());
        x.highlights.want((), move |_| explore::fetch_highlights(&dd, rank, scope, &auth));
    }
    match topic {
        Topic::Items => {
            let q = item_query(base, ch);
            if let Some(item) = ch.item {
                let users = UsersQuery::new(&q, item, ch.common_users);
                let (d, a) = (dd.clone(), auth.clone());
                x.users.want(users, move |q| explore::fetch_users(&d, q, &a));
                // Splits over every champion can take most of a minute, and only four background
                // requests run at once. One at a time leaves room for everything else; the next
                // one starts when it lands.
                if base.champion.is_some() || x.splits.asking.is_none() {
                    let (d, a) = (dd.clone(), auth.clone());
                    x.splits.want((q, item), move |(q, item)| explore::fetch_splits(&d, q, *item, &a));
                }
            }
            match ch.choosing {
                Some(Earlier::Keystone) => {
                    let (d, a) = (dd.clone(), auth.clone());
                    x.keystones.want(base, move |base| explore::fetch_keystones(&d, base, &a));
                }
                Some(what) => {
                    let (d, a) = (dd.clone(), auth.clone());
                    x.options.want(ItemQuery::options(base, what), move |q| explore::fetch_items(&d, q, &a));
                }
                None => {}
            }
            x.items.want(q, move |q| explore::fetch_items(&dd, q, &auth));
        }
        Topic::Runes => {
            let (d, a) = (dd.clone(), auth.clone());
            x.keystones.want(base, move |base| explore::fetch_keystones(&d, base, &a));
            let Some(keystone) = x.keystone(&base, ch) else { return };
            let tree = x.pages.answer(&(base, keystone)).and_then(|page| secondary_tree(page, ch));
            let (d, a) = (dd.clone(), auth.clone());
            x.pages.want((base, keystone), move |(base, keystone)| explore::fetch_page(&d, base, *keystone, &a));
            if let Some(tree) = tree {
                x.trees.want((base, keystone, tree), move |(base, keystone, tree)| {
                    explore::fetch_tree(&dd, base, *keystone, *tree, &auth)
                });
            }
        }
        Topic::Spells => {
            let (d, a) = (dd.clone(), auth.clone());
            x.spells.want(base, move |base| explore::fetch_spells(&d, base, None, &a));
            if let Some(spell) = x.spell(&base, ch) {
                x.partners.want((base, spell), move |(base, spell)| {
                    explore::fetch_spells(&dd, base, Some(*spell), &auth)
                });
            }
        }
        Topic::Abilities => {
            if base.champion.is_some() && auth.has_pro() {
                let picks = ch.picks.clone();
                x.skills.want((base, picks), move |(base, picks)| explore::fetch_skills(&dd, base, picks, &auth));
            }
        }
    }
}

fn retry(s: &mut State) {
    s.explore.forget_failures();
    load(s);
}

/// Called when the screen is shown. Loads what is missing.
pub fn open(s: &mut State) {
    s.explore.stats.choosing = None;
    retry(s);
}

/// The champion page opened (or its champion, role or matchup changed on) this topic.
pub fn open_section(s: &mut State, _topic: Topic) {
    if s.explore.opened.0 != s.champ_key || s.explore.opened.1 != s.role {
        s.explore.opened = (s.champ_key.clone(), s.role);
        // How to look at a table carries over. What was picked in it belonged to the last champion.
        let old = &s.explore.champion;
        s.explore.champion = Choices {
            category: old.category,
            position: old.position,
            sort: old.sort,
            min_games: old.min_games,
            ..Default::default()
        };
    }
    s.explore.champion.choosing = None;
    retry(s);
}

/// Rank, patch or account changed. Answers are kept by the filters they were for, so only
/// failures, which signing in may fix, are dropped.
pub fn filters_changed(s: &mut State) {
    retry(s);
}

/// Takes finished background work. True when something changed on screen.
pub fn poll(s: &mut State, _now: f64, _tx: &mut Tx) -> bool {
    if s.is_scene {
        return false;
    }
    let landed = s.explore.take_answers();
    // One answer can lead to the next question: a keystone's page needs the keystones first.
    load(s);
    landed
}

/// Opens a champion's build in `role`, or in the role it's played in most.
fn open_champion(s: &mut State, id: i64, role: Option<Role>) {
    let Some(dd) = s.dd.clone() else { return };
    let key = dd.champ_key(id);
    let listed = || s.tier_list.iter().filter(|e| e.champion_key == key).max_by_key(|e| e.games).map(|e| e.role);
    let role = role.or_else(|| s.explore.main_role(id)).or_else(listed).unwrap_or(s.role);
    open_build_for(s, &dd.champ_name(id), &key, role);
}

// ---------------------------------------------------------------------------------------------
// Shared pieces
// ---------------------------------------------------------------------------------------------

/// `n` columns that share the width evenly, whatever is in them.
fn columns(n: usize) -> El {
    let tracks: Vec<GridTrack> = vec![share(); n];
    el().w_full().grid_columns(&tracks)
}

/// Sample sizes across every champion reach tens of millions.
fn count(n: i64) -> String {
    if n >= 1_000_000 { format!("{:.1}M", n as f64 / 1e6) } else { games(n) }
}

/// A number against the right edge of its column.
fn cell(w: f32, value: &str, font: TextStyle, color: Color) -> El {
    row().w(w).shrink_by(0.0).pr(6.0).justify_end().child(text(value).font(font).color(color))
}

fn head(c: &Ctx, w: f32, label: &str) -> El {
    cell(w, label, ty::LABEL, c.p.muted)
}

/// A name that takes the space left in its row.
fn name(c: &Ctx, value: &str) -> El {
    text(value)
        .font(ty::BODY_STRONG)
        .color(c.p.text)
        .truncate()
        .help_when_truncated(value)
        .grow(1.0)
        .shrink()
}

fn waiting(c: &Ctx, what: &str) -> El {
    empty_state(what, "Asking Coachless for the numbers.", None, &c.p)
}

fn problem(c: &Ctx, title: &str, error: &ApiError) -> El {
    match error {
        ApiError::Locked => {
            notice("These numbers need Coachless Pro.", Some(unlock_button(c, "unlock-stats")), &c.p)
        }
        ApiError::Other(message) => {
            let again = button("retry-stats", Some(&icons::REFRESH), "Try again", &c.p, retry);
            empty_state(title, message, Some(again), &c.p)
        }
    }
}

/// One quiet line inside a panel, with a way to try again when something failed.
fn small_problem(c: &Ctx, error: &ApiError) -> El {
    let (message, action) = match error {
        ApiError::Locked => ("This needs Coachless Pro.", None),
        ApiError::Other(m) => (m.as_str(), Some(quiet_button("retry-part", None, "Try again", &c.p, retry))),
    };
    col()
        .w_full()
        .gap(6.0)
        .items_start()
        .child(row().w_full().child(text(message).font(ty::LABEL).color(c.p.muted).wrap().shrink()))
        .children(action)
}

fn small_note(c: &Ctx, message: &str) -> El {
    row().w_full().child(text(message).font(ty::LABEL).color(c.p.faint).wrap().shrink())
}

// ---------------------------------------------------------------------------------------------
// Screens
// ---------------------------------------------------------------------------------------------

pub fn view(c: &Ctx) -> El {
    let (s, p) = (c.s, &c.p);
    let topics = segments(Topic::ALL.map(|(topic, label)| {
        let on = s.explore.topic == topic;
        segment("stats-topic", &format!("topic-{label}"), None, Some(label), on, p, move |s: &mut State| {
            s.explore.topic = topic;
            retry(s);
        })
    }));
    // Skill orders only exist per champion, so there is no role to choose for them here.
    let roles = (s.explore.topic != Topic::Abilities).then(|| {
        c.role_control("stats-role", &Role::ALL_WITH_ANY, s.explore.role, |s, role| {
            s.explore.role = role;
            load(s);
        })
    });
    let header = row()
        .w_full()
        .items_end()
        .justify_between()
        .gap(20.0)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(4.0)
                .child(text("Stats").font(ty::TITLE).color(p.text))
                .child(row().max_w(520.0).child(text(WPA_HINT).font(ty::BODY).color(p.muted).wrap().shrink())),
        )
        .child(row().shrink_by(0.0).items_center().gap(10.0).children(roles).child(topics));
    let content = match (&s.dd, &s.build_error) {
        (Some(_), _) => body(c, s.explore.topic),
        (None, Some(error)) => {
            let again = button("retry-stats", Some(&icons::REFRESH), "Try again", p, request_meta);
            empty_state("Couldn't load this patch", error, Some(again), p)
        }
        (None, None) => waiting(c, "Loading this patch"),
    };
    c.page(
        col()
            .w_full()
            .pt(TITLEBAR_H + 26.0)
            .pb(40.0)
            .gap(24.0)
            .child(header)
            .children(s.dd.as_deref().and_then(|dd| match s.explore.topic {
                // An open item takes over the screen, so its details aren't pushed below the fold.
                Topic::Items => s.explore.stats.item.is_none().then(|| switching(c, dd, Kind::Item)),
                Topic::Runes => Some(switching(c, dd, Kind::Rune)),
                Topic::Spells | Topic::Abilities => None,
            }))
            .child(content),
    )
}

/// The same tables inside the champion page, for the open champion and role.
pub fn section(c: &Ctx, topic: Topic) -> El {
    let (s, p) = (c.s, &c.p);
    let locked_matchup = !s.vs_name.is_empty() && !s.account.has_pro() && topic != Topic::Abilities;
    let note = locked_matchup.then(|| {
        let message = format!(
            "Matchup data needs Coachless Pro. These are {}'s numbers against everyone, not just {}.",
            s.champ_name, s.vs_name
        );
        notice(&message, Some(unlock_button(c, "unlock-matchup")), p)
    });
    col().key("explore").w_full().gap(18.0).children(note).child(body(c, topic))
}

fn body(c: &Ctx, topic: Topic) -> El {
    let (Some(dd), Some(base)) = (c.s.dd.as_deref(), base(c.s)) else {
        return waiting(c, "Loading this patch");
    };
    match topic {
        Topic::Items => items(c, dd, base),
        Topic::Runes => runes(c, dd, base),
        Topic::Spells => spells(c, dd, base),
        Topic::Abilities => abilities(c, base),
    }
}

// ---------------------------------------------------------------------------------------------
// Worth switching
// ---------------------------------------------------------------------------------------------

fn switching(c: &Ctx, dd: &DDragonData, kind: Kind) -> El {
    const CARD_H: f32 = 140.0;
    const ABOUT: &str = "The usual choice, then the one that wins more. Role, rank and patch don't change this list.";
    let (s, p) = (c.s, &c.p);
    let shown = if c.compact() { 3 } else { 4 };
    let mut more = None;
    let cards = match s.explore.highlights.get(&()) {
        Shown::Failed(error) => small_problem(c, error),
        // Holds the space, so the table below doesn't jump when these arrive.
        Shown::Loading => columns(shown).gap(12.0).children((0..shown).map(|_| {
            el().w_full().h(CARD_H).radius(16.0).fill(p.panel)
        })),
        Shown::Ready(highlights) => {
            let rows: Vec<&Highlight> = highlights.rows.iter().filter(|h| h.kind == kind).collect();
            if rows.len() > shown {
                let all = s.explore.all_highlights;
                let label = if all { "Show fewer".into() } else { format!("Show all {}", rows.len()) };
                more = Some(quiet_button("more-switches", None, &label, p, |s: &mut State| {
                    s.explore.all_highlights = !s.explore.all_highlights;
                }));
            }
            if rows.is_empty() {
                small_note(c, "Every champion's usual choice is also its best one right now.")
            } else {
                let limit = if s.explore.all_highlights { rows.len() } else { shown };
                columns(shown)
                    .gap(12.0)
                    .children(rows.into_iter().take(limit).map(|h| switch_card(c, dd, h, CARD_H)))
            }
        }
    };
    col()
        .key("switching")
        .w_full()
        .gap(12.0)
        .child(
            row()
                .w_full()
                .h(28.0)
                .items_center()
                .gap(12.0)
                .child(heading("Worth switching", p))
                .child(
                    text(ABOUT)
                        .font(ty::LABEL)
                        .color(p.muted)
                        .truncate()
                        .help_when_truncated(ABOUT)
                        .grow(1.0)
                        .shrink(),
                )
                .children(more),
        )
        .child(cards)
}

fn switch_card(c: &Ctx, dd: &DDragonData, h: &Highlight, height: f32) -> El {
    let p = &c.p;
    let (champion, champion_name) = (h.champion, dd.champ_name(h.champion));
    let line = |pick: &Pick, strong: bool| {
        let art = match h.kind {
            Kind::Item => c.item(pick.id, &pick.name, 26.0),
            Kind::Rune => c.rune(&dd.rune_icon(pick.id), &pick.name, 26.0),
        };
        row()
            .w_full()
            .gap(9.0)
            .items_center()
            .child(art.opacity(if strong { 1.0 } else { 0.6 }))
            .child(
                text(&pick.name)
                    .font(if strong { ty::LABEL_STRONG } else { ty::LABEL })
                    .color(if strong { p.text } else { p.muted })
                    .truncate()
                    .help_when_truncated(&pick.name)
                    .grow(1.0)
                    .shrink(),
            )
            .child(text(wpa(Some(pick.wpa))).font(ty::NUM).color(wpa_color(Some(pick.wpa), p)))
    };
    pressable(
        col()
            .key(format!("switch-{champion}-{}", h.slot))
            .w_full()
            .min_w(0.0)
            .h(height)
            .padding(14.0)
            .gap(8.0)
            .justify_between()
            .radius(16.0)
            .continuous_corners()
            .fill(p.panel),
        p,
        move |s: &mut State| open_champion(s, champion, None),
    )
    .press_scale(0.985)
    .label(format!(
        "{champion_name}, {}: {} {} WPA instead of {} {}. Open build",
        h.slot,
        h.better.name,
        wpa(Some(h.better.wpa)),
        h.popular.name,
        wpa(Some(h.popular.wpa)),
    ))
    .child(
        row()
            .w_full()
            .gap(9.0)
            .items_center()
            .child(c.portrait(&dd.champ_key(champion), &champion_name, 30.0))
            .child(name(c, &champion_name))
            .child(text(&h.slot).font(ty::SMALL).color(p.faint)),
    )
    .child(line(&h.popular, false))
    .child(line(&h.better, true))
}

// ---------------------------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------------------------

struct Column {
    label: &'static str,
    help: &'static str,
    w: f32,
    sort: Option<Sort>,
    /// Left out when the details take up part of the width.
    extra: bool,
}

const COLUMNS: [Column; 5] = [
    Column { label: "WPA", help: WPA_HINT, w: 76.0, sort: Some(Sort::Wpa), extra: false },
    Column {
        label: "Win rate",
        help: "Win rate of players who bought it",
        w: 88.0,
        sort: Some(Sort::Winrate),
        extra: false,
    },
    Column {
        label: "Expected",
        help: "Win rate of players in the same position just before buying. WPA is the difference.",
        w: 88.0,
        sort: None,
        extra: true,
    },
    Column { label: "Bought", help: "Share of all purchases in this table", w: 78.0, sort: None, extra: true },
    Column {
        label: "Games",
        help: "Games it was bought in",
        w: 80.0,
        sort: Some(Sort::Games),
        extra: false,
    },
];

fn items(c: &Ctx, dd: &DDragonData, base: Base) -> El {
    let (s, p) = (c.s, &c.p);
    let ch = choices(s);
    let q = item_query(base, ch);
    let table = match s.explore.items.get(&q) {
        Shown::Failed(error) => problem(c, "Couldn't load items", error),
        Shown::Loading => waiting(c, "Loading items"),
        Shown::Ready(all) => {
            let rows = visible_items(dd, all, ch);
            if !rows.is_empty() {
                item_table(c, ch, rows)
            } else if all.is_empty() {
                empty_state("Nobody bought these", "Try another role, position or patch.", None, p)
            } else if ch.min_games > 0 && ch.search.text.trim().is_empty() {
                let any = button("any-sample", None, "Show every sample", p, |s: &mut State| {
                    change(s, |ch| ch.min_games = 0);
                });
                empty_state("Only small samples here", "Everything was bought in too few games to trust.", Some(any), p)
            } else {
                empty_state("No items match", "Try another name or a smaller number of games.", None, p)
            }
        }
    };
    col()
        .w_full()
        .gap(16.0)
        .child(item_filters(c, &q))
        .children(base.champion.is_some().then(|| after_filters(c, dd, &q)))
        .child(
            row()
                .w_full()
                .gap(16.0)
                .items_start()
                .child(col().grow(1.0).shrink().min_w(0.0).child(table))
                .children(ch.item.map(|id| item_details(c, dd, &q, id))),
        )
        .children(ch.choosing.map(|what| after_menu(c, dd, base, what)))
}

/// The rows that pass the search and sample filters, sorted.
fn visible_items(dd: &DDragonData, all: &[ItemRow], ch: &Choices) -> Rc<[ItemRow]> {
    let query = normalize_name(&ch.search.text);
    let mut rows: Vec<ItemRow> = all
        .iter()
        .filter(|r| r.games >= ch.min_games)
        .filter(|r| query.is_empty() || normalize_name(&dd.item_name(r.id)).contains(&query))
        .cloned()
        .collect();
    match ch.sort {
        Sort::Wpa => rows.sort_by(|a, b| b.wpa.total_cmp(&a.wpa)),
        Sort::Winrate => rows.sort_by(|a, b| b.winrate.total_cmp(&a.winrate)),
        Sort::Games => rows.sort_by_key(|r| std::cmp::Reverse(r.games)),
    }
    rows.into()
}

fn item_filters(c: &Ctx, q: &ItemQuery) -> El {
    let p = &c.p;
    let ch = choices(c.s);
    let categories = segments(Category::LISTED.into_iter().filter(|k| k.offered(q.base.role)).map(|category| {
        let label = category.label();
        segment("category", &format!("category-{label}"), None, Some(label), q.category == category, p, move |s: &mut State| {
            // The open item isn't in the other table.
            change(s, |ch| (ch.category, ch.item) = (category, None));
        })
    }));
    let positions = q.category.has_positions().then(|| {
        segments(Position::ALL.map(|position| {
            let label = position.label();
            segment("position", &format!("position-{label}"), None, Some(label), q.position == position, p, move |s: &mut State| {
                change(s, |ch| ch.position = position);
            })
            .help(if position == Position::Any { "Bought at any point" } else { "Which finished item it was" })
        }))
    });
    let samples = segments([(0, "Any"), (MIN_GAMES, "200+"), (COMMON_GAMES, "1k+"), (10_000, "10k+")].map(|(n, label)| {
        segment("sample", &format!("sample-{n}"), None, Some(label), ch.min_games == n, p, move |s: &mut State| {
            change(s, |ch| ch.min_games = n);
        })
        .label(if n == 0 { "Any number of games".into() } else { format!("At least {n} games") })
    }));
    let search = row()
        .h(36.0)
        .w(180.0)
        .px(11.0)
        .gap(8.0)
        .items_center()
        .radius(11.0)
        .fill(Color::srgba(0xFFFFFF0D))
        .child(ui_icon_el(&icons::SEARCH, 14.0, p.faint))
        .child(
            text_input(&ch.search, ty::LABEL)
                .key("item-search")
                .label("Find an item")
                .placeholder("Find an item", p.faint)
                .color(p.text)
                .grow(1.0)
                .shrink()
                .on_edit(|s: &mut State| &mut choices_mut(s).search),
        );
    row()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(10.0)
        .child(categories)
        .children(positions)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(text("Games").font(ty::LABEL).color(p.muted))
                .child(samples),
        )
        .child(search)
}

fn after_key(what: Earlier) -> String {
    format!("after-{}", what.label())
}

/// Narrows the table to games where these choices came first.
fn after_filters(c: &Ctx, dd: &DDragonData, q: &ItemQuery) -> El {
    let p = &c.p;
    let open = choices(c.s).choosing;
    let chips = Earlier::ALL.into_iter().filter(|what| what.applies(q.category, q.position)).map(|what| {
        let chosen = q.after.get(what);
        let chip = row()
            .key(after_key(what))
            .h(32.0)
            .pl(if chosen.is_some() { 6.0 } else { 11.0 })
            .pr(9.0)
            .gap(6.0)
            .items_center()
            .radius(10.0)
            .fill(if chosen.is_some() { p.raised } else { Color::srgba(FAINT_FILL) });
        let chip = pressable(chip, p, move |s: &mut State| change(s, |ch| ch.choosing = Some(what)))
            .expanded(open == Some(what));
        match chosen {
            Some(id) => {
                let label = option_name(dd, what, id);
                chip.label(format!("{}: {label}", what.label()))
                    .help(what.label())
                    .child(option_art(c, dd, what, id, 22.0))
                    .child(row().max_w(150.0).child(text(&label).font(ty::LABEL_STRONG).color(p.text).truncate().shrink()))
            }
            None => chip.child(text(what.label()).font(ty::LABEL).color(p.muted)),
        }
        .child(ui_icon_el(&icons::CHEVRON_DOWN, 11.0, p.faint))
    });
    let clear = (!q.after.is_empty()).then(|| {
        quiet_button("clear-after", None, "Clear", p, |s: &mut State| change(s, |ch| ch.after = After::default()))
    });
    row()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(6.0)
        .child(
            text("After").font(ty::LABEL).color(p.muted).help("Only count games where these were chosen first"),
        )
        .children(chips)
        .children(clear)
}

fn option_name(dd: &DDragonData, what: Earlier, id: i64) -> String {
    if what == Earlier::Keystone { dd.rune_name(id) } else { dd.item_name(id) }
}

fn option_art(c: &Ctx, dd: &DDragonData, what: Earlier, id: i64, size: f32) -> El {
    let label = option_name(dd, what, id);
    if what == Earlier::Keystone { c.rune(&dd.rune_icon(id), &label, size) } else { c.item(id, &label, size) }
}

fn after_menu(c: &Ctx, dd: &DDragonData, base: Base, what: Earlier) -> El {
    const OPTION_H: f32 = 36.0;
    let (x, p) = (&c.s.explore, &c.p);
    let most_common = |mut rows: Vec<(i64, i64)>| {
        rows.sort_by_key(|r| std::cmp::Reverse(r.1));
        rows.truncate(OPTIONS_SHOWN);
        rows
    };
    let options = if what == Earlier::Keystone {
        match x.keystones.get(&base) {
            Shown::Ready(rows) => Ok(most_common(rows.iter().map(|r| (r.id, r.games)).collect())),
            Shown::Failed(e) => Err(Some(e)),
            Shown::Loading => Err(None),
        }
    } else {
        match x.options.get(&ItemQuery::options(base, what)) {
            Shown::Ready(rows) => Ok(most_common(rows.iter().map(|r| (r.id, r.games)).collect())),
            Shown::Failed(e) => Err(Some(e)),
            Shown::Loading => Err(None),
        }
    };
    let chosen = choices(c.s).after.get(what);
    let option = |id: Option<i64>, n: Option<i64>| {
        let label = id.map_or_else(|| "Any".into(), |id| option_name(dd, what, id));
        let on = chosen == id;
        pressable(
            row()
                .key(format!("option-{}", id.unwrap_or(0)))
                .w_full()
                .h(OPTION_H)
                .px(8.0)
                .gap(9.0)
                .items_center()
                .radius(9.0),
            p,
            move |s: &mut State| {
                change(s, |ch| {
                    ch.after.set(what, id);
                    ch.choosing = None;
                });
            },
        )
        .press_scale(1.0)
        .role("menuitem")
        .children(id.map(|id| option_art(c, dd, what, id, 24.0)))
        .child(
            text(&label)
                .font(if on { ty::LABEL_STRONG } else { ty::LABEL })
                .color(if on { p.text } else { p.muted })
                .truncate()
                .help_when_truncated(&label)
                .grow(1.0)
                .shrink(),
        )
        .children(n.map(|n| text(count(n)).font(ty::NUM_SMALL).color(p.faint)))
        .child(ui_icon_el(&icons::CHECK, 14.0, if on { p.text } else { Color::TRANSPARENT }))
    };
    let list = match options {
        Ok(rows) => {
            let h = (rows.len() + 1) as f32 * OPTION_H;
            col()
                .key("after-options")
                .w_full()
                .h(h.min(330.0))
                .scroll(ScrollSpec { stick_bottom: false })
                .child(option(None, None))
                .children(rows.into_iter().map(|(id, n)| option(Some(id), Some(n))))
        }
        Err(Some(error)) => el().w_full().padding(10.0).child(small_problem(c, error)),
        Err(None) => el().w_full().padding(10.0).child(small_note(c, "Loading choices.")),
    };
    let anchor = after_key(what);
    col()
        .key("after-menu")
        .role("menu")
        .w(280.0)
        .padding(6.0)
        .radius(14.0)
        .continuous_corners()
        .fill(Color::srgba(0x1D1F22F2))
        .backdrop_blur(30.0)
        .border_gradient(1.0, Color::srgba(0xFFFFFF24), Color::srgba(0xFFFFFF0C))
        .shadow(12.0, 40.0, Color::srgba(0x000000A0))
        .anchored(anchor.clone(), Side::Bottom, Align::Start, 8.0)
        .focus_return(anchor)
        // Grows out of the button that opened it.
        .transition(Transition::scale_anchor(0.96, Vec2 { x: 0.0, y: 0.0 }).springs(motion::pair::SNAP))
        .modal(true, |s: &mut State| choices_mut(s).choosing = None)
        .child(list)
}

fn item_table(c: &Ctx, ch: &Choices, rows: Rc<[ItemRow]>) -> El {
    let p = &c.p;
    let narrow = ch.item.is_some();
    let header = row()
        .w_full()
        .h(34.0)
        .px(12.0)
        .items_center()
        .child(el().grow(1.0).child(text("Item").font(ty::LABEL).color(p.muted)))
        .children(COLUMNS.iter().filter(|column| !(narrow && column.extra)).map(|column| {
            let Some(sort) = column.sort else {
                return head(c, column.w, column.label).help(column.help);
            };
            let on = ch.sort == sort;
            row().w(column.w).shrink_by(0.0).justify_end().child(
                pressable(
                    row().key(format!("sort-{}", column.label)).h(28.0).px(6.0).gap(4.0).items_center().radius(7.0),
                    p,
                    move |s: &mut State| change(s, |ch| ch.sort = sort),
                )
                .label(format!("Sort by {}", column.label))
                .help(column.help)
                .children(on.then(|| ui_icon_el(&icons::CHEVRON_DOWN, 11.0, p.text)))
                .child(
                    text(column.label)
                        .font(if on { ty::LABEL_STRONG } else { ty::LABEL })
                        .color(if on { p.text } else { p.muted }),
                ),
            )
        }));
    let keys = rows.clone();
    let list = col().key("item-rows").w_full().virtual_rows(
        rows.len(),
        ROW_H,
        move |_: &State, i| format!("item-{}", keys[i].id).into(),
        move |s: &State, i| item_row(s, &rows[i], narrow),
    );
    col().w_full().child(header).child(list)
}

fn item_row(s: &State, r: &ItemRow, narrow: bool) -> El {
    let p = palette(None);
    let c = Ctx { s, p, w: 0.0, h: 0.0 };
    let (id, open) = (r.id, choices(s).item == Some(r.id));
    let label = s.dd.as_ref().map(|d| d.item_name(id)).unwrap_or_default();
    let sample = format!("{}{}", count(r.games), if r.capped { "+" } else { "" });
    let values = [
        (wpa(Some(r.wpa)), ty::NUM, wpa_color(Some(r.wpa), &p)),
        (format!("{:.1}%", r.winrate), ty::NUM_SMALL, p.text),
        (format!("{:.1}%", r.expected), ty::NUM_SMALL, p.muted),
        (format!("{:.1}%", r.share), ty::NUM_SMALL, p.muted),
        (sample.clone(), ty::NUM_SMALL, p.muted),
    ];
    pressable(
        row()
            .w_full()
            .h(ROW_H)
            .px(12.0)
            .items_center()
            .radius(12.0)
            .fill(if open { p.raised } else { Color::TRANSPARENT }),
        &p,
        move |s: &mut State| change(s, |ch| ch.item = (ch.item != Some(id)).then_some(id)),
    )
    .press_scale(1.0)
    .expanded(open)
    .label(format!("{label}, {} WPA in {sample} games. When to buy it", wpa(Some(r.wpa))))
    .child(
        row()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(12.0)
            .items_center()
            .child(c.item(id, &label, 30.0))
            .child(name(&c, &label)),
    )
    .children(
        COLUMNS
            .iter()
            .zip(values)
            .filter(|(column, _)| !(narrow && column.extra))
            .map(|(column, (value, font, color))| cell(column.w, &value, font, color)),
    )
}

/// When an item is worth buying, and for whom.
fn item_details(c: &Ctx, dd: &DDragonData, q: &ItemQuery, id: i64) -> El {
    let (x, p) = (&c.s.explore, &c.p);
    let label = dd.item_name(id);
    let known = x.items.answer(q).and_then(|rows| rows.iter().find(|r| r.id == id));
    let header = row()
        .w_full()
        .shrink_by(0.0)
        .padding(16.0)
        .gap(12.0)
        .items_center()
        .child(c.item(id, &label, 44.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(text(&label).font(ty::HEADING).color(p.text).truncate().help_when_truncated(&label))
                .children(known.map(|r| {
                    row()
                        .gap(6.0)
                        .items_baseline()
                        .child(text(wpa(Some(r.wpa))).font(ty::NUM).color(wpa_color(Some(r.wpa), p)))
                        .child(text(format!("WPA in {} games", count(r.games))).font(ty::NUM_SMALL).color(p.muted))
                })),
        )
        .child(icon_button("close-item", &icons::CLOSE, "Close", p, |s: &mut State| change(s, |ch| ch.item = None)));
    let splits = match x.splits.get(&(*q, id)) {
        Shown::Ready(splits) => when_to_buy(c, dd, splits),
        Shown::Failed(error) => small_problem(c, error),
        Shown::Loading if q.base.champion.is_none() => small_note(
            c,
            "Working out when to buy it. Across every champion this can take most of a minute.",
        ),
        Shown::Loading => small_note(c, "Working out when to buy it."),
    };
    let content = col()
        .key("item-details-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(16.0)
        .pb(16.0)
        .gap(20.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .scroll_edge_fade(20.0)
        .child(splits)
        .child(item_users(c, dd, q, id));
    // Stays beside the table while its rows scroll past.
    el().key("item-details")
        .w(if c.compact() { 344.0 } else { 384.0 })
        .shrink_by(0.0)
        .sticky_top(TITLEBAR_H + 12.0)
        .child(
            panel(p)
                .padding(0.0)
                .h((c.h - TITLEBAR_H - 36.0).min(860.0))
                .clip_rounded(18.0)
                .child(header)
                .child(content),
        )
        .transition(Transition::none())
}

fn when_to_buy(c: &Ctx, dd: &DDragonData, splits: &Splits) -> El {
    let p = &c.p;
    if splits.games < MIN_GAMES {
        return small_note(c, "Too few games to say when it's worth buying.");
    }
    let answer = col()
        .w_full()
        .gap(3.0)
        .child(row().w_full().child(text(splits.behind()).font(ty::BODY_STRONG).color(p.text).wrap().shrink()))
        .children(
            splits
                .enemies()
                .map(|m| row().w_full().child(text(m).font(ty::LABEL.lh(18.0)).color(p.muted).wrap().shrink())),
        );
    let group = |title: &str, cells: El| {
        col().w_full().gap(6.0).child(text(title).font(ty::LABEL).color(p.muted)).child(cells)
    };
    let parts: Vec<&(i64, Split)> = splits.components.iter().filter(|(_, s)| s.wpa.is_some()).take(4).collect();
    let components = (!parts.is_empty()).then(|| {
        let cells = parts.iter().map(|(id, split)| {
            let label = dd.item_name(*id);
            row()
                .gap(7.0)
                .items_center()
                .help(format!("{label}, {} games", count(split.games)))
                .child(c.item(*id, &label, 24.0))
                .child(text(wpa(split.wpa)).font(ty::NUM_SMALL).color(wpa_color(split.wpa, p)))
        });
        group("Parts bought on the way", row().w_full().flex_wrap().gap(14.0).children(cells))
    });
    col()
        .w_full()
        .gap(16.0)
        .child(answer)
        .children(
            SITUATIONS
                .iter()
                .zip(&splits.situations)
                .map(|(situation, cells)| group(situation.title, split_cells(c, &situation.labels, cells))),
        )
        .child(group("As your", split_cells(c, &["1st", "2nd", "3rd", "4th", "5th", "6th"], &splits.positions)))
        .child(group("By rank", split_cells(c, &RANKS, &splits.ranks)))
        .children(components)
}

/// Side by side WPA, with the best one raised when it is clearly the best.
fn split_cells(c: &Ctx, labels: &[&str], splits: &[Split]) -> El {
    const CLEARLY: f64 = 0.2;
    let p = &c.p;
    let scored = || splits.iter().filter_map(|s| s.wpa);
    let best = scored().fold(f64::NEG_INFINITY, f64::max);
    let clear = best - scored().fold(f64::INFINITY, f64::min) >= CLEARLY;
    columns(labels.len()).gap(4.0).children(labels.iter().zip(splits).map(|(label, split)| {
        let raised = clear && split.wpa == Some(best);
        let help = if split.wpa.is_some() {
            format!("{} games", count(split.games))
        } else {
            format!("Only {} games", count(split.games))
        };
        col()
            .w_full()
            .min_w(0.0)
            .py(7.0)
            .gap(1.0)
            .items_center()
            .radius(9.0)
            .fill(if raised { p.raised } else { Color::srgba(FAINT_FILL) })
            .help(help)
            .child(text(*label).font(ty::SMALL).color(if raised { p.text } else { p.muted }))
            .child(
                text(wpa(split.wpa))
                    .font(if labels.len() > 3 { ty::NUM_SMALL } else { ty::NUM })
                    .color(wpa_color(split.wpa, p)),
            )
    }))
}

fn item_users(c: &Ctx, dd: &DDragonData, q: &ItemQuery, id: i64) -> El {
    let p = &c.p;
    let common = choices(c.s).common_users;
    let order = segments([(false, "Best"), (true, "Most common")].map(|(by_games, label)| {
        segment("users", &format!("users-{by_games}"), None, Some(label), common == by_games, p, move |s: &mut State| {
            change(s, |ch| ch.common_users = by_games);
        })
    }));
    let lists = match c.s.explore.users.get(&UsersQuery::new(q, id, common)) {
        Shown::Failed(error) => small_problem(c, error),
        Shown::Loading => small_note(c, "Loading champions."),
        Shown::Ready(users) => {
            let role = (q.base.role != Role::All).then_some(q.base.role);
            columns(2)
                .gap(14.0)
                .items_start()
                .child(user_list(c, dd, "Bought by", &users.buyers, role))
                // Enemies can be in any lane.
                .child(user_list(c, dd, "Against", &users.targets, None))
        }
    };
    let ignored = (!q.after.is_empty()).then(|| small_note(c, "Champions are listed whatever you chose under After."));
    col()
        .w_full()
        .gap(10.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(heading("Champions", p))
                .child(order),
        )
        .child(lists)
        .children(ignored)
}

fn user_list(c: &Ctx, dd: &DDragonData, title: &str, users: &[User], role: Option<Role>) -> El {
    let p = &c.p;
    let rows = users.iter().take(USERS_SHOWN).map(|u| {
        let (id, label) = (u.champion, dd.champ_name(u.champion));
        pressable(
            row().key(format!("{title}-{id}")).w_full().h(36.0).px(6.0).gap(8.0).items_center().radius(9.0),
            p,
            move |s: &mut State| open_champion(s, id, role),
        )
        .press_scale(1.0)
        .label(format!("{title} {label}, {} WPA in {} games. Open build", wpa(Some(u.wpa)), count(u.games)))
        .help(format!("{label}, {} games", count(u.games)))
        .child(c.portrait(&dd.champ_key(id), &label, 24.0))
        .child(text(&label).font(ty::LABEL).color(p.text).truncate().grow(1.0).shrink())
        .child(text(wpa(Some(u.wpa))).font(ty::NUM_SMALL).color(wpa_color(Some(u.wpa), p)))
    });
    col()
        .w_full()
        .min_w(0.0)
        .child(el().px(6.0).pb(4.0).child(text(title).font(ty::LABEL).color(p.muted)))
        .children(rows)
        .children(users.is_empty().then(|| el().px(6.0).child(small_note(c, "Too few games."))))
}

// ---------------------------------------------------------------------------------------------
// Runes
// ---------------------------------------------------------------------------------------------

fn runes(c: &Ctx, dd: &DDragonData, base: Base) -> El {
    let (x, p) = (&c.s.explore, &c.p);
    let rows = match x.keystones.get(&base) {
        Shown::Failed(error) => return problem(c, "Couldn't load runes", error),
        Shown::Loading => return waiting(c, "Loading runes"),
        Shown::Ready(rows) => rows,
    };
    let Some(keystone) = x.keystone(&base, choices(c.s)) else {
        return empty_state("Not enough games", "Try another role, or widen the rank to All Ranks.", None, p);
    };
    let list = panel(p)
        .padding(10.0)
        .child(
            row()
                .w_full()
                .h(32.0)
                .px(8.0)
                .items_center()
                .child(el().grow(1.0).child(text("Keystone").font(ty::LABEL).color(p.muted)))
                .child(head(c, KEYSTONE_WPA_W, "WPA"))
                .child(head(c, KEYSTONE_GAMES_W, "Games")),
        )
        .children(rows.iter().map(|r| keystone_row(c, dd, r, r.id == keystone)));
    let page = match x.pages.get(&(base, keystone)) {
        Shown::Failed(error) => small_problem(c, error),
        Shown::Loading => waiting(c, "Loading the rune page"),
        Shown::Ready(page) => rune_page(c, dd, base, keystone, page),
    };
    row()
        .w_full()
        .gap(16.0)
        .items_start()
        // Wide enough for "Grasp of the Undying" beside its numbers.
        .child(el().w(if c.compact() { 326.0 } else { 344.0 }).shrink_by(0.0).child(list))
        .child(col().grow(1.0).shrink().min_w(0.0).child(panel(p).child(page)))
}

const KEYSTONE_WPA_W: f32 = 50.0;
const KEYSTONE_GAMES_W: f32 = 48.0;

fn keystone_row(c: &Ctx, dd: &DDragonData, r: &RuneRow, on: bool) -> El {
    let p = &c.p;
    let (id, label) = (r.id, dd.rune_name(r.id));
    pressable(
        row()
            .key(format!("keystone-{id}"))
            .w_full()
            .h(40.0)
            .px(8.0)
            .items_center()
            .radius(10.0)
            .fill(if on { p.raised } else { Color::TRANSPARENT }),
        p,
        move |s: &mut State| change(s, |ch| (ch.keystone, ch.tree) = (Some(id), None)),
    )
    .press_scale(1.0)
    .checked(on)
    .label(format!("{label}, {} WPA in {} games", wpa(Some(r.wpa)), count(r.games)))
    // Rarely taken ones sit at the end, where their numbers can't pass for a recommendation.
    .opacity(if r.games < COMMON_GAMES { 0.55 } else { 1.0 })
    .child(
        row()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(8.0)
            .items_center()
            .child(c.rune(&dd.rune_icon(id), &label, 26.0))
            .child(name(c, &label)),
    )
    .child(cell(KEYSTONE_WPA_W, &wpa(Some(r.wpa)), ty::NUM, wpa_color(Some(r.wpa), p)))
    .child(cell(KEYSTONE_GAMES_W, &count(r.games), ty::NUM_SMALL, p.muted))
}

/// The colour of a rune's WPA. Too few games to trust, and it stays grey.
fn trusted_color(r: &RuneRow, p: &Palette) -> Color {
    if r.games < COMMON_GAMES { p.faint } else { wpa_color(Some(r.wpa), p) }
}

/// The chosen keystone's page, laid out as the client does.
fn rune_page(c: &Ctx, dd: &DDragonData, base: Base, keystone: i64, page: &RunePage) -> El {
    // Both halves start with a header this tall, so their rune rows line up.
    const HEADER_H: f32 = 84.0;
    let (x, p) = (&c.s.explore, &c.p);
    let main = explore::keystone_tree(dd, keystone);
    let label = dd.rune_name(keystone);
    let title = row()
        .w_full()
        .h(HEADER_H)
        .gap(14.0)
        .items_center()
        .child(c.rune(&dd.rune_icon(keystone), &label, 56.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(&label)
                        .font(if c.compact() { ty::HEADING } else { ty::TITLE })
                        .color(p.text)
                        .truncate()
                        .help_when_truncated(&label),
                )
                .children(
                    main.and_then(|id| dd.tree(id))
                        .map(|tree| text(&tree.name).font(ty::BODY).color(p.muted)),
                ),
        );
    let primary = col()
        .w_full()
        .min_w(0.0)
        .gap(14.0)
        .child(title)
        .children(main.map(|tree| rune_rows(c, dd, tree, &page.primary)));
    let chosen = secondary_tree(page, choices(c.s));
    let tabs = columns(page.trees.len().max(1)).gap(4.0).children(page.trees.iter().map(|&(id, percent)| {
        let on = chosen == Some(id);
        let (icon, label) = dd.tree(id).map(|t| (t.icon.clone(), t.name.clone())).unwrap_or_default();
        pressable(
            col()
                .key(format!("tree-{id}"))
                .w_full()
                .min_w(0.0)
                .h(48.0)
                .gap(2.0)
                .items_center()
                .justify_center()
                .radius(10.0)
                .fill(if on { p.raised } else { Color::srgba(FAINT_FILL) }),
            p,
            move |s: &mut State| change(s, |ch| ch.tree = Some(id)),
        )
        .checked(on)
        .label(format!("{label}, taken by {percent:.0}%"))
        .help(format!("{label}, taken second by {percent:.1}%"))
        .child(c.rune(&icon, &label, 18.0).opacity(if on { 1.0 } else { 0.6 }))
        .child(text(format!("{percent:.0}%")).font(ty::NUM_SMALL).color(if on { p.text } else { p.muted }))
    }));
    let secondary_rows = chosen.map(|tree| match x.trees.get(&(base, keystone, tree)) {
        Shown::Ready(rows) => rune_rows(c, dd, tree, rows),
        Shown::Failed(error) => small_problem(c, error),
        Shown::Loading => small_note(c, "Loading secondary runes."),
    });
    let picker = col()
        .w_full()
        .h(HEADER_H)
        .justify_between()
        .child(
            row()
                .w_full()
                .items_baseline()
                .gap(8.0)
                .children(chosen.and_then(|id| dd.tree(id)).map(|tree| heading(&tree.name, p)))
                .child(text("Secondary tree").font(ty::LABEL).color(p.muted)),
        )
        .child(tabs);
    let secondary = col().w_full().min_w(0.0).gap(14.0).child(picker).children(secondary_rows);
    let trees = el()
        .w_full()
        .grid_columns(&[share(), GridTrack::fixed(1.0), share()])
        .gap(if c.compact() { 16.0 } else { 24.0 })
        .child(primary)
        .child(el().w_full().self_stretch().fill(p.line))
        .child(secondary);
    let shards = columns(3).gap(24.0).items_start().children(
        ["Offense", "Flex", "Defense"].iter().zip(&page.shards).map(|(title, rows)| shard_list(c, dd, title, rows)),
    );
    col()
        .w_full()
        .gap(18.0)
        .child(trees)
        .child(
            col()
                .w_full()
                .pt(16.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
                .child(shards),
        )
        .child(small_note(
            c,
            "The ring marks the best choice in a row that enough players take. Hover a rune to see what it did.",
        ))
}

fn rune_rows(c: &Ctx, dd: &DDragonData, tree: i64, stats: &[RuneRow]) -> El {
    let rows = dd.tree(tree).map(|t| t.rows.as_slice()).unwrap_or_default();
    // The first row holds the keystones.
    col().w_full().gap(10.0).children(rows.iter().skip(1).map(|options| {
        let stat = |id: i64| stats.iter().find(|r| r.id == id);
        let taken: Vec<&RuneRow> = options.iter().filter_map(|r| stat(r.id)).collect();
        let best = explore::best_rune(&taken);
        columns(options.len().max(1))
            .gap(6.0)
            .children(options.iter().map(|r| rune_cell(c, r, stat(r.id), best == Some(r.id))))
    }))
}

fn rune_cell(c: &Ctx, meta: &RuneMeta, stat: Option<&RuneRow>, best: bool) -> El {
    let p = &c.p;
    let icon = c.rune(&meta.icon, &meta.name, 34.0);
    let ring = el().size(42.0, 42.0).radius(21.0).center();
    let ring = match stat {
        Some(_) if best => ring.fill(p.raised).border(1.5, p.tint).child(icon),
        Some(_) => ring.child(icon),
        None => ring.child(icon.grayscale(1.0).opacity(0.35)),
    };
    let name_font = ty::SMALL.lh(14.0);
    let label = text(&meta.name).font(name_font).color(if best { p.text } else { p.muted });
    // Narrow cells fit two lines, or every "Legend: ..." would be cut to the same few letters.
    let label = if c.compact() {
        row().w_full().h(33.0).pt(4.0).justify_center().child(label.align(Align::Center).wrap().max_lines(2).shrink())
    } else {
        row().w_full().pt(4.0).justify_center().child(label.truncate().shrink())
    };
    let help = match stat {
        None => format!("{}, hardly ever taken", meta.name),
        Some(r) if r.effects.is_empty() => format!("{}, {} games", meta.name, count(r.games)),
        Some(r) => format!("{}, {} games. {}", meta.name, count(r.games), r.effects),
    };
    col()
        .w_full()
        .min_w(0.0)
        .gap(1.0)
        .items_center()
        .help(help)
        .child(ring)
        .child(label)
        .child(
            text(wpa(stat.map(|r| r.wpa)))
                .font(ty::NUM)
                .color(stat.map_or(p.faint, |r| trusted_color(r, p))),
        )
        .child(text(stat.map_or_else(String::new, |r| count(r.games))).font(ty::NUM_SMALL).color(p.faint))
}

fn shard_list(c: &Ctx, dd: &DDragonData, title: &str, rows: &[RuneRow]) -> El {
    let p = &c.p;
    let best = explore::best_rune(&rows.iter().collect::<Vec<_>>());
    col()
        .w_full()
        .min_w(0.0)
        .gap(2.0)
        .child(el().pb(4.0).child(text(title).font(ty::LABEL).color(p.muted)))
        .children(rows.iter().map(|r| {
            let label = dd.rune_name(r.id);
            let color = if best == Some(r.id) { p.text } else { p.muted };
            row()
                .w_full()
                .h(42.0)
                .gap(9.0)
                .items_center()
                .child(c.rune(shard_icon(r.id).unwrap_or_default(), &label, 22.0))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .child(text(&label).font(ty::LABEL).color(color).truncate().help_when_truncated(&label))
                        .child(text(format!("{} games", count(r.games))).font(ty::NUM_SMALL).color(p.faint)),
                )
                .child(text(wpa(Some(r.wpa))).font(ty::NUM).color(trusted_color(r, p)))
        }))
        .children(rows.is_empty().then(|| small_note(c, "Too few games.")))
}

// ---------------------------------------------------------------------------------------------
// Summoner spells
// ---------------------------------------------------------------------------------------------

fn spells(c: &Ctx, dd: &DDragonData, base: Base) -> El {
    let (x, p) = (&c.s.explore, &c.p);
    let rows = match x.spells.get(&base) {
        Shown::Failed(error) => return problem(c, "Couldn't load summoner spells", error),
        Shown::Loading => return waiting(c, "Loading summoner spells"),
        Shown::Ready(rows) => rows,
    };
    let Some(spell) = x.spell(&base, choices(c.s)) else {
        return empty_state("Not enough games", "Try another role, or widen the rank to All Ranks.", None, p);
    };
    let partners = match x.partners.get(&(base, spell)) {
        Shown::Failed(error) => small_problem(c, error),
        Shown::Loading => waiting(c, "Loading partners"),
        Shown::Ready(rows) => spell_table(c, dd, rows, None),
    };
    let side = |title: String, table: El| {
        panel(p).min_w(0.0).padding(12.0).gap(8.0).child(el().px(8.0).pt(4.0).child(heading(&title, p))).child(table)
    };
    columns(2)
        .gap(16.0)
        .items_start()
        .child(side("Every spell".into(), spell_table(c, dd, rows, Some(spell))))
        .child(side(format!("Best with {}", dd.spell_name(spell)), partners))
}

/// With `chosen`, pressing a spell shows its partners.
fn spell_table(c: &Ctx, dd: &DDragonData, rows: &[SpellRow], chosen: Option<i64>) -> El {
    const WIDTHS: [f32; 4] = [58.0, 70.0, 58.0, 60.0];
    let p = &c.p;
    let labels = ["WPA", "Win rate", "Taken", "Games"];
    let header = row()
        .w_full()
        .h(32.0)
        .px(8.0)
        .items_center()
        .child(el().grow(1.0).child(text("Spell").font(ty::LABEL).color(p.muted)))
        .children(labels.iter().zip(WIDTHS).map(|(label, w)| head(c, w, label)));
    col().w_full().child(header).children(rows.iter().map(|r| {
        let (id, label) = (r.id, dd.spell_name(r.id));
        let values = [
            (wpa(Some(r.wpa)), ty::NUM, wpa_color(Some(r.wpa), p)),
            (format!("{:.1}%", r.winrate), ty::NUM_SMALL, p.text),
            (format!("{:.1}%", r.share), ty::NUM_SMALL, p.muted),
            (count(r.games), ty::NUM_SMALL, p.muted),
        ];
        let line = row()
            .key(format!("spell-{id}"))
            .w_full()
            .h(ROW_H)
            .px(8.0)
            .items_center()
            .radius(10.0)
            .fill(if chosen == Some(id) { p.raised } else { Color::TRANSPARENT })
            .opacity(if r.games < COMMON_GAMES { 0.55 } else { 1.0 });
        let line = if chosen.is_some() {
            pressable(line, p, move |s: &mut State| change(s, |ch| ch.spell = Some(id)))
                .press_scale(1.0)
                .checked(chosen == Some(id))
                .label(format!("{label}, {} WPA. See its best partners", wpa(Some(r.wpa))))
        } else {
            line
        };
        line.child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(10.0)
                .items_center()
                .child(c.spell(&dd.spell_key(id), &label, 28.0))
                .child(name(c, &label)),
        )
        .children(values.into_iter().zip(WIDTHS).map(|((value, font, color), w)| cell(w, &value, font, color)))
    }))
}

// ---------------------------------------------------------------------------------------------
// Abilities
// ---------------------------------------------------------------------------------------------

fn abilities(c: &Ctx, base: Base) -> El {
    let (s, p) = (c.s, &c.p);
    if !s.account.has_pro() {
        return notice(
            "Skill orders and WPA for every level are part of Coachless Pro.",
            Some(unlock_button(c, "unlock-skills")),
            p,
        );
    }
    if base.champion.is_none() {
        let find = primary_button("find", Some(&icons::SEARCH), "Find a champion", p, |s: &mut State| {
            open_picker(s, PickerMode::Champion);
        });
        return empty_state("Pick a champion", "Skill orders are different for every champion.", Some(find), p);
    }
    let picks = &choices(s).picks;
    let skills = match s.explore.skills.get(&(base, picks.clone())) {
        Shown::Failed(error) => return problem(c, "Couldn't load skill orders", error),
        Shown::Loading => return waiting(c, "Loading skill orders"),
        Shown::Ready(skills) => skills,
    };
    let clear = (!picks.is_empty()).then(|| {
        quiet_button("clear-picks", None, "Clear your order", p, |s: &mut State| change(s, |ch| ch.picks.clear()))
    });
    let note = if picks.is_empty() {
        format!("Filled levels are the suggested order, from {} games. Press a level to plan your own.", count(skills.games))
    } else {
        format!("Only counts the {} games that followed your order this far.", count(skills.games))
    };
    let grid = panel(p)
        .gap(14.0)
        .child(
            row()
                .w_full()
                .h(28.0)
                .items_center()
                .gap(14.0)
                .child(heading("WPA by level", p))
                .child(text(note).font(ty::LABEL).color(p.muted).truncate().grow(1.0).shrink())
                .children(clear),
        )
        .child(level_grid(c, skills, picks, explore::max_level(base.role)));
    let mut tables = vec![order_table(c, "Maxed first to last", &skills.orders), order_table(c, "First levels", &skills.openers)];
    tables.extend(skills.evolves.iter().map(|(n, orders)| {
        let title = format!("With {n} {}", if *n == 1 { "evolution" } else { "evolutions" });
        order_table(c, &title, orders)
    }));
    col().w_full().gap(16.0).child(grid).child(columns(2).gap(16.0).items_start().children(tables))
}

fn level_grid(c: &Ctx, skills: &Skills, picks: &[u8], levels: usize) -> El {
    let p = &c.p;
    let suggested = &skills.suggested;
    let follows = suggested.starts_with(picks);
    let reach = explore::reachable_level(picks, suggested);
    let line = |label: &str, cells: Vec<El>| {
        row()
            .w_full()
            .gap(3.0)
            .items_center()
            .child(el().w(22.0).shrink_by(0.0).child(text(label).font(ty::LABEL_STRONG).color(p.muted)))
            .child(columns(levels).gap(3.0).grow(1.0).shrink().children(cells))
    };
    let numbers = (1..=levels)
        .map(|level| el().w_full().h(16.0).center().child(text(level.to_string()).font(ty::NUM_SMALL).color(p.faint)))
        .collect();
    col().w_full().gap(3.0).child(line("", numbers)).children((0..4_u8).map(|ability| {
        let letter = SKILLS[usize::from(ability)];
        let cells = (1..=levels).map(|level| {
            let split = skills.cells.iter().find(|x| x.ability == ability && x.level == level).map(|x| x.split);
            let value = split.and_then(|s| s.wpa);
            let picked = picks.get(level - 1) == Some(&ability);
            let next = follows && level > picks.len() && suggested.get(level - 1) == Some(&ability);
            let (fill, color) = match (picked, next) {
                (true, _) => (p.text, p.ink),
                (_, true) => (Color::srgba(0xFFFFFF24), wpa_color(value, p)),
                _ => (Color::srgba(FAINT_FILL), wpa_color(value, p)),
            };
            let square = el()
                .key(format!("level-{letter}-{level}"))
                .w_full()
                .min_w(0.0)
                .h(32.0)
                .radius(7.0)
                .center()
                .fill(fill)
                .children(split.map(|_| text(wpa(value)).font(ty::NUM_SMALL).color(color)));
            let games = split.map_or(0, |s| s.games);
            let help = format!("{letter} at level {level}, {} games", count(games));
            if level > reach {
                return square.help(help);
            }
            pressable(square, p, move |s: &mut State| choose_level(s, level, ability))
                .checked(picked)
                .label(format!("{letter} at level {level}, {} WPA", wpa(value)))
                .help(help)
        });
        line(letter, cells.collect())
    }))
}

fn choose_level(s: &mut State, level: usize, ability: u8) {
    let Some(base) = base(s) else { return };
    let mut picks = choices(s).picks.clone();
    let suggested = s.explore.skills.answer(&(base, picks.clone())).map(|x| x.suggested.clone()).unwrap_or_default();
    explore::pick_level(&mut picks, &suggested, level, ability);
    change(s, |ch| ch.picks = picks);
}

fn order_table(c: &Ctx, title: &str, orders: &[OrderRow]) -> El {
    const WIDTHS: [f32; 3] = [58.0, 70.0, 60.0];
    const SHOWN: usize = 8;
    let p = &c.p;
    let header = row()
        .w_full()
        .h(32.0)
        .items_center()
        .child(el().grow(1.0).child(heading(title, p)))
        .children(["WPA", "Win rate", "Games"].iter().zip(WIDTHS).map(|(label, w)| head(c, w, label)));
    panel(p)
        .min_w(0.0)
        .py(14.0)
        .child(header)
        .children(orders.iter().take(SHOWN).map(|o| {
            let letters = o.abilities.iter().map(|&a| {
                el().size(24.0, 24.0)
                    .radius(7.0)
                    .center()
                    .fill(p.raised)
                    .child(text(SKILLS[usize::from(a)]).font(ty::LABEL_STRONG).color(p.text))
            });
            row()
                .w_full()
                .h(40.0)
                .items_center()
                .opacity(if o.games < COMMON_GAMES { 0.55 } else { 1.0 })
                .child(row().grow(1.0).shrink().min_w(0.0).gap(4.0).children(letters))
                .child(cell(WIDTHS[0], &wpa(Some(o.wpa)), ty::NUM, wpa_color(Some(o.wpa), p)))
                .child(cell(WIDTHS[1], &format!("{:.1}%", o.winrate), ty::NUM_SMALL, p.text))
                .child(cell(WIDTHS[2], &count(o.games), ty::NUM_SMALL, p.muted))
        }))
        .children(orders.is_empty().then(|| small_note(c, "Too few games.")))
}

// ---------------------------------------------------------------------------------------------
// Scenes, from recorded answers
// ---------------------------------------------------------------------------------------------

fn recorded(raw: &str) -> serde_json::Value {
    serde_json::from_str(raw).expect("fixture is valid JSON")
}

fn recorded_items(s: &mut State) -> serde_json::Value {
    let v = recorded(include_str!("../fixtures/explore_items.json"));
    // The shared metadata only names the items its own scenes use.
    let mut dd = crate::scenes::demo_metadata();
    let names: HashMap<i64, String> =
        serde_json::from_value(v["names"].clone()).expect("fixture has item names");
    dd.items_by_id.extend(names);
    s.dd = Some(dd.into());
    v
}

fn stats_scene(s: &mut State, topic: Topic) -> Base {
    crate::scenes::base(s, Tab::Stats);
    s.explore.topic = topic;
    base(s).expect("scenes have metadata")
}

fn keep_highlights(s: &mut State) {
    let dd = crate::scenes::demo_metadata();
    let rows = explore::parse_highlights(&dd, &recorded(include_str!("../fixtures/explore_highlights.json")));
    let roles = explore::main_roles(crate::api::array(&crate::scenes::fixture("tierlist")));
    s.explore.highlights.keep((), Highlights { rows, roles });
}

pub fn scene_items(s: &mut State) {
    let base = stats_scene(s, Topic::Items);
    keep_highlights(s);
    let v = recorded_items(s);
    let q = item_query(base, &s.explore.stats);
    s.explore.items.keep(q, explore::parse_items(&v["all"]));
}

pub fn scene_item_detail(s: &mut State) {
    scene_items(s);
    let v = recorded_items(s);
    let (Some(base), Some(item)) = (base(s), v["item"].as_i64()) else { return };
    let q = item_query(base, &s.explore.stats);
    s.explore.stats.item = Some(item);
    s.explore.splits.keep((q, item), explore::parse_splits(&v["detail"]));
    let users = Users { buyers: explore::parse_users(&v["users"]), targets: explore::parse_users(&v["against"]) };
    s.explore.users.keep(UsersQuery::new(&q, item, false), users);
}

pub fn scene_runes(s: &mut State) {
    let base = stats_scene(s, Topic::Runes);
    keep_highlights(s);
    let v = recorded(include_str!("../fixtures/explore_runes.json"));
    let (Some(keystone), Some(tree)) = (v["keystone"].as_i64(), v["secondaryTree"].as_i64()) else { return };
    s.explore.keystones.keep(base, explore::parse_keystones(&v["keystones"]));
    let page = explore::parse_page(explore::parse_tree(&v["primary"]), &v["trees"], &v["shards"]);
    s.explore.pages.keep((base, keystone), page);
    s.explore.trees.keep((base, keystone, tree), explore::parse_tree(&v["secondary"]));
}

pub fn scene_spells(s: &mut State) {
    let base = stats_scene(s, Topic::Spells);
    let v = recorded(include_str!("../fixtures/explore_spells.json"));
    s.explore.spells.keep(base, explore::parse_spells(&v["single"], false));
    if let Some(spell) = v["spell"].as_i64() {
        s.explore.partners.keep((base, spell), explore::parse_spells(&v["paired"], true));
    }
}

/// The Pro layout. Skill statistics only answer Pro accounts, so nothing could be recorded: every
/// number here is made up to show the layout.
pub fn scene_abilities(s: &mut State) {
    crate::scenes::builds(s);
    s.section = Section::Topic(Topic::Abilities);
    s.account = crate::account::Account::preview("you@example.com", true);
    let Some(base) = base(s) else { return };
    let orders = |rows: &[(&[u8], f64, i64)]| -> Vec<OrderRow> {
        rows.iter()
            .map(|&(abilities, wpa, games)| OrderRow { abilities: abilities.into(), wpa, games, winrate: 52.0 + wpa })
            .collect()
    };
    let cells = (0..4_u8)
        .flat_map(|ability| (1..=18_usize).map(move |level| (ability, level)))
        .filter(|&(ability, level)| ability != 3 || level >= 6)
        .map(|(ability, level)| explore::SkillCell {
            ability,
            level,
            split: Split { wpa: Some(((usize::from(ability) * 7 + level * 5) % 9) as f64 / 10.0 - 0.4), games: 5000 },
        })
        .collect();
    let skills = Skills {
        games: 42_000,
        cells,
        orders: orders(&[(&[1, 0, 2], 0.3, 21_000), (&[0, 1, 2], 0.1, 12_000), (&[1, 2, 0], -0.2, 4000)]),
        openers: orders(&[(&[1, 0, 2, 1, 1], 0.2, 18_000), (&[1, 0, 1, 2, 1], 0.1, 9000), (&[0, 1, 2, 1, 1], -0.3, 2000)]),
        evolves: Vec::new(),
        suggested: vec![1, 0, 2, 1, 1, 3, 1, 0, 1, 0, 3, 0, 0, 2, 2, 3, 2, 2],
    };
    s.explore.skills.keep((base, Vec::new()), skills);
}

pub fn scene_champion_items(s: &mut State) {
    crate::scenes::builds(s);
    s.section = Section::Topic(Topic::Items);
    let v = recorded_items(s);
    let Some(base) = base(s) else { return };
    // Recorded for games with Lethal Tempo.
    s.explore.champion.after.set(Earlier::Keystone, Some(8008));
    let q = item_query(base, &s.explore.champion);
    s.explore.items.keep(q, explore::parse_items(&v["champion"]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::choose_champion;

    fn shown(s: &State) -> Option<usize> {
        let q = item_query(base(s)?, choices(s));
        s.explore.items.answer(&q).map(Vec::len)
    }

    #[test]
    fn numbers_only_show_under_the_filters_they_were_asked_with() {
        let mut s = State::default();
        scene_items(&mut s);
        assert!(shown(&s).is_some());
        s.explore.role = Role::Mid;
        assert!(shown(&s).is_none());
        s.explore.role = Role::All;
        choices_mut(&mut s).position = Position::Second;
        assert!(shown(&s).is_none());
        choices_mut(&mut s).position = Position::Any;
        // Going back needs no new request.
        assert!(shown(&s).is_some());
    }

    #[test]
    fn items_filter_by_name_and_sample_then_sort() {
        let mut s = State::default();
        scene_items(&mut s);
        let rows = |s: &State| {
            let q = item_query(base(s).unwrap(), choices(s));
            visible_items(s.dd.as_ref().unwrap(), s.explore.items.answer(&q).unwrap(), choices(s))
        };
        assert!(rows(&s).is_sorted_by(|a, b| a.wpa >= b.wpa));
        choices_mut(&mut s).min_games = 1_000_000;
        choices_mut(&mut s).sort = Sort::Games;
        let common = rows(&s);
        assert!(!common.is_empty() && common.iter().all(|r| r.games >= 1_000_000));
        assert!(common.is_sorted_by(|a, b| a.games >= b.games));
        choices_mut(&mut s).search = TextEdit::new("zhonyas");
        assert_eq!(rows(&s).iter().map(|r| r.id).collect::<Vec<_>>(), [3157]);
    }

    #[test]
    fn choices_made_for_one_champion_do_not_follow_to_the_next() {
        let mut s = State::default();
        scene_champion_items(&mut s);
        open_section(&mut s, Topic::Items);
        change(&mut s, |ch| {
            ch.after.set(Earlier::First, Some(3124));
            ch.item = Some(3085);
            ch.sort = Sort::Games;
        });
        choose_champion(&mut s, PickerMode::Champion, "Jax", "Jax");
        open_section(&mut s, Topic::Items);
        assert!(choices(&s).after.is_empty() && choices(&s).item.is_none());
        assert_eq!(choices(&s).sort, Sort::Games);
    }

    #[test]
    fn a_known_answer_or_failure_is_not_asked_for_again() {
        let mut loader = Loader::<i64, i64>::default();
        loader.keep(1, 10);
        loader.failed = Some((2, ApiError::Locked));
        loader.want(1, |_| unreachable!());
        loader.want(2, |_| unreachable!());
        assert!(loader.asking.is_none());
        assert!(matches!(loader.get(&2), Shown::Failed(ApiError::Locked)));
        for key in 3..100 {
            loader.keep(key, 0);
        }
        assert_eq!(loader.ready.len(), KEPT);
        assert!(loader.answer(&99).is_some() && loader.answer(&1).is_none());
    }
}
