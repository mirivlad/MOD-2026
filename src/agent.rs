//! H2: experimental local perception, M-network and an online SARSA readout.
//! No historical claims; no hand-coded action policy or external capabilities.
use crate::learning::{Learning, Network, Report};
use crate::world::{Action, Observation, Outcome, Tile, Vitals, World};
use crate::{Error, Params, step, unit};

pub const SENSORS: usize = 30;
const ACTIONS: usize = Action::ALL.len();
const WEIGHT_LIMIT: f64 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Config {
    pub network: Params,
    pub structural: Learning,
    pub learn_actions: bool,
    pub action_rate: f64,
    pub discount: f64,
    pub exploration: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            network: Params {
                retention: 0.2,
                boost: 0.1,
                inhibition: 0.3,
            },
            structural: Learning {
                weights: true,
                links: true,
                nodes: true,
                rate: 0.02,
                decay: 0.001,
                threshold: 0.6,
                initial_weight: 0.15,
                max_nodes: 400,
                max_edges: 2000,
                max_active: 8,
                repetitions: 3,
            },
            learn_actions: true,
            action_rate: 0.1,
            discount: 0.9,
            exploration: 0.15,
        }
    }
}

impl Config {
    fn validate(self, net: &Network) -> Result<(), Error> {
        self.structural.validate()?;
        if ![self.action_rate, self.discount, self.exploration]
            .into_iter()
            .all(unit)
            || self.discount >= 1.0
            || net.activity().len() > self.structural.max_nodes
            || net.edges().len() > self.structural.max_edges
        {
            return Err(Error::InvalidValue);
        }
        // Validate transition parameters before committing the new configuration.
        step(&[0.0], &[0.0], &[], self.network)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Pending {
    features: Vec<f64>,
    action: Action,
    reward: f64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "AgentState")]
pub struct Agent {
    network: Network,
    world: World,
    config: Config,
    rng: u64,
    readout: Vec<[f64; ACTIONS]>,
    pending: Option<Pending>,
    total_reward: f64,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentState {
    network: Network,
    world: World,
    config: Config,
    rng: u64,
    readout: Vec<[f64; ACTIONS]>,
    pending: Option<Pending>,
    total_reward: f64,
}

impl TryFrom<AgentState> for Agent {
    type Error = &'static str;
    fn try_from(s: AgentState) -> Result<Self, Self::Error> {
        let value = Self {
            network: s.network,
            world: s.world,
            config: s.config,
            rng: s.rng,
            readout: s.readout,
            pending: s.pending,
            total_reward: s.total_reward,
        };
        value.validate_state().map_err(|_| "invalid agent state")?;
        Ok(value)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    pub perception: Observation,
    pub network: Report,
    pub action_scores: [f64; ACTIONS],
    pub explored: bool,
    pub outcome: Outcome,
    pub previous_td_error: Option<f64>,
    pub terminal_td_error: Option<f64>,
    pub total_reward: f64,
}

/// Fixed receptor semantics. The network never receives position, global map,
/// or a precomputed path. Each cell has five categorical inputs.
pub fn encode(obs: Observation) -> [f64; SENSORS] {
    let mut result = [0.0; SENSORS];
    for (i, tile) in obs.local.into_iter().enumerate() {
        let kind = match tile {
            Tile::Empty => 0,
            Tile::Wall => 1,
            Tile::Food(_) => 2,
            Tile::Water => 3,
            Tile::Hazard => 4,
        };
        result[i * 5 + kind] = 1.0;
    }
    for (i, v) in [
        obs.vitals.energy,
        obs.vitals.hydration,
        obs.vitals.stamina,
        obs.vitals.health,
    ]
    .into_iter()
    .enumerate()
    {
        result[25 + i] = 1.0 - f64::from(v) / f64::from(Vitals::MAX);
    }
    result[29] = 1.0; // bias receptor
    result
}

fn features(sensors: &[f64; SENSORS], activity: &[f64]) -> Vec<f64> {
    let mut x = sensors.to_vec();
    x.extend_from_slice(&activity[SENSORS..]);
    let sum: f64 = x.iter().sum(); // positive due to bias
    for v in &mut x {
        *v /= sum;
    }
    x
}

fn scores(weights: &[[f64; ACTIONS]], x: &[f64]) -> [f64; ACTIONS] {
    let mut q = [0.0; ACTIONS];
    for (w, f) in weights.iter().zip(x) {
        for a in 0..ACTIONS {
            q[a] += w[a] * f;
        }
    }
    q
}

fn update(weights: &mut [[f64; ACTIONS]], p: &Pending, bootstrap: f64, c: Config) -> f64 {
    let a = p.action.index();
    let error = p.reward + c.discount * bootstrap - scores(weights, &p.features)[a];
    let norm: f64 = p.features.iter().map(|f| f * f).sum();
    for (w, f) in weights.iter_mut().zip(&p.features) {
        w[a] = (w[a] + c.action_rate * error * f / norm).clamp(-WEIGHT_LIMIT, WEIGHT_LIMIT);
    }
    error
}

/// SplitMix64; fixed integer operations, explicit state for future snapshots.
fn random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e3779b97f4a7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

impl Agent {
    pub(crate) fn validate_state(&self) -> Result<(), Error> {
        self.world.validate_state()?;
        self.network.validate_state()?;
        self.config.validate(&self.network)?;
        let n = self.network.activity().len();
        if n < SENSORS
            || n - self.network.births().len() != SENSORS
            || self.readout.len() != n
            || self
                .readout
                .iter()
                .flatten()
                .any(|w| !w.is_finite() || w.abs() > WEIGHT_LIMIT)
            || !self.total_reward.is_finite()
            || self.total_reward.abs() > self.network.tick() as f64 + 1e-8
        {
            return Err(Error::InvalidValue);
        }
        if let Some(p) = &self.pending
            && (!self.config.learn_actions
                || !self.world.vitals().alive()
                || self.network.tick() == 0
                || p.features.len() < SENSORS
                || p.features.len() > n
                || !p.features.iter().copied().all(unit)
                || p.features[29] <= 0.0
                || (p.features.iter().sum::<f64>() - 1.0).abs() > 1e-8
                || !p.reward.is_finite()
                || p.reward.abs() > 1.0)
        {
            return Err(Error::InvalidValue);
        }
        Ok(())
    }

    pub fn new(world: World, seed: u64, config: Config) -> Result<Self, Error> {
        let network = Network::new(vec![0.0; SENSORS], vec![])?;
        config.validate(&network)?;
        Ok(Self {
            network,
            world,
            config,
            rng: seed,
            readout: vec![[0.0; ACTIONS]; SENSORS],
            pending: None,
            total_reward: 0.0,
        })
    }
    pub fn network(&self) -> &Network {
        &self.network
    }
    pub fn world(&self) -> &World {
        &self.world
    }
    pub fn config(&self) -> Config {
        self.config
    }
    pub fn readout(&self) -> &[[f64; ACTIONS]] {
        &self.readout
    }
    pub fn total_reward(&self) -> f64 {
        self.total_reward
    }
    pub fn set_config(&mut self, config: Config) -> Result<(), Error> {
        config.validate(&self.network)?;
        if !config.learn_actions || !self.config.learn_actions {
            self.pending = None;
        }
        self.config = config;
        Ok(())
    }
    pub fn advance(&mut self) -> Result<Tick, Error> {
        if !self.world.vitals().alive() {
            return Err(Error::InvalidValue);
        }
        let c = self.config;
        let perception = self.world.observe();
        let sensors = encode(perception);
        let mut stimulus = vec![0.0; self.network.activity().len()];
        stimulus[..SENSORS].copy_from_slice(&sensors);
        let network = self.network.advance(&stimulus, c.network, c.structural)?;
        // Newly born node takes effect on the next tick.
        let x = features(&sensors, &network.transition.activity);
        self.readout
            .resize(self.network.activity().len(), [0.0; ACTIONS]);
        let action_scores = scores(&self.readout, &x);
        let draw = (random(&mut self.rng) >> 11) as f64 / (1_u64 << 53) as f64;
        let explored = draw < c.exploration;
        let action = if explored {
            Action::ALL[(random(&mut self.rng) % ACTIONS as u64) as usize]
        } else {
            let mut best = 0;
            for i in 1..ACTIONS {
                if action_scores[i] > action_scores[best] {
                    best = i;
                }
            }
            Action::ALL[best]
        };
        // On-policy bootstrap from the action actually selected at this tick.
        let previous_td_error = if c.learn_actions {
            self.pending
                .take()
                .map(|p| update(&mut self.readout, &p, action_scores[action.index()], c))
        } else {
            None
        };
        let outcome = self.world.apply(action)?;
        self.total_reward += outcome.reward;
        let mut terminal_td_error = None;
        if c.learn_actions {
            let p = Pending {
                features: x,
                action,
                reward: outcome.reward,
            };
            if outcome.after.alive() {
                self.pending = Some(p);
            } else {
                terminal_td_error = Some(update(&mut self.readout, &p, 0.0, c));
            }
        }
        Ok(Tick {
            perception,
            network,
            action_scores,
            explored,
            outcome,
            previous_td_error,
            terminal_td_error,
            total_reward: self.total_reward,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{Effect, Position};
    fn world() -> World {
        World::new(
            3,
            2,
            vec![
                Tile::Food(500),
                Tile::Water,
                Tile::Empty,
                Tile::Wall,
                Tile::Empty,
                Tile::Hazard,
            ],
            Position { x: 0, y: 0 },
            Vitals {
                energy: 300,
                hydration: 300,
                ..Vitals::FULL
            },
        )
        .unwrap()
    }
    fn fixed() -> Config {
        let mut c = Config {
            exploration: 0.0,
            ..Config::default()
        };
        c.structural.weights = false;
        c.structural.links = false;
        c.structural.nodes = false;
        c
    }
    #[test]
    fn sensor_encoding_is_local_and_normalized() {
        let obs = world().observe();
        let x = encode(obs);
        assert_eq!(x[2], 1.0); // food underfoot
        assert_eq!(x[6], 1.0); // north wall
        assert_eq!(x[13], 1.0); // water to east
        assert_eq!(x[25], 0.7);
        let f = features(&x, &[0.0; SENSORS]);
        assert!((f.iter().sum::<f64>() - 1.0).abs() < 1e-12);
    }
    #[test]
    fn positive_and_negative_outcomes_change_action_values() {
        let c = fixed();
        let mut w = vec![[0.0; ACTIONS]; 2];
        let mut p = Pending {
            features: vec![0.5, 0.5],
            action: Action::Eat,
            reward: 1.0,
        };
        assert_eq!(update(&mut w, &p, 0.0, c), 1.0);
        let before = scores(&w, &p.features)[Action::Eat.index()];
        assert!((before - 0.1).abs() < 1e-12);
        p.reward = -1.0;
        update(&mut w, &p, 0.0, c);
        assert!(scores(&w, &p.features)[Action::Eat.index()] < before);
        assert_eq!(scores(&w, &p.features)[Action::Drink.index()], 0.0);
    }
    #[test]
    fn action_learning_uses_actual_outcomes() {
        let mut a = Agent::new(world(), 42, fixed()).unwrap();
        a.readout[29][Action::Eat.index()] = 0.1; // controlled initial preference, test only
        let first = a.advance().unwrap();
        assert_eq!(first.outcome.effect, Effect::Ate(120));
        assert!(first.previous_td_error.is_none());
        let next = a.advance().unwrap();
        assert!(next.previous_td_error.unwrap() > 0.0);
        assert!(a.readout[29][Action::Eat.index()] > 0.1);
    }
    #[test]
    fn zero_initialized_policy_learns_from_seeded_exploration() {
        let w = World::new(
            1,
            1,
            vec![Tile::Water],
            Position { x: 0, y: 0 },
            Vitals {
                hydration: 100,
                ..Vitals::FULL
            },
        )
        .unwrap();
        let c = Config {
            exploration: 1.0,
            ..fixed()
        };
        let mut a = Agent::new(w, 10, c).unwrap();
        let first = a.advance().unwrap();
        assert_eq!(first.action_scores, [0.0; ACTIONS]);
        assert_eq!(first.outcome.effect, Effect::Drank(150));
        let next = a.advance().unwrap();
        assert!(next.previous_td_error.unwrap() > 0.0);
        let x = features(&encode(first.perception), &[0.0; SENSORS]);
        let q = scores(a.readout(), &x);
        assert!(q[Action::Drink.index()] > 0.0);
        assert_eq!(q[Action::Eat.index()], 0.0);
    }

    #[test]
    fn cloned_agents_replay_exactly_in_same_build() {
        let mut a = Agent::new(world(), 123, Config::default()).unwrap();
        let mut b = a.clone();
        for _ in 0..80 {
            if !a.world().vitals().alive() {
                break;
            }
            assert_eq!(a.advance(), b.advance());
        }
        assert_eq!(a, b);
        assert!(a.network().tick() > 0);
        assert_eq!(a.readout().len(), a.network().activity().len());
    }
    #[test]
    fn learning_can_be_frozen_and_configuration_is_atomic() {
        let mut a = Agent::new(world(), 42, fixed()).unwrap();
        a.advance().unwrap();
        let c = Config {
            learn_actions: false,
            ..fixed()
        };
        a.set_config(c).unwrap();
        let weights = a.readout().to_vec();
        let edges = a.network().edges().to_vec();
        for _ in 0..5 {
            a.advance().unwrap();
        }
        assert_eq!(a.readout(), weights);
        assert_eq!(a.network().edges(), edges);
        assert!(a.pending.is_none());
        let before = a.clone();
        assert!(a.set_config(Config { discount: 1.0, ..c }).is_err());
        assert_eq!(a, before);
    }
    #[test]
    fn terminal_action_is_learned_and_dead_agent_cannot_advance() {
        let world = World::new(
            1,
            1,
            vec![Tile::Hazard],
            Position { x: 0, y: 0 },
            Vitals {
                health: 1,
                ..Vitals::FULL
            },
        )
        .unwrap();
        let mut a = Agent::new(world, 1, fixed()).unwrap();
        let r = a.advance().unwrap();
        assert!(!r.outcome.after.alive());
        assert_eq!(r.terminal_td_error, Some(-1.0));
        assert!(a.pending.is_none());
        let before = a.clone();
        assert!(a.advance().is_err());
        assert_eq!(a, before);
    }
}
