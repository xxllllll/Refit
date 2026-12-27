//! Fine-grained concurrency locking primitives per container, Compose stack,
//! detection cycle, and host self-update.
//!
//! Design goals:
//! - Never use a single global lock across independent containers.
//! - Ordinary container / stack updates hold a shared host read lock so
//!   unrelated containers update concurrently without blocking each other.
//! - Host self-updates acquire the exclusive host write lock so no concurrent
//!   container mutations race with replacing Refit itself.
//! - Multi-container stack locks sort container names lexicographically before
//!   acquiring locks to eliminate lock-order deadlocks by construction.
//! - Weak references in the lock table ensure completed lock entries do not
//!   leak memory over long-running daemons.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex as StdMutex, Weak};

use thiserror::Error;
use tokio::sync::{
    Mutex as AsyncMutex, OwnedMutexGuard, OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock,
};

/// Key identifying a fine-grained lockable target on a host.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LockKey {
    Container(String),
    Stack(String),
    Detect,
}

/// Conflict errors returned by non-blocking lock acquisition methods.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LockError {
    #[error("容器 `{0}` 正在执行更新任务，请勿并发重复操作")]
    ContainerBusy(String),
    #[error("Compose Stack `{0}` 正在执行更新任务，请稍后重试")]
    StackBusy(String),
    #[error("当前主机正在执行巡检任务")]
    DetectBusy,
    #[error("当前主机正在执行自更新，已暂停其他容器变更操作")]
    HostSelfUpdating,
    #[error("当前主机存在运行中的容器更新任务，暂时无法执行自更新")]
    HostBusyForSelfUpdate,
}

/// RAII guard for a single fine-grained target lock (and optional host read/write lock).
#[derive(Debug)]
pub struct LockGuard {
    _host_read: Option<OwnedRwLockReadGuard<()>>,
    _host_write: Option<OwnedRwLockWriteGuard<()>>,
    _target: Option<OwnedMutexGuard<()>>,
}

/// RAII guard for an ordered Compose stack update locking both the stack key
/// and every container in the stack in lexicographical order.
#[derive(Debug)]
pub struct StackLockGuard {
    _host_read: OwnedRwLockReadGuard<()>,
    _stack: OwnedMutexGuard<()>,
    _containers: Vec<OwnedMutexGuard<()>>,
}

/// Fine-grained lock manager scoped to a single host executor.
#[derive(Debug, Default)]
pub struct LockManager {
    host_rw: Arc<RwLock<()>>,
    targets: StdMutex<HashMap<LockKey, Weak<AsyncMutex<()>>>>,
}

impl LockManager {
    pub fn new() -> Self {
        Self::default()
    }

    fn normalize_name(name: &str) -> String {
        name.trim().trim_start_matches('/').to_string()
    }

    fn get_or_insert_mutex(&self, key: LockKey) -> Arc<AsyncMutex<()>> {
        let mut guard = self
            .targets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        // Opportunistically prune dead weak entries to keep the map compact.
        if guard.len() > 64 {
            guard.retain(|_, weak| weak.strong_count() > 0);
        }

        if let Some(existing) = guard.get(&key).and_then(Weak::upgrade) {
            return existing;
        }

        let mutex = Arc::new(AsyncMutex::new(()));
        guard.insert(key, Arc::downgrade(&mutex));
        mutex
    }

    /// Try to acquire a non-blocking exclusive lock for updating `name`.
    ///
    /// Multiple different containers acquire distinct mutexes and proceed in
    /// parallel while holding a shared read lock on `host_rw`.
    pub fn try_lock_container(&self, name: &str) -> Result<LockGuard, LockError> {
        let clean = Self::normalize_name(name);
        let host_read = self
            .host_rw
            .clone()
            .try_read_owned()
            .map_err(|_| LockError::HostSelfUpdating)?;

        let mutex = self.get_or_insert_mutex(LockKey::Container(clean.clone()));
        let target = mutex
            .try_lock_owned()
            .map_err(|_| LockError::ContainerBusy(clean))?;

        Ok(LockGuard {
            _host_read: Some(host_read),
            _host_write: None,
            _target: Some(target),
        })
    }

    /// Asynchronously wait to acquire the exclusive lock for container `name`.
    ///
    /// Useful when callers prefer serialization over immediate conflict failure.
    pub async fn lock_container(&self, name: &str) -> LockGuard {
        let clean = Self::normalize_name(name);
        let host_read = self.host_rw.clone().read_owned().await;
        let mutex = self.get_or_insert_mutex(LockKey::Container(clean));
        let target = mutex.lock_owned().await;

        LockGuard {
            _host_read: Some(host_read),
            _host_write: None,
            _target: Some(target),
        }
    }

    /// Try to acquire a non-blocking exclusive lock for a Compose stack project.
    pub fn try_lock_stack(&self, project: &str) -> Result<LockGuard, LockError> {
        let clean = project.trim().to_string();
        let host_read = self
            .host_rw
            .clone()
            .try_read_owned()
            .map_err(|_| LockError::HostSelfUpdating)?;

        let mutex = self.get_or_insert_mutex(LockKey::Stack(clean.clone()));
        let target = mutex
            .try_lock_owned()
            .map_err(|_| LockError::StackBusy(clean))?;

        Ok(LockGuard {
            _host_read: Some(host_read),
            _host_write: None,
            _target: Some(target),
        })
    }

    /// Try to lock a Compose stack and all of its target containers in strict
    /// lexicographical order to prevent cross-lock deadlocks.
    pub fn try_lock_stack_containers(
        &self,
        project: &str,
        containers: &[String],
    ) -> Result<StackLockGuard, LockError> {
        let clean_project = project.trim().to_string();
        let host_read = self
            .host_rw
            .clone()
            .try_read_owned()
            .map_err(|_| LockError::HostSelfUpdating)?;

        let stack_mutex = self.get_or_insert_mutex(LockKey::Stack(clean_project.clone()));
        let stack_guard = stack_mutex
            .try_lock_owned()
            .map_err(|_| LockError::StackBusy(clean_project))?;

        // Deduplicate and sort lexicographically.
        let ordered: BTreeSet<String> = containers
            .iter()
            .map(|c| Self::normalize_name(c))
            .filter(|c| !c.is_empty())
            .collect();

        let mut container_guards = Vec::with_capacity(ordered.len());
        for container in ordered {
            let mutex = self.get_or_insert_mutex(LockKey::Container(container.clone()));
            let guard = mutex
                .try_lock_owned()
                .map_err(|_| LockError::ContainerBusy(container))?;
            container_guards.push(guard);
        }

        Ok(StackLockGuard {
            _host_read: host_read,
            _stack: stack_guard,
            _containers: container_guards,
        })
    }

    /// Try to acquire the host-level detect deduplication lock.
    pub fn try_lock_detect(&self) -> Result<LockGuard, LockError> {
        let mutex = self.get_or_insert_mutex(LockKey::Detect);
        let target = mutex
            .try_lock_owned()
            .map_err(|_| LockError::DetectBusy)?;

        Ok(LockGuard {
            _host_read: None,
            _host_write: None,
            _target: Some(target),
        })
    }

    /// Try to acquire the exclusive host write lock for self-update.
    ///
    /// Fails with [`LockError::HostBusyForSelfUpdate`] if any container/stack
    /// update or another self-update is currently active on this host.
    pub fn try_lock_self_update(&self) -> Result<LockGuard, LockError> {
        let host_write = self
            .host_rw
            .clone()
            .try_write_owned()
            .map_err(|_| LockError::HostBusyForSelfUpdate)?;

        Ok(LockGuard {
            _host_read: None,
            _host_write: Some(host_write),
            _target: None,
        })
    }

    /// Count of currently active (live) entries in the fine-grained target table.
    #[cfg(test)]
    pub(crate) fn active_target_count(&self) -> usize {
        let guard = self
            .targets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.values().filter(|w| w.strong_count() > 0).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[tokio::test]
    async fn different_containers_run_in_parallel() {
        let locks = Arc::new(LockManager::new());
        let active = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::new();
        for name in ["app-a", "app-b", "app-c", "app-d"] {
            let locks = Arc::clone(&locks);
            let active = Arc::clone(&active);
            let max_concurrent = Arc::clone(&max_concurrent);
            handles.push(tokio::spawn(async move {
                let _guard = locks
                    .try_lock_container(name)
                    .expect("independent container lock must succeed");
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_concurrent.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(60)).await;
                active.fetch_sub(1, Ordering::SeqCst);
            }));
        }

        for h in handles {
            h.await.unwrap();
        }

        assert!(
            max_concurrent.load(Ordering::SeqCst) >= 2,
            "different containers must execute concurrently"
        );
        assert_eq!(locks.active_target_count(), 0);
    }

    #[tokio::test]
    async fn same_container_conflicts_and_recovers_after_drop() {
        let locks = LockManager::new();
        let g1 = locks.try_lock_container("/nginx").unwrap();
        assert_eq!(
            locks.try_lock_container("nginx").unwrap_err(),
            LockError::ContainerBusy("nginx".into())
        );

        // Unrelated container still succeeds.
        let _other = locks.try_lock_container("redis").unwrap();

        drop(g1);
        let _g2 = locks.try_lock_container("nginx").unwrap();
    }

    #[tokio::test]
    async fn same_container_async_lock_serializes_cleanly() {
        let locks = Arc::new(LockManager::new());
        let active = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::new();
        for _ in 0..4 {
            let locks = Arc::clone(&locks);
            let active = Arc::clone(&active);
            let max_concurrent = Arc::clone(&max_concurrent);
            handles.push(tokio::spawn(async move {
                let _guard = locks.lock_container("shared-db").await;
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_concurrent.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(15)).await;
                active.fetch_sub(1, Ordering::SeqCst);
            }));
        }

        for h in handles {
            h.await.unwrap();
        }

        assert_eq!(max_concurrent.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn stack_lock_isolates_members_and_releases_all_on_partial_conflict() {
        let locks = LockManager::new();
        let held = locks.try_lock_container("svc-b").unwrap();

        // Attempting to lock stack containing svc-a and svc-b must fail on svc-b
        // and MUST NOT leave svc-a or the stack locked.
        let err = locks
            .try_lock_stack_containers("my-stack", &["svc-b".into(), "svc-a".into()])
            .unwrap_err();
        assert_eq!(err, LockError::ContainerBusy("svc-b".into()));

        // svc-a must remain free.
        let _a = locks.try_lock_container("svc-a").unwrap();
        drop(_a);
        drop(held);

        // Now whole stack acquisition succeeds.
        let stack_guard = locks
            .try_lock_stack_containers("my-stack", &["svc-b".into(), "svc-a".into()])
            .unwrap();
        assert_eq!(
            locks.try_lock_container("svc-a").unwrap_err(),
            LockError::ContainerBusy("svc-a".into())
        );
        assert_eq!(
            locks.try_lock_stack("my-stack").unwrap_err(),
            LockError::StackBusy("my-stack".into())
        );
        // Unrelated container still proceeds.
        let _unrelated = locks.try_lock_container("unrelated").unwrap();
        drop(stack_guard);
    }

    #[tokio::test]
    async fn self_update_write_lock_mutually_exclusive_with_container_updates() {
        let locks = LockManager::new();

        // Active container update blocks self-update.
        let c_guard = locks.try_lock_container("api").unwrap();
        assert_eq!(
            locks.try_lock_self_update().unwrap_err(),
            LockError::HostBusyForSelfUpdate
        );
        drop(c_guard);

        // Active self-update blocks container and stack updates.
        let s_guard = locks.try_lock_self_update().unwrap();
        assert_eq!(
            locks.try_lock_container("api").unwrap_err(),
            LockError::HostSelfUpdating
        );
        assert_eq!(
            locks.try_lock_stack("media").unwrap_err(),
            LockError::HostSelfUpdating
        );
        drop(s_guard);

        // Recovered once self-update guard drops.
        let _ok = locks.try_lock_container("api").unwrap();
    }
}
