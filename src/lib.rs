//! H0: illustrative synchronous M-network, not a historical reconstruction.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub weight: f64,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Params {
    pub retention: f64,
    pub boost: f64,
    pub inhibition: f64,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub preliminary: Vec<f64>,
    pub activity: Vec<f64>,
    pub winner: Option<usize>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Shape,
    InvalidValue,
    InvalidEdge,
    NumericOverflow,
}
fn unit(x: f64) -> bool {
    x.is_finite() && (0.0..=1.0).contains(&x)
}
/// Synchronous transition: all edge inputs use the previous state.
pub fn step(previous: &[f64], stimulus: &[f64], edges: &[Edge], p: Params) -> Result<Step, Error> {
    if previous.is_empty() || previous.len() != stimulus.len() {
        return Err(Error::Shape);
    }
    if ![p.retention, p.boost, p.inhibition].into_iter().all(unit)
        || !previous.iter().copied().all(unit)
        || !stimulus.iter().all(|v| v.is_finite())
    {
        return Err(Error::InvalidValue);
    }
    let mut preliminary: Vec<f64> = previous
        .iter()
        .zip(stimulus)
        .map(|(a, x)| p.retention * a + x)
        .collect();
    for e in edges {
        if e.from >= previous.len()
            || e.to >= previous.len()
            || !e.weight.is_finite()
            || e.weight.abs() > 1.0
        {
            return Err(Error::InvalidEdge);
        }
        preliminary[e.to] += previous[e.from] * e.weight;
    }
    if !preliminary.iter().all(|x| x.is_finite()) {
        return Err(Error::NumericOverflow);
    }
    for x in &mut preliminary {
        *x = x.clamp(0.0, 1.0);
    }
    let mut winner = None;
    let mut max = 0.0;
    for (i, &v) in preliminary.iter().enumerate() {
        if v > max {
            max = v;
            winner = Some(i);
        }
    }
    let activity = preliminary
        .iter()
        .enumerate()
        .map(|(i, &a)| {
            if Some(i) == winner {
                (a + p.boost).min(1.0)
            } else {
                a * (1.0 - p.inhibition)
            }
        })
        .collect();
    Ok(Step {
        preliminary,
        activity,
        winner,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    const P: Params = Params {
        retention: 0.5,
        boost: 0.2,
        inhibition: 0.5,
    };
    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-12, "{a} != {b}");
    }
    #[test]
    fn winner_and_inhibition() {
        let s = step(&[0.0, 0.0], &[0.4, 0.6], &[], P).unwrap();
        assert_eq!(s.winner, Some(1));
        close(s.activity[0], 0.2);
        close(s.activity[1], 0.8);
    }
    #[test]
    fn synchronous_edges() {
        let edges = [
            Edge {
                from: 0,
                to: 1,
                weight: 1.0,
            },
            Edge {
                from: 1,
                to: 2,
                weight: 1.0,
            },
        ];
        let s = step(&[1.0, 0.0, 0.0], &[0.0; 3], &edges, P).unwrap();
        assert_eq!(s.preliminary, vec![0.5, 1.0, 0.0]);
    }
    #[test]
    fn signed_edges_and_clamping() {
        let s = step(
            &[1.0, 0.0],
            &[0.0, 0.2],
            &[Edge {
                from: 0,
                to: 1,
                weight: -1.0,
            }],
            P,
        )
        .unwrap();
        assert_eq!(s.preliminary, vec![0.5, 0.0]);
    }
    #[test]
    fn stable_tie_and_zero() {
        assert_eq!(step(&[0.0; 2], &[0.3; 2], &[], P).unwrap().winner, Some(0));
        assert_eq!(step(&[0.0; 2], &[0.0; 2], &[], P).unwrap().winner, None);
    }
    #[test]
    fn invalid_input() {
        assert_eq!(step(&[0.0], &[f64::NAN], &[], P), Err(Error::InvalidValue));
        assert_eq!(step(&[0.0], &[], &[], P), Err(Error::Shape));
        assert_eq!(
            step(
                &[0.0],
                &[0.0],
                &[Edge {
                    from: 1,
                    to: 0,
                    weight: 0.2
                }],
                P
            ),
            Err(Error::InvalidEdge)
        );
    }
}

pub mod learning;

pub mod world;

pub mod agent;

pub mod checkpoint;

pub mod classic;

pub mod lab;

pub mod planner;
