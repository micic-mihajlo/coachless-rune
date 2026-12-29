//! Draft advice: who the enemies are likely to play where, what to pick and what to ban.
//! Pure functions over loaded data, so every rule can be tested.
//!
//! Estimates add up in log-odds: a champion's own win rate, plus how much better or worse each
//! pairing went than both champions' own win rates predict. The sum is then split back into
//! percentage points, so a suggestion's reasons always add up to its win rate.

use crate::coachless::Role;
use crate::lcu::{DraftPhase, DraftSlot, LcuState, Mastery, PickState};
use crate::pairings::{LaneStat, Pairing, PairingBook, Pairings};

// The priors and rare pick figures were measured on patch 16.24, Emerald and above.

/// Added to every role's share, so two champions who share their only role still get a line-up.
const ROLE_FLOOR: f64 = 0.002;
/// Role guesses below this chance are dropped.
const MIN_ROLE_CHANCE: f64 = 0.03;
/// How likely an enemy must be to play the player's role before its pairings are worth a request.
const LIKELY_ROLE: f64 = 0.25;

/// Games a champion needs in a role before its win rate is taken as it is.
const MIN_LANE_GAMES: i64 = 1000;
/// Percent of games a champion must appear in to be a normal pick for a role.
const MIN_PICK_RATE: f64 = 0.5;
/// The same for champions the player has experience on, who can make rarer picks work.
const POOL_PICK_RATE: f64 = 0.1;
/// What picks with too few games win on average, used to fill up their missing games.
const RARE_WINRATE: f64 = 45.0;

/// Pairings with fewer games than this are ignored.
const MIN_PAIR_GAMES: i64 = 100;
/// Average games added to a lane matchup: real matchup effects are around 1.5 points.
const MATCHUP_PRIOR: f64 = 1100.0;
/// The same for teammates, whose real effects are only around half a point.
const SYNERGY_PRIOR: f64 = 8000.0;
/// The same for bot lane partners, who affect each other almost as much as opponents do.
const LANE_DUO_PRIOR: f64 = 1300.0;
/// Log-odds below which an effect is left out of the estimate and the reasons: 0.05 points.
const MIN_EFFECT: f64 = 0.002;

/// Most win rate points that experience on a champion can add.
const MAX_COMFORT: f64 = 1.5;
/// Mastery points that give half of `MAX_COMFORT`.
const HALF_COMFORT: f64 = 50_000.0;
/// Mastery points that count as real experience, roughly 25 games.
const POOL_POINTS: i64 = 20_000;

/// Log-odds an opponent must take away to be called a strong counter: 1.5 points.
const STRONG_COUNTER: f64 = 0.06;
/// How much more often than usual a counter is picked by enemies who have seen the pick.
const COUNTER_LIFT: f64 = 2.0;
/// Counters named in one reason.
const MAX_COUNTERS: usize = 3;

const MAX_BANS: usize = 8;
/// Leading picks whose own pairings are worth loading.
const TOP_PICKS: usize = 5;
/// Requests suggested per call.
const MAX_WANTED: usize = 12;
/// When each cell picks in a standard draft: cells 0 to 4 are blue side, 5 to 9 red side.
const PICK_TURNS: [usize; 10] = [0, 3, 4, 7, 8, 1, 2, 5, 6, 9];

/// How likely a champion is to be played in a role, given everyone else on its team.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoleGuess {
    pub role: Role,
    /// 0 to 1. A slot's guesses add up to 1.
    pub chance: f64,
}

/// Why a champion is suggested or discouraged. `points` are win rate percentage points from that
/// champion's side, except in `Comfort`.
#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    /// Its win rate in this role against everyone. With few games it is pulled towards what rare
    /// picks usually win; `games` is 0 without any data.
    Strong { winrate: f64, games: i64 },
    /// An enemy it is likely to face in lane. `chance` is how sure we are they meet, and is
    /// already part of `points`.
    Against { champion_id: i64, chance: f64, points: f64, games: i64 },
    With { champion_id: i64, role: Role, points: f64, games: i64 },
    /// The player's own experience on it: mastery level and mastery points.
    Comfort { level: i64, points: i64 },
    /// Enemies who can still pick could answer it with these. `points` is never positive.
    Exposed { champion_ids: Vec<i64>, points: f64 },
}

impl Reason {
    /// Win rate percentage points this adds. `Strong` counts from an even 50%, so 50 plus every
    /// reason's points is the suggestion's win rate.
    pub fn points(&self) -> f64 {
        match self {
            Reason::Strong { winrate, .. } => winrate - 50.0,
            Reason::Against { points, .. } | Reason::With { points, .. } | Reason::Exposed { points, .. } => *points,
            Reason::Comfort { points, .. } => comfort(*points),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub champion_id: i64,
    pub role: Role,
    /// Estimated win rate in this draft, percent. For a ban, the banned champion's own.
    pub winrate: f64,
    /// Strongest first.
    pub reasons: Vec<Reason>,
    /// Whether the player has real experience on it.
    pub in_pool: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Advice {
    /// The role advice is for, once known.
    pub role: Option<Role>,
    pub picks: Vec<Suggestion>,
    pub bans: Vec<Suggestion>,
    /// Parallel to `LcuState::enemies`; empty for a slot without a champion.
    pub enemy_roles: Vec<Vec<RoleGuess>>,
    /// Index into `LcuState::enemies` of the most likely lane opponent, with its chance.
    pub opponent: Option<(usize, f64)>,
    /// The player's current pick or hover, scored for this draft.
    pub current: Option<Suggestion>,
}

/// What a champion costs the player over many drafts, which is what bans are ordered by: how often
/// it shows up, times how far above even it wins.
pub fn threat(ban: &Suggestion, stat: &LaneStat) -> f64 {
    presence(stat) * (ban.winrate - 50.0)
}

/// Pairings worth loading next for this draft, most useful first, without ones already in `book`.
/// Matchups only exist within a lane, so enemies are only wanted in the player's own role.
pub fn wanted(lcu: &LcuState, role: Role, lanes: &[LaneStat], book: &PairingBook) -> Vec<(i64, Role)> {
    if !lcu.has_roles || role == Role::All {
        return Vec::new();
    }
    let enemy_roles = role_chances(&lcu.enemies, lanes, None);
    let board = Board::new(lcu, role, lanes, book, &enemy_roles);

    let mut enemies: Vec<&Partner> = board.foes.iter().filter(|f| f.chance >= LIKELY_ROLE).collect();
    enemies.sort_by(|a, b| b.chance.total_cmp(&a.chance));

    let mut out = Vec::with_capacity(MAX_WANTED);
    let mut add = |key: (i64, Role)| {
        if out.len() < MAX_WANTED && !out.contains(&key) && !book.contains_key(&key) {
            out.push(key);
        }
    };
    enemies.iter().for_each(|e| add((e.champion_id, role)));
    board.allies.iter().for_each(|a| add((a.champion_id, a.role)));
    if let Some(id) = board.own_champion() {
        add((id, role));
    }
    if board.me.is_none_or(|me| me.state != PickState::Locked) {
        board.picks().iter().take(TOP_PICKS).for_each(|p| add((p.champion_id, role)));
    }
    out
}

pub fn advise(lcu: &LcuState, role: Option<Role>, lanes: &[LaneStat], book: &PairingBook) -> Advice {
    let enemy_roles = role_chances(&lcu.enemies, lanes, None);
    let Some(role) = role.filter(|r| lcu.has_roles && *r != Role::All) else {
        return Advice { enemy_roles, ..Default::default() };
    };
    let board = Board::new(lcu, role, lanes, book, &enemy_roles);
    let picks = board.picks();
    let bans = board.bans();
    let current = board
        .own_champion()
        .filter(|_| !lanes.is_empty())
        .map(|id| board.score(id, lane(lanes, id, role)));
    let opponent = enemy_roles
        .iter()
        .enumerate()
        .filter_map(|(i, guesses)| Some((i, chance_in(guesses, role)?)))
        .max_by(|a, b| a.1.total_cmp(&b.1));
    Advice { role: Some(role), picks, bans, enemy_roles, opponent, current }
}

// ---------------------------------------------------------------------------------------------
// Roles
// ---------------------------------------------------------------------------------------------

/// Chances per slot for one team, where every role is taken once. A role the client gives is
/// certain; `own_role` replaces the local player's.
fn role_chances(slots: &[DraftSlot], lanes: &[LaneStat], own_role: Option<Role>) -> Vec<Vec<RoleGuess>> {
    let mut seats = Vec::with_capacity(slots.len());
    let mut weights = Vec::with_capacity(slots.len());
    for (i, slot) in slots.iter().enumerate() {
        let known = if slot.is_local { own_role.or(slot.role) } else { slot.role };
        if let Some(role) = known {
            let mut certain = [0.0; 5];
            certain[role_index(role)] = 1.0;
            seats.push(i);
            weights.push(certain);
        } else if slot.champion_id > 0 {
            seats.push(i);
            weights.push(role_shares(slot.champion_id, lanes));
        }
    }

    let mut chances = vec![[0.0; 5]; weights.len()];
    if assign(&weights, &mut chances, 0, 0, 1.0) <= 0.0 {
        // The client gave two players the same role, so each is judged alone.
        chances = weights;
    }

    let mut out = vec![Vec::new(); slots.len()];
    for (i, chances) in seats.into_iter().zip(&chances) {
        if slots[i].champion_id > 0 {
            out[i] = guesses(chances);
        }
    }
    out
}

fn role_index(role: Role) -> usize {
    role.api_id() as usize
}

/// How a champion's games split over the roles.
fn role_shares(champion_id: i64, lanes: &[LaneStat]) -> [f64; 5] {
    let mut shares = [0.0; 5];
    for l in lanes.iter().filter(|l| l.champion_id == champion_id) {
        shares[role_index(l.role)] += l.games as f64;
    }
    let total: f64 = shares.iter().sum();
    shares.map(|games| if total > 0.0 { games / total + ROLE_FLOOR } else { 1.0 })
}

/// Tries every line-up with one player per role. Adds each line-up's likelihood to the roles it
/// uses in `chances` and returns the sum.
fn assign(weights: &[[f64; 5]], chances: &mut [[f64; 5]], seat: usize, used: u8, likelihood: f64) -> f64 {
    let Some(seat_weights) = weights.get(seat) else {
        return likelihood;
    };
    let mut total = 0.0;
    for (role, weight) in seat_weights.iter().enumerate() {
        let bit = 1u8 << role;
        if used & bit == 0 && *weight > 0.0 {
            let sum = assign(weights, chances, seat + 1, used | bit, likelihood * weight);
            chances[seat][role] += sum;
            total += sum;
        }
    }
    total
}

fn guesses(chances: &[f64; 5]) -> Vec<RoleGuess> {
    let total: f64 = chances.iter().sum();
    let mut out: Vec<RoleGuess> = Role::ALL_PLAYABLE
        .into_iter()
        .zip(chances)
        .map(|(role, c)| RoleGuess { role, chance: c / total })
        .filter(|g| g.chance >= MIN_ROLE_CHANCE)
        .collect();
    let kept: f64 = out.iter().map(|g| g.chance).sum();
    out.iter_mut().for_each(|g| g.chance /= kept);
    out.sort_by(|a, b| b.chance.total_cmp(&a.chance));
    out
}

fn chance_in(guesses: &[RoleGuess], role: Role) -> Option<f64> {
    guesses.iter().find(|g| g.role == role).map(|g| g.chance)
}

// ---------------------------------------------------------------------------------------------
// Statistics
// ---------------------------------------------------------------------------------------------

fn odds(percent: f64) -> f64 {
    (percent / (100.0 - percent)).ln()
}

fn percent(odds: f64) -> f64 {
    100.0 / (1.0 + (-odds).exp())
}

fn lane(lanes: &[LaneStat], champion_id: i64, role: Role) -> Option<&LaneStat> {
    lanes.iter().find(|l| l.champion_id == champion_id && l.role == role)
}

/// A champion's win rate in a role, with missing games filled up so a handful can't mislead.
fn settled(stat: Option<&LaneStat>) -> f64 {
    let Some(s) = stat else {
        return RARE_WINRATE;
    };
    if s.games >= MIN_LANE_GAMES {
        return s.winrate;
    }
    // Early in a patch even popular champions have few games, and those are average, not bad.
    let fill = if presence(s) >= MIN_PICK_RATE { 50.0 } else { RARE_WINRATE };
    let known = s.games as f64 / MIN_LANE_GAMES as f64;
    s.winrate * known + fill * (1.0 - known)
}

/// Percent of games a champion is in when nobody bans it.
fn presence(s: &LaneStat) -> f64 {
    s.pick_rate / (1.0 - s.ban_rate.min(90.0) / 100.0)
}

/// Log-odds a pairing adds to what both champions' own win rates predict (`expected`).
fn effect(winrate: f64, games: i64, expected: f64, prior: f64) -> f64 {
    if games < MIN_PAIR_GAMES {
        return 0.0;
    }
    let games = games as f64;
    odds((winrate * games + percent(expected) * prior) / (games + prior)) - expected
}

/// Win rate points for mastery points. Rises quickly at first and never passes `MAX_COMFORT`.
fn comfort(points: i64) -> f64 {
    let points = points.max(0) as f64;
    MAX_COMFORT * points / (points + HALF_COMFORT)
}

fn find_pairing(
    book: &PairingBook,
    who: (i64, Role),
    other: (i64, Role),
    rows: fn(&Pairings) -> &[Pairing],
) -> Option<&Pairing> {
    rows(book.get(&who)?)
        .iter()
        .find(|p| (p.champion_id, p.role) == other)
}

/// Win rate and games of `id` against `other` in the same lane, from whichever side is loaded.
fn matchup(book: &PairingBook, role: Role, id: i64, other: i64) -> Option<(f64, i64)> {
    fn rows(p: &Pairings) -> &[Pairing] {
        &p.matchups
    }
    find_pairing(book, (id, role), (other, role), rows)
        .map(|p| (p.winrate, p.games))
        .or_else(|| find_pairing(book, (other, role), (id, role), rows).map(|p| (100.0 - p.winrate, p.games)))
}

/// Win rate and games of two teammates together, from whichever side is loaded.
fn synergy(book: &PairingBook, who: (i64, Role), other: (i64, Role)) -> Option<(f64, i64)> {
    fn rows(p: &Pairings) -> &[Pairing] {
        &p.synergies
    }
    find_pairing(book, who, other, rows)
        .or_else(|| find_pairing(book, other, who, rows))
        .map(|p| (p.winrate, p.games))
}

fn synergy_prior(a: Role, b: Role) -> f64 {
    match (a, b) {
        (Role::Bot, Role::Support) | (Role::Support, Role::Bot) => LANE_DUO_PRIOR,
        _ => SYNERGY_PRIOR,
    }
}

// ---------------------------------------------------------------------------------------------
// Scoring
// ---------------------------------------------------------------------------------------------

/// Another champion in the draft, in the role it probably plays.
struct Partner {
    champion_id: i64,
    role: Role,
    chance: f64,
    /// Log-odds of its own win rate in that role.
    odds: f64,
}

/// One draft, with everything shared between candidates worked out once.
struct Board<'a> {
    lcu: &'a LcuState,
    role: Role,
    lanes: &'a [LaneStat],
    book: &'a PairingBook,
    me: Option<&'a DraftSlot>,
    /// Enemies who may be in the player's lane.
    foes: Vec<Partner>,
    allies: Vec<Partner>,
    /// Chance that the lane opponent is picked after the player.
    unanswered: f64,
    /// Normal picks for the lane that enemies could still take. Empty when nobody can answer.
    rivals: Vec<&'a LaneStat>,
}

impl<'a> Board<'a> {
    fn new(
        lcu: &'a LcuState,
        role: Role,
        lanes: &'a [LaneStat],
        book: &'a PairingBook,
        enemy_roles: &[Vec<RoleGuess>],
    ) -> Self {
        let partner = |champion_id, role, chance| Partner {
            champion_id,
            role,
            chance,
            odds: odds(settled(lane(lanes, champion_id, role))),
        };
        let foes: Vec<Partner> = lcu
            .enemies
            .iter()
            .zip(enemy_roles)
            .filter_map(|(slot, guesses)| Some(partner(slot.champion_id, role, chance_in(guesses, role)?)))
            .collect();
        let allies = lcu
            .allies
            .iter()
            .zip(role_chances(&lcu.allies, lanes, Some(role)))
            .filter(|(slot, _)| !slot.is_local)
            .filter_map(|(slot, guesses)| {
                let best = guesses.first().filter(|g| g.role != role)?;
                Some(partner(slot.champion_id, best.role, best.chance))
            })
            .collect();

        let me = lcu.allies.iter().find(|a| a.is_local);
        let unanswered = if lcu.enemies.iter().any(|e| picks_after(e, me, lcu.phase)) {
            (1.0 - foes.iter().map(|f| f.chance).sum::<f64>()).max(0.0)
        } else {
            0.0
        };
        let rivals = if unanswered > 0.0 {
            lanes
                .iter()
                .filter(|l| is_normal_pick(l, role) && !is_gone(lcu, l.champion_id))
                .collect()
        } else {
            Vec::new()
        };
        Self { lcu, role, lanes, book, me, foes, allies, unanswered, rivals }
    }

    fn own_champion(&self) -> Option<i64> {
        self.me.map(|m| m.champion_id).filter(|id| *id > 0)
    }

    fn mastery(&self, champion_id: i64) -> Option<&'a Mastery> {
        self.lcu.mastery.iter().find(|m| m.champion_id == champion_id)
    }

    /// Gone, or wanted by a teammate.
    fn is_taken(&self, champion_id: i64) -> bool {
        is_gone(self.lcu, champion_id)
            || self.lcu.allies.iter().any(|a| !a.is_local && a.champion_id == champion_id)
    }

    fn can_suggest(&self, l: &LaneStat) -> bool {
        let id = l.champion_id;
        let plausible = is_normal_pick(l, self.role)
            || (l.role == self.role
                && l.games >= MIN_LANE_GAMES
                && presence(l) >= POOL_PICK_RATE
                && self.mastery(id).is_some_and(is_experienced));
        plausible && !self.is_taken(id) && (self.lcu.pickable.is_empty() || self.lcu.pickable.contains(&id))
    }

    /// Every plausible pick, best first.
    fn picks(&self) -> Vec<Suggestion> {
        let mut out: Vec<Suggestion> = self
            .lanes
            .iter()
            .filter(|l| self.can_suggest(l))
            .map(|l| self.score(l.champion_id, Some(l)))
            .collect();
        out.sort_by(|a, b| b.winrate.total_cmp(&a.winrate).then(a.champion_id.cmp(&b.champion_id)));
        out
    }

    fn score(&self, champion_id: i64, stat: Option<&LaneStat>) -> Suggestion {
        let own = odds(settled(stat));
        // Room for these, plus win rate, comfort and exposure.
        let mut effects = Vec::with_capacity(self.foes.len() + self.allies.len() + 3);
        for foe in &self.foes {
            if let Some((winrate, games)) = matchup(self.book, self.role, champion_id, foe.champion_id) {
                effects.push(Reason::Against {
                    champion_id: foe.champion_id,
                    chance: foe.chance,
                    points: foe.chance * effect(winrate, games, own - foe.odds, MATCHUP_PRIOR),
                    games,
                });
            }
        }
        for ally in &self.allies {
            let other = (ally.champion_id, ally.role);
            if let Some((winrate, games)) = synergy(self.book, (champion_id, self.role), other) {
                let prior = synergy_prior(self.role, ally.role);
                effects.push(Reason::With {
                    champion_id: ally.champion_id,
                    role: ally.role,
                    points: ally.chance * effect(winrate, games, own + ally.odds, prior),
                    games,
                });
            }
        }
        effects.extend(self.exposed(champion_id, own));
        estimate(champion_id, self.role, stat, effects, self.mastery(champion_id))
    }

    /// Strong counters the enemy can still pick. A champion's own win rate already includes
    /// meeting them as often as usual, so only the extra chance of a deliberate answer counts.
    fn exposed(&self, champion_id: i64, own: f64) -> Option<Reason> {
        if self.rivals.is_empty() {
            return None;
        }
        let matchups = &self.book.get(&(champion_id, self.role))?.matchups;
        let mut counters: Vec<(f64, i64)> = self
            .rivals
            .iter()
            .filter(|r| r.champion_id != champion_id)
            .filter_map(|r| {
                let p = matchups.iter().find(|p| p.champion_id == r.champion_id)?;
                let loss = effect(p.winrate, p.games, own - odds(r.winrate), MATCHUP_PRIOR);
                // Presence counts both teams, so half of it is this one enemy's.
                (loss <= -STRONG_COUNTER).then(|| (loss * presence(r) / 200.0, r.champion_id))
            })
            .collect();
        counters.sort_by(|a, b| a.0.total_cmp(&b.0));
        counters.truncate(MAX_COUNTERS);
        if counters.is_empty() {
            return None;
        }
        Some(Reason::Exposed {
            points: counters.iter().map(|c| c.0).sum::<f64>() * COUNTER_LIFT * self.unanswered,
            champion_ids: counters.into_iter().map(|c| c.1).collect(),
        })
    }

    /// Likely lane opponents that cost the most games: how often they show up, times how far
    /// above even they win against the player.
    fn bans(&self) -> Vec<Suggestion> {
        let own = self.own_champion();
        let own_odds = own.map(|id| odds(settled(lane(self.lanes, id, self.role))));
        let mut out: Vec<(f64, Suggestion)> = self
            .lanes
            .iter()
            .filter(|l| is_normal_pick(l, self.role) && own != Some(l.champion_id) && !self.is_taken(l.champion_id))
            .filter_map(|l| {
                let mut effects = Vec::with_capacity(2);
                if let (Some(own), Some(own_odds)) = (own, own_odds)
                    && let Some((winrate, games)) = matchup(self.book, self.role, l.champion_id, own)
                {
                    effects.push(Reason::Against {
                        champion_id: own,
                        chance: 1.0,
                        points: effect(winrate, games, odds(l.winrate) - own_odds, MATCHUP_PRIOR),
                        games,
                    });
                }
                let ban = estimate(l.champion_id, self.role, Some(l), effects, None);
                let cost = threat(&ban, l);
                (cost > 0.0).then_some((cost, ban))
            })
            .collect();
        out.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.champion_id.cmp(&b.1.champion_id)));
        out.truncate(MAX_BANS);
        out.into_iter().map(|(_, ban)| ban).collect()
    }
}

/// Adds up a suggestion. `effects` arrive with their `points` in log-odds and leave in win rate
/// points, each with its share of the total change.
fn estimate(
    champion_id: i64,
    role: Role,
    stat: Option<&LaneStat>,
    effects: Vec<Reason>,
    mastery: Option<&Mastery>,
) -> Suggestion {
    let base = settled(stat);
    let mut reasons = effects;
    // Too small to show, so left out of the total as well.
    reasons.retain(|r| r.points().abs() >= MIN_EFFECT);
    let change: f64 = reasons.iter().map(Reason::points).sum();
    let gained = percent(odds(base) + change) - base;
    // Effects that cancel out leave nothing to divide by, so use the slope at the base win rate.
    let per_odds = if change.abs() > 1e-9 { gained / change } else { base * (100.0 - base) / 100.0 };
    for r in &mut reasons {
        if let Reason::Against { points, .. } | Reason::With { points, .. } | Reason::Exposed { points, .. } = r {
            *points *= per_odds;
        }
    }

    reasons.push(Reason::Strong { winrate: base, games: stat.map_or(0, |s| s.games) });
    let mut winrate = base + gained;
    if let Some(m) = mastery
        && comfort(m.points) >= 0.05
    {
        winrate += comfort(m.points);
        reasons.push(Reason::Comfort { level: m.level, points: m.points });
    }
    reasons.sort_by(|a, b| b.points().abs().total_cmp(&a.points().abs()));
    Suggestion { champion_id, role, winrate, reasons, in_pool: mastery.is_some_and(is_experienced) }
}

fn is_experienced(m: &Mastery) -> bool {
    m.points >= POOL_POINTS
}

fn is_normal_pick(l: &LaneStat, role: Role) -> bool {
    l.role == role && l.games >= MIN_LANE_GAMES && presence(l) >= MIN_PICK_RATE
}

/// Banned, on the enemy team, or locked by a teammate, so neither team can take it any more.
fn is_gone(lcu: &LcuState, champion_id: i64) -> bool {
    lcu.ally_bans.contains(&champion_id)
        || lcu.enemy_bans.contains(&champion_id)
        || lcu.enemies.iter().any(|e| e.champion_id == champion_id)
        || lcu
            .allies
            .iter()
            .any(|a| !a.is_local && a.state == PickState::Locked && a.champion_id == champion_id)
}

/// Whether an enemy still has to pick once the player has.
fn picks_after(enemy: &DraftSlot, me: Option<&DraftSlot>, phase: DraftPhase) -> bool {
    if enemy.champion_id > 0 && enemy.state != PickState::Hovering {
        return false;
    }
    let Some(me) = me else {
        return true;
    };
    // Everyone acts at once while banning, so a turn only says something while picking.
    if me.state == PickState::Locked || (me.acting && phase == DraftPhase::Picking) {
        return true;
    }
    let turn = |s: &DraftSlot| PICK_TURNS.get(usize::try_from(s.cell_id).ok()?).copied();
    match (turn(enemy), turn(me)) {
        (Some(enemy_turn), Some(my_turn)) if (enemy.cell_id < 5) != (me.cell_id < 5) => enemy_turn > my_turn,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairings::{parse_lanes, parse_pairings};
    use serde_json::Value;

    const PLENTY: i64 = 50_000;

    fn stat(champion_id: i64, role: Role, winrate: f64, pick_rate: f64) -> LaneStat {
        LaneStat { champion_id, role, winrate, pick_rate, ban_rate: 0.0, games: (pick_rate * 10_000.0) as i64 }
    }

    fn pair(champion_id: i64, role: Role, winrate: f64, games: i64) -> Pairing {
        Pairing { champion_id, role, winrate, games }
    }

    fn versus(rows: &[(i64, f64, i64)]) -> Pairings {
        let matchups = rows.iter().map(|r| pair(r.0, Role::Top, r.1, r.2)).collect();
        Pairings { matchups, synergies: Vec::new() }
    }

    fn slot(champion_id: i64, role: Option<Role>) -> DraftSlot {
        let state = if champion_id > 0 { PickState::Locked } else { PickState::Waiting };
        DraftSlot { champion_id, role, state, ..Default::default() }
    }

    /// The player is top and hovers `hover`.
    fn draft(hover: i64, allies: &[(i64, Role)], enemies: &[i64]) -> LcuState {
        let me = DraftSlot { is_local: true, state: PickState::Hovering, ..slot(hover, Some(Role::Top)) };
        LcuState {
            has_roles: true,
            phase: DraftPhase::Picking,
            allies: std::iter::once(me)
                .chain(allies.iter().map(|(id, role)| slot(*id, Some(*role))))
                .collect(),
            enemies: enemies.iter().map(|id| slot(*id, None)).collect(),
            ..Default::default()
        }
    }

    /// Tops 1 to 4 are picks to choose from, 9 is a top, 20 a jungler, 30 a mid.
    fn lanes() -> Vec<LaneStat> {
        vec![
            stat(1, Role::Top, 52.0, 5.0),
            stat(2, Role::Top, 51.0, 5.0),
            stat(3, Role::Top, 50.0, 5.0),
            stat(4, Role::Top, 46.0, 5.0),
            stat(9, Role::Top, 50.0, 5.0),
            stat(20, Role::Jungle, 50.0, 5.0),
            stat(30, Role::Mid, 50.0, 5.0),
        ]
    }

    fn top(lcu: &LcuState, lanes: &[LaneStat], book: &PairingBook) -> Advice {
        advise(lcu, Some(Role::Top), lanes, book)
    }

    fn ids(list: &[Suggestion]) -> Vec<i64> {
        list.iter().map(|s| s.champion_id).collect()
    }

    fn find(list: &[Suggestion], id: i64) -> &Suggestion {
        list.iter().find(|s| s.champion_id == id).unwrap()
    }

    fn assert_explained(s: &Suggestion) {
        let sum: f64 = s.reasons.iter().map(Reason::points).sum();
        assert!((50.0 + sum - s.winrate).abs() < 1e-6, "{s:?}");
    }

    #[test]
    fn flex_pick_moves_when_its_main_role_is_taken() {
        let lanes = [
            stat(1, Role::Mid, 50.0, 6.0),
            stat(1, Role::Top, 50.0, 4.0),
            stat(2, Role::Mid, 50.0, 5.0),
        ];
        let guess = |enemies: Vec<DraftSlot>| {
            let lcu = LcuState { enemies, ..Default::default() };
            advise(&lcu, None, &lanes, &PairingBook::new()).enemy_roles
        };

        let alone = guess(vec![slot(1, None), slot(0, None)]);
        assert_eq!(alone[0].iter().map(|g| g.role).collect::<Vec<_>>(), [Role::Mid, Role::Top]);
        assert!((alone[0][0].chance - 0.6).abs() < 0.01);
        assert!((alone[0].iter().map(|g| g.chance).sum::<f64>() - 1.0).abs() < 1e-9);
        assert!(alone[1].is_empty());

        let with_mid = guess(vec![slot(1, None), slot(2, None)]);
        assert_eq!((with_mid[0][0].role, with_mid[1][0].role), (Role::Top, Role::Mid));
        assert!(with_mid[0][0].chance > 0.95);

        let known = guess(vec![slot(1, None), slot(2, Some(Role::Top))]);
        assert_eq!(known[1], [RoleGuess { role: Role::Top, chance: 1.0 }]);
        assert_eq!(known[0][0].role, Role::Mid);
        assert!(known[0].iter().all(|g| g.role != Role::Top));
    }

    #[test]
    fn champions_sharing_their_only_role_still_get_one_each() {
        let lanes = [stat(1, Role::Bot, 50.0, 5.0), stat(2, Role::Bot, 50.0, 5.0)];
        let lcu = LcuState { enemies: vec![slot(1, None), slot(2, None)], ..Default::default() };
        let roles = advise(&lcu, None, &lanes, &PairingBook::new()).enemy_roles;
        for guesses in &roles {
            assert_eq!(guesses[0].role, Role::Bot);
            assert!((guesses[0].chance - 0.5).abs() < 0.01);
        }
    }

    #[test]
    fn a_handful_of_games_changes_nothing() {
        let lcu = draft(1, &[(20, Role::Jungle)], &[9]);
        let mut book = PairingBook::new();
        book.insert((9, Role::Top), versus(&[(1, 100.0, 1), (2, 0.0, 20), (3, 0.0, 5)]));
        let synergies = vec![pair(1, Role::Top, 0.0, 20), pair(3, Role::Top, 100.0, 20)];
        book.insert((20, Role::Jungle), Pairings { matchups: Vec::new(), synergies });
        assert_eq!(top(&lcu, &lanes(), &book), top(&lcu, &lanes(), &PairingBook::new()));
    }

    #[test]
    fn matchups_read_the_same_from_either_side_and_count_once() {
        let lcu = draft(0, &[], &[9]);
        let from_enemy = PairingBook::from([((9, Role::Top), versus(&[(1, 56.0, PLENTY)]))]);
        let from_pick = PairingBook::from([((1, Role::Top), versus(&[(9, 44.0, PLENTY)]))]);
        let both: PairingBook = from_enemy.clone().into_iter().chain(from_pick.clone()).collect();

        let advice = top(&lcu, &lanes(), &from_enemy);
        assert_eq!(advice, top(&lcu, &lanes(), &from_pick));
        assert_eq!(advice, top(&lcu, &lanes(), &both));

        // Predicted 52%, played 44%.
        let pick = find(&advice.picks, 1);
        assert!((44.0..44.5).contains(&pick.winrate), "{pick:?}");
        assert!(matches!(pick.reasons[0], Reason::Against { champion_id: 9, points, .. } if points < -7.0));
        assert_explained(pick);
    }

    #[test]
    fn synergies_read_the_same_from_either_side_and_count_once() {
        let lcu = draft(0, &[(20, Role::Jungle)], &[]);
        let book = |who, with: Pairing| {
            PairingBook::from([(who, Pairings { matchups: Vec::new(), synergies: vec![with] })])
        };
        let from_ally = book((20, Role::Jungle), pair(1, Role::Top, 56.0, PLENTY));
        let from_pick = book((1, Role::Top), pair(20, Role::Jungle, 56.0, PLENTY));
        let both: PairingBook = from_ally.clone().into_iter().chain(from_pick.clone()).collect();

        let advice = top(&lcu, &lanes(), &from_ally);
        assert_eq!(advice, top(&lcu, &lanes(), &from_pick));
        assert_eq!(advice, top(&lcu, &lanes(), &both));
        assert!((55.0..56.0).contains(&find(&advice.picks, 1).winrate));
    }

    #[test]
    fn a_strong_champion_is_not_counted_twice() {
        let lcu = draft(0, &[], &[9]);
        // 52% against an average champion is exactly what its own win rate predicts.
        let book = PairingBook::from([((1, Role::Top), versus(&[(9, 52.0, PLENTY)]))]);
        let pick = find(&top(&lcu, &lanes(), &book).picks, 1).clone();
        assert!((pick.winrate - 52.0).abs() < 1e-9);
        assert_eq!(pick.reasons, [Reason::Strong { winrate: 52.0, games: PLENTY }]);
    }

    #[test]
    fn unavailable_and_rare_champions_are_left_out() {
        let mut lanes = lanes();
        lanes.extend([
            stat(5, Role::Top, 55.0, 5.0),
            stat(6, Role::Top, 55.0, 5.0),
            stat(7, Role::Top, 55.0, 5.0),
            stat(8, Role::Top, 60.0, 0.2),
            LaneStat { games: 40, ..stat(10, Role::Top, 80.0, 0.01) },
        ]);
        // The player hovers a rare pick, a teammate hovers 7.
        let mut lcu = draft(10, &[(7, Role::Jungle)], &[9]);
        lcu.allies[1].state = PickState::Hovering;
        lcu.ally_bans = vec![5];
        lcu.enemy_bans = vec![6];
        lcu.pickable = vec![1, 2, 4, 5, 6, 7, 8, 9, 10];

        let advice = top(&lcu, &lanes, &PairingBook::new());
        assert_eq!(ids(&advice.picks), [1, 2, 4]);
        // 40 games at 80% say little: mostly what rare picks usually win.
        let current = advice.current.unwrap();
        assert_eq!(current.champion_id, 10);
        assert!((45.0..48.0).contains(&current.winrate), "{current:?}");

        // Real experience makes a rarer pick worth showing.
        lcu.mastery = vec![Mastery { champion_id: 8, level: 12, points: 150_000 }];
        assert!(ids(&top(&lcu, &lanes, &PairingBook::new()).picks).contains(&8));

        // The player's own hover is not taken.
        lcu.allies[0].champion_id = 1;
        assert!(ids(&top(&lcu, &lanes, &PairingBook::new()).picks).contains(&1));
    }

    #[test]
    fn experience_helps_but_never_saves_a_bad_pick() {
        let mut lcu = draft(0, &[], &[]);
        lcu.mastery = vec![
            Mastery { champion_id: 2, level: 10, points: 200_000 },
            Mastery { champion_id: 4, level: 90, points: 5_000_000 },
            Mastery { champion_id: 1, level: 2, points: 3_000 },
        ];
        let picks = top(&lcu, &lanes(), &PairingBook::new()).picks;
        assert_eq!(picks[0].champion_id, 2);
        assert_eq!(picks.last().unwrap().champion_id, 4);
        assert!(find(&picks, 4).winrate <= 46.0 + MAX_COMFORT);
        assert!(find(&picks, 2).in_pool && !find(&picks, 1).in_pool && !find(&picks, 3).in_pool);
        picks.iter().for_each(assert_explained);
    }

    #[test]
    fn warns_about_counters_only_while_enemies_can_answer() {
        let book = PairingBook::from([((1, Role::Top), versus(&[(9, 42.0, PLENTY), (3, 42.0, PLENTY)]))]);
        let mut lcu = draft(1, &[], &[20, 0]);
        lcu.ally_bans = vec![3];
        let exposed = |lcu: &LcuState| {
            let current = top(lcu, &lanes(), &book).current.unwrap();
            assert_explained(&current);
            current.reasons.into_iter().find_map(|r| match r {
                Reason::Exposed { champion_ids, points } => Some((champion_ids, points)),
                _ => None,
            })
        };
        let (counters, points) = exposed(&lcu).unwrap();
        assert_eq!(counters, [9]);
        assert!((-1.0..0.0).contains(&points));

        // Last pick on red side: the open enemy slot picks first.
        lcu.allies[0].cell_id = 9;
        lcu.enemies[1].cell_id = 4;
        assert_eq!(exposed(&lcu), None);
        lcu.allies[0].cell_id = 8;
        assert!(exposed(&lcu).is_some());

        lcu.enemies[1] = slot(30, None);
        assert_eq!(exposed(&lcu), None);
    }

    #[test]
    fn bans_weigh_strength_popularity_and_the_hovered_champion() {
        let lanes = [
            stat(1, Role::Top, 50.0, 5.0),
            stat(2, Role::Top, 53.0, 1.0),
            stat(3, Role::Top, 51.5, 12.0),
            stat(4, Role::Top, 50.0, 8.0),
            stat(5, Role::Top, 54.0, 12.0),
            stat(6, Role::Top, 54.0, 12.0),
            stat(20, Role::Jungle, 54.0, 20.0),
        ];
        let mut lcu = draft(0, &[(6, Role::Mid)], &[]);
        lcu.allies[1].state = PickState::Hovering;
        lcu.enemy_bans = vec![5];
        assert_eq!(ids(&top(&lcu, &lanes, &PairingBook::new()).bans), [3, 2]);

        // 4 is average overall but beats the hovered champion.
        lcu.allies[0].champion_id = 1;
        let book = PairingBook::from([((1, Role::Top), versus(&[(4, 44.0, PLENTY)]))]);
        let bans = top(&lcu, &lanes, &book).bans;
        assert_eq!(ids(&bans), [4, 3, 2]);
        assert!(matches!(bans[0].reasons[0], Reason::Against { champion_id: 1, points, .. } if points > 5.0));
        bans.iter().for_each(assert_explained);
    }

    #[test]
    fn wanted_starts_with_the_lane_opponent_and_never_repeats() {
        let lcu = draft(2, &[(40, Role::Support)], &[20, 9]);
        let all = wanted(&lcu, Role::Top, &lanes(), &PairingBook::new());
        assert_eq!(
            all,
            [
                (9, Role::Top),
                (40, Role::Support),
                (2, Role::Top),
                (1, Role::Top),
                (3, Role::Top),
                (4, Role::Top),
            ]
        );

        let book = PairingBook::from([
            ((9, Role::Top), Pairings::default()),
            ((2, Role::Top), Pairings::default()),
        ]);
        let rest = wanted(&lcu, Role::Top, &lanes(), &book);
        assert_eq!(rest, [all[1], all[3], all[4], all[5]]);
    }

    #[test]
    fn wanted_is_capped() {
        // Three enemies who could each be the lane opponent, or play one other role.
        let mut lanes = lanes();
        for (id, other) in [(100, Role::Jungle), (101, Role::Mid), (102, Role::Bot)] {
            lanes.push(stat(id, Role::Top, 50.0, 6.0));
            lanes.push(stat(id, other, 50.0, 2.0));
        }
        let allies = [(20, Role::Jungle), (30, Role::Mid), (50, Role::Bot), (60, Role::Support)];
        let lcu = draft(99, &allies, &[100, 101, 102]);
        let all = wanted(&lcu, Role::Top, &lanes, &PairingBook::new());
        // Three enemies, four allies, the hover and five top picks would make 13.
        assert_eq!(all.len(), MAX_WANTED);
        assert!(all[..3].iter().all(|(id, role)| (100..103).contains(id) && *role == Role::Top));
        assert_eq!(all[3..7], allies);
    }

    #[test]
    fn without_a_role_only_enemies_are_guessed() {
        let mut lcu = draft(1, &[], &[9]);
        let book = PairingBook::new();
        let unknown = advise(&lcu, None, &lanes(), &book);
        assert_eq!(unknown.enemy_roles[0][0].role, Role::Top);
        assert_eq!(unknown, Advice { enemy_roles: unknown.enemy_roles.clone(), ..Default::default() });

        lcu.has_roles = false;
        assert_eq!(top(&lcu, &lanes(), &book), unknown);
        assert!(wanted(&lcu, Role::Top, &lanes(), &book).is_empty());
    }

    #[test]
    fn recorded_responses_agree_from_both_sides() {
        const JAX: i64 = 24;
        const DARIUS: i64 = 122;
        const LEE_SIN: i64 = 64;
        let raw: Value = serde_json::from_str(include_str!("fixtures/draft_pairings.json")).unwrap();
        let tiers: Vec<Value> = serde_json::from_str(include_str!("fixtures/tierlist.json")).unwrap();
        let lanes = parse_lanes(&tiers);
        let lcu = draft(JAX, &[(LEE_SIN, Role::Jungle)], &[DARIUS]);
        let current = |loaded: &[(i64, Role, &str)]| {
            let book: PairingBook = loaded
                .iter()
                .map(|(id, role, key)| ((*id, *role), parse_pairings(&raw[*key])))
                .collect();
            let advice = top(&lcu, &lanes, &book);
            advice.picks.iter().chain(&advice.bans).for_each(assert_explained);
            assert_eq!(advice.opponent.map(|o| o.0), Some(0));
            advice.current.unwrap()
        };

        let from_jax = current(&[(JAX, Role::Top, "jax")]);
        let from_others = current(&[(DARIUS, Role::Top, "darius"), (LEE_SIN, Role::Jungle, "lee_sin")]);
        for s in [&from_jax, &from_others] {
            assert_explained(s);
            // Jax wins 51.5% of 8,452 games where their own win rates predict 49.6%.
            let points = s.reasons.iter().find_map(|r| match r {
                Reason::Against { champion_id: DARIUS, points, .. } => Some(*points),
                _ => None,
            });
            assert!(points.is_some_and(|p| (1.2..1.7).contains(&p)), "{s:?}");
        }
        assert!((from_jax.winrate - from_others.winrate).abs() < 0.1);
    }
}
