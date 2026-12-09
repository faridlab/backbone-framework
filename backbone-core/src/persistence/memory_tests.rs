//! A panic while a repository lock is held must not make every later call panic too.

use super::*;
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use std::panic::{catch_unwind, AssertUnwindSafe};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Note {
    id: String,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    deleted_at: Option<DateTime<Utc>>,
}

impl Note {
    fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            created_at: None,
            updated_at: None,
            deleted_at: None,
        }
    }
}

impl PersistentEntity for Note {
    fn entity_id(&self) -> String {
        self.id.clone()
    }
    fn set_entity_id(&mut self, id: String) {
        self.id = id;
    }
    fn created_at(&self) -> Option<DateTime<Utc>> {
        self.created_at
    }
    fn set_created_at(&mut self, ts: DateTime<Utc>) {
        self.created_at = Some(ts);
    }
    fn updated_at(&self) -> Option<DateTime<Utc>> {
        self.updated_at
    }
    fn set_updated_at(&mut self, ts: DateTime<Utc>) {
        self.updated_at = Some(ts);
    }
    fn deleted_at(&self) -> Option<DateTime<Utc>> {
        self.deleted_at
    }
    fn set_deleted_at(&mut self, ts: Option<DateTime<Utc>>) {
        self.deleted_at = ts;
    }
}

/// Poison both locks by panicking while their write guards are held.
fn poison(repo: &InMemoryRepository<Note>) {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _store = repo.store.write();
        let _trash = repo.trash.write();
        panic!("simulated panic while the repository locks are held");
    }));
    assert!(result.is_err());
    assert!(repo.store.is_poisoned());
    assert!(repo.trash.is_poisoned());
}

#[tokio::test]
async fn a_poisoned_repository_still_answers() {
    let repo = InMemoryRepository::with_data(vec![Note::new("a")]);
    poison(&repo);

    assert_eq!(repo.len(), 1);
    assert!(!repo.is_empty());
    assert_eq!(repo.trash_len(), 0);
    assert!(matches!(repo.find_by_id("a").await, Ok(Some(_))));
    assert!(matches!(repo.create(Note::new("b")).await, Ok(_)));
    assert!(matches!(repo.soft_delete("a").await, Ok(true)));
    assert_eq!(repo.trash_len(), 1);
    repo.clear();
    assert!(repo.is_empty());
}
