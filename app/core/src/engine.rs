//! In-process connection pool, one-time schema initialization cache, and
//! startup recovery registry keyed by canonical `(root, DbKind)`.
use anyhow::Result;
use rusqlite::Connection;
use std::{
    collections::{HashMap, HashSet},
    fs,
    ops::{Deref, DerefMut},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

const MAX_POOL_PER_DB: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DbKind {
    Storage,
    Knowledge,
    Chat,
}

#[derive(Default)]
struct EngineState {
    pools: HashMap<(PathBuf, DbKind), Vec<Connection>>,
    initialized: HashMap<(PathBuf, DbKind), (u64, u64)>,
    recovered_roots: HashSet<PathBuf>,
}

static ENGINE: OnceLock<Mutex<EngineState>> = OnceLock::new();

fn lock_engine() -> std::sync::MutexGuard<'static, EngineState> {
    ENGINE
        .get_or_init(|| Mutex::new(EngineState::default()))
        .lock()
        .unwrap_or_else(|poisoned| {
            let mut guard = poisoned.into_inner();
            guard.pools.clear();
            guard.initialized.clear();
            guard.recovered_roots.clear();
            guard
        })
}

pub(crate) fn canonical_root(root: &Path) -> PathBuf {
    fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}

fn file_identity(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    Some((meta.dev(), meta.ino()))
}

pub(crate) struct PooledConn {
    key: (PathBuf, DbKind),
    conn: Option<Connection>,
    discard: bool,
}

impl PooledConn {
    #[allow(dead_code)]
    pub(crate) fn discard(&mut self) {
        self.discard = true;
    }
}

impl Deref for PooledConn {
    type Target = Connection;
    fn deref(&self) -> &Self::Target {
        self.conn.as_ref().expect("pooled connection already taken")
    }
}

impl DerefMut for PooledConn {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.conn.as_mut().expect("pooled connection already taken")
    }
}

impl Drop for PooledConn {
    fn drop(&mut self) {
        let Some(conn) = self.conn.take() else {
            return;
        };
        if self.discard {
            return;
        }
        // Never return a connection with an open transaction (which would pin WAL snapshots).
        if !conn.is_autocommit() {
            if conn.execute_batch("ROLLBACK;").is_err() || !conn.is_autocommit() {
                return;
            }
        }
        let mut state = lock_engine();
        let pool = state.pools.entry(self.key.clone()).or_default();
        if pool.len() < MAX_POOL_PER_DB {
            pool.push(conn);
        }
    }
}

pub(crate) fn checkout(
    root: &Path,
    kind: DbKind,
    db_path: &Path,
    configure: impl Fn(&Connection) -> Result<()>,
    init: impl FnOnce(&Connection) -> Result<()>,
) -> Result<PooledConn> {
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let key = (canonical_root(root), kind);
    let current_id = file_identity(db_path);

    let (pooled, already_init) = {
        let mut state = lock_engine();
        let cached_id = state.initialized.get(&key).copied();
        if current_id.is_some() && cached_id == current_id {
            let conn = state.pools.get_mut(&key).and_then(|pool| pool.pop());
            (conn, true)
        } else {
            state.pools.remove(&key);
            state.initialized.remove(&key);
            (None, false)
        }
    };

    if let Some(conn) = pooled {
        if conn.is_autocommit() {
            return Ok(PooledConn {
                key,
                conn: Some(conn),
                discard: false,
            });
        }
    }

    let conn = Connection::open(db_path)?;
    configure(&conn)?;
    if !already_init {
        init(&conn)?;
        if let Some(id) = file_identity(db_path) {
            let mut state = lock_engine();
            state.initialized.insert(key.clone(), id);
        }
    }

    Ok(PooledConn {
        key,
        conn: Some(conn),
        discard: false,
    })
}

pub(crate) fn open_cached(
    root: &Path,
    kind: DbKind,
    db_path: &Path,
    configure: impl Fn(&Connection) -> Result<()>,
    init: impl FnOnce(&Connection) -> Result<()>,
) -> Result<Connection> {
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let key = (canonical_root(root), kind);
    let current_id = file_identity(db_path);
    let already_init = {
        let mut state = lock_engine();
        let cached_id = state.initialized.get(&key).copied();
        if current_id.is_some() && cached_id == current_id {
            true
        } else {
            state.pools.remove(&key);
            state.initialized.remove(&key);
            false
        }
    };
    let conn = Connection::open(db_path)?;
    configure(&conn)?;
    if !already_init {
        init(&conn)?;
        if let Some(id) = file_identity(db_path) {
            let mut state = lock_engine();
            state.initialized.insert(key, id);
        }
    }
    Ok(conn)
}

pub(crate) fn is_initialized(root: &Path, kind: DbKind, db_path: &Path) -> bool {
    let Some(id) = file_identity(db_path) else {
        return false;
    };
    let key = (canonical_root(root), kind);
    let state = lock_engine();
    state.initialized.get(&key).copied() == Some(id)
}

pub(crate) fn is_root_recovered(root: &Path) -> bool {
    let key = canonical_root(root);
    lock_engine().recovered_roots.contains(&key)
}

pub(crate) fn mark_root_recovered(root: &Path) {
    let key = canonical_root(root);
    lock_engine().recovered_roots.insert(key);
}

pub(crate) fn purge_root(root: &Path, clear_init: bool) {
    let root_key = canonical_root(root);
    let mut state = lock_engine();
    for kind in [DbKind::Storage, DbKind::Knowledge, DbKind::Chat] {
        let key = (root_key.clone(), kind);
        state.pools.remove(&key);
        if clear_init {
            state.initialized.remove(&key);
        }
    }
    if clear_init {
        state.recovered_roots.remove(&root_key);
    }
}
