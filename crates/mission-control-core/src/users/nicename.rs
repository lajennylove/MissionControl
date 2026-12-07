//! Author nicenames, unique as WordPress makes `user_nicename` unique.
//!
//! A user's nicename is the slug of the login (`make_slug`). When another user already has it,
//! WordPress gives the later user the suffix `-2`, then `-3`, and so on. The nicename is stored in
//! the user's `user_profiles` row (one per user, the nicename unique), because the `users` table
//! belongs to Ignite.
//!
//! The row is written when Ignite creates the user, in the same transaction
//! ([`profile::create_profile`](super::profile::create_profile)), with the first free name
//! ([`free_nicename`]). [`sync_nicenames`] brings the rows up to date for users no callback saw
//! (an install from before the profiles, or a row written by hand) and for renamed users. A row
//! that still matches its user's name is kept, so a user who joins later never moves an existing
//! author link. A user without a matching row (a new user, a renamed one, or an older duplicate)
//! is given the first free name of the base, `base`, `base-2`, ..., taking users in id order, so
//! the lower id keeps the plain name. The existing duplicates were given their suffixes the
//! first time the rows were synced (Orbit migrations run SQL only, and the slug is computed in
//! Rust).

use std::collections::{HashMap, HashSet};

use orbit_orm::{Database, Error, Transaction, Value, raw};

use crate::content::make_slug;

/// The base nicename of a name: its slug. A name with no letters or digits has none (as before
/// the stored nicenames, Ruling R59), so its user gets no author archive.
#[must_use]
pub fn base_nicename(name: &str) -> Option<String> {
    Some(make_slug(name)).filter(|slug| !slug.is_empty())
}

/// Whether `nicename` is `base` or `base` with a numeric suffix (`ann`, `ann-2`, `ann-10`), so
/// that it still belongs to a user named `base`.
fn is_base_or_suffixed(nicename: &str, base: &str) -> bool {
    match nicename.strip_prefix(base) {
        Some("") => true,
        Some(rest) => rest
            .strip_prefix('-')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    }
}

/// The first of `base`, `base-2`, `base-3`, ... that `taken` does not hold, as `wp_insert_user`
/// makes `user_nicename` unique.
fn first_free(base: &str, taken: &HashSet<String>) -> String {
    let mut candidate = base.to_owned();
    let mut suffix = 2;
    while taken.contains(&candidate) {
        candidate = format!("{base}-{suffix}");
        suffix += 1;
    }
    candidate
}

/// The nicename a new user named `name` gets, read in `tx`: the first free one of its base, or
/// `None` when the name has no letters or digits.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn free_nicename(tx: &mut Transaction, name: &str) -> Result<Option<String>, Error> {
    let Some(base) = base_nicename(name) else {
        return Ok(None);
    };
    // `LIKE` only narrows the rows read: an `_` in the base matches more, never fewer.
    let taken: Vec<(String,)> = raw::fetch_all(
        &mut *tx,
        "SELECT nicename FROM user_profiles WHERE nicename LIKE ?",
        &[format!("{base}%").into()],
    )
    .await?;
    let taken: HashSet<String> = taken.into_iter().map(|(name,)| name).collect();
    Ok(Some(first_free(&base, &taken)))
}

/// Brings the nicenames of `user_profiles` up to date with the users: stored names that still
/// match their user's name are kept; the other users get the first free name of their base, in
/// id order; a user without a row gets one; rows of deleted users are removed.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn sync_nicenames(db: &Database) -> Result<(), Error> {
    let users: Vec<(i64, String)> =
        raw::fetch_all(db, "SELECT id, name FROM users ORDER BY id", &[]).await?;
    let stored: HashMap<i64, Option<String>> =
        raw::fetch_all(db, "SELECT user_id, nicename FROM user_profiles", &[])
            .await?
            .into_iter()
            .collect();
    let live: HashSet<i64> = users.iter().map(|(id, _)| *id).collect();

    let mut claimed: HashSet<String> = HashSet::new();
    let mut assigned: HashMap<i64, Option<String>> = HashMap::new();
    let mut pending: Vec<(i64, String)> = Vec::new();
    for (id, name) in &users {
        let Some(base) = base_nicename(name) else {
            assigned.insert(*id, None);
            continue;
        };
        match stored.get(id) {
            Some(Some(nicename))
                if is_base_or_suffixed(nicename, &base) && !claimed.contains(nicename) =>
            {
                claimed.insert(nicename.clone());
                assigned.insert(*id, Some(nicename.clone()));
            }
            _ => pending.push((*id, base)),
        }
    }
    for (id, base) in pending {
        let candidate = first_free(&base, &claimed);
        claimed.insert(candidate.clone());
        assigned.insert(id, Some(candidate));
    }

    // Removals and cleared names first, so a freed name can be taken in the same pass.
    let mut changed: Vec<i64> = Vec::new();
    for (id, nicename) in &stored {
        if !live.contains(id) {
            raw::execute(
                db,
                "DELETE FROM user_profiles WHERE user_id = ?",
                &[(*id).into()],
            )
            .await?;
        } else if assigned.get(id) != Some(nicename) {
            if nicename.is_some() {
                raw::execute(
                    db,
                    "UPDATE user_profiles SET nicename = NULL WHERE user_id = ?",
                    &[(*id).into()],
                )
                .await?;
            }
            changed.push(*id);
        }
    }
    for (id, _) in &users {
        let nicename: Value = match assigned.get(id).cloned().flatten() {
            Some(name) => name.into(),
            None => Value::Null,
        };
        if !stored.contains_key(id) {
            raw::execute(
                db,
                "INSERT INTO user_profiles (user_id, nicename) VALUES (?, ?)",
                &[(*id).into(), nicename],
            )
            .await?;
        } else if changed.contains(id) && !matches!(nicename, Value::Null) {
            raw::execute(
                db,
                "UPDATE user_profiles SET nicename = ? WHERE user_id = ?",
                &[nicename, (*id).into()],
            )
            .await?;
        }
    }
    Ok(())
}

/// The nicename of every user that has one, after [`sync_nicenames`].
///
/// # Errors
///
/// Fails with the database's error.
pub async fn nicenames(db: &Database) -> Result<HashMap<i64, String>, Error> {
    sync_nicenames(db).await?;
    Ok(raw::fetch_all(
        db,
        "SELECT user_id, nicename FROM user_profiles WHERE nicename IS NOT NULL",
        &[],
    )
    .await?
    .into_iter()
    .collect())
}

/// The user whose nicename is `nicename`, after [`sync_nicenames`].
///
/// # Errors
///
/// Fails with the database's error.
pub async fn user_by_nicename(db: &Database, nicename: &str) -> Result<Option<i64>, Error> {
    sync_nicenames(db).await?;
    let row: Option<(i64,)> = raw::fetch_optional(
        db,
        "SELECT user_id FROM user_profiles WHERE nicename = ?",
        &[nicename.into()],
    )
    .await?;
    Ok(row.map(|(id,)| id))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{base_nicename, first_free, is_base_or_suffixed};

    #[test]
    fn the_first_free_name_takes_the_next_suffix() {
        let taken: HashSet<String> = ["ann", "ann-2"].map(String::from).into();
        assert_eq!(first_free("ann", &taken), "ann-3");
        assert_eq!(first_free("bea", &taken), "bea");
    }

    #[test]
    fn a_suffix_is_a_dash_and_digits() {
        assert!(is_base_or_suffixed("ann", "ann"));
        assert!(is_base_or_suffixed("ann-2", "ann"));
        assert!(is_base_or_suffixed("ann-10", "ann"));
        assert!(!is_base_or_suffixed("ann-b", "ann"));
        assert!(!is_base_or_suffixed("ann-", "ann"));
        assert!(!is_base_or_suffixed("anna", "ann"));
        assert!(!is_base_or_suffixed("bea", "ann"));
    }

    #[test]
    fn a_name_without_letters_has_no_base() {
        assert_eq!(base_nicename("Ann <b>"), Some("ann".to_owned()));
        assert_eq!(base_nicename("!!!"), None);
    }
}
