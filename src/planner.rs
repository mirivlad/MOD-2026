//! P0: experimental MOD-1-inspired goal/route planner. No access to World.
use crate::world::{Action, Effect, Observation, Outcome, Position, Tile, Vitals};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
const DIRS: [Action; 4] = [Action::North, Action::East, Action::South, Action::West];
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Goal {
    Food,
    Water,
    Rest,
    Explore,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub goal: Goal,
    pub target: Position,
    pub route: Vec<Position>,
    pub intention: Action,
    pub estimated_steps: usize,
    pub predicted_energy: u16,
    pub predicted_water: u16,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Planner {
    pub width: usize,
    pub height: usize,
    pub memory: Vec<Option<Tile>>,
    pub visits: Vec<u32>,
    pub plan: Option<Plan>,
    pub matched: u64,
    pub deferred: u64,
    pub failed: u64,
    pub goal: Option<Goal>,
}
impl Planner {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            memory: vec![None; width * height],
            visits: vec![0; width * height],
            plan: None,
            matched: 0,
            deferred: 0,
            failed: 0,
            goal: None,
        }
    }
    fn index(&self, p: Position) -> usize {
        p.y * self.width + p.x
    }
    fn pos(&self, i: usize) -> Position {
        Position {
            x: i % self.width,
            y: i / self.width,
        }
    }
    fn neighbor(&self, p: Position, a: Action) -> Option<Position> {
        match a {
            Action::North if p.y > 0 => Some(Position { x: p.x, y: p.y - 1 }),
            Action::East if p.x + 1 < self.width => Some(Position { x: p.x + 1, y: p.y }),
            Action::South if p.y + 1 < self.height => Some(Position { x: p.x, y: p.y + 1 }),
            Action::West if p.x > 0 => Some(Position { x: p.x - 1, y: p.y }),
            _ => None,
        }
    }
    pub fn valid(&self, dims: (usize, usize)) -> bool {
        let inside = |p: Position| p.x < self.width && p.y < self.height;
        (self.width, self.height) == dims
            && self.width.checked_mul(self.height) == Some(self.memory.len())
            && self.visits.len() == self.memory.len()
            && self
                .memory
                .iter()
                .all(|t| !matches!(t, Some(Tile::Food(0))))
            && self.plan.as_ref().is_none_or(|p| {
                inside(p.target)
                    && p.route.len() <= self.memory.len()
                    && p.route.iter().copied().all(inside)
                    && p.estimated_steps == p.route.len()
                    && p.predicted_energy <= 1000
                    && p.predicted_water <= 1000
            })
    }
    fn observe(&mut self, p: Position, o: Observation) {
        let i = self.index(p);
        self.memory[i] = Some(o.local[0]);
        for (j, a) in DIRS.into_iter().enumerate() {
            if let Some(q) = self.neighbor(p, a) {
                let i = self.index(q);
                self.memory[i] = Some(o.local[j + 1]);
            }
        }
    }
    fn safe(&self, i: usize) -> bool {
        matches!(
            self.memory[i],
            Some(Tile::Empty | Tile::Food(_) | Tile::Water)
        )
    }
    fn frontier(&self, i: usize) -> bool {
        DIRS.into_iter().any(|a| {
            self.neighbor(self.pos(i), a)
                .is_some_and(|p| self.memory[self.index(p)].is_none())
        })
    }
    fn choose_goal(&self, v: Vitals) -> Goal {
        if v.stamina < 25 {
            return Goal::Rest;
        }
        // Compare estimated depletion times, with hysteresis until a resource is replenished.
        let water = v.hydration / 3;
        let food = v.energy / 2;
        if self.goal == Some(Goal::Water) && v.hydration < 800 && water <= food.saturating_add(30) {
            return Goal::Water;
        }
        if self.goal == Some(Goal::Food) && v.energy < 800 && food <= water.saturating_add(30) {
            return Goal::Food;
        }
        if water <= food {
            Goal::Water
        } else {
            Goal::Food
        }
    }
    pub fn update(&mut self, p: Position, o: Observation) -> Option<Action> {
        self.observe(p, o);
        let start = self.index(p);
        if self.visits[start] == 0 {
            self.visits[start] = 1;
        }
        let goal = self.choose_goal(o.vitals);
        self.goal = Some(goal);
        if goal == Goal::Rest {
            self.plan = Some(Self::make_plan(goal, p, vec![], Action::Rest, o.vitals));
            return Some(Action::Rest);
        }
        let matches_goal = |t: Option<Tile>| match goal {
            Goal::Food => matches!(t, Some(Tile::Food(_))),
            Goal::Water => t == Some(Tile::Water),
            _ => false,
        };
        let consume = if goal == Goal::Water {
            Action::Drink
        } else {
            Action::Eat
        };
        if matches_goal(self.memory[start]) {
            self.plan = Some(Self::make_plan(goal, p, vec![], consume, o.vitals));
            return Some(consume);
        }
        let n = self.memory.len();
        let mut previous = vec![None; n];
        let mut distance = vec![usize::MAX; n];
        let mut queue = VecDeque::from([start]);
        distance[start] = 0;
        while let Some(i) = queue.pop_front() {
            for a in DIRS {
                if let Some(q) = self.neighbor(self.pos(i), a) {
                    let j = self.index(q);
                    if distance[j] == usize::MAX && self.safe(j) {
                        distance[j] = distance[i] + 1;
                        previous[j] = Some(i);
                        queue.push_back(j);
                    }
                }
            }
        }
        let reachable = |i: usize| i != start && distance[i] != usize::MAX;
        let resource = (0..n)
            .filter(|&i| reachable(i) && matches_goal(self.memory[i]))
            .min_by_key(|&i| (distance[i], i));
        let target = resource
            .or_else(|| {
                (0..n)
                    .filter(|&i| reachable(i) && self.frontier(i))
                    .min_by_key(|&i| (distance[i] + 2 * self.visits[i].min(100) as usize, i))
            })
            .or_else(|| {
                (0..n)
                    .filter(|&i| reachable(i))
                    .min_by_key(|&i| (self.visits[i], distance[i], i))
            });
        let Some(target) = target else {
            self.plan = None;
            return None;
        };
        let mut route = vec![];
        let mut i = target;
        while i != start {
            route.push(self.pos(i));
            i = previous[i].expect("reachable");
        }
        route.reverse();
        let intention = DIRS
            .into_iter()
            .find(|&a| self.neighbor(p, a) == Some(route[0]))
            .expect("adjacent");
        let pgoal = if resource.is_some() {
            goal
        } else {
            Goal::Explore
        };
        self.plan = Some(Self::make_plan(
            pgoal,
            self.pos(target),
            route,
            intention,
            o.vitals,
        ));
        Some(intention)
    }
    fn make_plan(
        goal: Goal,
        target: Position,
        route: Vec<Position>,
        intention: Action,
        v: Vitals,
    ) -> Plan {
        let steps = route.len();
        Plan {
            goal,
            target,
            route,
            intention,
            estimated_steps: steps,
            predicted_energy: v.energy.saturating_sub((steps * 4).min(1000) as u16),
            predicted_water: v.hydration.saturating_sub((steps * 3).min(1000) as u16),
        }
    }
    pub fn feedback(&mut self, intention: Option<Action>, outcome: Outcome) {
        if outcome.effect == Effect::Moved {
            let i = self.index(outcome.position);
            self.visits[i] = self.visits[i].saturating_add(1);
        }
        if let Some(a) = intention {
            if a != outcome.action {
                self.deferred = self.deferred.saturating_add(1);
            } else if matches!(
                outcome.effect,
                Effect::Blocked | Effect::Unavailable | Effect::Ate(0) | Effect::Drank(0)
            ) {
                self.failed = self.failed.saturating_add(1);
            } else {
                self.matched = self.matched.saturating_add(1);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sees_only_local_cells_and_routes_to_water() {
        let mut p = Planner::new(5, 5);
        let obs = Observation {
            local: [
                Tile::Empty,
                Tile::Wall,
                Tile::Water,
                Tile::Empty,
                Tile::Hazard,
            ],
            vitals: Vitals {
                hydration: 300,
                ..Vitals::FULL
            },
        };
        assert_eq!(p.update(Position { x: 2, y: 2 }, obs), Some(Action::East));
        assert_eq!(p.memory.iter().filter(|x| x.is_some()).count(), 5);
        assert!(p.memory[0].is_none());
        let next = Observation {
            local: [
                Tile::Water,
                Tile::Empty,
                Tile::Empty,
                Tile::Empty,
                Tile::Empty,
            ],
            ..obs
        };
        assert_eq!(p.update(Position { x: 3, y: 2 }, next), Some(Action::Drink));
    }
    #[test]
    fn unknown_resource_is_not_invented() {
        let mut p = Planner::new(5, 5);
        let obs = Observation {
            local: [Tile::Empty; 5],
            vitals: Vitals::FULL,
        };
        assert!(p.update(Position { x: 2, y: 2 }, obs).is_some());
        assert_eq!(p.plan.as_ref().unwrap().goal, Goal::Explore);
        assert!(
            p.plan
                .as_ref()
                .unwrap()
                .route
                .iter()
                .all(|&q| p.memory[p.index(q)].is_some())
        );
    }
}
