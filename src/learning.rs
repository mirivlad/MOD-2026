//! H1: bounded, deterministic structural plasticity. Not historical MOD-2.
use crate::{Edge, Error, Params, Step, step, unit};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Learning {
    pub weights: bool,
    pub links: bool,
    pub nodes: bool,
    pub rate: f64,
    pub decay: f64,
    pub threshold: f64,
    pub initial_weight: f64,
    pub max_nodes: usize,
    pub max_edges: usize,
    pub max_active: usize,
    pub repetitions: u32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Birth {
    pub tick: u64,
    pub parents: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub tick: u64,
    pub transition: Step,
    pub changed_weights: usize,
    pub added_edges: Vec<Edge>,
    pub born: Option<(usize, Birth)>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "NetworkState")]
pub struct Network {
    tick: u64,
    activity: Vec<f64>,
    edges: Vec<Edge>,
    births: BTreeMap<usize, Birth>,
    patterns: BTreeSet<Vec<usize>>,
    pending: Vec<usize>,
    repeats: u32,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct NetworkState {
    tick: u64,
    activity: Vec<f64>,
    edges: Vec<Edge>,
    births: BTreeMap<usize, Birth>,
    patterns: BTreeSet<Vec<usize>>,
    pending: Vec<usize>,
    repeats: u32,
}

impl TryFrom<NetworkState> for Network {
    type Error = &'static str;
    fn try_from(s: NetworkState) -> Result<Self, Self::Error> {
        let value = Self {
            tick: s.tick,
            activity: s.activity,
            edges: s.edges,
            births: s.births,
            patterns: s.patterns,
            pending: s.pending,
            repeats: s.repeats,
        };
        value
            .validate_state()
            .map_err(|_| "invalid network state")?;
        Ok(value)
    }
}

impl Learning {
    pub(crate) fn validate(self) -> Result<(), Error> {
        if ![self.rate, self.decay, self.threshold, self.initial_weight]
            .into_iter()
            .all(unit)
            || self.threshold == 0.0
            || self.initial_weight == 0.0
            || self.max_nodes == 0
            || self.max_active < 2
            || self.max_active > 64
            || self.repetitions == 0
        {
            return Err(Error::InvalidValue);
        }
        Ok(())
    }
}

impl Network {
    pub(crate) fn validate_state(&self) -> Result<(), Error> {
        let n = self.activity.len();
        if n == 0
            || !self.activity.iter().copied().all(unit)
            || self.births.len() >= n
            || self
                .edges
                .iter()
                .any(|e| e.from >= n || e.to >= n || !e.weight.is_finite() || e.weight.abs() > 1.0)
            || self
                .edges
                .windows(2)
                .any(|w| (w[0].from, w[0].to) >= (w[1].from, w[1].to))
        {
            return Err(Error::InvalidValue);
        }
        let valid_pattern = |p: &[usize], limit: usize| {
            (2..=64).contains(&p.len())
                && p.iter().all(|i| *i < limit)
                && p.windows(2).all(|w| w[0] < w[1])
        };
        let mut last_tick = 0;
        let start = n - self.births.len();
        for (offset, (&id, birth)) in self.births.iter().enumerate() {
            if id != start + offset
                || birth.tick <= last_tick
                || birth.tick > self.tick
                || !valid_pattern(&birth.parents, id)
                || !self.patterns.contains(&birth.parents)
            {
                return Err(Error::InvalidValue);
            }
            last_tick = birth.tick;
        }
        if self.patterns.len() != self.births.len()
            || self
                .births
                .values()
                .map(|b| &b.parents)
                .collect::<BTreeSet<_>>()
                .len()
                != self.patterns.len()
            || (self.pending.is_empty() != (self.repeats == 0))
            || (!self.pending.is_empty()
                && (!valid_pattern(&self.pending, n) || self.patterns.contains(&self.pending)))
            || u64::from(self.repeats) > self.tick
        {
            return Err(Error::InvalidValue);
        }
        Ok(())
    }

    pub fn new(activity: Vec<f64>, mut edges: Vec<Edge>) -> Result<Self, Error> {
        if activity.is_empty() || !activity.iter().copied().all(unit) {
            return Err(Error::InvalidValue);
        }
        if edges.iter().any(|e| {
            e.from >= activity.len()
                || e.to >= activity.len()
                || !e.weight.is_finite()
                || e.weight.abs() > 1.0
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
            tick: 0,
            activity,
            edges,
            births: BTreeMap::new(),
            patterns: BTreeSet::new(),
            pending: Vec::new(),
            repeats: 0,
        })
    }
    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn activity(&self) -> &[f64] {
        &self.activity
    }
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }
    pub fn births(&self) -> &BTreeMap<usize, Birth> {
        &self.births
    }

    /// Stimuli address every current node. Births take effect on the next tick.
    /// Invalid inputs leave state unchanged. Limits constrain logical graph size,
    /// not OS memory or CPU usage. Candidate pairs are bounded by max_active^2.
    pub fn advance(&mut self, stimulus: &[f64], p: Params, l: Learning) -> Result<Report, Error> {
        l.validate()?;
        if self.activity.len() > l.max_nodes || self.edges.len() > l.max_edges {
            return Err(Error::InvalidValue);
        }
        let tick = self.tick.checked_add(1).ok_or(Error::NumericOverflow)?;
        let transition = step(&self.activity, stimulus, &self.edges, p)?;
        let mut active: Vec<usize> = transition
            .preliminary
            .iter()
            .enumerate()
            .filter_map(|(i, a)| (*a >= l.threshold).then_some(i))
            .collect();
        active.sort_by(|&a, &b| {
            transition.preliminary[b]
                .total_cmp(&transition.preliminary[a])
                .then_with(|| a.cmp(&b))
        });
        active.truncate(l.max_active);
        active.sort_unstable();

        let mut changed_weights = 0;
        if l.weights {
            for e in &mut self.edges {
                let old = e.weight;
                let co = self.activity[e.from] * transition.preliminary[e.to];
                let mag = (old.abs() * (1.0 - l.decay * (1.0 - co))
                    + l.rate * co * (1.0 - old.abs()))
                .clamp(0.0, 1.0);
                e.weight = mag.copysign(old);
                changed_weights += usize::from(old != e.weight);
            }
        }

        let mut added_edges = Vec::new();
        if l.links && self.edges.len() < l.max_edges {
            let existing: BTreeSet<_> = self.edges.iter().map(|e| (e.from, e.to)).collect();
            'pairs: for &a in &active {
                for &b in &active {
                    if a == b || existing.contains(&(a, b)) {
                        continue;
                    }
                    if self.edges.len() + added_edges.len() >= l.max_edges {
                        break 'pairs;
                    }
                    added_edges.push(Edge {
                        from: a,
                        to: b,
                        weight: l.initial_weight,
                    });
                }
            }
        }

        let mut born = None;
        if l.nodes && active.len() >= 2 && !self.patterns.contains(&active) {
            if self.pending == active {
                self.repeats = self.repeats.saturating_add(1);
            } else {
                self.pending.clone_from(&active);
                self.repeats = 1;
            }
            // All parent links must fit; never create a disconnected node.
            let free = l.max_edges - self.edges.len() - added_edges.len();
            if self.repeats >= l.repetitions
                && self.activity.len() < l.max_nodes
                && free >= active.len()
            {
                let id = self.activity.len();
                let birth = Birth {
                    tick,
                    parents: active.clone(),
                };
                for &from in &active {
                    added_edges.push(Edge {
                        from,
                        to: id,
                        weight: l.initial_weight,
                    });
                }
                self.patterns.insert(active);
                self.births.insert(id, birth.clone());
                born = Some((id, birth));
                self.pending.clear();
                self.repeats = 0;
            }
        } else {
            self.pending.clear();
            self.repeats = 0;
        }
        if !added_edges.is_empty() {
            self.edges.extend_from_slice(&added_edges);
            self.edges.sort_by_key(|e| (e.from, e.to));
        }
        self.activity.clone_from(&transition.activity);
        if born.is_some() {
            self.activity.push(0.0);
        }
        self.tick = tick;
        Ok(Report {
            tick,
            transition,
            changed_weights,
            added_edges,
            born,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const P: Params = Params {
        retention: 0.0,
        boost: 0.0,
        inhibition: 0.0,
    };
    const L: Learning = Learning {
        weights: true,
        links: true,
        nodes: true,
        rate: 0.2,
        decay: 0.1,
        threshold: 0.5,
        initial_weight: 0.2,
        max_nodes: 8,
        max_edges: 20,
        max_active: 4,
        repetitions: 2,
    };
    #[test]
    fn growth_is_repeatable_and_has_provenance() {
        let mut n = Network::new(vec![0.0; 2], vec![]).unwrap();
        let l = Learning { links: false, ..L };
        assert!(n.advance(&[0.8, 0.8], P, l).unwrap().born.is_none());
        let r = n.advance(&[0.8, 0.8], P, l).unwrap();
        assert_eq!(
            r.born,
            Some((
                2,
                Birth {
                    tick: 2,
                    parents: vec![0, 1]
                }
            ))
        );
        assert_eq!(n.activity().len(), 3);
        assert_eq!(n.edges().len(), 2);
        // Same parent signature cannot create another copy.
        for _ in 0..4 {
            assert!(n.advance(&[0.8, 0.8, 0.0], P, l).unwrap().born.is_none());
        }
    }
    #[test]
    fn weight_learning_preserves_sign_and_bounds() {
        let mut n = Network::new(
            vec![1.0, 0.0],
            vec![Edge {
                from: 0,
                to: 1,
                weight: -0.5,
            }],
        )
        .unwrap();
        let l = Learning {
            links: false,
            nodes: false,
            ..L
        };
        n.advance(&[1.0, 1.5], P, l).unwrap();
        assert!((n.edges()[0].weight + 0.6).abs() < 1e-12);
        n.advance(&[0.0, 0.0], P, l).unwrap();
        assert!((n.edges()[0].weight + 0.54).abs() < 1e-12);
    }
    #[test]
    fn limits_and_disabled_learning() {
        let mut n = Network::new(vec![0.0; 2], vec![]).unwrap();
        let l = Learning {
            max_edges: 1,
            max_nodes: 2,
            ..L
        };
        for _ in 0..5 {
            n.advance(&[1.0; 2], P, l).unwrap();
        }
        assert_eq!(n.edges().len(), 1);
        assert_eq!(n.activity().len(), 2);
        let edges = n.edges().to_vec();
        let l = Learning {
            weights: false,
            links: false,
            nodes: false,
            ..l
        };
        n.advance(&[1.0; 2], P, l).unwrap();
        assert_eq!(n.edges(), edges);
    }
    #[test]
    fn no_partial_birth_when_edges_exhausted() {
        let mut n = Network::new(vec![0.0; 2], vec![]).unwrap();
        let l = Learning {
            links: false,
            max_edges: 1,
            ..L
        };
        for _ in 0..4 {
            assert!(n.advance(&[1.0; 2], P, l).unwrap().born.is_none());
        }
        assert!(n.edges().is_empty());
    }
    #[test]
    fn invalid_step_is_atomic_and_replay_is_deterministic() {
        let mut n = Network::new(vec![0.0; 2], vec![]).unwrap();
        let before = n.clone();
        assert!(n.advance(&[f64::NAN, 1.0], P, L).is_err());
        assert_eq!(n, before);
        let mut other = n.clone();
        for _ in 0..10 {
            let mut s = vec![0.0; n.activity().len()];
            s[0] = 0.8;
            s[1] = 0.8;
            assert_eq!(n.advance(&s, P, L), other.advance(&s, P, L));
        }
        assert_eq!(n, other);
    }
    #[test]
    fn new_links_are_unique_and_independent_of_weight_learning() {
        let mut n = Network::new(vec![0.0; 3], vec![]).unwrap();
        let l = Learning {
            weights: false,
            nodes: false,
            ..L
        };
        let report = n.advance(&[1.0; 3], P, l).unwrap();
        assert_eq!(report.added_edges.len(), 6);
        assert!(
            report
                .added_edges
                .iter()
                .all(|e| e.from != e.to && e.weight == l.initial_weight)
        );
        assert!(n.advance(&[1.0; 3], P, l).unwrap().added_edges.is_empty());
        assert_eq!(n.edges().len(), 6);
    }

    #[test]
    fn interrupted_pattern_does_not_count_as_consecutive() {
        let mut n = Network::new(vec![0.0; 2], vec![]).unwrap();
        let l = Learning {
            links: false,
            weights: false,
            ..L
        };
        assert!(n.advance(&[1.0; 2], P, l).unwrap().born.is_none());
        assert!(n.advance(&[1.0, 0.0], P, l).unwrap().born.is_none());
        assert!(n.advance(&[1.0; 2], P, l).unwrap().born.is_none());
        assert!(n.advance(&[1.0; 2], P, l).unwrap().born.is_some());
    }

    #[test]
    fn active_candidates_are_bounded_and_ties_are_stable() {
        let mut n = Network::new(vec![0.0; 5], vec![]).unwrap();
        let l = Learning {
            max_active: 2,
            nodes: false,
            ..L
        };
        let r = n.advance(&[0.6, 0.7, 0.7, 0.6, 0.7], P, l).unwrap();
        assert_eq!(
            r.added_edges,
            vec![
                Edge {
                    from: 1,
                    to: 2,
                    weight: 0.2
                },
                Edge {
                    from: 2,
                    to: 1,
                    weight: 0.2
                },
            ]
        );
    }

    #[test]
    fn rejects_duplicate_edges() {
        let e = Edge {
            from: 0,
            to: 1,
            weight: 0.1,
        };
        assert_eq!(
            Network::new(vec![0.0; 2], vec![e, e]),
            Err(Error::InvalidEdge)
        );
    }
}
