//! Words that are keys, at a purge of the whole history of a structured doc
//! (`session/live/purge/keys.rs`): the map keys its history names that the live doc holds no more
//! go from the versions and the change records (`purge.rs`) and from the element rows (here).

use redb::ReadableTable;

use super::structured::ELEM_WRITES;
use super::{DocId, StoreError};

/// Whether `(root, key)` is among `keys` (sorted, as the session gives them).
pub(super) fn gone(keys: &[(String, String)], root: &str, key: &str) -> bool {
    keys.binary_search_by(|(r, k)| (r.as_str(), k.as_str()).cmp(&(root, key)))
        .is_ok()
}

/// Remove every element row of doc `id` whose key is among `keys`: how many keys had any.
pub(super) fn forget_rows(
    w: &redb::WriteTransaction,
    id: DocId,
    keys: &[(String, String)],
) -> Result<u64, StoreError> {
    if keys.is_empty() {
        return Ok(0);
    }
    let mut t = w.open_table(ELEM_WRITES)?;
    let mut n = 0;
    for (root, key) in keys {
        let facets: Vec<u8> = t
            .range(
                (id, root.as_str(), key.as_str(), 0u8)..=(id, root.as_str(), key.as_str(), u8::MAX),
            )?
            .map(|kv| kv.map(|(k, _)| k.value().3))
            .collect::<Result<_, _>>()?;
        for f in &facets {
            t.remove((id, root.as_str(), key.as_str(), *f))?;
        }
        n += u64::from(!facets.is_empty());
    }
    Ok(n)
}
