//! Named states for headless snapshots, built from recorded Coachless and Riot responses.

use serde_json::Value;
use std::sync::Arc;

use rune::TextEdit;

use crate::account::Account;
use crate::api::{parse_builds, parse_metadata, parse_slot, parse_tier_list};
use crate::coachless::{BuildReport, DDragonData, FunBuildEntry, Pro, RecommendedBuild, Role, Slot};
use crate::recent::remember;
use crate::ui::{self, Load, Menu, PickerMode, SignIn, State, Tab, open_picker, toggle_compare};

pub const ALL: &[(&str, fn(&mut State))] = &[
    ("home", home),
    ("demo", builds),
    ("matchup", matchup),
    ("pro", pro),
    ("compare", compare),
    ("tierlist", tier_list),
    ("roulette", roulette),
    ("lcu", champ_select),
    ("standby", standby),
    ("picker", picker),
    ("patches", patches),
    ("sign-in", sign_in),
    ("account", account),
    ("no-champion", no_champion),
    ("empty", empty_role),
    ("error", error),
    ("matchups", ui::matchups::scene),
    ("stats-items", ui::explore::scene_items),
    ("stats-item", ui::explore::scene_item_detail),
    ("stats-runes", ui::explore::scene_runes),
    ("stats-spells", ui::explore::scene_spells),
    ("stats-abilities", ui::explore::scene_abilities),
    ("champion-items", ui::explore::scene_champion_items),
    ("review", ui::review::scene_history),
    ("review-match", ui::review::scene_match),
    ("review-offline", ui::review::scene_offline),
    ("worlds", ui::proplay::scene_worlds),
    ("worlds-game", ui::proplay::scene_game),
    ("leaderboard", ui::proplay::scene_leaderboard),
    ("saved", ui::saved::scene_list),
    ("saved-editor", ui::saved::scene_editor),
    ("draft-empty", ui::draft::scene_empty_draft),
    ("draft-pick", ui::draft::scene_pick),
    ("draft-ban", ui::draft::scene_ban),
    ("draft-locked", ui::draft::scene_locked),
    ("draft-waiting", ui::draft::scene_waiting),
];

pub fn fixture(name: &str) -> Value {
    let raw = match name {
        "meta" => include_str!("fixtures/meta.json"),
        "kogmaw_bot" => include_str!("fixtures/kogmaw_bot.json"),
        "jax_top" => include_str!("fixtures/jax_top.json"),
        "tierlist" => include_str!("fixtures/tierlist.json"),
        _ => panic!("no fixture named {name}"),
    };
    serde_json::from_str(raw).expect("fixture is valid JSON")
}

pub fn demo_metadata() -> DDragonData {
    let meta = fixture("meta");
    parse_metadata(
        meta["version"].as_str().unwrap_or_default().into(),
        serde_json::from_value(meta["patches"].clone()).expect("fixture has patches"),
        &meta["champions"],
        &meta["items"],
        &meta["runes"],
        &meta["spells"],
    )
    .expect("fixture metadata parses")
}

pub fn report(name: &str, champion: &str, role: Role) -> BuildReport {
    let dd = demo_metadata();
    let data = fixture(name);
    let (id, champion) = dd.resolve_champion(champion).expect("fixture champion exists");
    let slots = [
        (Slot::First, "first"),
        (Slot::Boots, "boots"),
        (Slot::Second, "second"),
        (Slot::Third, "third"),
        (Slot::Late, "late"),
    ];
    BuildReport {
        champion,
        champion_key: dd.champ_key(id),
        champion_title: dd.champ_title(id),
        role,
        patch: "16.24".into(),
        rank: "Emerald+".into(),
        slots: slots.map(|(slot, key)| parse_slot(&dd, slot, &data["slots"][key])).into(),
        ..parse_builds(&dd, &data["builds"])
    }
}

pub fn jax_report() -> BuildReport {
    report("jax_top", "Jax", Role::Top)
}

pub fn base(s: &mut State, tab: Tab) {
    s.is_scene = true;
    s.build_load = Load::Idle;
    s.tab = tab;
    s.dd = Some(Arc::new(demo_metadata()));
}

pub fn show(s: &mut State, report: BuildReport) {
    s.champ_name = report.champion.clone();
    s.champ_key = report.champion_key.clone();
    s.role = report.role;
    s.report = Some(report);
}

fn home(s: &mut State) {
    tier_list(s);
    s.tab = Tab::Home;
    for (name, key, role) in [
        ("Thresh", "Thresh", Role::Support),
        ("Lee Sin", "LeeSin", Role::Jungle),
        ("Ahri", "Ahri", Role::Mid),
        ("Jax", "Jax", Role::Top),
        ("Jinx", "Jinx", Role::Bot),
    ] {
        remember(&mut s.recent, name, key, role);
    }
}

fn no_champion(s: &mut State) {
    base(s, Tab::Builds);
}

pub fn builds(s: &mut State) {
    base(s, Tab::Builds);
    show(s, report("kogmaw_bot", "Kog'Maw", Role::Bot));
}

fn matchup(s: &mut State) {
    builds(s);
    s.vs_name = "Draven".into();
    s.vs_key = "Draven".into();
    if let Some(r) = &mut s.report {
        r.vs = Some("Draven".into());
        r.matchup = Some(Pro::Locked);
    }
}

fn pro(s: &mut State) {
    matchup(s);
    s.account = Account::preview("you@example.com", true);
    if let Some(r) = &mut s.report {
        r.matchup = Some(Pro::Ready(()));
        r.skills = Pro::Ready(vec![1, 0, 2, 1, 1, 3, 1, 0, 1, 0, 3, 0, 0, 2, 2, 3, 2, 2]);
    }
}

fn compare(s: &mut State) {
    base(s, Tab::Builds);
    show(s, jax_report());
    toggle_compare(s);
}

pub fn tier_list(s: &mut State) {
    base(s, Tab::TierList);
    let rows = fixture("tierlist");
    s.tier_list = parse_tier_list(
        &demo_metadata(),
        Role::All,
        rows.as_array().map(Vec::as_slice).unwrap_or_default(),
    );
}

fn roulette(s: &mut State) {
    base(s, Tab::Roulette);
    let dd = demo_metadata();
    let builds: Vec<RecommendedBuild> = [
        report("kogmaw_bot", "Kog'Maw", Role::Bot).builds,
        jax_report().builds,
    ]
    .concat();
    let picks = [
        ("Singed", Role::Top, 53.2, 1.4, 7890),
        ("Zilean", Role::Mid, 52.9, 0.6, 3410),
        ("Cho'Gath", Role::Mid, 53.8, 0.8, 4120),
        ("Viego", Role::Mid, 51.6, 0.9, 4610),
        ("Ahri", Role::Support, 51.9, 0.5, 3180),
        ("Nautilus", Role::Mid, 52.4, 0.4, 3020),
        ("Jinx", Role::Mid, 51.2, 0.3, 3350),
        ("Orianna", Role::Support, 51.4, 0.4, 3240),
        ("Aatrox", Role::Jungle, 51.1, 0.7, 5230),
    ];
    s.fun_builds = picks
        .iter()
        .zip(builds.iter().cycle())
        .filter_map(|(&(name, role, winrate, pick_rate, games), b)| {
            let (id, champion) = dd.resolve_champion(name)?;
            Some(FunBuildEntry {
                champion,
                champion_key: dd.champ_key(id),
                role,
                winrate,
                pick_rate,
                games,
                keystone: b.keystone.clone(),
                keystone_icon: b.keystone_icon.clone(),
                first_item: b.first_item.clone(),
                first_item_id: b.first_item_id,
                second_item: b.second_item.clone(),
                second_item_id: b.second_item_id,
            })
        })
        .collect();
    s.roulette_pick = 2;
}

/// Blind pick: the client shows neither roles nor enemy picks.
fn champ_select(s: &mut State) {
    ui::draft::scene_locked(s);
    s.lcu.has_roles = false;
    s.lcu.local_role = None;
    s.lcu.ally_bans.clear();
    s.lcu.enemy_bans.clear();
    s.lcu.enemies.clear();
    for ally in &mut s.lcu.allies {
        ally.role = None;
    }
    // Without an enemy to face, the build is the champion's overall one.
    show(s, report("kogmaw_bot", "Kog'Maw", Role::Bot));
    s.vs_name.clear();
    s.vs_key.clear();
}

fn standby(s: &mut State) {
    base(s, Tab::ChampSelect);
}

fn picker(s: &mut State) {
    builds(s);
    open_picker(s, PickerMode::Champion);
}

fn patches(s: &mut State) {
    builds(s);
    s.menu = Some(Menu::Patch);
}

fn sign_in(s: &mut State) {
    home(s);
    s.account_open = true;
    s.remember = true;
    s.email_edit = TextEdit::new("you@example.com");
    s.sign_in = SignIn::Failed("That email and password don't match.".into());
}

fn account(s: &mut State) {
    home(s);
    s.account_open = true;
    s.account = Account::preview("you@example.com", true);
}

fn empty_role(s: &mut State) {
    builds(s);
    s.role = Role::Jungle;
    if let Some(r) = &mut s.report {
        r.role = Role::Jungle;
        r.builds.clear();
        r.slots.clear();
        r.available_roles = vec![
            crate::coachless::RoleSummary { role: Role::Bot, winrate: 52.8, games: 114_856 },
            crate::coachless::RoleSummary { role: Role::Mid, winrate: 50.9, games: 21_400 },
        ];
    }
}

fn error(s: &mut State) {
    base(s, Tab::Builds);
    s.champ_name = "Kog'Maw".into();
    s.champ_key = "KogMaw".into();
    s.role = Role::Bot;
    s.build_error = Some("Can't reach Coachless. Check your connection.".into());
}
