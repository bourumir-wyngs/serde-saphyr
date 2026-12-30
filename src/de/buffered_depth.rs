//! Serde's content buffer discards the YAML deserializer and its depth budget.
//! Keep the enclosing visitor's depth while a buffered Spanned value is read.
//! A nested document on the same thread gets its own limit and breach record.

use std::cell::Cell;

use super::Error;
use super::budget::BudgetBreach;
use super::error::budget_error;

thread_local! {
    static LIMIT: Cell<Option<u32>> = const { Cell::new(None) };
    static DEPTH: Cell<u32> = const { Cell::new(0) };
    static BREACH: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Restore the enclosing visitor's depth even on an early return or unwind.
pub(crate) struct Depth(u32);

impl Depth {
    pub(crate) fn enter(depth: u32) -> Self {
        Self(DEPTH.replace(depth))
    }
}

impl Drop for Depth {
    fn drop(&mut self) {
        DEPTH.set(self.0);
    }
}

/// A map under a field adds a level. A flattened map shares its parent's
/// entries, so its depth is already accounted for by the active YAML visitor.
pub(crate) fn enter_map<D>() -> Option<Depth> {
    let name = std::any::type_name::<D>();
    if name.contains("::FlatMapDeserializer<") || LIMIT.get().is_none() {
        return None;
    }
    Some(Depth::enter(DEPTH.get().saturating_add(1)))
}

/// A newtype consumes no input. Count each level until the visitor returns,
/// just as the live deserializer does for a newtype around a YAML node.
pub(crate) fn enter_newtype<E: serde_core::de::Error>() -> Result<Option<Depth>, E> {
    // A user callback may deserialize a separate format on this thread.
    // Its untagged variants must not consume the enclosing YAML budget.
    let Some(limit) = LIMIT.get() else {
        return Ok(None);
    };
    if std::any::type_name::<E>() != std::any::type_name::<Error>() {
        return Ok(None);
    }
    let next = DEPTH.get().saturating_add(1);
    if next > limit {
        BREACH.set(Some(next));
        return Err(E::custom("buffered newtype depth limit exceeded"));
    }
    Ok(Some(Depth::enter(next)))
}

/// Run the root read with its configured limit. Serde can discard a variant
/// error and try the next untagged variant, so check the breach even on success.
pub(super) fn with_limit<T>(
    limit: Option<u32>,
    read: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    struct Document {
        limit: Option<u32>,
        breach: Option<u32>,
    }

    impl Drop for Document {
        fn drop(&mut self) {
            LIMIT.set(self.limit);
            BREACH.set(self.breach);
        }
    }

    let _document = Document {
        limit: LIMIT.replace(limit),
        breach: BREACH.take(),
    };
    let _root = Depth::enter(0);
    let result = read();
    if let Some(depth) = BREACH.get() {
        return Err(budget_error(BudgetBreach::Depth {
            depth: depth as usize,
        }));
    }
    result
}
