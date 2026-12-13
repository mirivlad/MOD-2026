//! Local C0 laboratory. No external network or automatic start.
use crate::{
    Edge, Error, checkpoint,
    classic::{self, Need, Node, Role},
    world::{Action, Effect, Position, Tile, Vitals, World},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader, BufWriter, Cursor, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
pub const MAX_SPEED: u32 = 200;
const MAX_NODES: usize = 4096;
const MAX_EDGES: usize = 20000;
const BASE_MODELS: usize = 38;
const BASE_EDGES: usize = 25;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct InitialTopology {
    models: usize,
    reserve: usize,
    max_edges: usize,
    seed: u32,
}
impl Default for InitialTopology {
    fn default() -> Self {
        Self {
            models: 38,
            reserve: 362,
            max_edges: 2000,
            seed: 42,
        }
    }
}
impl InitialTopology {
    fn validate(self) -> Result<usize, String> {
        let total = self
            .models
            .checked_add(self.reserve)
            .ok_or("Слишком много узлов")?;
        if self.models < BASE_MODELS || total > MAX_NODES || self.max_edges > MAX_EDGES {
            return Err(
                "Начальные модели: 38–4096; суммарно до 4096 узлов; до 20000 связей".into(),
            );
        }
        let extra = self.models - BASE_MODELS;
        let links = BASE_EDGES + 3 * extra + if extra > 1 { extra } else { 0 };
        if self.max_edges < links {
            return Err(format!(
                "Для такой начальной сети требуется минимум {links} связей"
            ));
        }
        Ok(total)
    }
}
// Reproducible topology initialization, independent of the cognitive RNG.
fn topology_draw(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e3779b97f4a7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}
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
const FOOD_SITES: [(usize, usize); 6] = [(12, 11), (4, 5), (18, 4), (18, 19), (5, 18), (9, 9)];
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Statistics {
    from_tick: u64,
    attempts: [u64; 8],
    successes: [u64; 8],
    thought_ticks: u64,
    food: u64,
    water: u64,
    moves: u64,
    visits: Vec<u64>,
}
impl Statistics {
    fn new(tick: u64, p: Position) -> Self {
        let mut visits = vec![0; 576];
        visits[p.y * 24 + p.x] = 1;
        Self {
            from_tick: tick,
            attempts: [0; 8],
            successes: [0; 8],
            thought_ticks: 0,
            food: 0,
            water: 0,
            moves: 0,
            visits,
        }
    }
    fn record(&mut self, t: &classic::Tick) {
        if t.transition.action.is_none() {
            self.thought_ticks += 1;
        } else {
            let i = t.outcome.action.index();
            self.attempts[i] += 1;
            if !matches!(
                t.outcome.effect,
                Effect::Blocked | Effect::Unavailable | Effect::Ate(0) | Effect::Drank(0)
            ) {
                self.successes[i] += 1;
            }
        }
        match t.outcome.effect {
            Effect::Moved => self.moves += 1,
            Effect::Ate(n) => self.food += u64::from(n),
            Effect::Drank(n) => self.water += u64::from(n),
            _ => {}
        }
        self.visits[t.outcome.position.y * 24 + t.outcome.position.x] += 1;
    }
}
const TRACE_LIMIT: usize = 256;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Decision {
    tick: u64,
    selected: Option<usize>,
    intention: Option<Action>,
    action: Action,
    effect: Effect,
    before: Vitals,
    after: Vitals,
    position: Position,
    #[serde(default)]
    hazard: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Saved {
    agent: classic::Agent,
    last: Option<classic::Tick>,
    history: VecDeque<Sample>,
    events: VecDeque<String>,
    #[serde(default)]
    generation: u64,
    #[serde(default)]
    parent: Option<Parent>,
    #[serde(default)]
    stats: Option<Statistics>,
    #[serde(default)]
    auto_offspring: bool,
    #[serde(default = "default_penalty")]
    auto_penalty: bool,
    #[serde(default)]
    renewable: bool,
    #[serde(default)]
    experiment: u64,
    #[serde(default)]
    initial_topology: Option<InitialTopology>,
    #[serde(default)]
    decisions: VecDeque<Decision>,
    #[serde(default)]
    recording: bool,
    #[serde(default)]
    branch: Option<BranchSource>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct BranchSource {
    archive: String,
    experiment: u64,
    generation: u64,
    tick: u64,
    newborn: bool,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentOptions {
    planning: bool,
    planning_assistance: f64,
    balanced_attention: bool,
    outcome_learning: bool,
    plasticity: bool,
    renewable: bool,
    auto_offspring: bool,
    auto_penalty: bool,
    recording: bool,
    speed: u32,
}
impl ExperimentOptions {
    fn apply(self, s: &mut Saved) -> Result<(), String> {
        if !(1..=MAX_SPEED).contains(&self.speed) {
            return Err("Скорость 1–200".into());
        }
        let mut c = s.agent.network().config();
        c.planning = self.planning;
        c.planning_assistance = self.planning_assistance;
        c.balanced_attention = self.balanced_attention;
        c.outcome_learning = self.outcome_learning;
        c.plasticity = self.plasticity;
        s.agent.set_config(c).map_err(|e| format!("{e:?}"))?;
        s.renewable = self.renewable;
        s.auto_offspring = self.auto_offspring;
        s.auto_penalty = self.auto_penalty;
        s.recording = self.recording;
        Ok(())
    }
}
fn default_penalty() -> bool {
    true
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Parent {
    generation: u64,
    age: u64,
    archive: String,
    causes: Vec<String>,
    penalty: Vec<String>,
}
impl Saved {
    fn validate(&self) -> Result<(), String> {
        self.agent.validate_state().map_err(|e| format!("{e:?}"))?;
        let n = self.agent.network().nodes().len();
        let tick = self.agent.network().tick();
        if n > MAX_NODES
            || self.agent.network().config().max_edges > MAX_EDGES
            || self.initial_topology.is_some_and(|t| t.validate().is_err())
            || self.agent.world().dimensions() != (24, 24)
            || self.stats.as_ref().is_some_and(|s| {
                s.visits.len() != 576
                    || s.from_tick > tick
                    || s.attempts.iter().zip(s.successes).any(|(a, b)| b > *a)
            })
            || self.decisions.len() > TRACE_LIMIT
            || self.decisions.iter().any(|d| {
                d.tick == 0
                    || d.tick > tick
                    || d.selected.is_some_and(|id| id >= n)
                    || d.position.x >= 24
                    || d.position.y >= 24
            })
            || self
                .decisions
                .iter()
                .zip(self.decisions.iter().skip(1))
                .any(|(a, b)| a.tick >= b.tick)
            || self.history.len() > 300
            || self.events.len() > 100
            || self.last.as_ref().is_some_and(|t| {
                t.transition.tick != tick
                    || t.transition.activity.len() > n
                    || t.transition.activity.len() < BASE_MODELS
                    || t.transition.preliminary.len() != t.transition.activity.len()
            })
            || self.history.iter().any(|s| s.tick > tick)
        {
            return Err("invalid laboratory snapshot".into());
        }
        Ok(())
    }
}
struct TraceRecorder {
    writer: BufWriter<fs::File>,
    since_check: u64,
    snapshots: PathBuf,
}
impl TraceRecorder {
    fn open(root: &Path, s: &Saved) -> Result<Self, String> {
        let dir = root.join("trace");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for i in 1u64.. {
            let path = dir.join(format!(
                "e{}-g{}-segment-{i:06}.jsonl",
                s.experiment, s.generation
            ));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(f) => {
                    let snapshots = path.with_extension("snapshots");
                    let result = (|| -> Result<Self, String> {
                        let base = checkpoint::save_version(&snapshots, s, MAX_FILE, VERSION)
                            .map_err(|e| e.to_string())?;
                        let mut writer = BufWriter::with_capacity(64 * 1024, f);
                        serde_json::to_writer(&mut writer,&serde_json::json!({"kind":"trace_start","experiment":s.experiment,"generation":s.generation,
                            "base_tick":s.agent.network().tick(),"first_tick":s.agent.network().tick().saturating_add(1),"software":env!("CARGO_PKG_VERSION"),
                            "base_snapshot":format!("{}/{}",snapshots.file_name().unwrap_or_default().to_string_lossy(),base.file_name().unwrap_or_default().to_string_lossy())})).map_err(|e|e.to_string())?;
                        writer.write_all(b"\n").map_err(|e| e.to_string())?;
                        writer.flush().map_err(|e| e.to_string())?;
                        Ok(Self {
                            writer,
                            since_check: 0,
                            snapshots,
                        })
                    })();
                    // A partially initialized segment stays on disk for diagnosis.
                    return result;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        unreachable!()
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
    trace: Option<TraceRecorder>,
}
fn initial(seed: u64) -> Result<Saved, Error> {
    initial_with_topology(InitialTopology::default(), seed).map_err(|_| Error::InvalidValue)
}
fn initial_with_topology(topology: InitialTopology, seed: u64) -> Result<Saved, String> {
    let total = topology.validate()?;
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
    nodes.resize(topology.models, Node::new(Role::Association));
    nodes.resize(total, Node::new(Role::Reserve));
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
    // Generic initially connected models, no preassigned semantic knowledge.
    let mut random = u64::from(topology.seed);
    let extra = topology.models - BASE_MODELS;
    for id in BASE_MODELS..topology.models {
        let a = (topology_draw(&mut random) % 30) as usize;
        let mut b = (topology_draw(&mut random) % 29) as usize;
        if b >= a {
            b += 1;
        }
        add(a, id, 0.2);
        add(b, id, 0.2);
        add(id, 30 + (topology_draw(&mut random) % 8) as usize, 0.15);
        if extra > 1 {
            let offset = 1 + (topology_draw(&mut random) % (extra - 1) as u64) as usize;
            let to = BASE_MODELS + (id - BASE_MODELS + offset) % extra;
            let weight = if topology_draw(&mut random) % 4 == 0 {
                -0.15
            } else {
                0.15
            };
            add(id, to, weight);
        }
    }
    let config = classic::Config {
        max_edges: topology.max_edges,
        ..classic::Config::default()
    };
    let network =
        classic::Network::new(nodes, edges, config, seed).map_err(|e| format!("{e:?}"))?;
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
    for (x, y) in FOOD_SITES {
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
    )
    .map_err(|e| format!("{e:?}"))?;
    Ok(Saved {
        agent: classic::Agent::new(network, world),
        last: None,
        history: VecDeque::new(),
        events: VecDeque::new(),
        generation: 0,
        parent: None,
        stats: Some(Statistics::new(0, Position { x: 12, y: 12 })),
        auto_offspring: false,
        auto_penalty: true,
        renewable: false,
        experiment: 0,
        initial_topology: Some(topology),
        decisions: VecDeque::new(),
        recording: false,
        branch: None,
    })
}
fn disk_usage(dir: &Path) -> Result<u64, String> {
    let mut total = 0u64;
    for e in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let e = e.map_err(|e| e.to_string())?;
        let kind = e.file_type().map_err(|e| e.to_string())?;
        let size = if kind.is_file() {
            e.metadata().map_err(|e| e.to_string())?.len()
        } else if kind.is_dir() {
            disk_usage(&e.path())?
        } else {
            0
        };
        total = total.saturating_add(size);
    }
    Ok(total)
}
fn quota(dir: &Path, files: u64) -> Result<(), String> {
    if disk_usage(dir)?.saturating_add(MAX_FILE.saturating_mul(files)) > QUOTA {
        return Err("Дисковая квота; освободите место".into());
    }
    Ok(())
}
fn death_context(s: &Saved) -> Vec<(&'static str, Role)> {
    let v = s.agent.world().vitals();
    if v.alive() {
        return Vec::new();
    }
    let mut causes = Vec::new();
    if v.hydration == 0 {
        causes.push(("Обезвоживание", Role::Motivation(Need::Water)));
    }
    if v.energy == 0 {
        causes.push(("Истощение", Role::Motivation(Need::Energy)));
    }
    // The final observation can precede a movement; use the terminal position
    // and tile, not a possibly subsequently edited map.
    if let Some(t) = &s.last {
        {
            let hazard = match t.outcome.action {
                Action::North if t.outcome.effect == crate::world::Effect::Moved => {
                    t.observation.local[1] == Tile::Hazard
                }
                Action::East if t.outcome.effect == crate::world::Effect::Moved => {
                    t.observation.local[2] == Tile::Hazard
                }
                Action::South if t.outcome.effect == crate::world::Effect::Moved => {
                    t.observation.local[3] == Tile::Hazard
                }
                Action::West if t.outcome.effect == crate::world::Effect::Moved => {
                    t.observation.local[4] == Tile::Hazard
                }
                _ => t.observation.local[0] == Tile::Hazard,
            };
            if hazard {
                causes.push(("Опасная клетка", Role::Receptor(4)));
            }
        }
    }
    causes
}
fn death_penalties(
    saved: &Saved,
    network: &mut classic::Network,
    contexts: &[(&str, Role)],
) -> Vec<String> {
    use std::collections::BTreeMap;
    let mut notes = Vec::new();
    if contexts.is_empty() {
        return vec!["Штраф не применён: фактор гибели не установлен".into()];
    }
    let retrospective = network.config().outcome_learning || network.config().planning;
    let roles: Vec<_> = network.nodes().iter().map(|n| n.role).collect();
    let is_wait_target = |n: usize| {
        roles
            .get(n)
            .is_some_and(|r| matches!(r, Role::Association | Role::Effector(Action::Wait)))
    };
    let last = saved.last.as_ref().and_then(|t| {
        t.transition
            .selected
            .filter(|&id| t.outcome.action == Action::Wait && is_wait_target(id))
    });
    let mut changed = 0usize;
    for &(cause, role) in contexts {
        let Some(from) = network.nodes().iter().position(|n| n.role == role) else {
            notes.push(format!("{cause}: нет модели причины"));
            continue;
        };
        let mut counts = BTreeMap::<usize, (usize, u64)>::new();
        if retrospective {
            for d in &saved.decisions {
                // Only stalled cognitive/Wait winners during the relevant deficit;
                // do not penalize food/drink/motion merely because death followed.
                let critical = match role {
                    Role::Motivation(Need::Water) => d.before.hydration <= 250,
                    Role::Motivation(Need::Energy) => d.before.energy <= 250,
                    _ => d.hazard && d.after.health < d.before.health,
                };
                if critical
                    && d.effect == Effect::Waited
                    && let Some(to) = d.selected.filter(|&id| is_wait_target(id))
                {
                    let entry = counts.entry(to).or_default();
                    entry.0 += 1;
                    entry.1 = d.tick;
                }
            }
        }
        let mut ranked: Vec<_> = counts.into_iter().collect();
        ranked.sort_by(|(ai, a), (bi, b)| b.cmp(a).then_with(|| ai.cmp(bi)));
        ranked.truncate(3);
        if ranked.is_empty()
            && let Some(to) = last
        {
            ranked.push((to, (0, saved.agent.network().tick())));
        }
        if ranked.is_empty() {
            let detail = match saved.last.as_ref() {
                None => "нет отчёта последнего такта".into(),
                Some(t) => match t.transition.selected {
                    None => "СУТ не выбрала узел".into(),
                    Some(id) => format!(
                        "последний узел #{id} ({:?}), результат {:?}",
                        network.nodes().get(id).map(|n| n.role),
                        t.outcome.effect
                    ),
                },
            };
            notes.push(format!(
                "{cause}: нет подходящих непродуктивных решений в доступной истории; {detail}"
            ));
            continue;
        }
        for (to, (count, tick)) in ranked {
            if from == to {
                notes.push(format!("{cause}: источник и цель совпадают"));
                continue;
            }
            let suffix = if count > 0 {
                format!("; {count} тактов ожидания, последний {tick}")
            } else {
                "; только последний такт".into()
            };
            let exists = network.edges().iter().any(|e| e.from == from && e.to == to);
            let result = network.death_penalty(from, to);
            match result {
                Some((old, new)) if old != new => {
                    changed += 1;
                    notes.push(format!(
                        "{cause}: #{from} → #{to}: {old:.3} → {new:.3}{suffix}"
                    ));
                }
                _ => {
                    let reason = if result.is_some() {
                        "вес уже на нижнем пределе"
                    } else if !exists && network.edges().len() >= network.config().max_edges {
                        "нет свободных связей"
                    } else {
                        "неподходящая связь"
                    };
                    let n = if retrospective {
                        network.attenuate_winner(to)
                    } else {
                        0
                    };
                    if n > 0 {
                        changed += n;
                        notes.push(format!("{cause}: #{from} → #{to}: {reason}; ослаблено положительных входов {n}{suffix}"));
                    } else {
                        notes.push(format!("{cause}: #{from} → #{to}: {reason}; дополнительных изменений нет{suffix}"));
                    }
                }
            }
        }
    }
    if changed == 0 {
        notes.insert(0, "Штраф не применён: веса не изменились".into());
    } else if retrospective {
        notes.push("Ретроспективная эвристика, не доказанная причина гибели".into());
    }
    notes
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
            trace: None,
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
        if self.saved.recording
            && self.trace.is_none()
            && let Err(e) = (|| -> Result<(), String> {
                quota(&self.dir, 2)?;
                self.trace = Some(TraceRecorder::open(&self.dir, &self.saved)?);
                Ok(())
            })()
        {
            self.running = false;
            self.status = format!("Ошибка начала трассы: {e}");
            return Err(self.status.clone());
        }
        let was_running = self.running;
        let stats = self.saved.stats.get_or_insert_with(|| {
            Statistics::new(
                self.saved.agent.network().tick(),
                self.saved.agent.world().position(),
            )
        });
        let t = self
            .saved
            .agent
            .advance_with_recovery(self.saved.renewable)
            .map_err(|e| format!("{e:?}"))?;
        stats.record(&t);
        if self.saved.decisions.len() >= TRACE_LIMIT {
            self.saved.decisions.pop_front();
        }
        self.saved.decisions.push_back(Decision {
            tick: t.transition.tick,
            selected: t.transition.selected,
            intention: if self.saved.agent.network().config().planning {
                self.saved
                    .agent
                    .planner()
                    .and_then(|p| p.plan.as_ref().map(|plan| plan.intention))
            } else {
                None
            },
            action: t.outcome.action,
            effect: t.outcome.effect,
            before: t.outcome.before,
            after: t.outcome.after,
            position: t.outcome.position,
            hazard: self.saved.agent.world().tiles()
                [t.outcome.position.y * 24 + t.outcome.position.x]
                == Tile::Hazard,
        });
        if self.saved.renewable && t.transition.tick % 10 == 0 && t.outcome.after.alive() {
            for (x, y) in FOOD_SITES {
                let p = Position { x, y };
                let tile = self.saved.agent.world().tiles()[y * 24 + x];
                let amount = match tile {
                    Tile::Empty => 0,
                    Tile::Food(n) => n,
                    _ => continue,
                };
                if amount < 1000 {
                    self.saved
                        .agent
                        .set_tile(p, Tile::Food((amount + 10).min(1000)))
                        .map_err(|e| format!("{e:?}"))?;
                }
            }
        }
        if let Some(e) = &t.transition.reserve_event {
            self.event(format!("{e:?}"));
        }
        if t.delayed_feedback > 0 {
            self.event(format!(
                "Отложенное подкрепление перемещений: обновлений весов {}",
                t.delayed_feedback
            ));
        }
        if t.transition.pruned > 0 {
            self.event(format!("Освобождено связей: {}", t.transition.pruned));
        }
        if let Some((signal, n)) = t.feedback
            && signal != 0.0
        {
            self.event(format!(
                "Оценка действия {:?}: {signal:+.3}; изменено связей: {n}",
                t.outcome.action
            ));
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
        if self.saved.recording
            && let Err(e) = self.record_tick()
        {
            self.running = false;
            self.status = format!("Ошибка записи трассы: {e}");
            return Err(self.status.clone());
        }
        if !alive {
            self.running = false;
            self.event(format!(
                "Агент погиб; причина: {}",
                death_context(&self.saved)
                    .iter()
                    .map(|(s, _)| *s)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            self.save()?;
            if was_running && self.saved.auto_offspring {
                if let Err(e) = self.offspring(self.saved.auto_penalty) {
                    self.status = e.clone();
                    return Err(e);
                }
                self.running = true;
            }
        }
        Ok(())
    }
    pub fn save(&mut self) -> Result<(), String> {
        self.saved.validate()?;
        let result = (|| -> Result<PathBuf, String> {
            self.flush_trace()?;
            quota(&self.dir, 1)?;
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
    fn flush_trace(&mut self) -> Result<(), String> {
        if let Some(t) = &mut self.trace {
            t.writer.flush().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    fn record_tick(&mut self) -> Result<(), String> {
        let s = &self.saved;
        let t = s.last.as_ref().ok_or("Нет отчёта такта")?;
        let n = s.agent.network();
        let recorder = self.trace.as_mut().unwrap();
        let row = serde_json::json!({"kind":"tick","experiment":s.experiment,"generation":s.generation,
            "decision":s.decisions.back(),"observation":t.observation,"group_means":t.transition.group_means,
            "group_scores":t.transition.group_scores,"local_winners":t.transition.local_winners,
            "selected_group":t.transition.group_winner,"winner_activity":t.transition.selected.and_then(|i|t.transition.activity.get(i)),
            "feedback":t.feedback,"delayed_feedback":t.delayed_feedback,"new_link":t.transition.new_link,
            "reserve_event":t.transition.reserve_event,"explored":t.transition.explored,"pruned":t.transition.pruned,
            "nodes":n.nodes().len(),"edges":n.edges().len(),
            "goal":s.agent.planner().and_then(|p|p.goal),
            "plan":s.agent.planner().and_then(|p|p.plan.as_ref()),
            "config":n.config(),"renewable":s.renewable});
        let bytes = serde_json::to_vec(&row).map_err(|e| e.to_string())?;
        if recorder.since_check + bytes.len() as u64 >= 1024 * 1024 {
            recorder.writer.flush().map_err(|e| e.to_string())?;
            quota(&self.dir, 1)?;
            recorder.since_check = 0;
        }
        recorder
            .writer
            .write_all(&bytes)
            .and_then(|()| recorder.writer.write_all(b"\n"))
            .map_err(|e| e.to_string())?;
        recorder.since_check += bytes.len() as u64 + 1;
        if n.tick() % 10000 == 0 {
            recorder.writer.flush().map_err(|e| e.to_string())?;
            quota(&self.dir, 2)?;
            checkpoint::save_version(&recorder.snapshots, s, MAX_FILE, VERSION)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    pub fn autosave(&mut self) -> Result<(), String> {
        if self.dirty && self.last_save.elapsed() >= Duration::from_secs(30) {
            self.save()?;
        }
        Ok(())
    }
    fn offspring(&mut self, penalize: bool) -> Result<(), String> {
        if self.running || self.saved.agent.world().vitals().alive() {
            return Err("Потомок создаётся только после гибели агента".into());
        }
        let generation = self
            .saved
            .generation
            .checked_add(1)
            .ok_or("Переполнение поколения")?;
        let age = self.saved.agent.network().tick();
        let contexts = death_context(&self.saved);
        let mut child = initial(42).map_err(|e| format!("{e:?}"))?;
        let mut network = self.saved.agent.network().offspring(
            u64::from(self.saved.initial_topology.map_or(42, |t| t.seed)).wrapping_add(generation),
        );
        let penalty = if penalize {
            death_penalties(&self.saved, &mut network, &contexts)
        } else {
            vec!["Контрольный потомок: без штрафа".into()]
        };
        child.agent = classic::Agent::new(network, child.agent.world().clone());
        child.generation = generation;
        child.experiment = self.saved.experiment;
        child.initial_topology = self.saved.initial_topology;
        child.auto_offspring = self.saved.auto_offspring;
        child.auto_penalty = self.saved.auto_penalty;
        child.renewable = self.saved.renewable;
        child.recording = self.saved.recording;
        child.branch = self.saved.branch.clone();
        let causes: Vec<String> = if contexts.is_empty() {
            vec!["Причина не определена".into()]
        } else {
            contexts.iter().map(|(s, _)| s.to_string()).collect()
        };
        quota(&self.dir, 2)?;
        let relative = self.archive_current(false)?;
        child.parent = Some(Parent {
            generation: self.saved.generation,
            age,
            archive: relative.clone(),
            causes: causes.clone(),
            penalty: penalty.clone(),
        });
        child.events.push_back(format!(
            "0: Поколение {generation}, родитель жил {age} тактов; причина: {}",
            causes.join(", ")
        ));
        for p in &penalty {
            child.events.push_back(format!("0: {p}"));
        }
        child
            .events
            .push_back(format!("0: Архив родителя: {relative}"));
        self.publish_replacement(child, "Потомок сохранён")
    }
    fn archive_current(&self, manual: bool) -> Result<String, String> {
        self.saved.validate()?;
        let age = self.saved.agent.network().tick();
        let lineage = self.dir.join("lineage");
        fs::create_dir_all(&lineage).map_err(|e| e.to_string())?;
        let (archive, label) = (1u64..)
            .find_map(|i| {
                let prefix = if self.saved.experiment == 0 {
                    String::new()
                } else {
                    format!("experiment-{:06}-", self.saved.experiment)
                };
                let kind = if manual { "manual-" } else { "" };
                let label = format!(
                    "{prefix}{kind}generation-{:06}-age-{age}-{i}",
                    self.saved.generation
                );
                let dir = lineage.join(&label);
                match fs::create_dir(&dir) {
                    Ok(()) => Some(Ok((dir, label))),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                    Err(e) => Some(Err(e.to_string())),
                }
            })
            .expect("unbounded archive IDs")?;
        checkpoint::save_version(&archive, &self.saved, MAX_FILE, VERSION)
            .map_err(|e| e.to_string())?;
        Ok(format!("lineage/{label}"))
    }
    fn publish_replacement(&mut self, next: Saved, label: &str) -> Result<(), String> {
        next.validate()?;
        self.flush_trace()?;
        self.trace = None;
        let path = checkpoint::save_version(&self.dir, &next, MAX_FILE, VERSION)
            .map_err(|e| e.to_string())?;
        self.saved = next;
        self.running = false;
        self.dirty = false;
        self.last_save = Instant::now();
        self.status = format!(
            "{label}: {}",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        match checkpoint::entries(&self.dir) {
            Ok(files) => {
                for (_, old) in files.iter().take(files.len().saturating_sub(KEEP)) {
                    if let Err(e) = fs::remove_file(old) {
                        self.status = format!("{label}; ошибка ротации: {e}");
                        break;
                    }
                }
            }
            Err(e) => self.status = format!("{label}; ошибка ротации: {e}"),
        }
        Ok(())
    }
    fn next_experiment(&self) -> Result<u64, String> {
        let mut max = self.saved.experiment;
        if let Some(rows) = self.archives()?.as_array() {
            for row in rows {
                max = max.max(row["experiment"].as_u64().unwrap_or(0));
            }
        }
        max.checked_add(1)
            .ok_or("Переполнение номера эксперимента".into())
    }
    fn restart(
        &mut self,
        topology: InitialTopology,
        options: Option<ExperimentOptions>,
    ) -> Result<(), String> {
        if self.running {
            return Err("Сначала пауза".into());
        }
        let mut fresh = initial_with_topology(topology, u64::from(topology.seed))?;
        fresh.experiment = self.next_experiment()?;
        let mut c = fresh.agent.network().config();
        c.balanced_attention = self.saved.agent.network().config().balanced_attention;
        c.outcome_learning = self.saved.agent.network().config().outcome_learning;
        c.planning = self.saved.agent.network().config().planning;
        c.planning_assistance = self.saved.agent.network().config().planning_assistance;
        c.plasticity = self.saved.agent.network().config().plasticity;
        fresh.agent.set_config(c).map_err(|e| format!("{e:?}"))?;
        fresh.auto_offspring = self.saved.auto_offspring;
        fresh.auto_penalty = self.saved.auto_penalty;
        fresh.renewable = self.saved.renewable;
        fresh.recording = self.saved.recording;
        if let Some(o) = options {
            o.apply(&mut fresh)?;
        }

        fresh.validate()?;
        quota(&self.dir, 2)?;
        self.flush_trace()?;
        let archive = self.archive_current(true)?;
        fresh.events.push_back(format!("0: Новый эксперимент {}; моделей {}, резерв {}, лимит связей {}, seed {}; предыдущий агент: {archive}",fresh.experiment,topology.models,topology.reserve,topology.max_edges,topology.seed));
        self.publish_replacement(fresh, "Новый эксперимент сохранён")?;
        if let Some(o) = options {
            self.speed = o.speed;
        }
        Ok(())
    }
    fn fork(
        &mut self,
        id: &str,
        newborn: bool,
        options: Option<ExperimentOptions>,
    ) -> Result<(), String> {
        if self.running {
            return Err("Сначала пауза".into());
        }
        let source = self.archive_saved(id)?;
        if !newborn && !source.agent.world().vitals().alive() {
            return Err(
                "Мёртвого агента можно использовать только для рождения новой ветки".into(),
            );
        }
        let mut next = if newborn {
            let mut s = initial(42).map_err(|e| format!("{e:?}"))?;
            let seed = u64::from(source.initial_topology.map_or(42, |t| t.seed));
            s.agent = classic::Agent::new(
                source.agent.network().offspring(seed),
                s.agent.world().clone(),
            );
            s.initial_topology = source.initial_topology;
            s.auto_offspring = source.auto_offspring;
            s.auto_penalty = source.auto_penalty;
            s.renewable = source.renewable;
            s.recording = source.recording;
            s
        } else {
            source.clone()
        };
        next.experiment = self.next_experiment()?;
        next.branch = Some(BranchSource {
            archive: format!("lineage/{id}"),
            experiment: source.experiment,
            generation: source.generation,
            tick: source.agent.network().tick(),
            newborn,
        });
        if let Some(o) = options {
            o.apply(&mut next)?;
        }
        if next.events.len() >= 100 {
            next.events.pop_front();
        }
        next.events.push_back(format!(
            "{}: Ветка эксперимента {} из {id}; новорождённый: {newborn}",
            next.agent.network().tick(),
            next.experiment
        ));
        next.validate()?;
        quota(&self.dir, 2)?;
        self.flush_trace()?;
        self.archive_current(true)?;
        self.publish_replacement(next, "Ветка сохранена")?;
        if let Some(o) = options {
            self.speed = o.speed;
        }
        Ok(())
    }
    fn expand(&mut self, total: usize, max_edges: usize) -> Result<(), String> {
        if self.running {
            return Err("Сначала пауза".into());
        }
        if total > MAX_NODES
            || max_edges > MAX_EDGES
            || total < self.saved.agent.network().nodes().len()
            || max_edges < self.saved.agent.network().edges().len()
        {
            return Err("Недопустимый размер сети или лимит связей".into());
        }
        // Persist both the pre-intervention and replacement state, without changing the generation.
        quota(&self.dir, 2)?;
        self.save()?;
        let mut next = self.saved.clone();
        let before = next.agent.network().nodes().len();
        next.agent
            .expand(total, max_edges)
            .map_err(|e| format!("{e:?}"))?;
        if next.events.len() >= 100 {
            next.events.pop_front();
        }
        next.events.push_back(format!(
            "{}: Вмешательство: резерв +{}, узлов {}, лимит связей {}",
            next.agent.network().tick(),
            total - before,
            total,
            max_edges
        ));
        self.publish_replacement(next, "Размер сети изменён")
    }
    pub fn command(&mut self, cmd: Command) -> Result<bool, String> {
        let audit = if self.trace.is_some()
            && matches!(
                cmd,
                Command::Learning { .. }
                    | Command::Tile { .. }
                    | Command::Attention { .. }
                    | Command::OutcomeLearning { .. }
                    | Command::Planning { .. }
                    | Command::Assistance { .. }
                    | Command::AutoOffspring { .. }
                    | Command::Renewable { .. }
                    | Command::Speed { .. }
            ) {
            Some(serde_json::to_value(&cmd).map_err(|e| e.to_string())?)
        } else {
            None
        };
        match cmd {
            Command::Run => {
                if !self.saved.agent.world().vitals().alive() {
                    if self.saved.auto_offspring {
                        self.offspring(self.saved.auto_penalty)?;
                    } else {
                        return Err("Агент погиб".into());
                    }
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
            Command::Attention { balanced } => {
                if self.running {
                    return Err("Сначала пауза".into());
                }
                self.save()?;
                let mut c = self.saved.agent.network().config();
                c.balanced_attention = balanced;
                self.saved
                    .agent
                    .set_config(c)
                    .map_err(|e| format!("{e:?}"))?;
                self.event(format!(
                    "Вмешательство: режим СУТ = {}",
                    if balanced { "C1" } else { "C0" }
                ));
                self.dirty = true;
                self.save()?;
            }
            Command::OutcomeLearning { enabled } => {
                if self.running {
                    return Err("Сначала пауза".into());
                }
                self.save()?;
                let mut c = self.saved.agent.network().config();
                c.outcome_learning = enabled;
                self.saved
                    .agent
                    .set_config(c)
                    .map_err(|e| format!("{e:?}"))?;
                self.event(format!(
                    "Вмешательство: обучение на последствиях C2 = {enabled}"
                ));
                self.dirty = true;
                self.save()?;
            }
            Command::Planning { enabled } => {
                if self.running {
                    return Err("Сначала пауза".into());
                }
                self.save()?;
                let mut c = self.saved.agent.network().config();
                c.planning = enabled;
                self.saved
                    .agent
                    .set_config(c)
                    .map_err(|e| format!("{e:?}"))?;
                self.event(format!("Вмешательство: планировщик P0 = {enabled}"));
                self.dirty = true;
                self.save()?;
            }
            Command::Assistance { value } => {
                if self.running {
                    return Err("Сначала пауза".into());
                }
                if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                    return Err("Помощь P0: 0–1".into());
                }
                self.save()?;
                let mut c = self.saved.agent.network().config();
                c.planning_assistance = value;
                self.saved
                    .agent
                    .set_config(c)
                    .map_err(|e| format!("{e:?}"))?;
                self.event(format!("Вмешательство: помощь P0 = {value:.3}"));
                self.dirty = true;
                self.save()?;
            }
            Command::AutoOffspring { enabled, penalize } => {
                self.saved.auto_offspring = enabled;
                self.saved.auto_penalty = penalize;
                self.event(format!("Автопотомок: {enabled}; штраф: {penalize}"));
                self.dirty = true;
                self.save()?;
            }
            Command::Renewable { enabled } => {
                if self.running {
                    return Err("Сначала пауза".into());
                }
                self.save()?;
                self.saved.renewable = enabled;
                self.event(format!("Возобновляемая среда: {enabled}"));
                self.dirty = true;
                self.save()?;
            }
            Command::Expand { total, max_edges } => self.expand(total, max_edges)?,
            Command::Restart {
                models,
                reserve,
                max_edges,
                seed,
                options,
            } => self.restart(
                InitialTopology {
                    models,
                    reserve,
                    max_edges,
                    seed,
                },
                options,
            )?,
            Command::Fork {
                id,
                newborn,
                options,
            } => self.fork(&id, newborn, options)?,
            Command::Recording { enabled } => {
                if self.running {
                    return Err("Сначала пауза".into());
                }
                self.flush_trace()?;
                self.trace = None;
                self.saved.recording = enabled;
                self.event(format!("Подробная трасса: {enabled}"));
                self.dirty = true;
                self.save()?;
            }
            Command::Archive => {
                if self.running {
                    return Err("Сначала пауза".into());
                }
                quota(&self.dir, 1)?;
                self.flush_trace()?;
                let archive = self.archive_current(true)?;
                self.status = format!("Архив сохранён: {archive}");
            }
            Command::Offspring { penalize } => self.offspring(penalize)?,
            Command::Shutdown => {
                self.running = false;
                self.save()?;
                return Ok(true);
            }
        }
        if let Some(command) = audit
            && let Some(trace) = &mut self.trace
        {
            let record = serde_json::json!({"kind":"intervention","experiment":self.saved.experiment,"generation":self.saved.generation,"tick":self.saved.agent.network().tick(),"command":command});
            let result = (|| -> Result<(), String> {
                serde_json::to_writer(&mut trace.writer, &record).map_err(|e| e.to_string())?;
                trace.writer.write_all(b"\n").map_err(|e| e.to_string())?;
                trace.writer.flush().map_err(|e| e.to_string())
            })();
            if let Err(e) = result {
                self.running = false;
                self.status = format!("Вмешательство выполнено, ошибка записи трассы: {e}");
                return Err(self.status.clone());
            }
        }
        Ok(false)
    }
    pub fn archives(&self) -> Result<serde_json::Value, String> {
        let root = self.dir.join("lineage");
        let mut rows = Vec::new();
        if !root.exists() {
            return Ok(serde_json::json!([]));
        }
        for e in fs::read_dir(root).map_err(|e| e.to_string())? {
            let e = e.map_err(|e| e.to_string())?;
            if !e.file_type().map_err(|e| e.to_string())?.is_dir() {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some((experiment, generation, age, manual)) = archive_label(&name)
                && !checkpoint::entries(&e.path())
                    .map_err(|e| e.to_string())?
                    .is_empty()
            {
                rows.push((experiment, generation, age, manual, name));
            }
        }
        rows.sort_by(|a, b| b.cmp(a));
        Ok(serde_json::json!(rows.into_iter().map(|(experiment,generation,age,manual,id)|serde_json::json!({"experiment":experiment,"generation":generation,"age":age,"manual":manual,"id":id})).collect::<Vec<_>>()))
    }
    fn archive_saved(&self, id: &str) -> Result<Saved, String> {
        if archive_label(id).is_none() {
            return Err("Неверный ID архива".into());
        }
        let dir = self.dir.join("lineage").join(id);
        if !fs::symlink_metadata(&dir)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_dir()
        {
            return Err("Архив не найден".into());
        }
        for (_, path) in checkpoint::entries(&dir)
            .map_err(|e| e.to_string())?
            .into_iter()
            .rev()
        {
            if !fs::symlink_metadata(&path)
                .map_err(|e| e.to_string())?
                .file_type()
                .is_file()
            {
                continue;
            }
            let saved: Saved =
                checkpoint::load_version(&path, MAX_FILE, VERSION).map_err(|e| e.to_string())?;
            saved.validate()?;
            return Ok(saved);
        }
        Err("Архив пуст".into())
    }
    pub fn archive(&self, id: &str) -> Result<serde_json::Value, String> {
        let saved = self.archive_saved(id)?;
        Ok(state_json(
            &saved,
            false,
            0,
            false,
            "Архив · только чтение",
            true,
        ))
    }
    pub fn export_agent(&self, id: Option<&str>) -> Result<serde_json::Value, String> {
        let archived;
        let s = if let Some(id) = id {
            archived = self.archive_saved(id)?;
            &archived
        } else {
            &self.saved
        };
        Ok(
            serde_json::json!({"format":"mod2026-agent-v1","software":env!("CARGO_PKG_VERSION"),"checkpoint_version":VERSION,
            "source":id,"summary":summary_json(s),"state":s}),
        )
    }
    /// Consistent export at a paused tick boundary. Streams one record at a time.
    pub fn export(
        &mut self,
        summary: bool,
        current_experiment: bool,
    ) -> Result<ExportReader, String> {
        if self.running {
            return Err("Для согласованной выгрузки сначала поставьте эксперимент на паузу".into());
        }
        self.flush_trace()?;
        let filter = current_experiment.then_some(self.saved.experiment);
        let mut items = VecDeque::new();
        items.push_back(ExportItem::Record(serde_json::json!({"kind":"manifest","format":"mod2026-research-jsonl-v1",
            "software":env!("CARGO_PKG_VERSION"),"checkpoint_version":VERSION,"summary_only":summary,"experiment_filter":filter,
            "current_experiment":self.saved.experiment,"current_generation":self.saved.generation,"current_tick":self.saved.agent.network().tick(),"current_speed":self.speed,
            "trace_limit":TRACE_LIMIT,"history_limit":300,"event_limit":100,"trace_note":"Per-tick trace starts only when enabled. Segments may overlap after rollback. Past discarded records cannot be recovered.",
            "action_order":Action::ALL,"world_rules":{"size":[24,24],"energy_per_tick":2,"extra_energy_per_move":2,"water_per_tick":3,"stamina_per_move":5,"food_sites":FOOD_SITES}})));
        items.push_back(ExportItem::Record(export_record(
            "current",
            None,
            &self.saved,
            summary,
        )));
        let rows = self.archives()?;
        if let Some(rows) = rows.as_array() {
            for row in rows {
                if filter.is_some_and(|id| row["experiment"].as_u64() != Some(id)) {
                    continue;
                }
                let id = row["id"].as_str().ok_or("Недопустимый ID")?;
                let dir = self.dir.join("lineage").join(id);
                let mut entries = checkpoint::entries(&dir).map_err(|e| e.to_string())?;
                if summary {
                    if let Some((_, path)) = entries.pop() {
                        items.push_back(ExportItem::Snapshot {
                            kind: "archive",
                            id: id.to_owned(),
                            path,
                            summary: true,
                            filter,
                        });
                    }
                } else {
                    for (_, path) in entries {
                        let key = format!(
                            "{id}/{}",
                            path.file_name().unwrap_or_default().to_string_lossy()
                        );
                        items.push_back(ExportItem::Snapshot {
                            kind: "archive",
                            id: key,
                            path,
                            summary: false,
                            filter,
                        });
                    }
                }
            }
        }
        if !summary {
            for (_, path) in checkpoint::entries(&self.dir).map_err(|e| e.to_string())? {
                let id = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                items.push_back(ExportItem::Snapshot {
                    kind: "checkpoint",
                    id,
                    path,
                    summary: false,
                    filter,
                });
            }
            let trace = self.dir.join("trace");
            if trace.exists() {
                let mut files = Vec::new();
                for e in fs::read_dir(trace).map_err(|e| e.to_string())? {
                    let e = e.map_err(|e| e.to_string())?;
                    let file_type = e.file_type().map_err(|e| e.to_string())?;
                    let id = e.file_name().to_string_lossy().into_owned();
                    let Some(experiment) = id
                        .strip_prefix('e')
                        .and_then(|s| s.split_once("-g"))
                        .and_then(|(e, _)| e.parse::<u64>().ok())
                    else {
                        continue;
                    };
                    if filter.is_some_and(|f| f != experiment) {
                        continue;
                    }
                    if file_type.is_file() && id.ends_with(".jsonl") {
                        files.push((id, e.path()));
                    } else if file_type.is_dir() && id.ends_with(".snapshots") {
                        for (_, path) in
                            checkpoint::entries(&e.path()).map_err(|e| e.to_string())?
                        {
                            let key = format!(
                                "{id}/{}",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            );
                            items.push_back(ExportItem::Snapshot {
                                kind: "research_checkpoint",
                                id: key,
                                path,
                                summary: false,
                                filter,
                            });
                        }
                    }
                }
                files.sort();
                for (id, path) in files {
                    items.push_back(ExportItem::Trace { id, path });
                }
            }
        }
        Ok(ExportReader {
            items,
            buffer: Cursor::new(Vec::new()),
            trace: None,
            records: 0,
            errors: 0,
            finished: false,
        })
    }
    pub fn state(&self) -> serde_json::Value {
        state_json(
            &self.saved,
            self.running,
            self.speed,
            self.dirty,
            &self.status,
            false,
        )
    }
}
fn summary_json(s: &Saved) -> serde_json::Value {
    let n = s.agent.network();
    let w = s.agent.world();
    let roles = n.nodes().iter().fold([0usize; 5], |mut counts, node| {
        counts[match node.role {
            Role::Receptor(_) => 0,
            Role::Motivation(_) => 1,
            Role::Association => 2,
            Role::Effector(_) => 3,
            Role::Reserve => 4,
        }] += 1;
        counts
    });
    let stats=s.stats.as_ref().map(|t|serde_json::json!({"from_tick":t.from_tick,"attempts":t.attempts,"successes":t.successes,
        "thought_ticks":t.thought_ticks,"food":t.food,"water":t.water,"moves":t.moves,"visited_cells":t.visits.iter().filter(|&&v|v>0).count()}));
    let planner = s.agent.planner().map(|p| {
        serde_json::json!({"matched":p.matched,"deferred":p.deferred,"failed":p.failed,
        "known_cells":p.memory.iter().filter(|t|t.is_some()).count(),"goal":p.goal,"plan":p.plan})
    });
    serde_json::json!({"experiment":s.experiment,"generation":s.generation,"tick":n.tick(),"alive":w.vitals().alive(),
        "vitals":w.vitals(),"position":w.position(),"nodes":n.nodes().len(),"role_counts":roles,
        "role_order":["receptor","motivation","association","effector","reserve"],
        "edges":n.edges().len(),"positive_edges":n.edges().iter().filter(|e|e.weight>0.0).count(),
        "negative_edges":n.edges().iter().filter(|e|e.weight<0.0).count(),
        "config":n.config(),"initial_topology":s.initial_topology,"parent":s.parent,"branch":s.branch,
        "renewable":s.renewable,"auto_offspring":s.auto_offspring,"auto_penalty":s.auto_penalty,
        "recording":s.recording,"stats":stats,"planner":planner,"death_causes":death_context(s).iter().map(|(r,_)|*r).collect::<Vec<_>>(),
        "coverage":{"history_first":s.history.front().map(|v|v.tick),"history_last":s.history.back().map(|v|v.tick),
        "decisions_first":s.decisions.front().map(|v|v.tick),"decisions_last":s.decisions.back().map(|v|v.tick),"events":s.events.len()}})
}
fn export_record(kind: &str, id: Option<&str>, s: &Saved, summary: bool) -> serde_json::Value {
    let mut row = serde_json::json!({"kind":kind,"id":id,"summary":summary_json(s)});
    if !summary {
        row["state"] = serde_json::to_value(s).expect("validated serializable state");
    }
    row
}
enum ExportItem {
    Record(serde_json::Value),
    Snapshot {
        kind: &'static str,
        id: String,
        path: PathBuf,
        summary: bool,
        filter: Option<u64>,
    },
    Trace {
        id: String,
        path: PathBuf,
    },
}
pub struct ExportReader {
    items: VecDeque<ExportItem>,
    buffer: Cursor<Vec<u8>>,
    trace: Option<(String, BufReader<fs::File>)>,
    records: u64,
    errors: u64,
    finished: bool,
}
impl ExportReader {
    fn error(&mut self, id: &str, e: impl std::fmt::Display) -> serde_json::Value {
        self.errors += 1;
        serde_json::json!({"kind":"error","id":id,"message":e.to_string()})
    }
    fn next_record(&mut self) -> Option<serde_json::Value> {
        loop {
            if let Some((id, reader)) = &mut self.trace {
                let mut bytes = Vec::new();
                let result = reader.take(128 * 1024).read_until(b'\n', &mut bytes);
                match result {
                    Ok(0) => {
                        self.trace = None;
                        continue;
                    }
                    Ok(_) if bytes.ends_with(b"\n") => {
                        match serde_json::from_slice::<serde_json::Value>(&bytes) {
                            Ok(mut v) if v.is_object() => {
                                v["segment"] = serde_json::json!(id);
                                return Some(v);
                            }
                            _ => {
                                let id = id.clone();
                                return Some(self.error(&id, "Некорректная запись трассы"));
                            }
                        }
                    }
                    Ok(_) => {
                        let id = id.clone();
                        self.trace = None;
                        return Some(
                            self.error(&id, "Незавершённая или слишком длинная строка трассы"),
                        );
                    }
                    Err(e) => {
                        let id = id.clone();
                        self.trace = None;
                        return Some(self.error(&id, e));
                    }
                }
            }
            match self.items.pop_front() {
                Some(ExportItem::Record(v)) => return Some(v),
                Some(ExportItem::Snapshot {
                    kind,
                    id,
                    path,
                    summary,
                    filter,
                }) => {
                    let result = (|| -> Result<Saved, String> {
                        if !fs::symlink_metadata(&path)
                            .map_err(|e| e.to_string())?
                            .file_type()
                            .is_file()
                        {
                            return Err("Не обычный файл".into());
                        }
                        let s: Saved = checkpoint::load_version(&path, MAX_FILE, VERSION)
                            .map_err(|e| e.to_string())?;
                        s.validate()?;
                        Ok(s)
                    })();
                    match result {
                        Ok(s) if filter.is_none_or(|f| s.experiment == f) => {
                            return Some(export_record(kind, Some(&id), &s, summary));
                        }
                        Ok(_) => continue,
                        Err(e) => return Some(self.error(&id, e)),
                    }
                }
                Some(ExportItem::Trace { id, path }) => match fs::File::open(path) {
                    Ok(f) => {
                        self.trace = Some((id, BufReader::new(f)));
                        continue;
                    }
                    Err(e) => return Some(self.error(&id, e)),
                },
                None if !self.finished => {
                    self.finished = true;
                    return Some(
                        serde_json::json!({"kind":"end","records_before_end":self.records,"errors":self.errors}),
                    );
                }
                None => return None,
            }
        }
    }
}
impl Read for ExportReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let n = self.buffer.read(buf)?;
            if n > 0 {
                return Ok(n);
            }
            let Some(v) = self.next_record() else {
                return Ok(0);
            };
            let mut line = serde_json::to_vec(&v).map_err(std::io::Error::other)?;
            line.push(b'\n');
            self.records += 1;
            self.buffer = Cursor::new(line);
        }
    }
}
fn archive_label(id: &str) -> Option<(u64, u64, u64, bool)> {
    let (experiment, id) = if let Some(s) = id.strip_prefix("experiment-") {
        let (n, rest) = s.split_once('-')?;
        if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        (n.parse::<u64>().ok()?, rest)
    } else {
        (0, id)
    };
    let (manual, id) = if let Some(s) = id.strip_prefix("manual-") {
        (true, s)
    } else {
        (false, id)
    };
    let (generation, rest) = id.strip_prefix("generation-")?.split_once("-age-")?;
    let (age, seq) = rest.split_once('-')?;
    if [generation, age, seq]
        .iter()
        .any(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    seq.parse::<u64>().ok()?;
    Some((
        experiment,
        generation.parse().ok()?,
        age.parse().ok()?,
        manual,
    ))
}
fn state_json(
    saved: &Saved,
    running: bool,
    speed: u32,
    dirty: bool,
    status: &str,
    archived: bool,
) -> serde_json::Value {
    let a = &saved.agent;
    let n = a.network();
    let w = a.world();
    serde_json::json!({"tick":n.tick(),"running":running,"speed":speed,"status":status,
        "nodes":n.nodes(),"edges":n.edges(),"learning":n.config().plasticity,"last":saved.last,
        "dimensions":w.dimensions(),"tiles":w.tiles(),"position":w.position(),"vitals":w.vitals(),
        "history":saved.history,"events":saved.events,"dirty":dirty,
        "balanced_attention":n.config().balanced_attention,"outcome_learning":n.config().outcome_learning,"planning":n.config().planning,"planner":a.planner(),"decisions":saved.decisions,"generation":saved.generation,"parent":saved.parent,
        "death_causes":death_context(saved).iter().map(|(s,_)|*s).collect::<Vec<_>>(),
        "stats":saved.stats,"auto_offspring":saved.auto_offspring,"auto_penalty":saved.auto_penalty,
        "renewable":saved.renewable,"archived":archived,"experiment":saved.experiment,"initial_topology":saved.initial_topology,
        "recording":saved.recording,"branch":saved.branch,"config":n.config(),"max_edges":n.config().max_edges,"max_nodes":MAX_NODES,"max_edge_limit":MAX_EDGES})
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Run,
    Pause,
    Step,
    Speed {
        value: u32,
    },
    Save,
    Learning {
        enabled: bool,
    },
    Tile {
        x: usize,
        y: usize,
        tile: Tile,
    },
    Attention {
        balanced: bool,
    },
    OutcomeLearning {
        enabled: bool,
    },
    Planning {
        enabled: bool,
    },
    Assistance {
        value: f64,
    },
    AutoOffspring {
        enabled: bool,
        penalize: bool,
    },
    Renewable {
        enabled: bool,
    },
    Expand {
        total: usize,
        max_edges: usize,
    },
    Restart {
        models: usize,
        reserve: usize,
        max_edges: usize,
        seed: u32,
        #[serde(default)]
        options: Option<ExperimentOptions>,
    },
    Fork {
        id: String,
        newborn: bool,
        #[serde(default)]
        options: Option<ExperimentOptions>,
    },
    Recording {
        enabled: bool,
    },
    Archive,
    Offspring {
        penalize: bool,
    },
    Shutdown,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn research_export_and_forks_keep_source_immutable() {
        let dir = std::env::temp_dir().join(format!(
            "mod2026-research-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut lab = Lab::open(&dir).unwrap();
        lab.command(Command::Recording { enabled: true }).unwrap();
        lab.command(Command::Planning { enabled: true }).unwrap();
        for _ in 0..15 {
            lab.step().unwrap();
        }
        lab.command(Command::Assistance { value: 0.5 }).unwrap();
        for _ in 0..5 {
            lab.step().unwrap();
        }
        lab.command(Command::Archive).unwrap();
        let rows = lab.archives().unwrap();
        let id = rows[0]["id"].as_str().unwrap().to_owned();
        let source = lab.archive_saved(&id).unwrap();
        let exported = lab.export_agent(Some(&id)).unwrap();
        assert_eq!(exported["state"], serde_json::to_value(&source).unwrap());
        let parse = |reader: ExportReader| {
            BufReader::new(reader)
                .lines()
                .map(|l| serde_json::from_str::<serde_json::Value>(&l.unwrap()).unwrap())
                .collect::<Vec<_>>()
        };
        let summary = parse(lab.export(true, false).unwrap());
        assert_eq!(summary[0]["kind"], "manifest");
        assert_eq!(summary.last().unwrap()["errors"], 0);
        assert!(summary.iter().any(|r| r["kind"] == "archive"
            && r["summary"]["tick"] == 20
            && r.get("state").is_none()));
        let full = parse(lab.export(false, false).unwrap());
        assert_eq!(full.last().unwrap()["errors"], 0);
        assert_eq!(full.iter().filter(|r| r["kind"] == "tick").count(), 20);
        assert_eq!(
            full.iter().filter(|r| r["kind"] == "intervention").count(),
            1
        );
        assert!(
            full.iter()
                .any(|r| r["kind"] == "research_checkpoint" && r["summary"]["tick"] == 0)
        );
        assert!(full.iter().any(
            |r| r["kind"] == "archive" && r["state"] == serde_json::to_value(&source).unwrap()
        ));
        lab.command(Command::Fork {
            id: id.clone(),
            newborn: false,
            options: None,
        })
        .unwrap();
        assert_eq!(lab.saved.agent, source.agent);
        assert_eq!(lab.saved.stats, source.stats);
        assert_eq!(lab.saved.experiment, 1);
        assert_eq!(lab.saved.branch.as_ref().unwrap().tick, 20);
        assert_eq!(lab.archive_saved(&id).unwrap(), source);
        let mut expected = source.agent.clone();
        let expected_tick = expected.advance().unwrap();
        lab.step().unwrap();
        assert_eq!(lab.saved.last.as_ref().unwrap(), &expected_tick);
        let current = parse(lab.export(false, true).unwrap());
        assert!(
            current
                .iter()
                .filter(|r| r["kind"] == "tick")
                .all(|r| r["experiment"] == 1)
        );
        assert_eq!(current.iter().filter(|r| r["kind"] == "tick").count(), 1);
        let opts = ExperimentOptions {
            planning: true,
            planning_assistance: 0.0,
            balanced_attention: true,
            outcome_learning: true,
            plasticity: false,
            renewable: true,
            auto_offspring: false,
            auto_penalty: false,
            recording: false,
            speed: 123,
        };
        lab.command(Command::Fork {
            id: id.clone(),
            newborn: true,
            options: Some(opts),
        })
        .unwrap();
        assert_eq!(lab.saved.agent.network().tick(), 0);
        assert_eq!(lab.saved.agent.world().vitals().health, 1000);
        assert_eq!(lab.saved.agent.network().config().planning_assistance, 0.0);
        assert!(!lab.saved.agent.network().config().plasticity);
        assert!(lab.saved.renewable);
        assert_eq!(lab.speed(), 123);
        assert_eq!(lab.saved.experiment, 2);
        assert_eq!(lab.archive_saved(&id).unwrap(), source);
        assert_eq!(Lab::open(&dir).unwrap().saved, lab.saved);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn planner_diagnostic() {
        let root = std::env::temp_dir().join(format!(
            "mod2026-planner-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        for seed in [42, 43, 44] {
            for planning in [false, true] {
                let dir = root.join(format!("{seed}-{planning}"));
                let mut lab = Lab::open(&dir).unwrap();
                lab.saved = initial(seed).unwrap();
                lab.saved.renewable = true;
                let mut c = lab.saved.agent.network().config();
                c.balanced_attention = true;
                c.outcome_learning = true;
                c.planning = planning;
                lab.saved.agent.set_config(c).unwrap();
                for _ in 0..1200 {
                    if !lab.saved.agent.world().vitals().alive() {
                        break;
                    }
                    lab.step().unwrap();
                }
                let s = &lab.saved;
                let stats = s.stats.as_ref().unwrap();
                let p = s.agent.planner();
                println!(
                    "P0={planning} seed {seed}: age={} moves={} food={} water={} matched={} deferred={} failed={} vitals={:?}",
                    s.agent.network().tick(),
                    stats.moves,
                    stats.food,
                    stats.water,
                    p.map_or(0, |p| p.matched),
                    p.map_or(0, |p| p.deferred),
                    p.map_or(0, |p| p.failed),
                    s.agent.world().vitals()
                );
                if planning {
                    assert_eq!(s.agent.network().tick(), 1200);
                    assert!(s.agent.world().vitals().alive());
                    assert!(stats.moves > 0 && stats.water > 0 && stats.food > 0);
                }
                s.validate().unwrap();
                assert!(s.decisions.len() <= TRACE_LIMIT);
                let mut b: Saved = serde_json::from_slice(&serde_json::to_vec(s).unwrap()).unwrap();
                assert_eq!(*s, b);
                if s.agent.world().vitals().alive() {
                    let mut a = s.agent.clone();
                    assert_eq!(a.advance(), b.agent.advance());
                }
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn retrospective_uses_history_when_last_winner_is_receptor() {
        let mut s = initial(42).unwrap();
        let mut c = s.agent.network().config();
        c.outcome_learning = true;
        s.agent.set_config(c).unwrap();
        let t = s.agent.advance().unwrap();
        assert!(
            t.transition
                .selected
                .is_some_and(|id| matches!(s.agent.network().nodes()[id].role, Role::Receptor(_)))
        );
        s.last = Some(t);
        let mut n = s.agent.network().offspring(43);
        // Existing Wait effector, critical dehydration. Last decision is a receptor.
        s.decisions.push_back(Decision {
            tick: 1,
            selected: Some(30),
            intention: None,
            action: Action::Wait,
            effect: Effect::Waited,
            before: Vitals {
                hydration: 100,
                ..Vitals::FULL
            },
            after: Vitals {
                hydration: 97,
                ..Vitals::FULL
            },
            position: Position { x: 12, y: 12 },
            hazard: false,
        });
        let notes = death_penalties(
            &s,
            &mut n,
            &[("Обезвоживание", Role::Motivation(Need::Water))],
        );
        assert!(
            notes
                .iter()
                .any(|s| s.contains("→ #30") && s.contains("1 тактов ожидания"))
        );
        assert!(
            n.edges()
                .iter()
                .any(|e| e.from == 27 && e.to == 30 && e.weight < 0.0)
        );
    }
    #[test]
    fn initial_topology_is_seeded_connected_and_bounded() {
        let topology = InitialTopology {
            models: 400,
            reserve: 600,
            max_edges: 6000,
            seed: 42,
        };
        let a = initial_with_topology(topology, 42).unwrap();
        let b = initial_with_topology(topology, 42).unwrap();
        assert_eq!(a, b);
        let n = a.agent.network();
        assert_eq!(n.nodes().len(), 1000);
        assert_eq!(
            n.nodes()
                .iter()
                .filter(|n| n.role == Role::Association)
                .count(),
            362
        );
        assert_eq!(
            n.nodes().iter().filter(|n| n.role == Role::Reserve).count(),
            600
        );
        assert_eq!(n.edges().len(), 1473);
        for id in 38..400 {
            assert!(n.edges().iter().any(|e| e.to == id));
            assert!(n.edges().iter().any(|e| e.from == id));
        }
        let other = initial_with_topology(
            InitialTopology {
                seed: 43,
                ..topology
            },
            43,
        )
        .unwrap();
        assert_ne!(n.edges(), other.agent.network().edges());
        assert!(
            initial_with_topology(
                InitialTopology {
                    max_edges: 100,
                    ..topology
                },
                42
            )
            .is_err()
        );
        assert!(
            initial_with_topology(
                InitialTopology {
                    reserve: 4096,
                    ..topology
                },
                42
            )
            .is_err()
        );
        assert!(
            initial_with_topology(
                InitialTopology {
                    models: 37,
                    ..topology
                },
                42
            )
            .is_err()
        );
    }
    #[test]
    fn archive_restart_and_expansion_preserve_old_agents_and_metadata() {
        let dir = std::env::temp_dir().join(format!(
            "mod2026-restart-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut lab = Lab::open(&dir).unwrap();
        for _ in 0..15 {
            lab.step().unwrap();
        }
        let original = lab.saved.clone();
        lab.command(Command::Archive).unwrap();
        assert_eq!(lab.saved, original);
        let rows = lab.archives().unwrap();
        let id = rows[0]["id"].as_str().unwrap();
        assert_eq!(rows[0]["manual"], true);
        assert_eq!(lab.archive(id).unwrap()["tick"], 15);
        assert_eq!(lab.archive(id).unwrap()["vitals"]["health"], 1000);
        lab.command(Command::Expand {
            total: 800,
            max_edges: 4000,
        })
        .unwrap();
        assert_eq!(lab.saved.agent.network().tick(), 15);
        assert_eq!(
            &lab.saved.agent.network().nodes()[..400],
            original.agent.network().nodes()
        );
        assert_eq!(
            lab.saved.agent.network().edges(),
            original.agent.network().edges()
        );
        assert_eq!(Lab::open(&dir).unwrap().saved, lab.saved);
        let before = lab.saved.clone();
        assert!(
            lab.command(Command::Restart {
                models: 1000,
                reserve: 100,
                max_edges: 25,
                seed: 42,
                options: None
            })
            .is_err()
        );
        assert_eq!(lab.saved, before);
        lab.command(Command::Restart {
            models: 400,
            reserve: 600,
            max_edges: 6000,
            seed: 17,
            options: None,
        })
        .unwrap();
        assert_eq!(lab.saved.experiment, 1);
        assert_eq!(lab.saved.generation, 0);
        assert_eq!(lab.saved.agent.network().tick(), 0);
        assert_eq!(lab.saved.agent.world().vitals().health, 1000);
        assert!(lab.saved.parent.is_none());
        assert_eq!(lab.saved.agent.network().edges().len(), 1473);
        assert_eq!(lab.archives().unwrap().as_array().unwrap().len(), 2);
        assert_eq!(Lab::open(&dir).unwrap().saved, lab.saved);
        lab.command(Command::Restart {
            models: 38,
            reserve: 362,
            max_edges: 2000,
            seed: 42,
            options: None,
        })
        .unwrap();
        assert_eq!(lab.saved.experiment, 2);
        assert_eq!(lab.archives().unwrap()[0]["experiment"], 1);
        assert_eq!(lab.archive(id).unwrap()["tick"], 15);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn maximum_topology_fits_snapshot_budget() {
        let t = InitialTopology {
            models: 4096,
            reserve: 0,
            max_edges: 20000,
            seed: 42,
        };
        let mut s = initial_with_topology(t, 42).unwrap();
        s.agent.advance().unwrap();
        s.validate().unwrap();
        let bytes = serde_json::to_vec(&s).unwrap();
        assert!((bytes.len() as u64) + 52 < MAX_FILE);
        let restored: Saved = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(s, restored);
    }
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
        let parent = lab.saved.clone();
        assert_eq!(death_context(&parent)[0].0, "Обезвоживание");
        lab.command(Command::Offspring { penalize: true }).unwrap();
        assert_eq!(lab.state()["tick"], 0);
        assert_eq!(lab.state()["vitals"]["health"], 1000);
        assert_eq!(lab.state()["generation"], 1);
        assert!(!lab.running());
        let meta = lab.saved.parent.as_ref().unwrap();
        assert_eq!(meta.age, 228);
        assert!(meta.penalty.iter().any(|p| p.contains("→ #38")));
        let archive = Lab::open(&dir.join(&meta.archive)).unwrap();
        assert_eq!(archive.saved, parent);
        let control_dir = dir.join("control");
        fs::create_dir(&control_dir).unwrap();
        checkpoint::save_version(&control_dir, &parent, MAX_FILE, VERSION).unwrap();
        let mut control = Lab::open(&control_dir).unwrap();
        control
            .command(Command::Offspring { penalize: false })
            .unwrap();
        let expected = parent.agent.network().offspring(43);
        assert_eq!(control.saved.agent.network(), &expected);
        let edge = |n: &classic::Network| {
            n.edges()
                .iter()
                .find(|e| e.from == 27 && e.to == 38)
                .map_or(0.0, |e| e.weight)
        };
        assert!(
            (edge(lab.saved.agent.network()) - (edge(&expected) - 0.5).max(-1.0)).abs() < 1e-12
        );
        println!("offspring penalty: {:?}", meta.penalty);

        assert_eq!(Lab::open(&dir).unwrap().saved, lab.saved);
        assert!(lab.command(Command::Offspring { penalize: true }).is_err());
        assert_eq!(
            lab.saved
                .agent
                .network()
                .nodes()
                .iter()
                .filter(|n| n.role == Role::Association)
                .count(),
            parent
                .agent
                .network()
                .nodes()
                .iter()
                .filter(|n| n.role == Role::Association)
                .count()
        );
        assert!(
            lab.saved
                .agent
                .network()
                .nodes()
                .iter()
                .all(|n| n.activity == 0.0 && n.fatigue == 0.0)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn outcome_learning_diagnostic_across_seeds() {
        for seed in [42, 43, 44, 45, 46] {
            let mut s = initial(seed).unwrap();
            let mut c = s.agent.network().config();
            c.balanced_attention = true;
            c.outcome_learning = true;
            s.agent.set_config(c).unwrap();
            let mut stats = Statistics::new(0, s.agent.world().position());
            for _ in 0..1000 {
                if !s.agent.world().vitals().alive() {
                    break;
                }
                let t = s.agent.advance().unwrap();
                stats.record(&t);
            }
            println!(
                "C2 seed {seed}: age={} moves={} food={} water={} failures={} links={}",
                s.agent.network().tick(),
                stats.moves,
                stats.food,
                stats.water,
                stats.attempts.iter().sum::<u64>() - stats.successes.iter().sum::<u64>(),
                s.agent.network().edges().len()
            );
            assert!(s.agent.network().edges().len() <= c.max_edges);
            s.agent.validate_state().unwrap();
            let mut b: Saved = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
            assert_eq!(s, b);
            if s.agent.world().vitals().alive() {
                assert_eq!(s.agent.advance(), b.agent.advance());
            }
        }
    }
    #[test]
    fn compare_attention_variants() {
        for balanced in [false, true] {
            let mut s = initial(42).unwrap();
            let mut config = s.agent.network().config();
            config.balanced_attention = balanced;
            s.agent.set_config(config).unwrap();
            let mut actions = [0usize; 8];
            let mut winners = [0usize; 4];
            let mut drinks = 0;
            for _ in 0..400 {
                if !s.agent.world().vitals().alive() {
                    break;
                }
                let t = s.agent.advance().unwrap();
                actions[t.outcome.action.index()] += 1;
                if let Some(g) = t.transition.group_winner {
                    winners[g] += 1;
                }
                if matches!(t.outcome.effect,crate::world::Effect::Drank(n) if n>0) {
                    drinks += 1;
                }
            }
            println!(
                "balanced={balanced} tick={} vitals={:?} pos={:?} actions={actions:?} winners={winners:?} drinks={drinks}",
                s.agent.network().tick(),
                s.agent.world().vitals(),
                s.agent.world().position()
            );
            if balanced {
                assert!(winners[3] > 0);
            }
        }
    }
    #[test]
    fn balanced_attention_snapshot_replays_and_legacy_defaults() {
        let mut s = initial(42).unwrap();
        let mut c = s.agent.network().config();
        c.balanced_attention = true;
        s.agent.set_config(c).unwrap();
        for _ in 0..15 {
            s.agent.advance().unwrap();
        }
        let bytes = serde_json::to_vec(&s).unwrap();
        let mut b: Saved = serde_json::from_slice(&bytes).unwrap();
        for _ in 0..20 {
            assert_eq!(s.agent.advance(), b.agent.advance());
        }
        assert_eq!(s, b);
        let mut old = serde_json::to_value(initial(42).unwrap()).unwrap();
        old["agent"]["network"]
            .as_object_mut()
            .unwrap()
            .remove("group_fatigue");
        old["agent"]["network"]["config"]
            .as_object_mut()
            .unwrap()
            .remove("balanced_attention");
        let restored: Saved = serde_json::from_value(old).unwrap();
        assert!(!restored.agent.network().config().balanced_attention);
    }

    #[test]
    fn water_underfoot_diagnostic() {
        for balanced in [false, true] {
            let mut s = initial(42).unwrap();
            let mut config = s.agent.network().config();
            config.balanced_attention = balanced;
            s.agent.set_config(config).unwrap();
            s.agent
                .set_tile(Position { x: 12, y: 12 }, Tile::Water)
                .unwrap();
            let mut drinks = 0;
            let mut moves = 0;
            for _ in 0..400 {
                if !s.agent.world().vitals().alive() {
                    break;
                }
                let t = s.agent.advance().unwrap();
                if matches!(t.outcome.effect,crate::world::Effect::Drank(n) if n>0) {
                    drinks += 1;
                }
                if t.outcome.effect == crate::world::Effect::Moved {
                    moves += 1;
                }
            }
            println!(
                "water underfoot balanced={balanced} tick={} vitals={:?} pos={:?} drinks={drinks} moves={moves}",
                s.agent.network().tick(),
                s.agent.world().vitals(),
                s.agent.world().position()
            );
        }
    }
    #[test]
    fn auto_generations_archive_and_resume_without_browser() {
        let dir = std::env::temp_dir().join(format!(
            "mod2026-auto-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut lab = Lab::open(&dir).unwrap();
        lab.command(Command::AutoOffspring {
            enabled: true,
            penalize: true,
        })
        .unwrap();
        lab.command(Command::Run).unwrap();
        for _ in 0..800 {
            if lab.saved.generation >= 2 {
                break;
            }
            lab.step().unwrap();
        }
        assert_eq!(lab.saved.generation, 2);
        assert!(lab.running());
        assert_eq!(lab.saved.agent.network().tick(), 0);
        let rows = lab.archives().unwrap();
        let rows = rows.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for row in rows {
            let snap = lab.archive(row["id"].as_str().unwrap()).unwrap();
            assert_eq!(snap["archived"], true);
            assert_eq!(snap["running"], false);
            assert_eq!(snap["vitals"]["health"], 0);
            let stats = &snap["stats"];
            let attempts = stats["attempts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n.as_u64().unwrap())
                .sum::<u64>();
            assert_eq!(
                attempts + stats["thought_ticks"].as_u64().unwrap(),
                snap["tick"].as_u64().unwrap()
            );
            assert_eq!(
                stats["visits"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|n| n.as_u64().unwrap())
                    .sum::<u64>(),
                snap["tick"].as_u64().unwrap() + 1
            );
        }
        assert!(lab.archive("../").is_err());
        assert_eq!(lab.saved.generation, 2);
        lab.command(Command::Pause).unwrap();
        let restored = Lab::open(&dir).unwrap();
        assert!(restored.saved.auto_offspring);
        assert!(!restored.running());
        assert_eq!(restored.saved, lab.saved);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn legacy_snapshot_marks_missing_stats() {
        let mut value = serde_json::to_value(initial(42).unwrap()).unwrap();
        for field in ["stats", "auto_offspring", "auto_penalty", "renewable"] {
            value.as_object_mut().unwrap().remove(field);
        }
        let s: Saved = serde_json::from_value(value).unwrap();
        assert!(s.stats.is_none());
        assert!(!s.auto_offspring);
        assert!(s.auto_penalty);
        assert!(!s.renewable);
    }
    #[test]
    fn renewable_food_grows_only_in_enabled_mode() {
        let dir = std::env::temp_dir().join(format!(
            "mod2026-renew-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut lab = Lab::open(&dir).unwrap();
        lab.command(Command::Tile {
            x: 4,
            y: 5,
            tile: Tile::Empty,
        })
        .unwrap();
        for _ in 0..10 {
            lab.step().unwrap();
        }
        assert_eq!(lab.saved.agent.world().tiles()[5 * 24 + 4], Tile::Empty);
        lab.command(Command::Renewable { enabled: true }).unwrap();
        for _ in 0..10 {
            lab.step().unwrap();
        }
        assert_eq!(lab.saved.agent.world().tiles()[5 * 24 + 4], Tile::Food(10));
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
