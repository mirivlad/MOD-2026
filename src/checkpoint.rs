//! Versioned, immutable checkpoints. The caller must take them at tick boundaries.
use crate::agent::Agent;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"MOD2026\0";
const VERSION: u32 = 1;
const HEADER: u64 = 52;
pub const DEFAULT_MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug)]
pub enum CheckpointError {
    Io(io::Error),
    Json(serde_json::Error),
    Invalid(&'static str),
    TooLarge,
    Unsupported(u32),
    NoValid(Vec<(PathBuf, String)>),
}
impl From<io::Error> for CheckpointError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<serde_json::Error> for CheckpointError {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}
impl std::fmt::Display for CheckpointError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "checkpoint I/O: {e}"),
            Self::Json(e) => write!(f, "checkpoint state: {e}"),
            Self::Invalid(e) => write!(f, "invalid checkpoint: {e}"),
            Self::TooLarge => write!(f, "checkpoint exceeds configured byte limit"),
            Self::Unsupported(v) => write!(f, "unsupported checkpoint version {v}"),
            Self::NoValid(e) => write!(f, "no valid checkpoint; {} rejected", e.len()),
        }
    }
}
impl std::error::Error for CheckpointError {}

#[derive(Debug)]
pub struct Recovery {
    pub agent: Agent,
    pub path: PathBuf,
    pub rejected: Vec<(PathBuf, String)>,
}

// Stream payload directly to disk, enforcing a byte budget before each write.
struct PayloadWriter<'a> {
    file: BufWriter<&'a mut File>,
    hash: Sha256,
    len: u64,
    limit: u64,
    exceeded: bool,
}
impl Write for PayloadWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() as u64 > self.limit - self.len {
            self.exceeded = true;
            return Err(io::Error::other("checkpoint byte limit"));
        }
        let n = self.file.write(data)?;
        self.hash.update(&data[..n]);
        self.len += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
pub(crate) fn entries(dir: &Path) -> Result<Vec<(u64, PathBuf)>, CheckpointError> {
    let mut list = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(id) = name
            .strip_prefix("checkpoint-")
            .and_then(|s| s.strip_suffix(".mod"))
        else {
            continue;
        };
        if id.len() != 20 || !id.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Ok(id) = id.parse::<u64>() {
            list.push((id, entry.path()));
        }
    }
    list.sort_unstable_by_key(|e| e.0);
    Ok(list)
}

/// Write a new generation without replacing any previous generation.
/// Requires a local filesystem supporting hard links (e.g. NTFS, ext4).
/// A competing writer can fail safely; no existing checkpoint is overwritten.
pub fn save(dir: &Path, agent: &Agent, max_bytes: u64) -> Result<PathBuf, CheckpointError> {
    agent
        .validate_state()
        .map_err(|_| CheckpointError::Invalid("agent state"))?;
    save_version(dir, agent, max_bytes, VERSION)
}
pub(crate) fn save_version<T: serde::Serialize>(
    dir: &Path,
    agent: &T,
    max_bytes: u64,
    version: u32,
) -> Result<PathBuf, CheckpointError> {
    use std::io::{Seek, SeekFrom};
    if max_bytes < HEADER {
        return Err(CheckpointError::TooLarge);
    }
    fs::create_dir_all(dir)?;
    let mut id = entries(dir)?.last().map_or(Ok(1), |e| {
        e.0.checked_add(1)
            .ok_or(CheckpointError::Invalid("generation overflow"))
    })?;
    let (temp, final_path, mut file) = loop {
        let temp = dir.join(format!("checkpoint-{id:020}.tmp"));
        let dest = dir.join(format!("checkpoint-{id:020}.mod"));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(f) => break (temp, dest, f),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                id = id
                    .checked_add(1)
                    .ok_or(CheckpointError::Invalid("generation overflow"))?;
            }
            Err(e) => return Err(e.into()),
        }
    };
    let written = (|| -> Result<(), CheckpointError> {
        file.write_all(&[0; HEADER as usize])?;
        let (len, hash) = {
            let mut writer = PayloadWriter {
                file: BufWriter::with_capacity(64 * 1024, &mut file),
                hash: Sha256::new(),
                len: 0,
                limit: max_bytes - HEADER,
                exceeded: false,
            };
            let result = serde_json::to_writer(&mut writer, agent);
            if writer.exceeded {
                return Err(CheckpointError::TooLarge);
            }
            result?;
            writer.flush()?;
            (writer.len, writer.hash.finalize())
        };
        file.seek(SeekFrom::Start(0))?;
        file.write_all(MAGIC)?;
        file.write_all(&version.to_le_bytes())?;
        file.write_all(&len.to_le_bytes())?;
        file.write_all(&hash)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    let result = written.and_then(|()| {
        // Atomic publication without replacing a pre-existing name.
        fs::hard_link(&temp, &final_path)?;
        #[cfg(unix)]
        File::open(dir)?.sync_all()?;
        Ok(final_path)
    });
    let _ = fs::remove_file(temp);
    result
}

pub fn load(path: &Path, max_bytes: u64) -> Result<Agent, CheckpointError> {
    load_version(path, max_bytes, VERSION)
}
pub(crate) fn load_version<T: serde::de::DeserializeOwned>(
    path: &Path,
    max_bytes: u64,
    expected_version: u32,
) -> Result<T, CheckpointError> {
    let mut file = File::open(path)?;
    let actual = file.metadata()?.len();
    if actual > max_bytes {
        return Err(CheckpointError::TooLarge);
    }
    if actual < HEADER {
        return Err(CheckpointError::Invalid("truncated header"));
    }
    let mut header = [0u8; HEADER as usize];
    file.read_exact(&mut header)?;
    if &header[..8] != MAGIC {
        return Err(CheckpointError::Invalid("magic"));
    }
    let version = u32::from_le_bytes(header[8..12].try_into().unwrap());
    if version != expected_version {
        return Err(CheckpointError::Unsupported(version));
    }
    let len = u64::from_le_bytes(header[12..20].try_into().unwrap());
    if len != actual - HEADER {
        return Err(CheckpointError::Invalid("length"));
    }
    let capacity = usize::try_from(len).map_err(|_| CheckpointError::TooLarge)?;
    let mut payload = Vec::new();
    payload
        .try_reserve_exact(capacity)
        .map_err(|_| CheckpointError::TooLarge)?;
    file.take(len + 1).read_to_end(&mut payload)?;
    if payload.len() != capacity {
        return Err(CheckpointError::Invalid("payload length"));
    }
    if Sha256::digest(&payload)[..] != header[20..52] {
        return Err(CheckpointError::Invalid("checksum"));
    }
    // Aggregate types validate invariants during deserialization.
    Ok(serde_json::from_slice(&payload)?)
}

/// Recover newest valid generation; report rejected files explicitly.
/// Unknown versions stop recovery rather than silently rolling back a newer format.
pub fn recover(dir: &Path, max_bytes: u64) -> Result<Recovery, CheckpointError> {
    let mut rejected = Vec::new();
    for (_, path) in entries(dir)?.into_iter().rev() {
        match load(&path, max_bytes) {
            Ok(agent) => {
                return Ok(Recovery {
                    agent,
                    path,
                    rejected,
                });
            }
            Err(e @ CheckpointError::Unsupported(_)) => return Err(e),
            Err(e @ CheckpointError::TooLarge) => return Err(e),
            Err(e @ CheckpointError::Io(_)) => return Err(e),
            Err(e) => rejected.push((path, e.to_string())),
        }
    }
    Err(CheckpointError::NoValid(rejected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::Config;
    use crate::world::{Position, Tile, Vitals, World};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "mod2026-test-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn agent() -> Agent {
        let w = World::new(
            3,
            1,
            vec![Tile::Food(1000), Tile::Water, Tile::Empty],
            Position { x: 0, y: 0 },
            Vitals {
                energy: 300,
                hydration: 300,
                ..Vitals::FULL
            },
        )
        .unwrap();
        Agent::new(w, 42, Config::default()).unwrap()
    }
    #[test]
    fn exact_resume_including_pending_learning_and_rng() {
        let d = Temp::new();
        let mut a = agent();
        for _ in 0..15 {
            a.advance().unwrap();
        }
        let path = save(&d.0, &a, DEFAULT_MAX_BYTES).unwrap();
        let mut b = load(&path, DEFAULT_MAX_BYTES).unwrap();
        assert_eq!(a, b);
        for _ in 0..30 {
            if !a.world().vitals().alive() {
                break;
            }
            assert_eq!(a.advance(), b.advance());
        }
        assert_eq!(a, b);
    }
    #[test]
    fn corrupt_latest_falls_back_and_incomplete_is_ignored() {
        let d = Temp::new();
        let mut a = agent();
        let first = save(&d.0, &a, DEFAULT_MAX_BYTES).unwrap();
        let expected = a.clone();
        a.advance().unwrap();
        let second = save(&d.0, &a, DEFAULT_MAX_BYTES).unwrap();
        let mut bytes = fs::read(&second).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        fs::write(&second, bytes).unwrap();
        fs::write(d.0.join("checkpoint-00000000000000000003.tmp"), b"partial").unwrap();
        let r = recover(&d.0, DEFAULT_MAX_BYTES).unwrap();
        assert_eq!(r.agent, expected);
        assert_eq!(r.path, first);
        assert_eq!(r.rejected.len(), 1);
        let third = save(&d.0, &a, DEFAULT_MAX_BYTES).unwrap();
        assert!(third.ends_with("checkpoint-00000000000000000004.mod"));
        assert_eq!(recover(&d.0, DEFAULT_MAX_BYTES).unwrap().agent, a);
    }
    #[test]
    fn budget_failure_preserves_previous_generation() {
        let d = Temp::new();
        let a = agent();
        let first = save(&d.0, &a, DEFAULT_MAX_BYTES).unwrap();
        assert!(matches!(
            save(&d.0, &a, HEADER + 4),
            Err(CheckpointError::TooLarge)
        ));
        assert_eq!(entries(&d.0).unwrap().len(), 1);
        assert_eq!(load(&first, DEFAULT_MAX_BYTES).unwrap(), a);
        assert!(matches!(
            load(&first, HEADER),
            Err(CheckpointError::TooLarge)
        ));
    }
    #[test]
    fn unknown_version_is_not_silently_rolled_back() {
        let d = Temp::new();
        let a = agent();
        save(&d.0, &a, DEFAULT_MAX_BYTES).unwrap();
        let p = save(&d.0, &a, DEFAULT_MAX_BYTES).unwrap();
        let mut bytes = fs::read(&p).unwrap();
        bytes[8..12].copy_from_slice(&2_u32.to_le_bytes());
        fs::write(&p, bytes).unwrap();
        assert!(matches!(
            recover(&d.0, DEFAULT_MAX_BYTES),
            Err(CheckpointError::Unsupported(2))
        ));
    }
    #[test]
    fn invalid_aggregate_rejected_even_with_valid_json() {
        let mut value = serde_json::to_value(agent()).unwrap();
        value["world"]["position"]["x"] = serde_json::json!(999);
        assert!(serde_json::from_value::<Agent>(value).is_err());
        let mut value = serde_json::to_value(agent()).unwrap();
        value["readout"] = serde_json::json!([]);
        assert!(serde_json::from_value::<Agent>(value).is_err());
        let mut value = serde_json::to_value(agent()).unwrap();
        value["network"]["edges"] = serde_json::json!([{"from":999,"to":0,"weight":0.5}]);
        assert!(serde_json::from_value::<Agent>(value).is_err());
    }
}
