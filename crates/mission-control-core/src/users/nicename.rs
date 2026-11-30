//! Author nicenames, unique as WordPress makes `user_nicename` unique.
//!
//! A user's nicename is the slug of the name (`make_slug`). When another user already has it,
//! WordPress gives the later user the suffix `-2`, then `-3`, and so on. The nicename is stored in
//! `user_nicenames` (one row per user, unique), because the `users` table belongs to Ignite.
//!
//! [`sync_nicenames`] brings the rows up to date. A row that still matches its user's name is
//! kept, so a user who joins later never moves an existing author link. A user without a matching
//! row (a new user, a renamed one, or an older duplicate) is given the first free name of the
//! base, `base`, `base-2`, ..., taking users in id order, so the lower id keeps the plain name.
//! The migration creates the table; the existing duplicates are given their suffixes the first
//! time the rows are synced (Orbit migrations run SQL only, and the slug is computed in Rust).

use std::collections::{HashMap, HashSet};

use orbit_orm::{Database, Error, raw};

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

/// Brings `user_nicenames` up to date with the users: stored rows that still match their name are
/// kept; the other users get the first free name of their base, in id order; rows of deleted
/// users are removed.
///
/// # Errors
///
/// Fails with the database's error.
pub async fn sync_nicenames(db: &Database) -> Result<(), Error> {
    let users: Vec<(i64, String)> =
        raw::fetch_all(db, "SELECT id, name FROM users ORDER BY id", &[]).await?;
    let stored: HashMap<i64, String> =
        raw::fetch_all(db, "SELECT user_id, nicename FROM user_nicenames", &[])
            .await?
            .into_iter()
            .collect();
    let live: HashSet<i64> = users.iter().map(|(id, _)| *id).collect();

    let mut claimed: HashSet<String> = HashSet::new();
    let mut assigned: HashMap<i64, String> = HashMap::new();
    let mut pending: Vec<(i64, String)> = Vec::new();
    for (id, name) in &users {
        let Some(base) = base_nicename(name) else {
            continue;
        };
        match stored.get(id) {
            Some(nicename)
                if is_base_or_suffixed(nicename, &base) && !claimed.contains(nicename) =>
            {
                claimed.insert(nicename.clone());
                assigned.insert(*id, nicename.clone());
            }
            _ => pending.push((*id, base)),
        }
    }
    for (id, base) in pending {
        let mut candidate = base.clone();
        let mut suffix = 2;
        while claimed.contains(&candidate) {
            candidate = format!("{base}-{suffix}");
            suffix += 1;
        }
        claimed.insert(candidate.clone());
        assigned.insert(id, candidate);
    }

    // Removals first, so a freed name can be taken in the same pass.
    for id in stored.keys() {
        if !live.contains(id) || assigned.get(id) != stored.get(id) {
            raw::execute(
                db,
                "DELETE FROM user_nicenames WHERE user_id = ?",
                &[(*id).into()],
            )
            .await?;
        }
    }
    for (id, _) in &users {
        let Some(nicename) = assigned.get(id) else {
            continue;
        };
        if stored.get(id) != Some(nicename) {
            raw::execute(
                db,
                "INSERT INTO user_nicenames (user_id, nicename) VALUES (?, ?)",
                &[(*id).into(), nicename.as_str().into()],
            )
            .await?;
        }
    }
    Ok(())
}

/// The nicename of every user, after [`sync_nicenames`].
///
/// # Errors
///
/// Fails with the database's error.
pub async fn nicenames(db: &Database) -> Result<HashMap<i64, String>, Error> {
    sync_nicenames(db).await?;
    Ok(
        raw::fetch_all(db, "SELECT user_id, nicename FROM user_nicenames", &[])
            .await?
            .into_iter()
            .collect(),
    )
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
        "SELECT user_id FROM user_nicenames WHERE nicename = ?",
        &[nicename.into()],
    )
    .await?;
    Ok(row.map(|(id,)| id))
}

#[cfg(test)]
mod tests {
    use super::{base_nicename, is_base_or_suffixed};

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
