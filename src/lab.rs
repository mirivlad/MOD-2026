//! Local C0 laboratory. No external network or automatic start.
use crate::{
    Edge, Error, checkpoint,
    classic::{self, Need, Node, Role},
    world::{Action, Position, Tile, Vitals, World},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
pub const MAX_SPEED: u32 = 200;
const MAX_FILE: u64 = 8 * 1024 * 1024;
const QUOTA: u64 = 10 * 1024 * 1024 * 1024;
const VERSION: u32 = 2;
const KEEP: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    tick: u64,
    vitals: Vitals,
    associations: usize,
    edges: usize,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Saved {
    agent: classic::Agent,
    last: Option<classic::Tick>,
    history: VecDeque<Sample>,
    events: VecDeque<String>,
}
impl Saved {
    fn validate(&self) -> Result<(), String> {
        self.agent.validate_state().map_err(|e| format!("{e:?}"))?;
        let n = self.agent.network().nodes().len();
        let tick = self.agent.network().tick();
        if n > 400
            || self.agent.network().config().max_edges > 2000
            || self.agent.world().dimensions() != (24, 24)
            || self.history.len() > 300
            || self.events.len() > 100
            || self.last.as_ref().is_some_and(|t| {
                t.transition.tick != tick
                    || t.transition.activity.len() != n
                    || t.transition.preliminary.len() != n
            })
            || self.history.iter().any(|s| s.tick > tick)
        {
            return Err("invalid laboratory snapshot".into());
        }
        Ok(())
    }
}
pub struct Lab {
    saved: Saved,
    dir: PathBuf,
    running: bool,
    speed: u32,
    last_save: Instant,
    dirty: bool,
    status: String,
}
fn initial(seed: u64) -> Result<Saved, Error> {
    let mut nodes = Vec::new();
    for i in 0..25 {
        nodes.push(Node::new(Role::Receptor(i)));
    }
    nodes.push(Node::new(Role::Receptor(29)));
    for need in [Need::Energy, Need::Water, Need::Stamina, Need::Health] {
        nodes.push(Node::new(Role::Motivation(need)));
    }
    for a in Action::ALL {
        nodes.push(Node::new(Role::Effector(a)));
    }
    nodes.resize(400, Node::new(Role::Reserve));
    let mut edges = Vec::new();
    let mut add = |from, to, weight| edges.push(Edge { from, to, weight });
    // Explicit, editable-in-source innate links, not a pathfinder or learned solution.
    add(2, 30 + Action::Eat.index(), 0.85);
    add(3, 30 + Action::Drink.index(), 0.85);
    add(26, 30 + Action::Eat.index(), 0.35);
    add(27, 30 + Action::Drink.index(), 0.35);
    add(28, 30 + Action::Rest.index(), 0.65);
    for (i, a) in Action::ALL[1..5].iter().enumerate() {
        let base = (i + 1) * 5;
        let to = 30 + a.index();
        add(base + 2, to, 0.65);
        add(base + 3, to, 0.65);
        add(base + 1, to, -0.75);
        add(base + 4, to, -0.75);
        add(25, to, 0.16);
    }
    let network = classic::Network::new(nodes, edges, classic::Config::default(), seed)?;
    let mut tiles = vec![Tile::Empty; 24 * 24];
    for y in 0..24 {
        for x in 0..24 {
            if x == 0
                || x == 23
                || y == 0
                || y == 23
                || (x == 15 && (5..18).contains(&y) && y != 12)
            {
                tiles[y * 24 + x] = Tile::Wall;
            }
        }
    }
    for (x, y) in [(12, 11), (4, 5), (18, 4), (18, 19), (5, 18), (9, 9)] {
        tiles[y * 24 + x] = Tile::Food(1000);
    }
    for (x, y) in [(13, 12), (4, 18), (19, 5), (18, 18)] {
        tiles[y * 24 + x] = Tile::Water;
    }
    for (x, y) in [(10, 14), (11, 14), (18, 11), (19, 11)] {
        tiles[y * 24 + x] = Tile::Hazard;
    }
    let world = World::new(
        24,
        24,
        tiles,
        Position { x: 12, y: 12 },
        Vitals {
            energy: 600,
            hydration: 600,
            ..Vitals::FULL
        },
    )?;
    Ok(Saved {
        agent: classic::Agent::new(network, world),
        last: None,
        history: VecDeque::new(),
        events: VecDeque::new(),
    })
}
impl Lab {
    pub fn open(dir: &Path) -> Result<Self, String> {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let files = checkpoint::entries(dir).map_err(|e| e.to_string())?;
        let mut rejected = 0;
        let mut found = None;
        for (_, path) in files.iter().rev() {
            match checkpoint::load_version::<Saved>(path, MAX_FILE, VERSION) {
                Ok(s) if s.validate().is_ok() => {
                    found = Some(s);
                    break;
                }
                Err(
                    e @ (checkpoint::CheckpointError::Unsupported(_)
                    | checkpoint::CheckpointError::TooLarge
                    | checkpoint::CheckpointError::Io(_)),
                ) => return Err(e.to_string()),
                _ => rejected += 1,
            }
        }
        let status = if found.is_some() {
            format!("Восстановлено; отклонено снимков: {rejected}")
        } else {
            "Новый эксперимент C0".into()
        };
        let saved = match found {
            Some(s) => s,
            None if files.is_empty() => initial(42).map_err(|e| format!("{e:?}"))?,
            None => return Err("Нет валидных снимков; данные оставлены без изменений".into()),
        };
        Ok(Self {
            saved,
            dir: dir.to_owned(),
            running: false,
            speed: 10,
            last_save: Instant::now(),
            dirty: false,
            status,
        })
    }
    fn event(&mut self, s: String) {
        if self.saved.events.len() >= 100 {
            self.saved.events.pop_front();
        }
        self.saved
            .events
            .push_back(format!("{}: {s}", self.saved.agent.network().tick()));
    }
    pub fn running(&self) -> bool {
        self.running
    }
    pub fn speed(&self) -> u32 {
        self.speed
    }
    pub fn step(&mut self) -> Result<(), String> {
        if !self.saved.agent.world().vitals().alive() {
            self.running = false;
            return Err("Агент погиб. Состояние сохранено для исследования.".into());
        }
        let t = self.saved.agent.advance().map_err(|e| format!("{e:?}"))?;
        if let Some(e) = &t.transition.reserve_event {
            self.event(format!("{e:?}"));
        }
        if let Some(e) = &t.transition.new_link {
            self.event(format!("Связь {} → {}", e.from, e.to));
        }
        let network = self.saved.agent.network();
        let sample = Sample {
            tick: network.tick(),
            vitals: t.outcome.after,
            associations: network
                .nodes()
                .iter()
                .filter(|n| n.role == Role::Association)
                .count(),
            edges: network.edges().len(),
        };
        if sample.tick % 5 == 0 || self.saved.history.is_empty() || !t.outcome.after.alive() {
            if self.saved.history.len() >= 300 {
                self.saved.history.pop_front();
            }
            self.saved.history.push_back(sample);
        }
        let alive = t.outcome.after.alive();
        self.saved.last = Some(t);
        self.dirty = true;
        if !alive {
            self.running = false;
            self.event("Агент погиб; эксперимент остановлен".into());
            self.save()?;
        }
        Ok(())
    }
    pub fn save(&mut self) -> Result<(), String> {
        self.saved.validate()?;
        let result = (|| -> Result<PathBuf, String> {
            let mut used = 0u64;
            for e in fs::read_dir(&self.dir).map_err(|e| e.to_string())? {
                let e = e.map_err(|e| e.to_string())?;
                if e.file_type().map_err(|e| e.to_string())?.is_file() {
                    used = used.saturating_add(e.metadata().map_err(|e| e.to_string())?.len());
                }
            }
            if used.saturating_add(MAX_FILE) > QUOTA {
                return Err("Дисковая квота; освободите место".into());
            }
            let p = checkpoint::save_version(&self.dir, &self.saved, MAX_FILE, VERSION)
                .map_err(|e| e.to_string())?;
            let files = checkpoint::entries(&self.dir).map_err(|e| e.to_string())?;
            for (_, old) in files.iter().take(files.len().saturating_sub(KEEP)) {
                fs::remove_file(old).map_err(|e| e.to_string())?;
            }
            Ok(p)
        })();
        match result {
            Ok(p) => {
                self.dirty = false;
                self.last_save = Instant::now();
                self.status = format!(
                    "Сохранено: {}",
                    p.file_name().unwrap_or_default().to_string_lossy()
                );
                Ok(())
            }
            Err(e) => {
                self.running = false;
                self.last_save = Instant::now();
                self.status = e.clone();
                Err(e)
            }
        }
    }
    pub fn autosave(&mut self) -> Result<(), String> {
        if self.dirty && self.last_save.elapsed() >= Duration::from_secs(30) {
            self.save()?;
        }
        Ok(())
    }
    pub fn command(&mut self, cmd: Command) -> Result<bool, String> {
        match cmd {
            Command::Run => {
                if !self.saved.agent.world().vitals().alive() {
                    return Err("Агент погиб".into());
                }
                self.running = true;
            }
            Command::Pause => {
                self.running = false;
                if self.dirty {
                    self.save()?;
                }
            }
            Command::Step => {
                if self.running {
                    return Err("Сначала пауза".into());
                }
                self.step()?;
            }
            Command::Speed { value } => {
                if !(1..=MAX_SPEED).contains(&value) {
                    return Err("Скорость 1–200".into());
                }
                self.speed = value;
            }
            Command::Save => self.save()?,
            Command::Learning { enabled } => {
                if self.running {
                    return Err("Сначала пауза".into());
                }
                self.save()?;
                let mut c = self.saved.agent.network().config();
                c.plasticity = enabled;
                self.saved
                    .agent
                    .set_config(c)
                    .map_err(|e| format!("{e:?}"))?;
                self.event(format!("Вмешательство: обучение = {enabled}"));
                self.dirty = true;
                self.save()?;
            }
            Command::Tile { x, y, tile } => {
                if self.running {
                    return Err("Сначала пауза".into());
                }
                self.save()?;
                self.saved
                    .agent
                    .set_tile(Position { x, y }, tile)
                    .map_err(|e| format!("{e:?}"))?;
                self.event(format!("Вмешательство: клетка {x},{y} → {tile:?}"));
                self.dirty = true;
                self.save()?;
            }
            Command::Shutdown => {
                self.running = false;
                self.save()?;
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub fn state(&self) -> serde_json::Value {
        let a = &self.saved.agent;
        let n = a.network();
        let w = a.world();
        serde_json::json!({"tick":n.tick(),"running":self.running,"speed":self.speed,"status":self.status,
            "nodes":n.nodes(),"edges":n.edges(),"learning":n.config().plasticity,"last":self.saved.last,
            "dimensions":w.dimensions(),"tiles":w.tiles(),"position":w.position(),"vitals":w.vitals(),
            "history":self.saved.history,"events":self.saved.events,"dirty":self.dirty})
    }
}
#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Run,
    Pause,
    Step,
    Speed { value: u32 },
    Save,
    Learning { enabled: bool },
    Tile { x: usize, y: usize, tile: Tile },
    Shutdown,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn initial_layout_and_limits() {
        let s = initial(42).unwrap();
        s.validate().unwrap();
        assert_eq!(s.agent.network().nodes().len(), 400);
    }
    #[test]
    fn fresh_lab_and_terminal_state_are_consistent() {
        let dir = std::env::temp_dir().join(format!(
            "mod2026-lifecycle-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut lab = Lab::open(&dir).unwrap();
        assert_eq!(lab.state()["tick"], 0);
        assert_eq!(lab.state()["vitals"]["health"], 1000);
        assert_eq!(lab.state()["running"], false);
        lab.command(Command::Run).unwrap();
        for _ in 0..400 {
            if !lab.running() {
                break;
            }
            lab.step().unwrap();
        }
        let terminal = lab.state();
        println!(
            "tick={} vitals={} position={} running={} edges={}",
            terminal["tick"],
            terminal["vitals"],
            terminal["position"],
            terminal["running"],
            terminal["edges"].as_array().unwrap().len()
        );
        assert_eq!(terminal["vitals"]["health"], 0);
        assert_eq!(terminal["running"], false);
        assert!(lab.step().is_err());
        assert!(lab.command(Command::Run).is_err());
        assert_eq!(lab.state()["tick"], terminal["tick"]);
        let restored = Lab::open(&dir).unwrap();
        assert_eq!(restored.state()["tick"], terminal["tick"]);
        assert_eq!(restored.state()["vitals"], terminal["vitals"]);
        assert!(!restored.running());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn snapshot_replays_c0() {
        let mut a = initial(42).unwrap();
        for _ in 0..12 {
            a.agent.advance().unwrap();
        }
        let bytes = serde_json::to_vec(&a).unwrap();
        let mut b: Saved = serde_json::from_slice(&bytes).unwrap();
        b.validate().unwrap();
        for _ in 0..12 {
            assert_eq!(a.agent.advance(), b.agent.advance());
        }
        assert_eq!(a, b);
    }
    #[test]
    fn edits_reject_wall_on_agent() {
        let mut s = initial(42).unwrap();
        assert!(
            s.agent
                .set_tile(Position { x: 12, y: 12 }, Tile::Wall)
                .is_err()
        );
    }
}
