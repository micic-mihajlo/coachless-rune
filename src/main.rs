#![forbid(unsafe_code)]

#[allow(dead_code)]
mod assets;
mod coachless;
mod lcu;
mod ui;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rune::{App, AppSpec, Key, KeyEvent, Tx};

use coachless::{
    BuildReport, ChampMeta, DDragonData, FunBuildEntry, RankBracket, RecommendedBuild, Role,
    SpellDuo, TierEntry, WpaRune,
};
use lcu::{DraftSlot, LcuState};
use ui::{
    PickerMode, State, Tab, WorkerResult, open_picker, request_builds, request_meta,
    tick_lcu_poll, tick_roulette, view,
};

fn demo_ddragon() -> DDragonData {
    let champs = [
        (96, "KogMaw", "Kog'Maw", "the Mouth of the Abyss", &["Marksman", "Mage"][..]),
        (119, "Draven", "Draven", "the Glorious Executioner", &["Marksman"]),
        (31, "Chogath", "Cho'Gath", "the Terror of the Void", &["Tank", "Mage"]),
        (24, "Jax", "Jax", "Grandmaster at Arms", &["Fighter", "Assassin"]),
        (103, "Ahri", "Ahri", "the Nine-Tailed Fox", &["Mage", "Assassin"]),
        (234, "Viego", "Viego", "the Ruined King", &["Assassin", "Fighter"]),
        (27, "Singed", "Singed", "the Mad Chemist", &["Tank", "Mage"]),
        (26, "Zilean", "Zilean", "the Chronokeeper", &["Support", "Mage"]),
        (222, "Jinx", "Jinx", "the Loose Cannon", &["Marksman"]),
        (412, "Thresh", "Thresh", "the Chain Warden", &["Support", "Fighter"]),
        (64, "LeeSin", "Lee Sin", "the Blind Monk", &["Fighter", "Assassin"]),
        (145, "Kaisa", "Kai'Sa", "Daughter of the Void", &["Marksman", "Assassin"]),
        (99, "Lux", "Lux", "the Lady of Luminosity", &["Mage", "Support"]),
        (111, "Nautilus", "Nautilus", "the Titan of the Depths", &["Tank", "Support"]),
        (61, "Orianna", "Orianna", "the Lady of Clockwork", &["Mage", "Support"]),
        (266, "Aatrox", "Aatrox", "the Darkin Blade", &["Fighter", "Tank"]),
        (267, "Nami", "Nami", "the Tidecaller", &["Support", "Mage"]),
        (81, "Ezreal", "Ezreal", "the Prodigal Explorer", &["Marksman", "Mage"]),
    ];

    let mut champions: Vec<ChampMeta> = champs
        .iter()
        .map(|(id, key, name, title, tags)| ChampMeta {
            id: *id,
            key: (*key).into(),
            name: (*name).into(),
            title: (*title).into(),
            tags: tags.iter().map(|t| (*t).to_string()).collect(),
        })
        .collect();
    champions.sort_by(|a, b| a.name.cmp(&b.name));

    DDragonData {
        ddragon_version: assets::DEFAULT_DDRAGON_VERSION.into(),
        patch_major: 16,
        patch_minor: 24,
        patch_label: "16.24".into(),
        champions,
        ..Default::default()
    }
}

fn demo_kogmaw_report() -> BuildReport {
    BuildReport {
        champion_id: 96,
        champion: "Kog'Maw".into(),
        champion_key: "KogMaw".into(),
        champion_title: "the Mouth of the Abyss".into(),
        role: Role::Bot,
        vs_id: Some(119),
        vs: Some("Draven".into()),
        vs_key: Some("Draven".into()),
        patch: "16.24".into(),
        rank: "Emerald+".into(),
        note: None,
        available_roles: Vec::new(),
        spell_duos: vec![
            SpellDuo {
                spell_ids: vec![4, 1],
                spells: vec!["Flash".into(), "Cleanse".into()],
                spell_keys: vec!["SummonerFlash".into(), "SummonerBoost".into()],
                wpa: Some(1.96),
                games: 2687,
            },
            SpellDuo {
                spell_ids: vec![4, 6],
                spells: vec!["Flash".into(), "Ghost".into()],
                spell_keys: vec!["SummonerFlash".into(), "SummonerHaste".into()],
                wpa: Some(0.84),
                games: 11452,
            },
            SpellDuo {
                spell_ids: vec![4, 21],
                spells: vec!["Flash".into(), "Barrier".into()],
                spell_keys: vec!["SummonerFlash".into(), "SummonerBarrier".into()],
                wpa: Some(0.62),
                games: 8420,
            },
        ],
        builds: vec![
            RecommendedBuild {
                tier: "S+".into(),
                most_popular: true,
                winrate: 53.68,
                games: 42148,
                keystone_id: 8008,
                keystone: "Lethal Tempo".into(),
                keystone_icon: "perk-images/Styles/Precision/LethalTempo/LethalTempoTemp.png"
                    .into(),
                starter_ids: vec![1055, 2003],
                starters: vec!["Doran's Blade".into(), "Health Potion".into()],
                first_item_id: 3124,
                first_item: "Guinsoo's Rageblade".into(),
                second_item_id: 3085,
                second_item: "Runaan's Hurricane".into(),
                primary_tree: "Precision".into(),
                primary_tree_icon: "perk-images/Styles/7201_Precision.png".into(),
                secondary_tree: "Resolve".into(),
                secondary_tree_icon: "perk-images/Styles/7204_Resolve.png".into(),
                selected_runes: vec![
                    "Lethal Tempo".into(),
                    "Presence of Mind".into(),
                    "Legend: Alacrity".into(),
                    "Coup de Grace".into(),
                    "Conditioning".into(),
                    "Overgrowth".into(),
                ],
                selected_rune_icons: vec![
                    (
                        "Lethal Tempo".into(),
                        "perk-images/Styles/Precision/LethalTempo/LethalTempoTemp.png".into(),
                    ),
                    (
                        "Presence of Mind".into(),
                        "perk-images/Styles/Precision/PresenceOfMind/PresenceOfMind.png".into(),
                    ),
                    (
                        "Legend: Alacrity".into(),
                        "perk-images/Styles/Precision/LegendAlacrity/LegendAlacrity.png".into(),
                    ),
                    (
                        "Coup de Grace".into(),
                        "perk-images/Styles/Precision/CoupDeGrace/CoupDeGrace.png".into(),
                    ),
                    (
                        "Conditioning".into(),
                        "perk-images/Styles/Resolve/Conditioning/Conditioning.png".into(),
                    ),
                    (
                        "Overgrowth".into(),
                        "perk-images/Styles/Resolve/Overgrowth/Overgrowth.png".into(),
                    ),
                ],
                selected_shards: vec![
                    "Attack Speed".into(),
                    "Adaptive Force".into(),
                    "Health Scaling".into(),
                ],
                top_wpa_runes: vec![
                    WpaRune {
                        rune_id: 8008,
                        name: "Lethal Tempo".into(),
                        icon: "perk-images/Styles/Precision/LethalTempo/LethalTempoTemp.png".into(),
                        wpa: 2.84,
                        games: 38420,
                    },
                    WpaRune {
                        rune_id: 8429,
                        name: "Conditioning".into(),
                        icon: "perk-images/Styles/Resolve/Conditioning/Conditioning.png".into(),
                        wpa: 1.72,
                        games: 24910,
                    },
                    WpaRune {
                        rune_id: 8451,
                        name: "Overgrowth".into(),
                        icon: "perk-images/Styles/Resolve/Overgrowth/Overgrowth.png".into(),
                        wpa: 1.18,
                        games: 26340,
                    },
                    WpaRune {
                        rune_id: 8473,
                        name: "Bone Plating".into(),
                        icon: "perk-images/Styles/Resolve/BonePlating/BonePlating.png".into(),
                        wpa: -0.46,
                        games: 5412,
                    },
                ],
            },
            RecommendedBuild {
                tier: "S".into(),
                most_popular: false,
                winrate: 52.45,
                games: 9840,
                keystone_id: 8005,
                keystone: "Press the Attack".into(),
                keystone_icon: "perk-images/Styles/Precision/PressTheAttack/PressTheAttack.png"
                    .into(),
                starter_ids: vec![1055, 2003],
                starters: vec!["Doran's Blade".into(), "Health Potion".into()],
                first_item_id: 3153,
                first_item: "Blade of The Ruined King".into(),
                second_item_id: 3302,
                second_item: "Terminus".into(),
                primary_tree: "Precision".into(),
                primary_tree_icon: "perk-images/Styles/7201_Precision.png".into(),
                secondary_tree: "Resolve".into(),
                secondary_tree_icon: "perk-images/Styles/7204_Resolve.png".into(),
                selected_runes: vec![
                    "Press the Attack".into(),
                    "Presence of Mind".into(),
                    "Legend: Alacrity".into(),
                    "Coup de Grace".into(),
                    "Bone Plating".into(),
                    "Overgrowth".into(),
                ],
                selected_rune_icons: vec![
                    (
                        "Press the Attack".into(),
                        "perk-images/Styles/Precision/PressTheAttack/PressTheAttack.png".into(),
                    ),
                    (
                        "Presence of Mind".into(),
                        "perk-images/Styles/Precision/PresenceOfMind/PresenceOfMind.png".into(),
                    ),
                    (
                        "Legend: Alacrity".into(),
                        "perk-images/Styles/Precision/LegendAlacrity/LegendAlacrity.png".into(),
                    ),
                    (
                        "Coup de Grace".into(),
                        "perk-images/Styles/Precision/CoupDeGrace/CoupDeGrace.png".into(),
                    ),
                    (
                        "Bone Plating".into(),
                        "perk-images/Styles/Resolve/BonePlating/BonePlating.png".into(),
                    ),
                    (
                        "Overgrowth".into(),
                        "perk-images/Styles/Resolve/Overgrowth/Overgrowth.png".into(),
                    ),
                ],
                selected_shards: vec![
                    "Attack Speed".into(),
                    "Adaptive Force".into(),
                    "Health Scaling".into(),
                ],
                top_wpa_runes: vec![
                    WpaRune {
                        rune_id: 8005,
                        name: "Press the Attack".into(),
                        icon: "perk-images/Styles/Precision/PressTheAttack/PressTheAttack.png"
                            .into(),
                        wpa: 1.43,
                        games: 9840,
                    },
                    WpaRune {
                        rune_id: 8009,
                        name: "Presence of Mind".into(),
                        icon: "perk-images/Styles/Precision/PresenceOfMind/PresenceOfMind.png"
                            .into(),
                        wpa: 0.94,
                        games: 9120,
                    },
                ],
            },
        ],
    }
}

fn scene_demo(s: &mut State) {
    s.is_scene = true;
    s.loading = false;
    s.tab = Tab::Builds;
    s.role = Role::Bot;
    s.rank = RankBracket::EmeraldPlus;
    s.champ_name = "Kog'Maw".into();
    s.champ_key = "KogMaw".into();
    s.vs_name = "Draven".into();
    s.vs_key = "Draven".into();
    s.dd = Some(demo_ddragon());
    s.builds = Some(demo_kogmaw_report());
    s.assets.prefetch_demo_blocking(assets::DEFAULT_DDRAGON_VERSION);
}

fn scene_roulette(s: &mut State) {
    s.is_scene = true;
    s.loading = false;
    s.tab = Tab::OffMeta;
    s.fun_role = Role::All;
    s.rank = RankBracket::EmeraldPlus;
    s.dd = Some(demo_ddragon());
    s.fun_builds = vec![
        FunBuildEntry {
            champion_id: 31,
            champion: "Cho'Gath".into(),
            champion_key: "Chogath".into(),
            role: Role::Mid,
            winrate: 53.84,
            pick_rate: 0.78,
            games: 4120,
            keystone: "Hail of Blades".into(),
            keystone_icon: "perk-images/Styles/Domination/HailOfBlades/HailOfBlades.png".into(),
            first_item: "Rod of Ages".into(),
            first_item_id: 6657,
            second_item: "Heartsteel".into(),
            second_item_id: 3084,
            build_winrate: Some(54.9),
        },
        FunBuildEntry {
            champion_id: 27,
            champion: "Singed".into(),
            champion_key: "Singed".into(),
            role: Role::Top,
            winrate: 53.21,
            pick_rate: 1.42,
            games: 7890,
            keystone: "Conqueror".into(),
            keystone_icon: "perk-images/Styles/Precision/Conqueror/Conqueror.png".into(),
            first_item: "Liandry's Torment".into(),
            first_item_id: 6653,
            second_item: "Rylai's Crystal Scepter".into(),
            second_item_id: 3116,
            build_winrate: Some(54.1),
        },
        FunBuildEntry {
            champion_id: 26,
            champion: "Zilean".into(),
            champion_key: "Zilean".into(),
            role: Role::Mid,
            winrate: 52.94,
            pick_rate: 0.64,
            games: 3410,
            keystone: "Summon Aery".into(),
            keystone_icon: "perk-images/Styles/Sorcery/SummonAery/SummonAery.png".into(),
            first_item: "Rod of Ages".into(),
            first_item_id: 6657,
            second_item: "Shurelya's Battlesong".into(),
            second_item_id: 2065,
            build_winrate: Some(53.7),
        },
        FunBuildEntry {
            champion_id: 24,
            champion: "Jax".into(),
            champion_key: "Jax".into(),
            role: Role::Jungle,
            winrate: 52.68,
            pick_rate: 1.18,
            games: 6250,
            keystone: "Lethal Tempo".into(),
            keystone_icon: "perk-images/Styles/Precision/LethalTempo/LethalTempoTemp.png".into(),
            first_item: "Trinity Force".into(),
            first_item_id: 3078,
            second_item: "Sundered Sky".into(),
            second_item_id: 6610,
            build_winrate: Some(53.4),
        },
        FunBuildEntry {
            champion_id: 103,
            champion: "Ahri".into(),
            champion_key: "Ahri".into(),
            role: Role::Support,
            winrate: 51.92,
            pick_rate: 0.51,
            games: 2180,
            keystone: "Electrocute".into(),
            keystone_icon: "perk-images/Styles/Domination/Electrocute/Electrocute.png".into(),
            first_item: "Malignance".into(),
            first_item_id: 3118,
            second_item: "Rylai's Crystal Scepter".into(),
            second_item_id: 3116,
            build_winrate: Some(52.8),
        },
        FunBuildEntry {
            champion_id: 234,
            champion: "Viego".into(),
            champion_key: "Viego".into(),
            role: Role::Mid,
            winrate: 51.64,
            pick_rate: 0.92,
            games: 4610,
            keystone: "Conqueror".into(),
            keystone_icon: "perk-images/Styles/Precision/Conqueror/Conqueror.png".into(),
            first_item: "Kraken Slayer".into(),
            first_item_id: 6672,
            second_item: "Sundered Sky".into(),
            second_item_id: 6610,
            build_winrate: Some(52.5),
        },
    ];
    s.roulette_pick = Some(0);
    s.assets.prefetch_demo_blocking(assets::DEFAULT_DDRAGON_VERSION);
}

fn scene_tierlist(s: &mut State) {
    s.is_scene = true;
    s.loading = false;
    s.tab = Tab::TierList;
    s.tl_role = Role::All;
    s.rank = RankBracket::EmeraldPlus;
    s.dd = Some(demo_ddragon());
    s.tier_list = vec![
        TierEntry {
            champion_id: 96,
            champion: "Kog'Maw".into(),
            champion_key: "KogMaw".into(),
            role: Role::Bot,
            tier: "S+".into(),
            winrate: 53.68,
            pick_rate: 3.4,
            ban_rate: 2.1,
            games: 42148,
        },
        TierEntry {
            champion_id: 31,
            champion: "Cho'Gath".into(),
            champion_key: "Chogath".into(),
            role: Role::Mid,
            tier: "S+".into(),
            winrate: 53.42,
            pick_rate: 0.8,
            ban_rate: 1.4,
            games: 14120,
        },
        TierEntry {
            champion_id: 103,
            champion: "Ahri".into(),
            champion_key: "Ahri".into(),
            role: Role::Mid,
            tier: "S".into(),
            winrate: 52.34,
            pick_rate: 11.8,
            ban_rate: 8.6,
            games: 138420,
        },
        TierEntry {
            champion_id: 24,
            champion: "Jax".into(),
            champion_key: "Jax".into(),
            role: Role::Top,
            tier: "S".into(),
            winrate: 52.12,
            pick_rate: 8.9,
            ban_rate: 14.2,
            games: 96210,
        },
        TierEntry {
            champion_id: 222,
            champion: "Jinx".into(),
            champion_key: "Jinx".into(),
            role: Role::Bot,
            tier: "S".into(),
            winrate: 51.88,
            pick_rate: 14.6,
            ban_rate: 6.3,
            games: 164500,
        },
        TierEntry {
            champion_id: 412,
            champion: "Thresh".into(),
            champion_key: "Thresh".into(),
            role: Role::Support,
            tier: "A".into(),
            winrate: 51.45,
            pick_rate: 12.1,
            ban_rate: 7.4,
            games: 141200,
        },
        TierEntry {
            champion_id: 234,
            champion: "Viego".into(),
            champion_key: "Viego".into(),
            role: Role::Jungle,
            tier: "A".into(),
            winrate: 51.18,
            pick_rate: 13.4,
            ban_rate: 11.9,
            games: 152800,
        },
        TierEntry {
            champion_id: 119,
            champion: "Draven".into(),
            champion_key: "Draven".into(),
            role: Role::Bot,
            tier: "A".into(),
            winrate: 50.94,
            pick_rate: 6.2,
            ban_rate: 18.5,
            games: 71340,
        },
        TierEntry {
            champion_id: 64,
            champion: "Lee Sin".into(),
            champion_key: "LeeSin".into(),
            role: Role::Jungle,
            tier: "B".into(),
            winrate: 49.82,
            pick_rate: 15.2,
            ban_rate: 9.8,
            games: 174900,
        },
        TierEntry {
            champion_id: 145,
            champion: "Kai'Sa".into(),
            champion_key: "Kaisa".into(),
            role: Role::Bot,
            tier: "B".into(),
            winrate: 49.46,
            pick_rate: 19.7,
            ban_rate: 5.2,
            games: 214300,
        },
    ];
    s.assets.prefetch_demo_blocking(assets::DEFAULT_DDRAGON_VERSION);
}

fn scene_lcu(s: &mut State) {
    s.is_scene = true;
    s.loading = false;
    s.tab = Tab::ChampSelect;
    s.rank = RankBracket::EmeraldPlus;
    s.champ_name = "Kog'Maw".into();
    s.champ_key = "KogMaw".into();
    s.vs_name = "Draven".into();
    s.vs_key = "Draven".into();
    s.dd = Some(demo_ddragon());
    s.lcu = LcuState {
        connected: true,
        in_champ_select: true,
        status_message: "In Champion Select — auto-synced".into(),
        local_champion: Some("Kog'Maw".into()),
        local_role: Some(Role::Bot),
        lane_opponent: Some("Draven".into()),
        allies: vec![
            DraftSlot {
                champion_id: 266,
                champion_name: "Aatrox".into(),
                champion_key: Some("Aatrox".into()),
                role: Some(Role::Top),
                is_local: false,
            },
            DraftSlot {
                champion_id: 234,
                champion_name: "Viego".into(),
                champion_key: Some("Viego".into()),
                role: Some(Role::Jungle),
                is_local: false,
            },
            DraftSlot {
                champion_id: 103,
                champion_name: "Ahri".into(),
                champion_key: Some("Ahri".into()),
                role: Some(Role::Mid),
                is_local: false,
            },
            DraftSlot {
                champion_id: 96,
                champion_name: "Kog'Maw".into(),
                champion_key: Some("KogMaw".into()),
                role: Some(Role::Bot),
                is_local: true,
            },
            DraftSlot {
                champion_id: 412,
                champion_name: "Thresh".into(),
                champion_key: Some("Thresh".into()),
                role: Some(Role::Support),
                is_local: false,
            },
        ],
        enemies: vec![
            DraftSlot {
                champion_id: 24,
                champion_name: "Jax".into(),
                champion_key: Some("Jax".into()),
                role: Some(Role::Top),
                is_local: false,
            },
            DraftSlot {
                champion_id: 64,
                champion_name: "Lee Sin".into(),
                champion_key: Some("LeeSin".into()),
                role: Some(Role::Jungle),
                is_local: false,
            },
            DraftSlot {
                champion_id: 61,
                champion_name: "Orianna".into(),
                champion_key: Some("Orianna".into()),
                role: Some(Role::Mid),
                is_local: false,
            },
            DraftSlot {
                champion_id: 119,
                champion_name: "Draven".into(),
                champion_key: Some("Draven".into()),
                role: Some(Role::Bot),
                is_local: false,
            },
            DraftSlot {
                champion_id: 111,
                champion_name: "Nautilus".into(),
                champion_key: Some("Nautilus".into()),
                role: Some(Role::Support),
                is_local: false,
            },
        ],
    };
    s.builds = Some(demo_kogmaw_report());
    s.assets.prefetch_demo_blocking(assets::DEFAULT_DDRAGON_VERSION);
}

fn scene_picker(s: &mut State) {
    scene_demo(s);
    s.picker_open = Some(PickerMode::Champion);
}

fn on_key(s: &mut State, event: &KeyEvent, _tx: &mut Tx) -> bool {
    match &event.key {
        Key::Text(t) if t == "/" && s.picker_open.is_none() => {
            open_picker(s, PickerMode::Champion);
            true
        }
        Key::Text(t) if t.eq_ignore_ascii_case("k") && (event.mods.ctrl || event.mods.cmd) => {
            if s.picker_open.is_some() {
                s.picker_open = None;
            } else {
                open_picker(s, PickerMode::Champion);
            }
            true
        }
        Key::Escape if s.picker_open.is_some() => {
            s.picker_open = None;
            true
        }
        _ => false,
    }
}

fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;

    if s.assets_dirty.swap(false, Ordering::AcqRel) {
        changed = true;
    }
    if tick_roulette(s, now, tx) {
        changed = true;
    }
    if tick_lcu_poll(s, now, tx) {
        changed = true;
    }

    if let Some(res) = s.worker.take() {
        s.loading = false;
        changed = true;
        match res {
            WorkerResult::Meta(Ok(dd)) => {
                s.dd = Some(dd);
                tx.instant();
                request_builds(s);
            }
            WorkerResult::Meta(Err(e)) => s.error = Some(e),
            WorkerResult::Builds(Ok(rep)) => {
                s.champ_name = rep.champion.clone();
                s.champ_key = rep.champion_key.clone();
                if let Some(ref v) = rep.vs {
                    s.vs_name = v.clone();
                }
                if let Some(ref vk) = rep.vs_key {
                    s.vs_key = vk.clone();
                }
                s.builds = Some(rep);
            }
            WorkerResult::Builds(Err(e)) => s.error = Some(e),
            WorkerResult::TierList(Ok(rows)) => s.tier_list = rows,
            WorkerResult::TierList(Err(e)) => s.error = Some(e),
            WorkerResult::FunBuilds(Ok(rows)) => {
                s.fun_builds = rows;
                if s.roulette_pick.is_none() && !s.fun_builds.is_empty() {
                    s.roulette_pick = Some(0);
                }
            }
            WorkerResult::FunBuilds(Err(e)) => s.error = Some(e),
            WorkerResult::Lcu(lcu, auto_build) => {
                s.lcu = lcu;
                if let Some(b) = auto_build {
                    s.builds = Some(b);
                }
            }
        }
    }

    changed
}

fn main() {
    let mut spec = AppSpec::new("Coachless", (1280.0, 820.0), State::default, view);
    spec.min_size = Some((940.0, 660.0));
    spec.scenes = &[
        ("demo", scene_demo),
        ("roulette", scene_roulette),
        ("tierlist", scene_tierlist),
        ("lcu", scene_lcu),
        ("picker", scene_picker),
    ];
    spec.setup = Some(|s: &mut State, waker| {
        s.worker.set_waker(waker.clone());
        let dirty = s.assets_dirty.clone();
        let asset_waker: rune::Waker = Arc::new(move || {
            dirty.store(true, Ordering::Release);
            waker();
        });
        s.assets.attach_waker(asset_waker);
    });
    spec.poll = Some(poll);
    spec.on_key = Some(on_key);

    let app = App::new(spec).settle_ready(Duration::from_secs(15), |s| s.assets.all_ready());
    let handle = app.handle();
    app.on_ready(move |_| {
        handle.update(|s, tx| {
            tx.instant();
            if !s.is_scene && s.dd.is_none() {
                request_meta(s);
            }
        });
    })
    .run();
}
