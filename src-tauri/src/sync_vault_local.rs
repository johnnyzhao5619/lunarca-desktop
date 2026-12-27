//! 一份打开的库 → 同步引擎的 [`LocalVault`]（ADR-148；TDD-14 §5）。
//!
//! 只依赖 `luna-sync` 与 `luna-vault`，不认识应用状态：网页版端到端的「桌面」
//! （`crates/luna-cloud/examples/web_e2e_seed.rs` 的 `desktop-sync`，TDD-17 §8）把这个文件原样编进去，
//! 跑的就是应用里的这一份。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use luna_sync::core::LocalFile;
use luna_sync::ports::{Expect, LocalError, LocalVault, Staged, WriteOutcome};
use luna_sync::state::SyncState;
use luna_vault::Vault;
use uuid::Uuid;

/// 内容哈希缓存：路径 → （大小，修改时间，哈希）。大小与修改时间都没变就不重读。
pub(crate) type HashCache = Arc<Mutex<HashMap<String, (u64, Option<i64>, String)>>>;

/// 打开的库 → 同步引擎的 [`LocalVault`]。
///
/// 每个操作都核对库代号：一轮进行中用户切了库，后续操作一律失败（引擎整轮中止、什么都不落账），
/// 绝不把这个库的改动写进另一个库。
pub struct VaultLocal {
    pub(crate) vault: Arc<Mutex<Option<Vault>>>,
    pub(crate) generation: Arc<AtomicU64>,
    pub(crate) expected_generation: u64,
    pub(crate) pin_owner: String,
    pub(crate) hashes: HashCache,
    /// 这一轮改过的路径（路径 → 是否删除），一轮结束后统一发 `vault://changed`。
    pub(crate) touched: Mutex<BTreeMap<String, bool>>,
    /// 这一轮扫到的同步范围总字节（账户页「本地」大小，ADR-152）。
    pub(crate) scanned_bytes: Mutex<Option<u64>>,
    /// 本机块缓存（下载到一半的大文件，跨轮、跨重启续传）：应用配置目录下，不进库——库可能
    /// 就在第三方同步盘里，几百 MB 的临时块会被它白白同步一遍。
    pub(crate) chunk_dir: PathBuf,
}

/// 边写边算哈希与大小（拼暂存文件用：写完不必再读一遍）。
struct HashingWriter<W> {
    inner: W,
    hasher: sha2::Sha256,
    size: u64,
}

impl<W: std::io::Write> std::io::Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use sha2::Digest as _;
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.size += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// 块缓存里超过这么久没动的块清掉（下了一半、之后再也用不上的）。
const CHUNK_CACHE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;

pub(crate) fn prune_chunk_cache(dir: &Path, now: i64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_millis()).ok())
            .is_some_and(|ms| now - ms > CHUNK_CACHE_TTL_MS);
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// 块 id 与暂存名都只认我们自己造的形状，绝不拼出一个逃出目录的路径。
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn io_error(op: &str, err: &std::io::Error) -> LocalError {
    LocalError(format!(
        "{op}:io:{:?}:{}",
        err.kind(),
        err.raw_os_error().unwrap_or(0)
    ))
}

/// 本地失败只留「哪一步 + 哪一类」，不留路径与文件名（TDD-12）：中止时打进日志，真机才分得清
/// 是读、写还是钉基线出的错、是权限还是磁盘（2026-10-11 真机：只有一个 `sync_local_io` 无从下手）。
fn local_error(op: &str, err: luna_vault::VaultError) -> LocalError {
    use luna_vault::VaultError as E;
    let kind = match &err {
        E::Io(io) => format!("io:{:?}:{}", io.kind(), io.raw_os_error().unwrap_or(0)),
        E::NotFound(_) => "not_found".to_owned(),
        E::PathEscape(_) => "path_escape".to_owned(),
        E::AlreadyExists(_) => "already_exists".to_owned(),
        E::AtomicPublishUnsupported(_) => "atomic_publish_unsupported".to_owned(),
        E::Decode(_) => "decode".to_owned(),
        _ => "other".to_owned(),
    };
    LocalError(format!("{op}:{kind}"))
}

impl VaultLocal {
    pub(crate) fn with<T>(
        &self,
        op: &str,
        f: impl FnOnce(&Vault) -> Result<T, luna_vault::VaultError>,
    ) -> Result<T, LocalError> {
        if self.generation.load(Ordering::SeqCst) != self.expected_generation {
            return Err(LocalError("vault_switched".into()));
        }
        let guard = self
            .vault
            .lock()
            .map_err(|_| LocalError("vault_poisoned".into()))?;
        let vault = guard
            .as_ref()
            .ok_or_else(|| LocalError("no_vault".into()))?;
        f(vault).map_err(|err| local_error(op, err))
    }

    fn touch(&self, path: &str, deleted: bool) {
        if let Ok(mut touched) = self.touched.lock() {
            touched.insert(path.to_owned(), deleted);
        }
    }

    /// 这一轮改过的路径。
    pub fn take_touched(&self) -> Vec<(String, bool)> {
        self.touched
            .lock()
            .map(|mut t| std::mem::take(&mut *t).into_iter().collect())
            .unwrap_or_default()
    }

    /// 把这个库的仅云端清单交给库对象（文件树与链接解析据此，ADR-156），进出清单的路径记为改过、
    /// 让文件树刷新。
    pub(crate) fn refresh_cloud_only(&self, state: &SyncState) {
        let paths: Vec<String> = state
            .bases()
            .map(|bases| {
                bases
                    .into_iter()
                    .filter(|b| b.cloud_only && !b.deleted)
                    .map(|b| b.path)
                    .collect()
            })
            .unwrap_or_default();
        if let Ok(changed) = self.with("cloud_only", |v| Ok(v.set_sync_cloud_only(paths))) {
            for path in changed {
                self.touch(&path, false);
            }
        }
    }

    fn outcome(done: bool) -> WriteOutcome {
        if done {
            WriteOutcome::Done
        } else {
            WriteOutcome::Changed
        }
    }
}

impl LocalVault for VaultLocal {
    fn vault_id(&self) -> Option<String> {
        self.with("id", |v| Ok(v.id().to_string())).ok()
    }

    fn list(&self) -> Result<Vec<LocalFile>, LocalError> {
        // 库锁里只取库根；整库遍历、逐个 stat 与哈希都在锁外。遍历只读目录项，不碰索引，
        // 而同一把锁挡着改名、删除、取目录树——它们跑在主线程上，等锁就是界面卡住
        // （2026-10-13 真机：开同步后改名删除很慢，同步报错时反而不慢）。
        let root = self.with("list", |v| Ok(v.root().to_path_buf()))?;
        let files = luna_vault::sync_scope_files(&root).map_err(|err| local_error("list", err))?;
        let mut cache = self
            .hashes
            .lock()
            .map_err(|_| LocalError("hash_cache_poisoned".into()))?;
        let mut out = Vec::with_capacity(files.len());
        let now = chrono::Utc::now().timestamp_millis();
        for file in files {
            // 还在写的大文件（正在录的 WAV）：不读不哈希——每轮整份重读几百 MB 只为得到一个
            // 马上又变的哈希；引擎这一轮也不碰它（ADR-156）。
            if luna_sync::policy::is_settling(&file.rel, file.size, file.modified_ms, now) {
                out.push(LocalFile {
                    path: luna_sync_core::path::nfc(&file.rel).into_owned(),
                    content_hash: String::new(),
                    size: file.size,
                    mtime_ms: file.modified_ms,
                    settling: true,
                });
                continue;
            }
            let hash = match cache.get(&file.rel) {
                Some((size, modified, hash))
                    if *size == file.size && *modified == file.modified_ms =>
                {
                    hash.clone()
                }
                // 流式算：几百 MB 的录音不整份进内存。
                _ => match std::fs::File::open(root.join(&file.rel))
                    .and_then(luna_sync_core::hashing::ContentHash::of_reader)
                {
                    Ok(hash) => {
                        let hash = hash.as_str().to_owned();
                        cache.insert(
                            file.rel.clone(),
                            (file.size, file.modified_ms, hash.clone()),
                        );
                        hash
                    }
                    // 列出来之后又没了：这一轮当它不在。
                    Err(_) => continue,
                },
            };
            out.push(LocalFile {
                path: luna_sync_core::path::nfc(&file.rel).into_owned(),
                content_hash: hash,
                size: file.size,
                mtime_ms: file.modified_ms,
                settling: false,
            });
        }
        if let Ok(mut scanned) = self.scanned_bytes.lock() {
            *scanned = Some(out.iter().map(|f| f.size).sum());
        }
        Ok(out)
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, LocalError> {
        // 锁里只解析路径；整份读（录音动辄几十 MB）在锁外。引擎按清单哈希核对读到的字节。
        let abs = self.with("read", |v| v.sync_path(path))?;
        luna_vault::read_sync_file(&abs, path).map_err(|err| local_error("read", err))
    }

    fn absence(&self, path: &str) -> luna_vault::absence::Absence {
        self.with("absence", |v| Ok(v.sync_absence(path)))
            .unwrap_or(luna_vault::absence::Absence::Unknown(
                luna_vault::absence::UnknownAbsence::RootUnavailable,
            ))
    }

    fn open(&self, path: &str) -> Result<Box<dyn std::io::Read + Send>, LocalError> {
        // 锁里只解析路径，读在锁外（同 `read`）。
        let abs = self.with("open", |v| v.sync_path(path))?;
        let file = std::fs::File::open(&abs).map_err(|e| io_error("open", &e))?;
        Ok(Box::new(std::io::BufReader::new(file)))
    }

    fn stage(
        &self,
        fill: &mut dyn FnMut(&mut dyn std::io::Write) -> Result<(), LocalError>,
    ) -> Result<Staged, LocalError> {
        use sha2::Digest as _;
        let dir = self.with("stage", luna_vault::Vault::sync_stage_dir)?;
        let token = format!("sync-{}", Uuid::now_v7().simple());
        let path = dir.join(&token);
        let file = std::fs::File::create(&path).map_err(|e| io_error("stage", &e))?;
        let mut writer = HashingWriter {
            inner: std::io::BufWriter::new(file),
            hasher: sha2::Sha256::new(),
            size: 0,
        };
        let filled = fill(&mut writer).and_then(|()| {
            use std::io::Write as _;
            writer.flush().map_err(|e| io_error("stage", &e))?;
            writer
                .inner
                .get_ref()
                .sync_all()
                .map_err(|e| io_error("stage", &e))
        });
        if let Err(err) = filled {
            let _ = std::fs::remove_file(&path);
            return Err(err);
        }
        let content_hash = format!("{:x}", writer.hasher.finalize());
        Ok(Staged {
            token,
            content_hash,
            size: writer.size,
        })
    }

    fn write_staged_if(
        &self,
        path: &str,
        staged: &Staged,
        expect: &Expect,
    ) -> Result<WriteOutcome, LocalError> {
        if !is_plain_name(&staged.token) {
            return Err(LocalError("staged_token".into()));
        }
        let expected = match expect {
            Expect::Absent => None,
            Expect::Hash(hash) => Some(hash.as_str()),
        };
        let done = self.with("write_staged", |v| {
            let tmp = v.sync_stage_dir()?.join(&staged.token);
            v.sync_write_file_if(path, &tmp, expected)
        })?;
        if done {
            self.touch(path, false);
        }
        Ok(Self::outcome(done))
    }

    fn discard(&self, staged: &Staged) {
        if !is_plain_name(&staged.token) {
            return;
        }
        if let Ok(dir) = self.with("discard", luna_vault::Vault::sync_stage_dir) {
            let _ = std::fs::remove_file(dir.join(&staged.token));
        }
    }

    fn cached_chunk(&self, chunk_id: &str) -> Option<Vec<u8>> {
        is_plain_name(chunk_id)
            .then(|| std::fs::read(self.chunk_dir.join(chunk_id)).ok())
            .flatten()
    }

    fn cache_chunk(&self, chunk_id: &str, plain: &[u8]) -> Result<(), LocalError> {
        if !is_plain_name(chunk_id) {
            return Err(LocalError("chunk_id".into()));
        }
        std::fs::create_dir_all(&self.chunk_dir).map_err(|e| io_error("cache_chunk", &e))?;
        luna_vault::atomic::write_atomic(&self.chunk_dir.join(chunk_id), plain)
            .map_err(|err| local_error("cache_chunk", err))
    }

    fn forget_chunks(&self, chunk_ids: &[String]) {
        for id in chunk_ids.iter().filter(|id| is_plain_name(id)) {
            let _ = std::fs::remove_file(self.chunk_dir.join(id));
        }
    }

    fn write_if(
        &self,
        path: &str,
        bytes: &[u8],
        expect: &Expect,
    ) -> Result<WriteOutcome, LocalError> {
        let expected = match expect {
            Expect::Absent => None,
            Expect::Hash(hash) => Some(hash.as_str()),
        };
        let done = self.with("write", |v| v.sync_write_if(path, bytes, expected))?;
        if done {
            self.touch(path, false);
        }
        Ok(Self::outcome(done))
    }

    fn evict_if(&self, path: &str, expected_hash: &str) -> Result<WriteOutcome, LocalError> {
        let done = self.with("evict", |v| v.sync_evict_if(path, expected_hash))?;
        if done {
            self.touch(path, true);
        }
        Ok(Self::outcome(done))
    }

    fn delete_if(&self, path: &str, expected_hash: &str) -> Result<WriteOutcome, LocalError> {
        let done = self.with("delete", |v| v.sync_delete_if(path, expected_hash))?;
        if done {
            self.touch(path, true);
        }
        Ok(Self::outcome(done))
    }

    fn rename_if(
        &self,
        from: &str,
        to: &str,
        expected_hash: &str,
    ) -> Result<WriteOutcome, LocalError> {
        let done = self.with("rename", |v| v.sync_rename_if(from, to, expected_hash))?;
        if done {
            self.touch(from, true);
            self.touch(to, false);
        }
        Ok(Self::outcome(done))
    }

    fn keep_version(&self, path: &str, content: &[u8]) -> Result<(), LocalError> {
        self.with("keep_version", |v| v.sync_keep_version(path, content))
    }

    fn pin(&self, content: &[u8]) -> Result<String, LocalError> {
        self.with("pin", |v| v.sync_pin(&self.pin_owner, content))
    }

    fn read_pinned(&self, hash: &str) -> Result<Vec<u8>, LocalError> {
        self.with("read_pinned", |v| v.sync_read_pinned(&self.pin_owner, hash))
    }

    fn unpin(&self, hash: &str) -> Result<(), LocalError> {
        self.with("unpin", |v| v.sync_unpin(&self.pin_owner, hash))
    }
}
