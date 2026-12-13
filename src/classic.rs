//! C0: source-informed reconstruction scaffold, NOT an exact MOD-2.
use crate::world::encode;
use crate::world::{Action, Observation, Outcome, World};
use crate::{Edge, Error, unit};
use std::collections::{BTreeSet, VecDeque};

const GROUPS: usize = 4;
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Need {
    Energy,
    Water,
    Stamina,
    Health,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Role {
    Receptor(usize),
    Motivation(Need),
    Association,
    Effector(Action),
    Reserve,
}
impl Role {
    fn group(self) -> Option<usize> {
        match self {
            Self::Receptor(_) => Some(0),
            Self::Motivation(_) => Some(1),
            Self::Association => Some(2),
            Self::Effector(_) => Some(3),
            Self::Reserve => None,
        }
    }
    fn input(self, sensors: &[f64; 30]) -> f64 {
        match self {
            Self::Receptor(i) => sensors[i],
            Self::Motivation(n) => sensors[25 + n as usize],
            _ => 0.0,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Node {
    pub role: Role,
    pub activity: f64,
    pub fatigue: f64,
}
impl Node {
    pub fn new(role: Role) -> Self {
        Self {
            role,
            activity: 0.0,
            fatigue: 0.0,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Config {
    #[serde(default)]
    pub balanced_attention: bool,
    #[serde(default)]
    pub outcome_learning: bool,
    #[serde(default)]
    pub planning: bool,
    #[serde(default = "full_assistance")]
    pub planning_assistance: f64,
    pub retention: f64,
    pub local_boost: f64,
    pub local_inhibition: f64,
    pub group_boost: f64,
    pub group_inhibition: f64,
    pub fatigue_gain: f64,
    pub fatigue_decay: f64,
    pub plasticity: bool,
    pub form_links: bool,
    pub rate: f64,
    pub decay: f64,
    pub reserve_probability: f64,
    pub association_threshold: f64,
    pub initial_weight: f64,
    pub probe_window: u64,
    pub max_edges: usize,
}
fn full_assistance() -> f64 {
    1.0
}
impl Default for Config {
    fn default() -> Self {
        Self {
            balanced_attention: false,
            outcome_learning: false,
            planning: false,
            planning_assistance: 1.0,
            retention: 0.2,
            local_boost: 0.1,
            local_inhibition: 0.3,
            group_boost: 0.1,
            group_inhibition: 0.3,
            fatigue_gain: 0.15,
            fatigue_decay: 0.2,
            plasticity: true,
            form_links: true,
            rate: 0.02,
            decay: 0.001,
            reserve_probability: 0.05,
            association_threshold: 0.6,
            initial_weight: 0.2,
            probe_window: 8,
            max_edges: 2000,
        }
    }
}
impl Config {
    fn validate(self) -> Result<(), Error> {
        if ![
            self.planning_assistance,
            self.retention,
            self.local_boost,
            self.local_inhibition,
            self.group_boost,
            self.group_inhibition,
            self.fatigue_gain,
            self.fatigue_decay,
            self.rate,
            self.decay,
            self.reserve_probability,
            self.association_threshold,
            self.initial_weight,
        ]
        .into_iter()
        .all(unit)
            || self.association_threshold == 0.0
            || self.initial_weight == 0.0
            || self.probe_window == 0
        {
            return Err(Error::InvalidValue);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Probe {
    node: usize,
    parents: Vec<usize>,
    started: u64,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ReserveEvent {
    Started { node: usize, parents: Vec<usize> },
    Consolidated { node: usize, parents: Vec<usize> },
    Expired { node: usize },
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Transition {
    pub tick: u64,
    pub preliminary: Vec<f64>,
    pub activity: Vec<f64>,
    pub group_means: [f64; GROUPS],
    #[serde(default)]
    pub group_scores: Option<[f64; GROUPS]>,
    pub local_winners: [Option<usize>; GROUPS],
    pub group_winner: Option<usize>,
    pub selected: Option<usize>,
    pub action: Option<Action>,
    pub reserve_event: Option<ReserveEvent>,
    pub new_link: Option<Edge>,
    #[serde(default)]
    pub explored: Option<usize>,
    #[serde(default)]
    pub pruned: usize,
}
const CREDIT_WINDOW: u64 = 32;
const MAX_CREDIT_MOVES: usize = 8;
const MAX_CREDIT_INPUTS: usize = 64;
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct MoveCredit {
    tick: u64,
    to: usize,
    inputs: Vec<(usize, f64)>,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "NetworkState")]
pub struct Network {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    config: Config,
    tick: u64,
    rng: u64,
    probe: Option<Probe>,
    patterns: BTreeSet<Vec<usize>>,
    #[serde(default)]
    group_fatigue: [f64; GROUPS],
    #[serde(default)]
    move_credit: VecDeque<MoveCredit>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct NetworkState {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    config: Config,
    tick: u64,
    rng: u64,
    probe: Option<Probe>,
    patterns: BTreeSet<Vec<usize>>,
    #[serde(default)]
    group_fatigue: [f64; GROUPS],
    #[serde(default)]
    move_credit: VecDeque<MoveCredit>,
}
impl TryFrom<NetworkState> for Network {
    type Error = &'static str;
    fn try_from(s: NetworkState) -> Result<Self, Self::Error> {
        let n = Self {
            nodes: s.nodes,
            edges: s.edges,
            config: s.config,
            tick: s.tick,
            rng: s.rng,
            probe: s.probe,
            patterns: s.patterns,
            group_fatigue: s.group_fatigue,
            move_credit: s.move_credit,
        };
        n.validate_state().map_err(|_| "invalid C0 network")?;
        Ok(n)
    }
}

fn draw(rng: &mut u64) -> f64 {
    *rng = rng.wrapping_add(0x9e3779b97f4a7c15);
    let mut z = *rng;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^= z >> 31;
    (z >> 11) as f64 / (1_u64 << 53) as f64
}
impl Network {
    pub(crate) fn validate_state(&self) -> Result<(), Error> {
        self.config.validate()?;
        let n = self.nodes.len();
        if !self.group_fatigue.iter().copied().all(unit)
            || n == 0
            || self.edges.len() > self.config.max_edges
            || self.nodes.iter().any(|v| {
                !unit(v.activity)
                    || !unit(v.fatigue)
                    || matches!(v.role,Role::Receptor(i) if i>=30 || (25..29).contains(&i))
            })
            || self
                .edges
                .windows(2)
                .any(|w| (w[0].from, w[0].to) >= (w[1].from, w[1].to))
        {
            return Err(Error::InvalidValue);
        }
        if self.move_credit.len() > MAX_CREDIT_MOVES
            || self.move_credit.iter().any(|m| {
                m.tick == 0
                    || m.tick > self.tick
                    || m.to >= n
                    || m.inputs.len() > MAX_CREDIT_INPUTS
                    || !matches!(
                        self.nodes[m.to].role,
                        Role::Effector(Action::North | Action::East | Action::South | Action::West)
                    )
                    || m.inputs.iter().any(|&(from, a)| from >= n || !unit(a))
            })
        {
            return Err(Error::InvalidValue);
        }
        let valid_parents = |p: &[usize]| {
            (2..=8).contains(&p.len())
                && p.windows(2).all(|w| w[0] < w[1])
                && p.iter()
                    .all(|&i| i < n && self.nodes[i].role != Role::Reserve)
        };
        if self.patterns.iter().any(|p| !valid_parents(p)) {
            return Err(Error::InvalidValue);
        }
        if let Some(p) = &self.probe
            && (p.node >= n
                || self.nodes[p.node].role != Role::Reserve
                || p.started == 0
                || p.started > self.tick
                || !valid_parents(&p.parents)
                || self.patterns.contains(&p.parents)
                || p.parents.iter().any(|&i| {
                    self.edges
                        .binary_search_by_key(&(i, p.node), |e| (e.from, e.to))
                        .is_err()
                }))
        {
            return Err(Error::InvalidValue);
        }
        for e in &self.edges {
            if e.from >= n
                || e.to >= n
                || !e.weight.is_finite()
                || e.weight.abs() > 1.0
                || self.nodes[e.from].role == Role::Reserve
                || (self.nodes[e.to].role == Role::Reserve
                    && !self
                        .probe
                        .as_ref()
                        .is_some_and(|p| p.node == e.to && p.parents.contains(&e.from)))
            {
                return Err(Error::InvalidEdge);
            }
        }
        for (i, node) in self.nodes.iter().enumerate() {
            if node.role == Role::Reserve
                && (node.fatigue != 0.0
                    || (node.activity != 0.0 && self.probe.as_ref().is_none_or(|p| p.node != i)))
            {
                return Err(Error::InvalidValue);
            }
        }
        Ok(())
    }

    pub fn new(
        nodes: Vec<Node>,
        mut edges: Vec<Edge>,
        config: Config,
        seed: u64,
    ) -> Result<Self, Error> {
        config.validate()?;
        if nodes.is_empty()
            || edges.len() > config.max_edges
            || nodes.iter().any(|n| {
                !unit(n.activity)
                    || !unit(n.fatigue)
                    || matches!(n.role,Role::Receptor(i) if i>=30 || (25..29).contains(&i))
                    || (n.role == Role::Reserve && (n.activity != 0.0 || n.fatigue != 0.0))
            })
        {
            return Err(Error::InvalidValue);
        }
        if edges.iter().any(|e| {
            e.from >= nodes.len()
                || e.to >= nodes.len()
                || !e.weight.is_finite()
                || e.weight.abs() > 1.0
                || nodes[e.from].role == Role::Reserve
                || nodes[e.to].role == Role::Reserve
        }) {
            return Err(Error::InvalidEdge);
        }
        edges.sort_by_key(|e| (e.from, e.to));
        if edges
            .windows(2)
            .any(|w| (w[0].from, w[0].to) == (w[1].from, w[1].to))
        {
            return Err(Error::InvalidEdge);
        }
        Ok(Self {
            nodes,
            edges,
            config,
            tick: 0,
            rng: seed,
            probe: None,
            patterns: BTreeSet::new(),
            group_fatigue: [0.0; GROUPS],
            move_credit: VecDeque::new(),
        })
    }
    /// Experimental intergenerational inheritance; not an original MOD-2 rule.
    pub(crate) fn offspring(&self, seed: u64) -> Self {
        let mut child = self.clone();
        if let Some(p) = child.probe.take() {
            child.edges.retain(|e| e.to != p.node);
        }
        for n in &mut child.nodes {
            n.activity = 0.0;
            n.fatigue = 0.0;
        }
        child.group_fatigue = [0.0; GROUPS];
        child.move_credit.clear();
        child.tick = 0;
        child.rng = seed;
        child
    }
    /// Contextual negative adjustment, never changes the parent.
    pub(crate) fn death_penalty(&mut self, from: usize, to: usize) -> Option<(f64, f64)> {
        if from == to
            || from >= self.nodes.len()
            || to >= self.nodes.len()
            || self.nodes[from].role == Role::Reserve
            || self.nodes[to].role == Role::Reserve
        {
            return None;
        }
        match self
            .edges
            .binary_search_by_key(&(from, to), |e| (e.from, e.to))
        {
            Ok(i) => {
                let old = self.edges[i].weight;
                let new = (old - 0.5).max(-1.0);
                self.edges[i].weight = new;
                Some((old, new))
            }
            Err(i) if self.edges.len() < self.config.max_edges => {
                self.edges.insert(
                    i,
                    Edge {
                        from,
                        to,
                        weight: -0.5,
                    },
                );
                Some((0.0, -0.5))
            }
            _ => None,
        }
    }
    fn feedback(&mut self, to: usize, activity: &[f64], signal: f64) -> usize {
        if signal == 0.0 {
            return 0;
        }
        let mut changed = 0;
        for e in &mut self.edges {
            if e.to == to
                && let Some(&a) = activity.get(e.from)
            {
                let old = e.weight;
                e.weight = (old + 0.12 * signal * a).clamp(-1.0, 1.0);
                changed += usize::from(e.weight != old);
            }
        }
        changed
    }
    fn remember_move(&mut self, to: usize, activity: &[f64]) {
        let mut inputs: Vec<_> = self
            .edges
            .iter()
            .filter(|e| e.to == to)
            .filter_map(|e| {
                activity
                    .get(e.from)
                    .copied()
                    .filter(|a| *a > 0.01)
                    .map(|a| (e.from, a))
            })
            .collect();
        inputs.sort_by(|(ai, a), (bi, b)| b.total_cmp(a).then_with(|| ai.cmp(bi)));
        inputs.truncate(MAX_CREDIT_INPUTS);
        if self.move_credit.len() >= MAX_CREDIT_MOVES {
            self.move_credit.pop_front();
        }
        self.move_credit.push_back(MoveCredit {
            tick: self.tick,
            to,
            inputs,
        });
    }
    fn expire_credit(&mut self) {
        self.move_credit
            .retain(|m| self.tick.saturating_sub(m.tick) <= CREDIT_WINDOW);
    }
    fn reward_recent_moves(&mut self, signal: f64) -> usize {
        self.expire_credit();
        let mut changed = 0;
        for m in self.move_credit.drain(..) {
            let gain =
                0.08 * signal * (1.0 - (self.tick - m.tick) as f64 / (CREDIT_WINDOW + 1) as f64);
            for (from, a) in m.inputs {
                if let Ok(i) = self
                    .edges
                    .binary_search_by_key(&(from, m.to), |e| (e.from, e.to))
                {
                    let old = self.edges[i].weight;
                    self.edges[i].weight = (old + gain * a).clamp(-1.0, 1.0);
                    changed += usize::from(old != self.edges[i].weight);
                }
            }
        }
        changed
    }
    /// Weaken actual excitatory inputs to an unproductive winner, independent of edge budget.
    pub(crate) fn attenuate_winner(&mut self, to: usize) -> usize {
        let mut changed = 0;
        for e in &mut self.edges {
            if e.to == to && e.weight > 0.0 {
                e.weight *= 0.85;
                changed += 1;
            }
        }
        changed
    }
    /// Append unused elements without changing existing IDs, topology or activity.
    pub(crate) fn expand(&mut self, total: usize, max_edges: usize) -> Result<(), Error> {
        if total < self.nodes.len() || max_edges < self.edges.len() {
            return Err(Error::InvalidValue);
        }
        let mut c = self.config;
        c.max_edges = max_edges;
        self.set_config(c)?;
        self.nodes.resize(total, Node::new(Role::Reserve));
        Ok(())
    }
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }
    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn config(&self) -> Config {
        self.config
    }
    /// Changing learning settings never changes the graph implicitly.
    pub fn set_config(&mut self, c: Config) -> Result<(), Error> {
        c.validate()?;
        if c.max_edges < self.edges.len() {
            return Err(Error::InvalidValue);
        }
        if self.config.balanced_attention != c.balanced_attention {
            self.group_fatigue = [0.0; GROUPS];
        }
        if self.config.outcome_learning != c.outcome_learning
            || self.config.plasticity != c.plasticity
        {
            self.move_credit.clear();
        }
        self.config = c;
        Ok(())
    }
    pub fn advance(&mut self, obs: Observation) -> Result<Transition, Error> {
        self.advance_intended(obs, None)
    }
    fn advance_intended(
        &mut self,
        obs: Observation,
        intention: Option<Action>,
    ) -> Result<Transition, Error> {
        let tick = self.tick.checked_add(1).ok_or(Error::NumericOverflow)?;
        let c = self.config;
        let inputs = encode(obs);
        if !inputs.iter().copied().all(unit) {
            return Err(Error::InvalidValue);
        }
        let mut preliminary: Vec<_> = self
            .nodes
            .iter()
            .map(|n| c.retention * n.activity + n.role.input(&inputs))
            .collect();
        if c.balanced_attention {
            let mut synaptic = vec![0.0; self.nodes.len()];
            let mut budget = vec![0.0_f64; self.nodes.len()];
            for e in &self.edges {
                synaptic[e.to] += self.nodes[e.from].activity * e.weight;
                budget[e.to] += e.weight.abs();
            }
            for i in 0..preliminary.len() {
                preliminary[i] += synaptic[i] / budget[i].max(1.0);
            }
        } else {
            for e in &self.edges {
                preliminary[e.to] += self.nodes[e.from].activity * e.weight;
            }
        }
        let mut explored = None;
        if c.outcome_learning {
            for (i, n) in self.nodes.iter().enumerate() {
                if matches!(n.role, Role::Receptor(_) | Role::Motivation(_)) {
                    preliminary[i] = n.role.input(&inputs);
                }
            }
            // Spontaneous excitation competes through SUT, not an external action override.
            if c.plasticity && draw(&mut self.rng) < 0.15 {
                let effectors: Vec<_> = self
                    .nodes
                    .iter()
                    .enumerate()
                    .filter_map(|(i, n)| matches!(n.role, Role::Effector(_)).then_some(i))
                    .collect();
                if !effectors.is_empty() {
                    let id = effectors[(draw(&mut self.rng) * effectors.len() as f64) as usize];
                    preliminary[id] += 0.9;
                    explored = Some(id);
                }
            }
        }
        if preliminary.iter().any(|a| !a.is_finite()) {
            return Err(Error::NumericOverflow);
        }
        for (i, a) in preliminary.iter_mut().enumerate() {
            *a = if c.balanced_attention {
                (a.clamp(0.0, 1.0) - self.nodes[i].fatigue).max(0.0)
            } else {
                (*a - self.nodes[i].fatigue).clamp(0.0, 1.0)
            };
        }
        if c.planning_assistance > 0.0
            && let Some(action) = intention
        {
            for (i, n) in self.nodes.iter().enumerate() {
                if n.role == Role::Effector(action) {
                    let boost = 0.75 * c.planning_assistance;
                    preliminary[i] = (boost + (1.0 - boost) * preliminary[i]).min(1.0);
                }
            }
        }
        let mut means = [0.0; GROUPS];
        let mut counts = [0usize; GROUPS];
        let mut local: [Option<usize>; GROUPS] = [None; GROUPS];
        for (i, n) in self.nodes.iter().enumerate() {
            if let Some(g) = n.role.group() {
                means[g] += preliminary[i];
                counts[g] += 1;
                if preliminary[i] > local[g].map_or(0.0, |j| preliminary[j]) {
                    local[g] = Some(i);
                }
            }
        }
        for g in 0..GROUPS {
            if counts[g] > 0 {
                means[g] /= counts[g] as f64;
            }
        }
        let mut group_scores = means;
        if c.balanced_attention {
            for (g, score) in group_scores.iter_mut().enumerate() {
                *score = (*score - self.group_fatigue[g]).max(0.0);
            }
        }
        if intention.is_some() && c.planning_assistance > 0.0 {
            group_scores[3] = (group_scores[3] + 0.65 * c.planning_assistance).min(1.0);
        }
        let mut group_winner = None;
        for g in 0..GROUPS {
            if group_scores[g] > group_winner.map_or(0.0, |j| group_scores[j]) {
                group_winner = Some(g);
            }
        }
        let selected = group_winner.and_then(|g| local[g]);
        let action = selected.and_then(|i| match self.nodes[i].role {
            Role::Effector(a) => Some(a),
            _ => None,
        });
        let mut activity = preliminary.clone();
        for (i, n) in self.nodes.iter().enumerate() {
            if let Some(g) = n.role.group() {
                if preliminary[i] > 0.0 && local[g] == Some(i) {
                    activity[i] = (activity[i] + c.local_boost).min(1.0);
                } else {
                    activity[i] *= 1.0 - c.local_inhibition;
                }
                if group_winner == Some(g) {
                    activity[i] = (activity[i] + c.group_boost * preliminary[i]).min(1.0);
                } else {
                    activity[i] *= 1.0 - c.group_inhibition;
                }
            }
        }

        let mut event = None;
        let mut new_link = None;
        if c.plasticity {
            // Fixed sign, local transmission training; provisional reserve edges
            // are governed by the probe rather than this generic update.
            for e in &mut self.edges {
                if self.nodes[e.to].role == Role::Reserve
                    || (c.outcome_learning && !matches!(self.nodes[e.to].role, Role::Association))
                {
                    continue;
                }
                let co = self.nodes[e.from].activity * preliminary[e.to];
                let mag = e.weight.abs();
                e.weight = (mag
                    * (1.0
                        - if c.outcome_learning {
                            c.decay.max(0.01)
                        } else {
                            c.decay
                        } * (1.0 - co))
                    + c.rate * co * (1.0 - mag))
                    .clamp(0.0, 1.0)
                    .copysign(e.weight);
            }
            if let Some(p) = self.probe.take() {
                if tick - p.started <= c.probe_window
                    && p.parents
                        .iter()
                        .all(|&i| preliminary[i] >= c.association_threshold)
                {
                    self.nodes[p.node].role = Role::Association;
                    self.patterns.insert(p.parents.clone());
                    event = Some(ReserveEvent::Consolidated {
                        node: p.node,
                        parents: p.parents,
                    });
                } else if tick - p.started >= c.probe_window {
                    self.edges.retain(|e| e.to != p.node);
                    activity[p.node] = 0.0;
                    event = Some(ReserveEvent::Expired { node: p.node });
                } else {
                    // Keep the candidate private to the reserve, outside SUT.
                    self.probe = Some(p);
                }
            } else if c.reserve_probability > 0.0
                && draw(&mut self.rng) < c.reserve_probability
                && let Some(id) = self.nodes.iter().position(|n| n.role == Role::Reserve)
            {
                let mut parents: Vec<_> = self
                    .nodes
                    .iter()
                    .enumerate()
                    .filter_map(|(i, n)| {
                        (n.role != Role::Reserve && preliminary[i] >= c.association_threshold)
                            .then_some(i)
                    })
                    .collect();
                parents.sort_by(|&a, &b| {
                    preliminary[b]
                        .total_cmp(&preliminary[a])
                        .then_with(|| a.cmp(&b))
                });
                parents.truncate(8);
                parents.sort_unstable();
                if parents.len() >= 2
                    && !self.patterns.contains(&parents)
                    && parents.len() <= c.max_edges - self.edges.len()
                {
                    for &from in &parents {
                        self.edges.push(Edge {
                            from,
                            to: id,
                            weight: c.initial_weight,
                        });
                    }
                    self.edges.sort_by_key(|e| (e.from, e.to));
                    activity[id] = 1.0;
                    self.probe = Some(Probe {
                        node: id,
                        parents: parents.clone(),
                        started: tick,
                    });
                    event = Some(ReserveEvent::Started { node: id, parents });
                }
            }
        }
        // A bounded temporal association rule between existing models.
        // Newly established links influence the following tick only.
        if c.plasticity
            && c.form_links
            && self.edges.len() < c.max_edges
            && let Some(to) = selected
            && (!c.outcome_learning || (self.nodes[to].role == Role::Association && tick % 8 == 0))
        {
            let from = self
                .nodes
                .iter()
                .enumerate()
                .filter(|(i, n)| {
                    *i != to
                        && n.role != Role::Reserve
                        && n.activity >= c.association_threshold
                        && self
                            .edges
                            .binary_search_by_key(&(*i, to), |e| (e.from, e.to))
                            .is_err()
                })
                .max_by(|(a, x), (b, y)| x.activity.total_cmp(&y.activity).then_with(|| b.cmp(a)))
                .map(|(i, _)| i);
            if let Some(from) = from {
                let edge = Edge {
                    from,
                    to,
                    weight: c.initial_weight,
                };
                let idx = self.edges.partition_point(|e| (e.from, e.to) < (from, to));
                self.edges.insert(idx, edge);
                new_link = Some(edge);
            }
        }
        let mut pruned = 0;
        if c.outcome_learning && c.plasticity && tick % 16 == 0 {
            self.edges.retain(|e| {
                let role = self.nodes[e.to].role;
                let remove = pruned < 32
                    && (matches!(role, Role::Receptor(_) | Role::Motivation(_))
                        || (role == Role::Association && e.weight.abs() < 0.03));
                if remove {
                    pruned += 1;
                }
                !remove
            });
        }
        for (i, n) in self.nodes.iter_mut().enumerate() {
            n.activity = activity[i];
            n.fatigue = (n.fatigue * (1.0 - c.fatigue_decay)
                + if selected == Some(i) {
                    c.fatigue_gain
                } else {
                    0.0
                })
            .min(1.0);
        }
        if c.balanced_attention {
            for (g, f) in self.group_fatigue.iter_mut().enumerate() {
                *f = (*f * 0.85 + if group_winner == Some(g) { 0.35 } else { 0.0 }).min(1.0);
            }
        }
        self.tick = tick;
        Ok(Transition {
            tick,
            preliminary,
            activity,
            group_means: means,
            group_scores: c.balanced_attention.then_some(group_scores),
            local_winners: local,
            group_winner,
            selected,
            action,
            reserve_event: event,
            new_link,
            explored,
            pruned,
        })
    }
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Agent {
    network: Network,
    world: World,
    #[serde(default)]
    planner: Option<crate::planner::Planner>,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Tick {
    pub observation: Observation,
    pub transition: Transition,
    pub outcome: Outcome,
    #[serde(default)]
    pub feedback: Option<(f64, usize)>,
    #[serde(default)]
    pub delayed_feedback: usize,
}
impl Agent {
    pub fn new(network: Network, world: World) -> Self {
        let planner = network.config.planning.then(|| {
            let (w, h) = world.dimensions();
            crate::planner::Planner::new(w, h)
        });
        Self {
            network,
            world,
            planner,
        }
    }
    pub fn network(&self) -> &Network {
        &self.network
    }
    pub fn world(&self) -> &World {
        &self.world
    }
    pub fn planner(&self) -> Option<&crate::planner::Planner> {
        self.planner.as_ref()
    }
    pub fn set_config(&mut self, c: Config) -> Result<(), Error> {
        self.network.set_config(c)?;
        if c.planning && self.planner.is_none() {
            let (w, h) = self.world.dimensions();
            self.planner = Some(crate::planner::Planner::new(w, h));
        }
        Ok(())
    }
    pub(crate) fn expand(&mut self, total: usize, max_edges: usize) -> Result<(), Error> {
        self.network.expand(total, max_edges)
    }

    pub fn set_tile(
        &mut self,
        p: crate::world::Position,
        t: crate::world::Tile,
    ) -> Result<(), Error> {
        self.world.set_tile(p, t)
    }
    pub(crate) fn validate_state(&self) -> Result<(), Error> {
        self.network.validate_state()?;
        self.world.validate_state()?;
        if self.network.config.planning && self.planner.is_none()
            || self
                .planner
                .as_ref()
                .is_some_and(|p| !p.valid(self.world.dimensions()))
        {
            return Err(Error::InvalidValue);
        }
        Ok(())
    }
    pub fn advance(&mut self) -> Result<Tick, Error> {
        self.advance_with_recovery(false)
    }
    pub(crate) fn advance_with_recovery(&mut self, recover: bool) -> Result<Tick, Error> {
        if !self.world.vitals().alive() {
            return Err(Error::InvalidValue);
        }
        let observation = self.world.observe();
        let learn = self.network.config.outcome_learning && self.network.config.plasticity;
        let previous = if learn {
            self.network
                .nodes
                .iter()
                .map(|n| n.activity)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let intention = if self.network.config.planning {
            self.planner
                .as_mut()
                .and_then(|p| p.update(self.world.position(), observation))
        } else {
            None
        };
        let transition = self.network.advance_intended(observation, intention)?;
        // No effector selected means a metabolic tick without motor action.
        let outcome = self
            .world
            .apply_with_recovery(transition.action.unwrap_or(Action::Wait), recover)?;
        if self.network.config.planning
            && let Some(p) = &mut self.planner
        {
            p.feedback(intention, outcome);
        }
        let mut delayed_feedback = 0;
        if learn {
            self.network.expire_credit();
        }
        let feedback = if learn
            && transition.action.is_some()
            && let Some(to) = transition.selected
        {
            use crate::world::Effect;
            let signal = match outcome.effect {
                Effect::Blocked | Effect::Unavailable | Effect::Ate(0) | Effect::Drank(0) => -1.0,
                Effect::Ate(n) => f64::from(n) / 120.0,
                Effect::Drank(n) => f64::from(n) / 150.0,
                Effect::Moved if outcome.after.health < outcome.before.health => -1.0,
                // No reward for motion itself: do not reinforce endless pacing.
                _ => 0.0,
            };
            let changed = self.network.feedback(to, &previous, signal);
            if outcome.effect == Effect::Moved && signal >= 0.0 {
                self.network.remember_move(to, &previous);
            }
            if matches!(outcome.effect,Effect::Ate(n)|Effect::Drank(n) if n>0) {
                delayed_feedback = self.network.reward_recent_moves(signal);
            }
            Some((signal, changed))
        } else {
            None
        };
        Ok(Tick {
            observation,
            transition,
            outcome,
            feedback,
            delayed_feedback,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{Effect, Position, Tile, Vitals};
    fn quiet() -> Config {
        Config {
            retention: 0.0,
            local_boost: 0.2,
            local_inhibition: 0.5,
            group_boost: 0.2,
            group_inhibition: 0.5,
            fatigue_gain: 0.0,
            plasticity: false,
            form_links: false,
            ..Config::default()
        }
    }
    fn world() -> World {
        World::new(
            1,
            1,
            vec![Tile::Food(500)],
            Position { x: 0, y: 0 },
            Vitals {
                energy: 200,
                ..Vitals::FULL
            },
        )
        .unwrap()
    }
    #[test]
    fn upper_sut_compares_means_not_maxima() {
        let nodes = vec![
            Node::new(Role::Receptor(2)),
            Node::new(Role::Receptor(0)),
            Node::new(Role::Motivation(Need::Energy)),
        ];
        let mut n = Network::new(nodes, vec![], quiet(), 0).unwrap();
        let t = n.advance(world().observe()).unwrap();
        assert_eq!(t.group_means, [0.5, 0.8, 0.0, 0.0]);
        assert_eq!(t.local_winners, [Some(0), Some(2), None, None]);
        assert_eq!(t.selected, Some(2));
        assert!(t.action.is_none());
        assert_eq!(t.activity[0], 0.5);
    }
    #[test]
    fn effector_selected_inside_network_executes_action() {
        let nodes = vec![
            Node {
                role: Role::Effector(Action::Eat),
                activity: 0.9,
                fatigue: 0.0,
            },
            Node::new(Role::Motivation(Need::Energy)),
        ];
        let edges = vec![Edge {
            from: 0,
            to: 0,
            weight: 1.0,
        }];
        let mut a = Agent::new(Network::new(nodes, edges, quiet(), 0).unwrap(), world());
        let t = a.advance().unwrap();
        assert_eq!(t.transition.action, Some(Action::Eat));
        assert_eq!(t.outcome.effect, Effect::Ate(120));
    }
    #[test]
    fn outcome_learning_changes_existing_weights_at_full_capacity() {
        let c = Config {
            outcome_learning: true,
            plasticity: true,
            form_links: false,
            reserve_probability: 0.0,
            max_edges: 1,
            ..quiet()
        };
        let nodes = vec![Node {
            role: Role::Effector(Action::Drink),
            activity: 0.9,
            fatigue: 0.0,
        }];
        let edges = vec![Edge {
            from: 0,
            to: 0,
            weight: 0.8,
        }];
        for (tile, positive) in [(Tile::Water, true), (Tile::Empty, false)] {
            let w = World::new(
                1,
                1,
                vec![tile],
                Position { x: 0, y: 0 },
                Vitals {
                    hydration: 300,
                    ..Vitals::FULL
                },
            )
            .unwrap();
            let mut a = Agent::new(Network::new(nodes.clone(), edges.clone(), c, 0).unwrap(), w);
            let t = a.advance().unwrap();
            assert_eq!(t.feedback, Some((if positive { 1.0 } else { -1.0 }, 1)));
            let weight = a.network().edges()[0].weight;
            assert_eq!(a.network().edges().len(), 1);
            if positive {
                assert!(weight > 0.8);
            } else {
                assert!(weight < 0.8);
            }
        }
    }
    #[test]
    fn delayed_move_credit_is_bounded_and_survives_serialization() {
        let c = Config {
            outcome_learning: true,
            max_edges: 1,
            ..quiet()
        };
        let nodes = vec![
            Node::new(Role::Receptor(0)),
            Node::new(Role::Effector(Action::East)),
        ];
        let mut n = Network::new(
            nodes,
            vec![Edge {
                from: 0,
                to: 1,
                weight: 0.2,
            }],
            c,
            42,
        )
        .unwrap();
        n.advance(world().observe()).unwrap();
        n.remember_move(1, &[1.0, 0.0]);
        let mut b: Network = serde_json::from_slice(&serde_json::to_vec(&n).unwrap()).unwrap();
        assert_eq!(n, b);
        assert_eq!(n.reward_recent_moves(1.0), 1);
        assert_eq!(b.reward_recent_moves(1.0), 1);
        assert_eq!(n, b);
        assert!(n.edges()[0].weight > 0.2);
        assert_eq!(n.reward_recent_moves(1.0), 0);
        for _ in 0..12 {
            n.remember_move(1, &[1.0, 0.0]);
        }
        assert_eq!(n.move_credit.len(), MAX_CREDIT_MOVES);
        let mut child = n.offspring(43);
        assert!(child.move_credit.is_empty());
        for _ in 0..33 {
            n.advance(world().observe()).unwrap();
        }
        assert_eq!(n.reward_recent_moves(1.0), 0);
        child
            .set_config(Config {
                outcome_learning: false,
                ..c
            })
            .unwrap();
        assert!(child.move_credit.is_empty());
    }
    #[test]
    fn outcome_learning_reclaims_useless_inputs_without_new_edges() {
        let c = Config {
            outcome_learning: true,
            plasticity: true,
            form_links: false,
            reserve_probability: 0.0,
            max_edges: 1,
            ..quiet()
        };
        let nodes = vec![
            Node::new(Role::Receptor(0)),
            Node::new(Role::Motivation(Need::Water)),
        ];
        let edges = vec![Edge {
            from: 0,
            to: 1,
            weight: 1.0,
        }];
        let mut n = Network::new(nodes, edges, c, 42).unwrap();
        for _ in 0..15 {
            n.advance(world().observe()).unwrap();
        }
        assert_eq!(n.edges().len(), 1);
        assert_eq!(n.advance(world().observe()).unwrap().pruned, 1);
        assert!(n.edges().is_empty());
    }
    #[test]
    fn zero_planner_assistance_does_not_change_network_transition() {
        let c = Config {
            planning_assistance: 0.0,
            balanced_attention: true,
            ..quiet()
        };
        let nodes = vec![
            Node::new(Role::Receptor(2)),
            Node::new(Role::Effector(Action::East)),
        ];
        let mut a = Network::new(nodes, vec![], c, 42).unwrap();
        let mut b = a.clone();
        for _ in 0..20 {
            assert_eq!(
                a.advance(world().observe()).unwrap(),
                b.advance_intended(world().observe(), Some(Action::East))
                    .unwrap()
            );
        }
        assert_eq!(a, b);
    }
    #[test]
    fn all_motor_effectors_move_and_drink_when_selected() {
        for (action, expected) in [
            (Action::North, Position { x: 1, y: 0 }),
            (Action::East, Position { x: 2, y: 1 }),
            (Action::South, Position { x: 1, y: 2 }),
            (Action::West, Position { x: 0, y: 1 }),
            (Action::Drink, Position { x: 1, y: 1 }),
        ] {
            let mut tiles = vec![Tile::Empty; 9];
            tiles[4] = Tile::Water;
            let w = World::new(
                3,
                3,
                tiles,
                Position { x: 1, y: 1 },
                Vitals {
                    hydration: 300,
                    ..Vitals::FULL
                },
            )
            .unwrap();
            let nodes = vec![Node {
                role: Role::Effector(action),
                activity: 0.9,
                fatigue: 0.0,
            }];
            let n = Network::new(
                nodes,
                vec![Edge {
                    from: 0,
                    to: 0,
                    weight: 1.0,
                }],
                quiet(),
                0,
            )
            .unwrap();
            let mut a = Agent::new(n, w);
            let t = a.advance().unwrap();
            assert_eq!(t.transition.action, Some(action));
            assert_eq!(a.world().position(), expected);
            if action == Action::Drink {
                assert_eq!(t.outcome.effect, Effect::Drank(150));
            } else {
                assert_eq!(t.outcome.effect, Effect::Moved);
            }
        }
    }

    #[test]
    fn motivated_effector_receives_signal_on_following_tick() {
        let nodes = vec![
            Node::new(Role::Motivation(Need::Energy)),
            Node::new(Role::Effector(Action::Eat)),
        ];
        let mut c = quiet();
        c.fatigue_gain = 1.0;
        let mut a = Agent::new(
            Network::new(
                nodes,
                vec![Edge {
                    from: 0,
                    to: 1,
                    weight: 1.0,
                }],
                c,
                0,
            )
            .unwrap(),
            world(),
        );
        assert!(a.advance().unwrap().transition.action.is_none());
        assert_eq!(a.advance().unwrap().transition.action, Some(Action::Eat));
    }
    #[test]
    fn reserve_is_excited_then_consolidated_without_sarsa() {
        let nodes = vec![
            Node::new(Role::Receptor(2)),
            Node::new(Role::Motivation(Need::Energy)),
            Node::new(Role::Reserve),
        ];
        let c = Config {
            plasticity: true,
            reserve_probability: 1.0,
            ..quiet()
        };
        let mut n = Network::new(nodes, vec![], c, 0).unwrap();
        let t = n.advance(world().observe()).unwrap();
        assert_eq!(
            t.reserve_event,
            Some(ReserveEvent::Started {
                node: 2,
                parents: vec![0, 1]
            })
        );
        assert_eq!(n.nodes()[2].role, Role::Reserve);
        assert_eq!(n.edges().len(), 2);
        let t = n.advance(world().observe()).unwrap();
        assert_eq!(
            t.reserve_event,
            Some(ReserveEvent::Consolidated {
                node: 2,
                parents: vec![0, 1]
            })
        );
        assert_eq!(n.nodes()[2].role, Role::Association);
    }
    #[test]
    fn unreinforced_probe_expires_and_releases_edges() {
        let nodes = vec![
            Node::new(Role::Receptor(2)),
            Node::new(Role::Motivation(Need::Energy)),
            Node::new(Role::Reserve),
        ];
        let c = Config {
            plasticity: true,
            reserve_probability: 1.0,
            probe_window: 1,
            ..quiet()
        };
        let mut n = Network::new(nodes, vec![], c, 0).unwrap();
        n.advance(world().observe()).unwrap();
        let other = World::new(
            1,
            1,
            vec![Tile::Empty],
            Position { x: 0, y: 0 },
            Vitals::FULL,
        )
        .unwrap();
        assert_eq!(
            n.advance(other.observe()).unwrap().reserve_event,
            Some(ReserveEvent::Expired { node: 2 })
        );
        assert!(n.edges().is_empty());
        assert_eq!(n.nodes()[2].activity, 0.0);
    }
    #[test]
    fn temporal_link_forms_inside_network_and_is_bounded() {
        let nodes = vec![
            Node {
                role: Role::Association,
                activity: 0.9,
                fatigue: 0.0,
            },
            Node::new(Role::Motivation(Need::Energy)),
        ];
        let c = Config {
            plasticity: true,
            form_links: true,
            reserve_probability: 0.0,
            max_edges: 1,
            ..quiet()
        };
        let mut n = Network::new(nodes, vec![], c, 0).unwrap();
        let r = n.advance(world().observe()).unwrap();
        assert_eq!(
            r.new_link,
            Some(Edge {
                from: 0,
                to: 1,
                weight: c.initial_weight
            })
        );
        assert!(n.advance(world().observe()).unwrap().new_link.is_none());
        assert_eq!(n.edges().len(), 1);
    }
    #[test]
    fn same_seed_and_inputs_replay() {
        let nodes = vec![
            Node::new(Role::Receptor(2)),
            Node::new(Role::Motivation(Need::Energy)),
            Node::new(Role::Reserve),
            Node::new(Role::Reserve),
        ];
        let mut a = Network::new(nodes, vec![], Config::default(), 42).unwrap();
        let mut b = a.clone();
        for _ in 0..50 {
            assert_eq!(a.advance(world().observe()), b.advance(world().observe()));
        }
        assert_eq!(a, b);
    }
    #[test]
    fn no_reserve_growth_when_disabled_or_over_budget() {
        let nodes = vec![
            Node::new(Role::Receptor(2)),
            Node::new(Role::Motivation(Need::Energy)),
            Node::new(Role::Reserve),
        ];
        for c in [
            Config {
                reserve_probability: 1.0,
                ..quiet()
            },
            Config {
                plasticity: true,
                reserve_probability: 1.0,
                max_edges: 1,
                ..quiet()
            },
        ] {
            let mut n = Network::new(nodes.clone(), vec![], c, 0).unwrap();
            assert!(
                n.advance(world().observe())
                    .unwrap()
                    .reserve_event
                    .is_none()
            );
            assert!(n.edges().is_empty());
        }
    }
}
