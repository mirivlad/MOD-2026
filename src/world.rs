//! H2 virtual environment. No external-world capabilities.
use crate::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Tile {
    Empty,
    Wall,
    Food(u16),
    Water,
    Hazard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Position {
    pub x: usize,
    pub y: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(usize)]
pub enum Action {
    Wait,
    North,
    East,
    South,
    West,
    Eat,
    Drink,
    Rest,
}
impl Action {
    pub const ALL: [Self; 8] = [
        Self::Wait,
        Self::North,
        Self::East,
        Self::South,
        Self::West,
        Self::Eat,
        Self::Drink,
        Self::Rest,
    ];
    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Vitals {
    pub energy: u16,
    pub hydration: u16,
    pub stamina: u16,
    pub health: u16,
}

impl Vitals {
    pub const MAX: u16 = 1000;
    pub const FULL: Self = Self {
        energy: Self::MAX,
        hydration: Self::MAX,
        stamina: Self::MAX,
        health: Self::MAX,
    };
    fn valid(self) -> bool {
        [self.energy, self.hydration, self.stamina, self.health]
            .into_iter()
            .all(|v| v <= Self::MAX)
    }
    pub fn alive(self) -> bool {
        self.health > 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Observation {
    /// Current cell, then north, east, south, west. Out of bounds appears as Wall.
    pub local: [Tile; 5],
    pub vitals: Vitals,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Effect {
    Waited,
    Moved,
    Blocked,
    Ate(u16),
    Drank(u16),
    Rested,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Outcome {
    pub action: Action,
    pub effect: Effect,
    pub before: Vitals,
    pub after: Vitals,
    pub position: Position,
    pub reward: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "WorldState")]
pub struct World {
    width: usize,
    height: usize,
    tiles: Vec<Tile>,
    position: Position,
    vitals: Vitals,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WorldState {
    width: usize,
    height: usize,
    tiles: Vec<Tile>,
    position: Position,
    vitals: Vitals,
}

impl TryFrom<WorldState> for World {
    type Error = &'static str;
    fn try_from(s: WorldState) -> Result<Self, Self::Error> {
        let value = Self {
            width: s.width,
            height: s.height,
            tiles: s.tiles,
            position: s.position,
            vitals: s.vitals,
        };
        value.validate_state().map_err(|_| "invalid world state")?;
        Ok(value)
    }
}

impl World {
    pub(crate) fn validate_state(&self) -> Result<(), Error> {
        if self.width == 0
            || self.height == 0
            || self.width > 512
            || self.height > 512
            || self.width.checked_mul(self.height) != Some(self.tiles.len())
            || self.position.x >= self.width
            || self.position.y >= self.height
            || !self.vitals.valid()
            || self.tiles.iter().any(|t| matches!(t, Tile::Food(0)))
            || self.tile(self.position) == Tile::Wall
        {
            return Err(Error::InvalidValue);
        }
        Ok(())
    }

    pub fn new(
        width: usize,
        height: usize,
        tiles: Vec<Tile>,
        position: Position,
        vitals: Vitals,
    ) -> Result<Self, Error> {
        if width == 0
            || height == 0
            || width > 512
            || height > 512
            || width.checked_mul(height) != Some(tiles.len())
            || position.x >= width
            || position.y >= height
            || !vitals.valid()
            || tiles.iter().any(|t| matches!(t, Tile::Food(0)))
        {
            return Err(Error::InvalidValue);
        }
        let world = Self {
            width,
            height,
            tiles,
            position,
            vitals,
        };
        if world.tile(position) == Tile::Wall {
            return Err(Error::InvalidValue);
        }
        Ok(world)
    }
    pub fn set_tile(&mut self, p: Position, t: Tile) -> Result<(), Error> {
        if p.x >= self.width
            || p.y >= self.height
            || matches!(t, Tile::Food(0))
            || (p == self.position && t == Tile::Wall)
        {
            return Err(Error::InvalidValue);
        }
        self.tiles[p.y * self.width + p.x] = t;
        Ok(())
    }
    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }
    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }
    pub fn position(&self) -> Position {
        self.position
    }
    pub fn vitals(&self) -> Vitals {
        self.vitals
    }
    fn tile(&self, p: Position) -> Tile {
        self.tiles[p.y * self.width + p.x]
    }
    fn adjacent(&self, a: Action) -> Option<Position> {
        let Position { x, y } = self.position;
        match a {
            Action::North => y.checked_sub(1).map(|y| Position { x, y }),
            Action::East if x + 1 < self.width => Some(Position { x: x + 1, y }),
            Action::South if y + 1 < self.height => Some(Position { x, y: y + 1 }),
            Action::West => x.checked_sub(1).map(|x| Position { x, y }),
            _ => None,
        }
    }
    pub fn observe(&self) -> Observation {
        let mut local = [Tile::Wall; 5];
        local[0] = self.tile(self.position);
        for (i, a) in Action::ALL[1..5].iter().enumerate() {
            if let Some(p) = self.adjacent(*a) {
                local[i + 1] = self.tile(p);
            }
        }
        Observation {
            local,
            vitals: self.vitals,
        }
    }
    /// One elementary action and one metabolic tick. Dead agents do not advance.
    pub fn apply(&mut self, action: Action) -> Result<Outcome, Error> {
        self.apply_with_recovery(action, false)
    }
    pub(crate) fn apply_with_recovery(
        &mut self,
        action: Action,
        recover: bool,
    ) -> Result<Outcome, Error> {
        if !self.vitals.alive() {
            return Err(Error::InvalidValue);
        }
        let before = self.vitals;
        self.vitals.energy = self.vitals.energy.saturating_sub(2);
        self.vitals.hydration = self.vitals.hydration.saturating_sub(3);
        let index = self.position.y * self.width + self.position.x;
        let effect = match action {
            Action::North | Action::East | Action::South | Action::West => {
                self.vitals.stamina = self.vitals.stamina.saturating_sub(5);
                self.vitals.energy = self.vitals.energy.saturating_sub(2);
                if let Some(p) = self
                    .adjacent(action)
                    .filter(|p| self.tile(*p) != Tile::Wall && before.stamina >= 5)
                {
                    self.position = p;
                    Effect::Moved
                } else {
                    Effect::Blocked
                }
            }
            Action::Eat => {
                if let Tile::Food(amount) = self.tiles[index] {
                    let eaten = amount.min(120).min(Vitals::MAX - self.vitals.energy);
                    self.vitals.energy += eaten;
                    self.tiles[index] = if eaten == amount {
                        Tile::Empty
                    } else {
                        Tile::Food(amount - eaten)
                    };
                    Effect::Ate(eaten)
                } else {
                    Effect::Unavailable
                }
            }
            Action::Drink => {
                if self.tiles[index] == Tile::Water {
                    let amount = 150.min(Vitals::MAX - self.vitals.hydration);
                    self.vitals.hydration += amount;
                    Effect::Drank(amount)
                } else {
                    Effect::Unavailable
                }
            }
            Action::Rest => {
                self.vitals.stamina = self.vitals.stamina.saturating_add(20).min(Vitals::MAX);
                Effect::Rested
            }
            Action::Wait => Effect::Waited,
        };
        if self.tile(self.position) == Tile::Hazard {
            self.vitals.health = self.vitals.health.saturating_sub(80);
        }
        if self.vitals.energy == 0 {
            self.vitals.health = self.vitals.health.saturating_sub(25);
        }
        if self.vitals.hydration == 0 {
            self.vitals.health = self.vitals.health.saturating_sub(35);
        }
        if recover
            && self.vitals.alive()
            && self.vitals.energy >= 700
            && self.vitals.hydration >= 700
            && self.tile(self.position) != Tile::Hazard
        {
            self.vitals.health = self.vitals.health.saturating_add(1).min(Vitals::MAX);
        }
        let after = self.vitals;
        let diff = |a: u16, b: u16| f64::from(a) - f64::from(b);
        let reward = (diff(after.energy, before.energy)
            + diff(after.hydration, before.hydration)
            + 0.25 * diff(after.stamina, before.stamina)
            + 4.0 * diff(after.health, before.health))
            / 200.0
            - if matches!(effect, Effect::Blocked | Effect::Unavailable) {
                0.05
            } else {
                0.0
            }
            - if after.alive() { 0.0 } else { 1.0 };
        Ok(Outcome {
            action,
            effect,
            before,
            after,
            position: self.position,
            reward: reward.clamp(-1.0, 1.0),
        })
    }
}

pub const SENSORS: usize = 30;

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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_is_opt_in_and_does_not_revive_dead_agents() {
        let mut w = World::new(
            1,
            1,
            vec![Tile::Empty],
            Position { x: 0, y: 0 },
            Vitals {
                health: 500,
                ..Vitals::FULL
            },
        )
        .unwrap();
        assert_eq!(w.apply(Action::Wait).unwrap().after.health, 500);
        assert_eq!(
            w.apply_with_recovery(Action::Wait, true)
                .unwrap()
                .after
                .health,
            501
        );
        let mut hazard = World::new(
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
        assert_eq!(
            hazard
                .apply_with_recovery(Action::Wait, true)
                .unwrap()
                .after
                .health,
            0
        );
        assert!(hazard.apply_with_recovery(Action::Wait, true).is_err());
    }
    #[test]
    fn local_observation_hides_remote_cells() {
        let mut tiles = vec![Tile::Empty; 25];
        tiles[24] = Tile::Food(100);
        let w = World::new(5, 5, tiles, Position { x: 0, y: 0 }, Vitals::FULL).unwrap();
        assert_eq!(
            w.observe().local,
            [
                Tile::Empty,
                Tile::Wall,
                Tile::Empty,
                Tile::Empty,
                Tile::Wall
            ]
        );
    }
    #[test]
    fn movement_food_and_water_have_real_consequences() {
        let mut w = World::new(
            4,
            1,
            vec![Tile::Empty, Tile::Food(100), Tile::Water, Tile::Wall],
            Position { x: 0, y: 0 },
            Vitals {
                energy: 400,
                hydration: 300,
                ..Vitals::FULL
            },
        )
        .unwrap();
        assert_eq!(w.apply(Action::East).unwrap().effect, Effect::Moved);
        let eat = w.apply(Action::Eat).unwrap();
        assert_eq!(eat.effect, Effect::Ate(100));
        assert!(eat.reward > 0.0);
        assert_eq!(w.tiles()[1], Tile::Empty);
        w.apply(Action::East).unwrap();
        assert_eq!(w.apply(Action::Drink).unwrap().effect, Effect::Drank(150));
        assert_eq!(w.apply(Action::East).unwrap().effect, Effect::Blocked);
        assert_eq!(w.position(), Position { x: 2, y: 0 });
    }
    #[test]
    fn hazards_and_death() {
        let mut w = World::new(
            2,
            1,
            vec![Tile::Empty, Tile::Hazard],
            Position { x: 0, y: 0 },
            Vitals {
                health: 80,
                ..Vitals::FULL
            },
        )
        .unwrap();
        let r = w.apply(Action::East).unwrap();
        assert!(!r.after.alive());
        assert_eq!(r.reward, -1.0);
        let before = w.clone();
        assert!(w.apply(Action::Wait).is_err());
        assert_eq!(w, before);
    }
    #[test]
    fn rest_cannot_create_food_and_bad_worlds_are_rejected() {
        let mut w = World::new(
            1,
            1,
            vec![Tile::Empty],
            Position { x: 0, y: 0 },
            Vitals {
                stamina: 20,
                ..Vitals::FULL
            },
        )
        .unwrap();
        let r = w.apply(Action::Rest).unwrap();
        assert!(r.after.energy < r.before.energy && r.after.stamina > r.before.stamina);
        assert!(
            World::new(
                1,
                1,
                vec![Tile::Wall],
                Position { x: 0, y: 0 },
                Vitals::FULL
            )
            .is_err()
        );
        assert!(World::new(1, 1, vec![], Position { x: 0, y: 0 }, Vitals::FULL).is_err());
    }
}
