//! Items, runes, spells and abilities by win probability added, for one champion or all of them.

use std::collections::HashMap;
use std::f32::consts::FRAC_PI_2;
use std::rc::Rc;

use rune::tok::motion;
use rune::{
    Align, Color, El, GridTrack, Latest, ScrollSpec, Side, TextEdit, Transition, Tx, Vec2, Waker, col, el, row,
    text, text_input,
};

use super::account::link;
use super::builds::{WPA_HINT, share};
use super::chrome::{TITLEBAR_H, filters_button, unlock_button};
use super::parts::{Ctx, PAGE_TOP};
use super::theme::{
    CONTROL_H, Palette, STEP, STEP_SMALL, button, empty_state, games, games_color, games_signal, games_stat, heading,
    icon_button, list_row, module, module_head, notice, page_head, palette, panel, pressable, primary_button,
    quiet_button, segment, segments, sort_mark, stacked, sticky_labels, table_body, table_head, tag, tree_colors, ty,
    winrate_color, winrate_signal, wpa, wpa_color, wpa_signal, wpa_stat,
};
use super::{PickerMode, Section, State, Tab, open_build_for, open_picker, open_tab, request_meta};
use crate::api::ApiError;
use crate::assets::{icons, ui_icon_el};
use crate::cache::{ANSWERS, Edition};
use crate::coachless::{DDragonData, RankBracket, Role, RuneMeta, normalize_name, shard_icon};
use crate::explore::{
    self, After, Base, COMMON_GAMES, Category, Earlier, Highlight, Highlights, ItemQuery, ItemRow,
    MIN_GAMES, OrderRow, Position, RANKS, RunePage, RuneRow, SITUATIONS, Skills, SpellRow, Split, Splits,
    User, Users, UsersQuery,
};

/// Answers kept per kind of table, so going back to an earlier filter is instant.
const KEPT: usize = 40;
/// Every table's rows, the labels over them, and the space at either end of both.
const ROW_H: f32 = 52.0;
const HEAD_H: f32 = 40.0;
const ROW_PAD: f32 = 16.0;
const USERS_SHOWN: usize = 6;
const OPTIONS_SHOWN: usize = 12;
const SKILLS: [&str; 4] = ["Q", "W", "E", "R"];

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
    worker: Latest<(K, Edition, Result<T, ApiError>)>,
    asking: Option<K>,
    /// Oldest first, with the edition each was asked for in.
    ready: Vec<(K, T, Edition)>,
    failed: Option<(K, ApiError)>,
}

impl<K: Send + 'static, T: Send + 'static> Default for Loader<K, T> {
    fn default() -> Self {
        Self { worker: Latest::default(), asking: None, ready: Vec::new(), failed: None }
    }
}

impl<K: Clone + PartialEq + Send + 'static, T: Send + 'static> Loader<K, T> {
    fn get(&self, key: &K) -> Shown<'_, T> {
        if let Some((_, answer, _)) = self.ready.iter().find(|a| a.0 == *key) {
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

    /// Asks unless the answer is known or already on its way. When there may be a newer one, the
    /// one it has stays up until that lands. Cheap enough for every poll.
    fn want(&mut self, key: K, work: impl FnOnce(&K) -> Result<T, ApiError> + Send + 'static) {
        if self.asking.as_ref() == Some(&key) {
            return;
        }
        let edition = ANSWERS.edition();
        let known = match self.ready.iter().find(|a| a.0 == key) {
            Some(answer) => answer.2 == edition,
            None => matches!(self.get(&key), Shown::Failed(_)),
        };
        if known {
            if self.asking.take().is_some() {
                self.worker.cancel();
            }
            return;
        }
        self.asking = Some(key.clone());
        self.worker.request(key, move |key| {
            let answer = work(&key);
            (key, edition, answer)
        });
    }

    fn keep(&mut self, key: K, answer: T) {
        self.keep_from(ANSWERS.edition(), key, answer);
    }

    /// Adds an answer, in place of an older one to the same question.
    fn keep_from(&mut self, edition: Edition, key: K, answer: T) {
        self.ready.retain(|a| a.0 != key);
        if self.ready.len() == KEPT {
            self.ready.remove(0);
        }
        self.ready.push((key, answer, edition));
    }

    fn take(&mut self) -> bool {
        let Some((key, edition, answer)) = self.worker.take() else {
            return false;
        };
        self.asking = None;
        match answer {
            Ok(answer) => self.keep_from(edition, key, answer),
            Err(e) => match self.ready.iter_mut().find(|a| a.0 == key) {
                // Without a newer answer, the one on screen is still the best there is.
                Some(kept) => kept.2 = edition,
                None => self.failed = Some((key, e)),
            },
        }
        true
    }

    /// Lets a failure be asked again, or `everything`.
    fn forget(&mut self, everything: bool) {
        self.failed = None;
        if everything {
            self.worker.cancel();
            self.asking = None;
            self.ready.clear();
        }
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

    pub fn loading(&self) -> bool {
        [
            self.items.asking.is_some(),
            self.options.asking.is_some(),
            self.splits.asking.is_some(),
            self.users.asking.is_some(),
            self.keystones.asking.is_some(),
            self.pages.asking.is_some(),
            self.trees.asking.is_some(),
            self.spells.asking.is_some(),
            self.partners.asking.is_some(),
            self.skills.asking.is_some(),
            self.highlights.asking.is_some(),
        ]
        .contains(&true)
    }

    /// Lets failures be asked again, or `everything`.
    fn forget(&mut self, everything: bool) {
        self.items.forget(everything);
        self.options.forget(everything);
        self.splits.forget(everything);
        self.users.forget(everything);
        self.keystones.forget(everything);
        self.pages.forget(everything);
        self.trees.forget(everything);
        self.spells.forget(everything);
        self.partners.forget(everything);
        self.skills.forget(everything);
        self.highlights.forget(everything);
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
        (Tab::Home, _) => {
            if let Some(dd) = s.dd.clone() {
                let (rank, scope, auth) = (s.rank, s.scope, s.account.clone());
                s.explore.highlights.want((), move |_| explore::fetch_highlights(&dd, rank, scope, &auth));
            }
            return;
        }
        (Tab::Stats, _) => s.explore.topic,
        (Tab::Builds, Section::Topic(topic)) => topic,
        _ => return,
    };
    let (Some(dd), Some(base)) = (s.dd.clone(), base(s)) else {
        return;
    };
    let on_stats = s.tab == Tab::Stats;
    let auth = s.account.clone();
    let x = &mut s.explore;
    let ch = if on_stats { &x.stats } else { &x.champion };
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
    s.explore.forget(false);
    load(s);
}

/// The list of patches changed, and answers are kept by their patch's place in it.
pub fn forget(s: &mut State) {
    s.explore.forget(true);
}

/// What the stats screen shows.
pub fn topic(s: &State) -> Topic {
    s.explore.topic
}

/// Opens the stats screen on `topic`.
pub fn show(s: &mut State, topic: Topic) {
    s.explore.topic = topic;
    open_tab(s, Tab::Stats);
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

/// Champions whose usual choice isn't their best one, for Home. `None` until they load, and empty
/// when they can't.
pub fn highlights(s: &State) -> Option<&[Highlight]> {
    match s.explore.highlights.get(&()) {
        Shown::Ready(highlights) => Some(&highlights.rows),
        Shown::Failed(_) => Some(&[]),
        Shown::Loading => None,
    }
}

/// Opens a champion's build in `role`, or in the role it's played in most.
pub fn open_champion(s: &mut State, id: i64, role: Option<Role>) {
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

/// Something against the right edge of its column.
pub(super) fn cell(w: f32, content: El) -> El {
    row().w(w).shrink_by(0.0).justify_end().child(content)
}

/// A column's label, over its [`cell`]s.
pub(super) fn label(c: &Ctx, w: f32, value: &str) -> El {
    cell(w, text(value).font(ty::SMALL).color(c.p.muted))
}

/// The label of the column that names each row.
pub(super) fn first_label(c: &Ctx, value: &str) -> El {
    row().grow(1.0).shrink().min_w(0.0).child(
        text(value).font(ty::LABEL_STRONG).color(c.p.text).truncate().help_when_truncated(value).shrink(),
    )
}

/// The labels of a table.
pub(super) fn labels() -> El {
    row().w_full().h(HEAD_H).px(ROW_PAD).items_center()
}

/// One row of a table. The card's border closes off the last one.
pub(super) fn table_row(h: f32, last: bool, p: &Palette) -> El {
    let row = row().w_full().h(h).px(ROW_PAD).items_center();
    if last { row.corners([0.0, 0.0, 17.0, 17.0]) } else { row.border_sides([0.0, 0.0, 1.0, 0.0], p.rule) }
}

pub(super) fn figure(value: String, color: Color) -> El {
    text(value).font(ty::NUM).color(color)
}

/// Art and a name, taking the space left in their row.
pub(super) fn named(c: &Ctx, art: El, value: &str) -> El {
    row().grow(1.0).shrink().min_w(0.0).pr(8.0).gap(12.0).items_center().child(art).child(
        text(value).font(ty::BODY_STRONG).color(c.p.text).truncate().help_when_truncated(value).shrink(),
    )
}

/// The box around a table's search input.
pub(super) fn search_box(w: f32, input: El, p: &Palette) -> El {
    row()
        .h(CONTROL_H)
        .w(w)
        .min_w(110.0)
        .shrink()
        .px(13.0)
        .gap(9.0)
        .items_center()
        .radius(12.0)
        .fill(p.panel)
        .border(1.0, p.line)
        .child(ui_icon_el(&icons::SEARCH, 15.0, p.faint))
        .child(input.color(p.text).grow(1.0).shrink())
}

fn waiting(c: &Ctx, what: &str) -> El {
    c.loading(what, "Asking Coachless for the numbers.")
}

/// [`waiting`] for a corner of the screen.
fn waiting_note(c: &Ctx, what: &str) -> El {
    if c.s.slow { small_note(c, what) } else { el() }
}

fn problem(c: &Ctx, title: &str, error: &ApiError) -> El {
    match error {
        ApiError::Locked => {
            notice("These numbers need Coachless Premium.", Some(unlock_button(c, "unlock-stats")), &c.p)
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
        ApiError::Locked => ("This needs Coachless Premium.", None),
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
    let topic = s.explore.topic;
    let content = match (&s.dd, &s.build_error) {
        (Some(_), _) => body(c, topic),
        (None, Some(error)) => {
            let again = button("retry-stats", Some(&icons::REFRESH), "Try again", p, request_meta);
            empty_state("Couldn't load this patch", error, Some(again), p)
        }
        (None, None) => waiting(c, "Loading this patch"),
    };
    // Skill orders only exist per champion, so nothing on that page depends on these.
    let filters = (topic != Topic::Abilities).then(|| {
        let roles = c.role_control("stats-role", &Role::ALL_WITH_ANY, s.explore.role, |s, role| {
            s.explore.role = role;
            load(s);
        });
        let mut line = row().w_full().gap(8.0).items_center().child(roles);
        if topic == Topic::Items {
            line = line.child(samples(c, true)).child(item_search(c));
        }
        line.child(el().grow(1.0)).child(filters_button(c))
    });
    c.page(
        col()
            .w_full()
            .pt(PAGE_TOP)
            .pb(48.0)
            .gap(20.0)
            .child(
                row()
                    .w_full()
                    .pb(8.0)
                    .gap(2.0)
                    .items_end()
                    .child(page_head(title(s), &about(s), p))
                    // Follows the line about the page as its last words.
                    .child(link("what-is-wpa", "What is WPA?", "/wpa", p).mb(-4.0)),
            )
            .children(filters)
            .child(content.key("stats-content")),
    )
}

/// What the site calls each kind of item: on its button, and over its table.
fn category_names(category: Category) -> (&'static str, &'static str) {
    match category {
        Category::Legendary => ("Legendaries", "Legendary items"),
        Category::Boots => ("Boots", "Boots"),
        Category::Starter => ("Starter", "Starter items"),
        Category::Support => ("Support", "Support items"),
        Category::Components | Category::FirstBack => ("Components", "Components"),
    }
}

fn title(s: &State) -> &'static str {
    match s.explore.topic {
        Topic::Items => category_names(s.explore.stats.category).1,
        Topic::Runes => "Runes",
        Topic::Spells => "Summoner spells",
        Topic::Abilities => "Abilities",
    }
}

fn about(s: &State) -> String {
    let what = match s.explore.topic {
        Topic::Items => "Every item",
        Topic::Runes => "Every keystone",
        Topic::Spells => "Every spell",
        Topic::Abilities => "Every level up",
    };
    let patch = s.dd.as_ref().map_or_else(|| "this patch".into(), |dd| format!("patch {}", dd.patch_label(s.scope)));
    let games = match s.rank {
        RankBracket::All => "ranked games at every rank".into(),
        rank => format!("{} ranked games", rank.label()),
    };
    format!("{what} on {patch}, ranked by WPA from {games}.")
}

/// The same tables inside the champion page, for the open champion and role.
pub fn section(c: &Ctx, topic: Topic) -> El {
    let (s, p) = (c.s, &c.p);
    let locked_matchup = !s.vs_name.is_empty() && !s.account.has_pro() && topic != Topic::Abilities;
    let note = locked_matchup.then(|| {
        let message = format!(
            "Matchup data needs Coachless Premium. These are {}'s numbers against everyone, not just {}.",
            s.champ_name, s.vs_name
        );
        notice(&message, Some(unlock_button(c, "unlock-matchup")), p)
    });
    col().key("explore").w_full().gap(16.0).children(note).child(body(c, topic))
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
// Items
// ---------------------------------------------------------------------------------------------

struct Column {
    label: &'static str,
    help: &'static str,
    sort: Option<Sort>,
    /// Left out when the details take up part of the width.
    extra: bool,
}

const COLUMNS: [Column; 5] = [
    Column { label: "WPA", help: WPA_HINT, sort: Some(Sort::Wpa), extra: false },
    Column { label: "Buys", help: "Games it was bought in", sort: Some(Sort::Games), extra: false },
    Column { label: "Pick Rate", help: "Share of all purchases in this table", sort: None, extra: true },
    Column {
        label: "Pre-Buy WP",
        help: "Win rate of players in the same position just before buying. WPA is the difference.",
        sort: None,
        extra: true,
    },
    Column {
        label: "Win Rate",
        help: "Win rate of players who bought it",
        sort: Some(Sort::Winrate),
        extra: false,
    },
];

/// Shared by the header and every row.
#[derive(Clone, Copy)]
struct Widths {
    /// Part of the table's width, so numbers stay near each other on a wide window.
    number: f32,
    /// Whether the details are open and the `extra` columns gone.
    narrow: bool,
}

impl Widths {
    fn new(c: &Ctx, narrow: bool) -> Self {
        let table = c.content_w() - 2.0 * ROW_PAD;
        if narrow {
            Self { number: (table - details_w(c) - GAP) * 0.17, narrow }
        } else {
            Self { number: table * 0.115, narrow }
        }
    }

    fn shown(self) -> impl Iterator<Item = (usize, &'static Column)> {
        COLUMNS.iter().enumerate().filter(move |(_, column)| !(self.narrow && column.extra))
    }
}

/// Space between the table and the details beside it.
const GAP: f32 = 16.0;
/// What the arrow at the end of a row takes, which says there is more to open.
const MORE_W: f32 = 32.0;

fn details_w(c: &Ctx) -> f32 {
    if c.compact() { 344.0 } else { 384.0 }
}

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
    let on_champion = base.champion.is_some();
    let kinds = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(categories(c, &q))
        .children((!on_champion).then(|| el().grow(1.0)))
        .children(q.category.has_positions().then(|| positions(c, &q)));
    // The champion's page has no row of its own to put these in.
    let kinds = if on_champion {
        let roomy = !c.compact() || !Category::Support.offered(base.role);
        kinds.child(el().grow(1.0)).child(samples(c, roomy))
    } else {
        kinds
    };
    col()
        .w_full()
        .gap(12.0)
        .child(kinds)
        .children(on_champion.then(|| {
            row().w_full().gap(12.0).items_start().child(after_filters(c, dd, &q)).child(item_search(c).shrink_by(0.0))
        }))
        .child(
            row()
                .w_full()
                .pt(4.0)
                .gap(GAP)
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

fn categories(c: &Ctx, q: &ItemQuery) -> El {
    segments(Category::LISTED.into_iter().filter(|k| k.offered(q.base.role)).map(|category| {
        let on = q.category == category;
        let key = format!("category-{}", category.label());
        segment("category", &key, None, Some(category_names(category).0), on, &c.p, move |s: &mut State| {
            // The open item isn't in the other table.
            change(s, |ch| (ch.category, ch.item) = (category, None));
        })
    }))
}

fn positions(c: &Ctx, q: &ItemQuery) -> El {
    segments(Position::ALL.map(|position| {
        let any = position == Position::Any;
        let label = position.label();
        let shown = if any { "All" } else { label };
        let on = q.position == position;
        segment("position", &format!("position-{label}"), None, Some(shown), on, &c.p, move |s: &mut State| {
            change(s, |ch| ch.position = position);
        })
        .label(label)
        .help(if any { "Bought at any point" } else { "Which finished item it was" })
    }))
}

/// The fewest games an item needs to be listed.
fn samples(c: &Ctx, labelled: bool) -> El {
    let (p, chosen) = (&c.p, choices(c.s).min_games);
    let options = [(0, "Any"), (MIN_GAMES, "200+"), (COMMON_GAMES, "1K+"), (10_000, "10K+")].map(|(n, label)| {
        let help = if n == 0 { "Any number of games".into() } else { format!("At least {n} games") };
        segment("sample", &format!("sample-{n}"), None, Some(label), chosen == n, p, move |s: &mut State| {
            change(s, |ch| ch.min_games = n);
        })
        .label(&help)
        .help(help)
    });
    let caption = labelled
        .then(|| row().h_full().pl(9.0).pr(4.0).items_center().child(text("Games").font(ty::LABEL).color(p.faint)));
    segments(caption.into_iter().chain(options))
}

fn item_search(c: &Ctx) -> El {
    let input = text_input(&choices(c.s).search, ty::LABEL)
        .key("item-search")
        .label("Find an item")
        .placeholder("Find an item", c.p.faint)
        .on_edit(|s: &mut State| &mut choices_mut(s).search);
    search_box(180.0, input, &c.p)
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
            .h(CONTROL_H)
            .pl(if chosen.is_some() { 8.0 } else { 12.0 })
            .pr(10.0)
            .gap(7.0)
            .items_center()
            .shrink_by(0.0)
            .radius(12.0)
            .fill(if chosen.is_some() { p.raised } else { p.panel })
            .border(1.0, if chosen.is_some() { p.outline } else { p.line });
        let chip = pressable(chip, p, move |s: &mut State| change(s, |ch| ch.choosing = Some(what)))
            .hover_group()
            .expanded(open == Some(what));
        match chosen {
            Some(id) => {
                let label = option_name(dd, what, id);
                chip.label(format!("{}: {label}", what.label()))
                    .help(what.label())
                    .child(option_art(c, dd, what, id, 26.0))
                    .child(row().max_w(130.0).child(text(&label).font(ty::LABEL_STRONG).color(p.text).truncate().shrink()))
            }
            None => chip.child(text(what.label()).font(ty::LABEL_STRONG).color(p.faint).group_color(p.text)),
        }
        .child(ui_icon_el(&icons::CHEVRON_DOWN, 12.0, p.faint))
    });
    let clear = (!q.after.is_empty()).then(|| {
        quiet_button("clear-after", None, "Clear", p, |s: &mut State| change(s, |ch| ch.after = After::default()))
    });
    row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(CONTROL_H)
        .flex_wrap()
        .items_center()
        .gap(8.0)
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
    const OPTION_H: f32 = 38.0;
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
                .gap(10.0)
                .items_center()
                .radius(8.0),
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
        .children(id.map(|id| option_art(c, dd, what, id, 26.0)))
        .child(
            text(&label)
                .font(ty::LABEL_STRONG)
                .color(if on { p.text } else { p.muted })
                .truncate()
                .help_when_truncated(&label)
                .grow(1.0)
                .shrink(),
        )
        .children(n.map(|n| text(games(n)).font(ty::NUM_SMALL).color(p.faint)))
        .child(ui_icon_el(&icons::CHECK, 14.0, if on { p.good } else { Color::TRANSPARENT }))
    };
    let list = match options {
        Ok(rows) => {
            let h = (rows.len() + 1) as f32 * OPTION_H;
            col()
                .key("after-options")
                .w_full()
                // Fits over or under its button, even in a short window.
                .h(h.min(c.h * 0.4).min(342.0))
                .scroll(ScrollSpec { stick_bottom: false })
                .child(option(None, None))
                .children(rows.into_iter().map(|(id, n)| option(Some(id), Some(n))))
        }
        Err(Some(error)) => el().w_full().padding(10.0).child(small_problem(c, error)),
        Err(None) => el().w_full().padding(10.0).child(waiting_note(c, "Loading choices.")),
    };
    let anchor = after_key(what);
    col()
        .key("after-menu")
        .role("menu")
        .w(280.0)
        .padding(6.0)
        .radius(12.0)
        .fill(p.panel)
        .border(1.0, p.outline)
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
    let widths = Widths::new(c, ch.item.is_some());
    let header = labels()
        .child(first_label(c, "Item"))
        .children(widths.shown().map(|(_, column)| item_heading(c, ch, column, widths.number)))
        .children((!widths.narrow).then(|| el().w(MORE_W).shrink_by(0.0)));
    let (keys, count) = (rows.clone(), rows.len());
    let list = col().key("item-rows").role("list").w_full().focus_group().virtual_rows(
        count,
        ROW_H,
        move |_: &State, i| format!("item-{}", keys[i].id).into(),
        move |s: &State, i| item_row(s, &rows[i], widths, i + 1 == count),
    );
    col().w_full().child(sticky_labels(header, p)).child(table_body(p).child(list))
}

fn item_heading(c: &Ctx, ch: &Choices, column: &Column, w: f32) -> El {
    let p = &c.p;
    let Some(sort) = column.sort else {
        return label(c, w, column.label).help(column.help);
    };
    let on = ch.sort == sort;
    let heading = pressable(
        row().key(format!("sort-{}", column.label)).h(28.0).px(6.0).gap(4.0).items_center().radius(8.0),
        p,
        move |s: &mut State| change(s, |ch| ch.sort = sort),
    )
    .checked(on)
    .label(format!("Sort by {}", column.label))
    .help(column.help)
    .children(on.then(|| sort_mark(p)))
    .child(text(column.label).font(ty::SMALL).color(if on { p.text } else { p.muted }));
    // Its padding hangs outside, so the label ends where its numbers do.
    cell(w, heading.mr(-6.0))
}

fn item_row(s: &State, r: &ItemRow, widths: Widths, last: bool) -> El {
    let p = palette();
    let c = Ctx::new(s, 0.0, 0.0);
    let (id, open) = (r.id, choices(s).item == Some(r.id));
    let label = s.dd.as_ref().map(|d| d.item_name(id)).unwrap_or_default();
    let sample = format!("{}{}", games(r.games), if r.capped { "+" } else { "" });
    let percent = |value: f64| figure(format!("{value:.1}%"), p.text);
    list_row(
        table_row(ROW_H, last, &p).fill(if open { p.raised } else { Color::TRANSPARENT }),
        &p,
        move |s: &mut State| change(s, |ch| ch.item = (ch.item != Some(id)).then_some(id)),
    )
    .hover_group()
    .expanded(open)
    .label(format!("{label}, {} WPA in {sample} games. When to buy it", wpa(Some(r.wpa))))
    .child(named(&c, c.item(id, &label, 36.0), &label))
    .children(widths.shown().map(|(i, _)| {
        let value = match i {
            0 => wpa_stat(Some(r.wpa), &p),
            1 => stacked(figure(sample.clone(), games_color(r.games, &p)), games_signal(r.games, STEP, &p)),
            2 => percent(r.share),
            3 => percent(r.expected),
            _ => percent(r.winrate),
        };
        cell(widths.number, value)
    }))
    .children((!widths.narrow).then(|| {
        let arrow = ui_icon_el(&icons::CHEVRON_DOWN, 14.0, p.faint).rotate(-FRAC_PI_2).group_color(p.text);
        cell(MORE_W, arrow)
    }))
}

/// When an item is worth buying, and for whom.
fn item_details(c: &Ctx, dd: &DDragonData, q: &ItemQuery, id: i64) -> El {
    let (x, p) = (&c.s.explore, &c.p);
    let name = dd.item_name(id);
    let known = x.items.answer(q).and_then(|rows| rows.iter().find(|r| r.id == id));
    let close = icon_button("close-item", &icons::CLOSE, "Close", p, |s: &mut State| change(s, |ch| ch.item = None));
    let numbers = known.map(|r| {
        let stat = |title: &str, value: String, color: Color, signal: El| {
            col()
                .gap(5.0)
                .child(text(title).font(ty::SMALL).color(p.faint))
                .child(text(value).font(ty::FIGURE).color(color))
                .child(signal)
        };
        columns(3)
            .grow(1.0)
            .shrink()
            .gap(8.0)
            .child(stat("WPA", wpa(Some(r.wpa)), wpa_color(Some(r.wpa), p), wpa_signal(Some(r.wpa), STEP, p)))
            .child(stat("Buys", games(r.games), games_color(r.games, p), games_signal(r.games, STEP, p)))
            .child(stat(
                "Win Rate",
                format!("{:.1}%", r.winrate),
                winrate_color(r.winrate, p),
                winrate_signal(r.winrate, STEP, p),
            ))
    });
    let summary = row()
        .w_full()
        .padding(14.0)
        .gap(16.0)
        .items_center()
        .child(c.item(id, &name, 56.0))
        .children(numbers);
    let splits: Vec<El> = match x.splits.get(&(*q, id)) {
        Shown::Ready(splits) if splits.games >= MIN_GAMES => when_to_buy(c, dd, splits),
        Shown::Ready(_) => vec![small_note(c, "Too few games to say when it's worth buying.")],
        Shown::Failed(error) => vec![small_problem(c, error)],
        Shown::Loading if q.base.champion.is_none() => vec![waiting_note(
            c,
            "Working out when to buy it. Across every champion this can take most of a minute.",
        )],
        Shown::Loading => vec![waiting_note(c, "Working out when to buy it.")],
    };
    // Stays beside the table while its rows scroll past.
    col()
        .key("item-details")
        .w(details_w(c))
        .h(c.h - TITLEBAR_H - 36.0)
        .shrink_by(0.0)
        .gap(10.0)
        .sticky_top(TITLEBAR_H + 12.0)
        .child(module(module_head(&name, "", Some(close.mr(-8.0)), p), summary, p).shrink_by(0.0))
        .child(
            col()
                .key("item-details-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .pb(24.0)
                .gap(10.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(24.0)
                .children(splits)
                .child(item_users(c, dd, q, id)),
        )
        .transition(Transition::none())
}

fn when_to_buy(c: &Ctx, dd: &DDragonData, splits: &Splits) -> Vec<El> {
    let p = &c.p;
    let answer = col()
        .w_full()
        .gap(4.0)
        .child(row().w_full().child(text(splits.behind()).font(ty::BODY_STRONG.lh(19.0)).color(p.text).wrap().shrink()))
        .children(
            splits
                .enemies()
                .map(|m| row().w_full().child(text(m).font(ty::LABEL.lh(18.0)).color(p.muted).wrap().shrink())),
        );
    let situations = SITUATIONS.iter().zip(&splits.situations).map(|(situation, cells)| {
        row()
            .w_full()
            .gap(8.0)
            .items_center()
            .child(
                row()
                    .w(if c.compact() { 70.0 } else { 84.0 })
                    .shrink_by(0.0)
                    .child(text(situation.title).font(ty::SMALL.lh(15.0)).color(p.muted).wrap().shrink()),
            )
            .child(split_cells(c, &situation.labels, cells).grow(1.0).shrink())
    });
    let group = |title: &str, cells: El| {
        col().w_full().gap(7.0).child(text(title).font(ty::SMALL).color(p.muted)).child(cells)
    };
    let body = || col().w_full().padding(12.0).gap(6.0);
    let mut out = vec![
        module(
            module_head("When to buy it", "", None, p),
            body().gap(12.0).child(answer).child(col().w_full().gap(4.0).children(situations)),
            p,
        )
        .shrink_by(0.0),
        module(
            module_head("Order and rank", "", None, p),
            body()
                .gap(12.0)
                .child(group("As your", split_cells(c, &["1st", "2nd", "3rd", "4th", "5th", "6th"], &splits.positions)))
                .child(group("By rank", split_cells(c, &RANKS, &splits.ranks))),
            p,
        )
        .shrink_by(0.0),
    ];
    let parts: Vec<&(i64, Split)> = splits.components.iter().filter(|(_, s)| s.wpa.is_some()).take(4).collect();
    if !parts.is_empty() {
        let cells = parts.iter().map(|(id, split)| {
            let label = dd.item_name(*id);
            row()
                .gap(8.0)
                .items_center()
                .help(format!("{label}, {} games", games(split.games)))
                .child(c.item(*id, &label, 30.0))
                .child(small_wpa(split.wpa, p))
        });
        out.push(
            module(
                module_head("Parts", "Bought on the way", None, p),
                row().w_full().padding(12.0).flex_wrap().gap(14.0).children(cells),
                p,
            )
            .shrink_by(0.0),
        );
    }
    out
}

/// A WPA over its signal, where numbers sit close together.
fn small_wpa(value: Option<f64>, p: &Palette) -> El {
    stacked(
        text(wpa(value)).font(ty::NUM_SMALL).color(wpa_color(value, p)),
        wpa_signal(value, STEP_SMALL, p),
    )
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
        let only = if split.wpa.is_some() { "" } else { "Only " };
        col()
            .w_full()
            .min_w(0.0)
            .py(7.0)
            .gap(3.0)
            .items_center()
            .radius(8.0)
            .fill(if raised { p.raised } else { Color::TRANSPARENT })
            .border(1.0, if raised { p.outline } else { p.line })
            .help(format!("{only}{} games", games(split.games)))
            .child(text(*label).font(ty::SMALL).color(if raised { p.text } else { p.faint }))
            .child(small_wpa(split.wpa, p).items_center())
    }))
}

fn item_users(c: &Ctx, dd: &DDragonData, q: &ItemQuery, id: i64) -> El {
    let p = &c.p;
    let common = choices(c.s).common_users;
    let order = segments([(false, "Best"), (true, "Most common")].map(|(by_games, label)| {
        segment("users", &format!("users-{by_games}"), None, Some(label), common == by_games, p, move |s: &mut State| {
            change(s, |ch| ch.common_users = by_games);
        })
    }))
    // Fits the module's band.
    .h(34.0)
    .padding(2.0)
    .radius(10.0)
    .mr(-8.0);
    let lists = match c.s.explore.users.get(&UsersQuery::new(q, id, common)) {
        Shown::Failed(error) => el().w_full().padding(6.0).child(small_problem(c, error)),
        Shown::Loading => el().w_full().padding(6.0).child(waiting_note(c, "Loading champions.")),
        Shown::Ready(users) => {
            let role = (q.base.role != Role::All).then_some(q.base.role);
            columns(2)
                .gap(6.0)
                .items_start()
                .child(user_list(c, dd, "Bought by", &users.buyers, role))
                // Enemies can be in any lane.
                .child(user_list(c, dd, "Against", &users.targets, None))
        }
    };
    let ignored = (!q.after.is_empty())
        .then(|| el().w_full().px(6.0).pb(4.0).child(small_note(c, "Champions are listed whatever you chose under After.")));
    module(
        module_head("Champions", "", Some(order), p),
        col().w_full().px(6.0).py(10.0).gap(8.0).child(lists).children(ignored),
        p,
    )
    .shrink_by(0.0)
}

fn user_list(c: &Ctx, dd: &DDragonData, title: &str, users: &[User], role: Option<Role>) -> El {
    let p = &c.p;
    let rows = users.iter().take(USERS_SHOWN).map(|u| {
        let (id, label) = (u.champion, dd.champ_name(u.champion));
        pressable(
            row().key(format!("{title}-{id}")).w_full().h(42.0).px(6.0).gap(6.0).items_center().radius(8.0),
            p,
            move |s: &mut State| open_champion(s, id, role),
        )
        .press_scale(1.0)
        .label(format!("{title} {label}, {} WPA in {} games. Open build", wpa(Some(u.wpa)), games(u.games)))
        .help(format!("{label}, {} games", games(u.games)))
        .child(c.portrait(&dd.champ_key(id), &label, 26.0))
        .child(text(&label).font(ty::LABEL).color(p.text).truncate().grow(1.0).shrink())
        .child(small_wpa(Some(u.wpa), p))
    });
    col()
        .w_full()
        .min_w(0.0)
        .child(el().px(6.0).pb(4.0).child(text(title).font(ty::SMALL).color(p.muted)))
        .children(rows)
        .children(users.is_empty().then(|| el().px(6.0).child(small_note(c, "Too few games."))))
}

// ---------------------------------------------------------------------------------------------
// Runes
// ---------------------------------------------------------------------------------------------

fn runes(c: &Ctx, dd: &DDragonData, base: Base) -> El {
    /// Wide enough for "Grasp of the Undying" beside its numbers.
    const LIST_W: f32 = 320.0;
    let (x, p) = (&c.s.explore, &c.p);
    let rows = match x.keystones.get(&base) {
        Shown::Failed(error) => return problem(c, "Couldn't load runes", error),
        Shown::Loading => return waiting(c, "Loading runes"),
        Shown::Ready(rows) => rows,
    };
    let Some(keystone) = x.keystone(&base, choices(c.s)) else {
        return empty_state("Not enough games", "Try another role, or widen the rank to All Ranks.", None, p);
    };
    let header = labels()
        .px(KEYSTONE_PAD)
        .child(first_label(c, "Keystone"))
        .child(label(c, KEYSTONE_NUMBER_W, "WPA"))
        .child(label(c, KEYSTONE_NUMBER_W, "Picks"));
    let list = col().w(LIST_W).shrink_by(0.0).child(table_head(header, p)).child(
        table_body(p)
            .children(rows.iter().enumerate().map(|(i, r)| {
                keystone_row(c, dd, r, r.id == keystone, i + 1 == rows.len())
            })),
    );
    let page = match x.pages.get(&(base, keystone)) {
        Shown::Failed(error) => small_problem(c, error),
        Shown::Loading => waiting(c, "Loading the rune page"),
        Shown::Ready(page) => rune_page(c, dd, base, keystone, page),
    };
    row().w_full().gap(GAP).items_start().child(list).child(col().grow(1.0).shrink().min_w(0.0).child(page))
}

const KEYSTONE_NUMBER_W: f32 = 58.0;
const KEYSTONE_PAD: f32 = 12.0;

/// How much of a rarely taken choice shows. Its numbers can't pass for a recommendation.
fn presence(n: i64) -> f32 {
    if n < COMMON_GAMES { 0.5 } else { 1.0 }
}

fn keystone_row(c: &Ctx, dd: &DDragonData, r: &RuneRow, on: bool, last: bool) -> El {
    let p = &c.p;
    let (id, name) = (r.id, dd.rune_name(r.id));
    pressable(
        table_row(48.0, last, p)
            .key(format!("keystone-{id}"))
            .px(KEYSTONE_PAD)
            .fill(if on { p.raised } else { Color::TRANSPARENT }),
        p,
        move |s: &mut State| change(s, |ch| (ch.keystone, ch.tree) = (Some(id), None)),
    )
    .press_scale(1.0)
    .focus_ring(1.0, -1.0, p.good)
    .checked(on)
    .label(format!("{name}, {} WPA in {} games", wpa(Some(r.wpa)), games(r.games)))
    .child(
        row()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(8.0)
            .items_center()
            .opacity(presence(r.games))
            .child(c.rune(&dd.rune_icon(id), &name, 32.0))
            .child(
                text(&name).font(ty::LABEL_STRONG).color(p.text).truncate().help_when_truncated(&name).shrink(),
            ),
    )
    .child(cell(KEYSTONE_NUMBER_W, wpa_stat(Some(r.wpa), p)).opacity(presence(r.games)))
    .child(cell(KEYSTONE_NUMBER_W, games_stat(r.games, p)).opacity(presence(r.games)))
}

/// The chosen keystone's page, laid out as the client does.
fn rune_page(c: &Ctx, dd: &DDragonData, base: Base, keystone: i64, page: &RunePage) -> El {
    // Both halves start with a header this tall, so their rune rows line up.
    const HEADER_H: f32 = 48.0;
    let (x, p) = (&c.s.explore, &c.p);
    let header = |start: El, title: &str, accent: Color| {
        row()
            .w_full()
            .h(HEADER_H)
            .gap(8.0)
            .items_center()
            .child(start.grow(1.0).shrink().min_w(0.0))
            .child(tag(title, accent))
    };
    let half = |header: El, rows: Option<El>| col().w_full().min_w(0.0).gap(12.0).child(header).children(rows);

    let main = explore::keystone_tree(dd, keystone);
    let name = dd.rune_name(keystone);
    let primary = main.and_then(|id| dd.tree(id)).map(|tree| {
        let colors = tree_colors(tree.id);
        let title = row()
            .gap(12.0)
            .items_center()
            .child(tree_ring(c, &tree.icon, &tree.name, colors.accent))
            .child(
                col()
                    .shrink()
                    .min_w(0.0)
                    .gap(1.0)
                    .child(text(&name).font(ty::HEADING).color(p.text).truncate().help_when_truncated(&name))
                    .child(text(&tree.name).font(ty::SMALL).color(colors.text)),
            );
        half(header(title, "Primary", colors.accent), Some(rune_rows(c, dd, tree.id, &page.primary)))
    });

    let chosen = secondary_tree(page, choices(c.s));
    let trees = page.trees.iter().map(|&(id, percent)| {
        let on = chosen == Some(id);
        let (icon, label) = dd.tree(id).map(|t| (t.icon.clone(), t.name.clone())).unwrap_or_default();
        let ring = if on { tree_colors(id).accent } else { Color::TRANSPARENT };
        let share = el()
            .pin(None, Some(-5.0), Some(-11.0), None)
            .px(3.0)
            .radius(4.0)
            .fill(p.bg)
            .child(text(format!("{percent:.0}%")).font(ty::NUM_TINY).color(if on { p.text } else { p.faint }));
        pressable(
            tree_ring(c, &icon, &label, ring).key(format!("tree-{id}")),
            p,
            move |s: &mut State| change(s, |ch| ch.tree = Some(id)),
        )
        .checked(on)
        .label(format!("{label}, taken by {percent:.0}%"))
        .help(format!("{label}, taken second by {percent:.1}%"))
        .opacity(if on { 1.0 } else { 0.6 })
        .child(share)
    });
    let accent = chosen.map_or(p.faint, |id| tree_colors(id).accent);
    let secondary = half(
        header(row().gap(if c.compact() { 13.0 } else { 17.0 }).children(trees), "Secondary", accent),
        chosen.map(|tree| match x.trees.get(&(base, keystone, tree)) {
            Shown::Ready(rows) => rune_rows(c, dd, tree, rows),
            Shown::Failed(error) => small_problem(c, error),
            Shown::Loading => waiting_note(c, "Loading secondary runes."),
        }),
    );
    let shards = columns(3).gap(CARD_GAP).items_start().children(
        ["Offense", "Flex", "Defense"].iter().zip(&page.shards).map(|(title, rows)| shard_list(c, dd, title, rows)),
    );
    col()
        .w_full()
        .gap(20.0)
        .child(columns(2).gap(18.0).items_start().children(primary).child(secondary))
        .child(col().w_full().gap(10.0).child(heading("Shards", p)).child(shards))
        .child(small_note(
            c,
            "Outlined in teal: the best choice in a row that enough players take. Hover a rune to see what it did.",
        ))
}

const CARD_GAP: f32 = 7.0;

/// A rune tree's emblem in a circle.
fn tree_ring(c: &Ctx, icon: &str, name: &str, ring: Color) -> El {
    el().size(42.0, 42.0).shrink_by(0.0).radius(21.0).border(1.0, ring).center().child(c.rune(icon, name, 28.0))
}

fn rune_rows(c: &Ctx, dd: &DDragonData, tree: i64, stats: &[RuneRow]) -> El {
    let rows = dd.tree(tree).map(|t| t.rows.as_slice()).unwrap_or_default();
    let accent = tree_colors(tree).accent;
    // The first row holds the keystones.
    col().w_full().gap(CARD_GAP).children(rows.iter().skip(1).map(|options| {
        let stat = |id: i64| stats.iter().find(|r| r.id == id);
        let taken: Vec<&RuneRow> = options.iter().filter_map(|r| stat(r.id)).collect();
        let best = explore::best_rune(&taken);
        columns(options.len().max(1))
            .gap(CARD_GAP)
            .children(options.iter().map(|r| rune_card(c, r, stat(r.id), best == Some(r.id), accent)))
    }))
}

/// A card for a rune or shard, outlined when it is the one to take.
fn choice_card(best: bool, p: &Palette) -> El {
    el().w_full()
        .min_w(0.0)
        .padding(8.0)
        .radius(12.0)
        .fill(if best { p.teal } else { p.panel })
        .border(1.0, if best { p.good } else { p.outline })
}

/// WPA and sample size, one over the other.
fn choice_stats(stat: Option<&RuneRow>, p: &Palette) -> El {
    let n = stat.map_or(0, |r| r.games);
    let sample = if n > 0 { games(n) } else { "\u{2013}".into() };
    col().items_end().shrink_by(0.0).gap(5.0).child(small_wpa(stat.map(|r| r.wpa), p)).child(stacked(
        text(sample).font(ty::NUM_SMALL).color(games_color(n, p)),
        games_signal(n, STEP_SMALL, p),
    ))
}

fn rune_card(c: &Ctx, meta: &RuneMeta, stat: Option<&RuneRow>, best: bool, accent: Color) -> El {
    let p = &c.p;
    let size = if c.compact() { 34.0 } else { 40.0 };
    let icon = c.greyed(if stat.is_some() { 0 } else { 100 }).rune(&meta.icon, &meta.name, size);
    let help = match stat {
        None => format!("{}, hardly ever taken", meta.name),
        Some(r) if r.effects.is_empty() => format!("{}, {} games", meta.name, games(r.games)),
        Some(r) => format!("{}, {} games. {}", meta.name, games(r.games), r.effects),
    };
    let name = row().w_full().child(
        text(&meta.name)
            // The longest word has to fit a narrow card.
            .font(ty::SMALL.tracking(0.0).lh(15.0))
            .color(if best { p.text } else { p.muted })
            .wrap()
            .max_lines(2)
            .shrink(),
    );
    // Narrow cards have no room for both words and number.
    let did = stat.filter(|_| !c.compact()).and_then(|r| first_effect(&r.effects)).map(|(what, value)| {
        row()
            .w_full()
            .gap(4.0)
            .child(text(what).font(ty::NUM_TINY).color(p.faint).truncate().grow(1.0).shrink())
            .child(text(value).font(ty::NUM_TINY).color(p.text))
    });
    choice_card(best, p)
        .help(help)
        .opacity(presence(stat.map_or(0, |r| r.games)))
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(9.0)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(icon)
                        .child(choice_stats(stat, p)),
                )
                .child(el().w_full().h(1.0).fill(accent))
                // Two lines of a name, or one and what the rune did.
                .child(col().w_full().h(if c.compact() { 30.0 } else { 46.0 }).gap(2.0).child(name).children(did)),
        )
}

/// What a rune did and how much of it, from `"Biscuits received 2, Biscuit healing 166"`.
fn first_effect(effects: &str) -> Option<(&str, &str)> {
    effects.split(", ").next()?.rsplit_once(' ')
}

fn shard_list(c: &Ctx, dd: &DDragonData, title: &str, rows: &[RuneRow]) -> El {
    let p = &c.p;
    let best = explore::best_rune(&rows.iter().collect::<Vec<_>>());
    col()
        .w_full()
        .min_w(0.0)
        .gap(CARD_GAP)
        .child(text(title).font(ty::SMALL).color(p.muted))
        .children(rows.iter().map(|r| {
            let name = dd.rune_name(r.id);
            let on = best == Some(r.id);
            choice_card(on, p).opacity(presence(r.games)).child(
                row()
                    .w_full()
                    .gap(8.0)
                    .items_center()
                    .child(c.rune(shard_icon(r.id).unwrap_or_default(), &name, 24.0))
                    .child(
                        row().grow(1.0).shrink().min_w(0.0).child(
                            text(&name)
                                .font(ty::SMALL.lh(15.0))
                                .color(if on { p.text } else { p.muted })
                                .wrap()
                                .max_lines(2)
                                .shrink(),
                        ),
                    )
                    .child(choice_stats(Some(r), p)),
            )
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
        Shown::Ready(rows) => {
            spell_table(c, dd, &format!("Best with {}", dd.spell_name(spell)), rows, &PICK_COLUMNS, None)
        }
    };
    let mut shown = PICK_COLUMNS.to_vec();
    if !c.compact() {
        // WPA is what the spell added to it.
        shown.push(("Pre-Game WP", |r, p| figure(format!("{:.1}%", r.winrate - r.wpa), p.text)));
    }
    shown.push(("Win Rate", |r, p| figure(format!("{:.1}%", r.winrate), p.text)));
    row()
        .w_full()
        .gap(GAP)
        .items_start()
        .child(col().grow(1.0).shrink().min_w(0.0).child(spell_table(c, dd, "Spell", rows, &shown, Some(spell))))
        .child(col().w(c.content_w() * if c.compact() { 0.42 } else { 0.38 }).shrink_by(0.0).child(partners))
}

type SpellColumn = (&'static str, fn(&SpellRow, &Palette) -> El);

const PICK_COLUMNS: [SpellColumn; 3] = [
    ("WPA", |r, p| wpa_stat(Some(r.wpa), p)),
    ("Picks", |r, p| games_stat(r.games, p)),
    ("Pick Rate", |r, p| figure(format!("{:.1}%", r.share), p.text)),
];

/// With `chosen`, pressing a spell shows its partners.
fn spell_table(
    c: &Ctx,
    dd: &DDragonData,
    title: &str,
    rows: &[SpellRow],
    columns: &[SpellColumn],
    chosen: Option<i64>,
) -> El {
    let number_w = match (chosen.is_some(), c.compact()) {
        (true, false) => 97.0,
        (true, true) => 80.0,
        (false, false) => 74.0,
        (false, true) => 66.0,
    };
    let p = &c.p;
    let header = labels()
        .child(first_label(c, title))
        .children(columns.iter().map(|(name, _)| label(c, number_w, name)));
    let body = table_body(p).children(rows.iter().enumerate().map(|(i, r)| {
        let (id, name) = (r.id, dd.spell_name(r.id));
        let line = table_row(ROW_H, i + 1 == rows.len(), p).key(format!("spell-{id}"));
        let line = if chosen.is_some() {
            pressable(line, p, move |s: &mut State| change(s, |ch| ch.spell = Some(id)))
                .press_scale(1.0)
                .focus_ring(1.0, -1.0, p.good)
                .fill(if chosen == Some(id) { p.raised } else { Color::TRANSPARENT })
                .checked(chosen == Some(id))
                .label(format!("{name}, {} WPA. See its best partners", wpa(Some(r.wpa))))
        } else {
            line
        };
        line.child(named(c, c.spell(&dd.spell_key(id), &name, 36.0), &name).opacity(presence(r.games)))
            .children(columns.iter().map(|(_, value)| cell(number_w, value(r, p)).opacity(presence(r.games))))
    }));
    col().w_full().child(table_head(header, p)).child(body)
}

// ---------------------------------------------------------------------------------------------
// Abilities
// ---------------------------------------------------------------------------------------------

fn abilities(c: &Ctx, base: Base) -> El {
    let (s, p) = (c.s, &c.p);
    if !s.account.has_pro() {
        return locked_abilities(c, base.champion.is_some());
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
        format!("Outlined levels are the suggested order, from {} games. Press a level to plan your own.", games(skills.games))
    } else {
        format!("Only counts the {} games that followed your order this far.", games(skills.games))
    };
    let grid = col()
        .w_full()
        .gap(10.0)
        .child(
            row()
                .w_full()
                .h(28.0)
                .items_center()
                .gap(12.0)
                .child(heading("Ability WPA by level", p))
                .child(text(&note).font(ty::LABEL).color(p.faint).truncate().help_when_truncated(&note).grow(1.0).shrink())
                .children(clear),
        )
        .child(panel(p).padding(12.0).child(level_grid(c, skills, picks, explore::max_level(base.role))));
    let mut tables = vec![order_table(c, "Max order", &skills.orders), order_table(c, "Opener", &skills.openers)];
    tables.extend(skills.evolves.iter().map(|(n, orders)| {
        let title = format!("With {n} {}", if *n == 1 { "evolution" } else { "evolutions" });
        order_table(c, &title, orders)
    }));
    col().w_full().gap(20.0).child(grid).child(columns(2).gap(GAP).items_start().children(tables))
}

/// What Premium adds here, and the way to it.
fn locked_abilities(c: &Ctx, on_champion: bool) -> El {
    let (s, p) = (c.s, &c.p);
    let title = if on_champion { format!("Unlock {}'s abilities", s.champ_name) } else { "Unlock abilities".into() };
    let icons_row = on_champion.then(|| row().gap(12.0).children((0..4).map(|slot| ability_icon(c, slot, 48.0))));
    let points = [
        ["WPA for every ability at every level", "Max orders and openers, best first"],
        ["Plan your own order, level by level", "Matchups and combined patches too"],
    ]
    .map(|points| {
        col().gap(12.0).children(points.map(|point| {
            row()
                .gap(10.0)
                .items_center()
                .child(ui_icon_el(&icons::CHECK, 16.0, p.good))
                .child(text(point).font(ty::BODY).color(p.text))
        }))
    });
    panel(p)
        .py(if on_champion { 30.0 } else { 56.0 })
        .gap(20.0)
        .items_center()
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(ui_icon_el(&icons::MARK, 18.0, p.good))
                .child(text("Premium").font(ty::HEADING).color(p.good)),
        )
        .children(icons_row)
        .child(text(title).font(ty::TITLE).color(p.text))
        .child(row().gap(36.0).children(points))
        .child(el().pt(4.0).child(unlock_button(c, "unlock-skills")))
}

/// An ability of the open champion with its key in the corner.
fn ability_icon(c: &Ctx, slot: usize, size: f32) -> El {
    let p = &c.p;
    let badge = (size * 0.46).max(13.0);
    el().size(size, size).shrink_by(0.0).child(c.ability(&c.s.champ_key, slot, size)).child(
        el().pin(None, None, Some(-1.0), Some(-1.0))
            .size(badge, badge)
            .radius(4.0)
            .center()
            .fill(p.bg)
            .border(1.0, p.line)
            .child(text(SKILLS[slot]).font(if size > 40.0 { ty::LABEL_STRONG } else { ty::BADGE }).color(p.text)),
    )
}

fn level_grid(c: &Ctx, skills: &Skills, picks: &[u8], levels: usize) -> El {
    const ICON: f32 = 36.0;
    const CELL_H: f32 = 60.0;
    let p = &c.p;
    let suggested = &skills.suggested;
    let follows = suggested.starts_with(picks);
    let reach = explore::reachable_level(picks, suggested);
    let line = |first: El, cells: Vec<El>| {
        row()
            .w_full()
            .gap(8.0)
            .items_center()
            .child(first)
            .child(columns(levels).gap(2.0).grow(1.0).shrink().children(cells))
    };
    let numbers = (1..=levels)
        .map(|level| el().w_full().h(20.0).center().child(text(level.to_string()).font(ty::NUM_SMALL).color(p.muted)))
        .collect();
    col().w_full().gap(2.0).child(line(el().w(ICON).shrink_by(0.0), numbers)).children((0..4_u8).map(|ability| {
        let letter = SKILLS[usize::from(ability)];
        let cells = (1..=levels).map(|level| {
            let split = skills.cells.iter().find(|x| x.ability == ability && x.level == level).map(|x| x.split);
            let value = split.and_then(|s| s.wpa);
            let picked = picks.get(level - 1) == Some(&ability);
            let next = follows && level > picks.len() && suggested.get(level - 1) == Some(&ability);
            let n = split.map_or(0, |s| s.games);
            let square = el().key(format!("level-{letter}-{level}")).w_full().min_w(0.0).h(CELL_H).radius(4.0).center();
            let square = match (picked, next) {
                (true, _) => square.fill(p.teal).border(1.0, p.good),
                (_, true) => square.fill(p.teal).border(1.0, p.good.alpha(0.8)).border_dash(3.0, 2.0),
                _ => square.fill(p.raised.alpha(0.5)).opacity(0.6),
            };
            let square = square.child(match split {
                Some(_) => col()
                    .items_center()
                    .gap(5.0)
                    .child(small_wpa(value, p).items_center().gap(3.0))
                    .child(
                        stacked(
                            text(games(n)).font(ty::NUM_TINY).color(games_color(n, p)),
                            games_signal(n, STEP_SMALL, p),
                        )
                        .items_center()
                        .gap(3.0),
                    ),
                None => text("\u{2013}").font(ty::NUM_SMALL).color(p.faint),
            });
            let help = format!("{letter} at level {level}, {} games", games(n));
            if level > reach {
                return square.help(help);
            }
            pressable(square, p, move |s: &mut State| choose_level(s, level, ability))
                .checked(picked)
                .label(format!("{letter} at level {level}, {} WPA", wpa(value)))
                .help(help)
        });
        line(ability_icon(c, usize::from(ability), ICON), cells.collect())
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
    const NUMBER_W: f32 = 70.0;
    const SHOWN: usize = 8;
    let p = &c.p;
    let header = labels()
        .child(first_label(c, title))
        .children(["WPA", "Picks", "Win Rate"].map(|name| label(c, NUMBER_W, name)));
    let shown = orders.len().min(SHOWN);
    let body = table_body(p)
        .children(orders.iter().take(SHOWN).enumerate().map(|(i, o)| {
            let icons = o.abilities.iter().enumerate().flat_map(|(at, &a)| {
                let arrow = (at > 0).then(|| ui_icon_el(&icons::CHEVRON_DOWN, 10.0, p.faint).rotate(-FRAC_PI_2));
                arrow.into_iter().chain([ability_icon(c, usize::from(a), 30.0)])
            });
            let order = row().grow(1.0).shrink().min_w(0.0).gap(3.0).items_center().children(icons);
            let numbers = [
                wpa_stat(Some(o.wpa), p),
                games_stat(o.games, p),
                figure(format!("{:.1}%", o.winrate), p.text),
            ];
            table_row(ROW_H, i + 1 == shown, p)
                .child(order.opacity(presence(o.games)))
                .children(numbers.map(|value| cell(NUMBER_W, value).opacity(presence(o.games))))
        }))
        .children(orders.is_empty().then(|| el().w_full().padding(ROW_PAD).child(small_note(c, "Too few games."))));
    col().w_full().min_w(0.0).child(table_head(header, p)).child(body)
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

pub fn keep_highlights(s: &mut State) {
    let dd = crate::scenes::demo_metadata();
    let rows = explore::parse_highlights(&dd, &recorded(include_str!("../fixtures/explore_highlights.json")));
    let roles = explore::main_roles(crate::api::array(&crate::scenes::fixture("tierlist")));
    s.explore.highlights.keep((), Highlights { rows, roles });
}

pub fn scene_items(s: &mut State) {
    let base = stats_scene(s, Topic::Items);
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

/// The Premium layout. Skill statistics only answer Premium accounts, so nothing could be recorded: every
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

    #[test]
    fn an_answer_stays_up_while_a_newer_one_is_asked_for() {
        let mut loader = Loader::<i64, i64>::default();
        let land = |loader: &mut Loader<i64, i64>| {
            for _ in 0..1000 {
                if loader.take() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("no answer");
        };
        loader.keep_from(Edition::default(), 1, 10);
        loader.want(1, |_| Ok(20));
        assert_eq!((loader.asking, loader.answer(&1)), (Some(1), Some(&10)));
        land(&mut loader);
        assert_eq!((loader.ready.len(), loader.answer(&1)), (1, Some(&20)));
        // One that fails is neither shown nor asked again right away.
        loader.keep_from(Edition::default(), 1, 30);
        loader.want(1, |_| Err(ApiError::Locked));
        land(&mut loader);
        assert_eq!(loader.answer(&1), Some(&30));
        loader.want(1, |_| unreachable!());
        assert!(loader.asking.is_none() && loader.failed.is_none());
    }
}
