//! A private Studio request occupies one server thread. Register only after
//! replay has been ruled out, and stop accepting cancellation before saving.
use super::{Error, Result, Store};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

// One entry per active provider request, true once canceled. Removing it
// under the same lock is the point at which saving wins the race.
static ACTIVE: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Mutex::default);

enum Scope {
    Outside,
    Ready,
    Active(String),
}

thread_local! {
    static CURRENT: RefCell<Scope> = const { RefCell::new(Scope::Outside) };
}

fn registry() -> std::sync::MutexGuard<'static, HashMap<String, bool>> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn dispatch(request: Value) -> Result<Value> {
    match request["action"].as_str() {
        Some("cancel_turn") => {
            if request.get("version").is_some_and(|v| v != 1)
                || request
                    .as_object()
                    .unwrap()
                    .keys()
                    .any(|k| !matches!(k.as_str(), "version" | "action" | "operation_id"))
            {
                return Err("Cancel a pending turn by operation_id alone.".into());
            }
            let id = request["operation_id"]
                .as_str()
                .ok_or("Missing operation_id.")?;
            Store::id_for(id)?;
            let mut turns = registry();
            let flag = turns.get_mut(id);
            let canceled = flag.is_some();
            if let Some(flag) = flag {
                *flag = true;
            }
            Ok(json!({"canceled": canceled}))
        }
        Some("decide") => scoped(|| super::dispatch(request)),
        _ => super::dispatch(request),
    }
}

fn scoped<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = before_save();
        }
    }
    CURRENT.set(Scope::Ready);
    let _guard = Guard;
    let value = work();
    // Cover provider errors, clarifications and previews that bypass save.
    before_save()?;
    value
}

pub(super) fn begin(id: &str) -> Result<()> {
    if CURRENT.with_borrow(|s| matches!(s, Scope::Ready)) {
        let mut turns = registry();
        let std::collections::hash_map::Entry::Vacant(entry) = turns.entry(id.to_owned()) else {
            return Err(super::StoreError::Busy.into());
        };
        entry.insert(false);
        CURRENT.set(Scope::Active(id.to_owned()));
    }
    Ok(())
}

pub(super) fn before_save() -> Result<()> {
    if let Scope::Active(id) = CURRENT.replace(Scope::Outside)
        && registry().remove(&id) == Some(true)
    {
        return Err(Error(
            json!({"code":"canceled","error":"Turn canceled before saving."}),
        ));
    }
    Ok(())
}

pub(crate) fn check() -> std::result::Result<(), &'static str> {
    CURRENT.with_borrow(|s| match s {
        Scope::Active(id) if registry().get(id) == Some(&true) => Err("Turn canceled."),
        _ => Ok(()),
    })
}

/// Keep the existing provider deadline while bounding the time a child can
/// hold the request open after cancellation, even if both pipes are blocked.
pub(crate) fn receive<T>(
    rx: &Receiver<T>,
    deadline: Instant,
    timeout: &'static str,
    disconnected: &'static str,
) -> std::result::Result<T, &'static str> {
    loop {
        check()?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(timeout);
        }
        match rx.recv_timeout(remaining.min(Duration::from_millis(50))) {
            Ok(value) => return Ok(value),
            Err(RecvTimeoutError::Disconnected) => return Err(disconnected),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cancel(id: &str) -> bool {
        dispatch(json!({"action":"cancel_turn","operation_id":id})).unwrap()["canceled"] == true
    }

    #[test]
    fn cancel_prevents_save_and_does_not_poison_a_retry() {
        let id = "studio-early-stop";
        let result: Result<()> = scoped(|| {
            begin(id)?;
            assert!(std::thread::spawn(move || cancel(id)).join().unwrap());
            assert!(check().is_err());
            before_save()?;
            panic!("must not save")
        });
        assert_eq!(result.unwrap_err().0["code"], "canceled");
        scoped(|| {
            begin(id)?;
            before_save()?;
            assert!(!cancel(id));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn duplicate_does_not_displace_an_active_turn() {
        let id = "studio-duplicate";
        let result = scoped(|| {
            begin(id)?;
            let err = std::thread::spawn(move || scoped(|| begin(id)))
                .join()
                .unwrap()
                .unwrap_err();
            assert_eq!(err.0["code"], "busy");
            assert!(cancel(id));
            Ok(())
        });
        assert_eq!(result.unwrap_err().0["code"], "canceled");
        assert!(!cancel(id));
    }

    #[test]
    fn outside_studio_and_mixed_requests_are_ineligible() {
        begin("cli").unwrap();
        assert!(!cancel("cli"));
        assert!(dispatch(json!({"action":"cancel_turn","operation_id":"x","patch":{}})).is_err());
        assert!(dispatch(json!({"action":"cancel_turn","operation_id":""})).is_err());
    }
}
