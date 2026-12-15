//! The users pass (plan section 5, pass 3): the WXR authors become Ignite users. The ledger
//! (`wp2mc_import_map`, source kind `user`, keyed by `wp:author_id`) says which author became which
//! user, so a second run adds nothing.
//!
//! Rulings, where the plan leaves a choice open (WordPress is the source of truth):
//! - Passwords are not in the file. A new user gets the argon2 hash of a random 32-byte secret that
//!   is never printed, logged or stored, so nobody can sign in until an admin sends a reset
//!   (owner decision, plan 5).
//! - A new user has a profile (`create_profile`, the callback Ignite runs on creation) and the
//!   first name, last name and display name as user meta. The role is not written: Ignite gives
//!   the default role, `subscriber` (`schema.php:466`), and the admin sets others.
//! - An existing login maps to the existing user and is not changed (`:412-430`). The mapping is
//!   recorded in the ledger, so a later run finds it.
//! - An author who cannot be created, because the login is not a valid username, the email is
//!   missing or not valid, or another user already has the email, maps to the importing admin and
//!   is listed in [`UserPass::fallback`], as WordPress does (`:434-462`). Nothing is recorded in
//!   the ledger for it, so a later run tries again.
//! - The new user and its profile, meta and ledger row are written in one transaction.
//! - The authors are keyed by login in [`UserPass::authors`], because posts name their author by
//!   login (`dc:creator`).

use std::collections::HashMap;

use mission_control_core::content::is_email;
use mission_control_core::users::profile::{DISPLAY_NAME, create_profile, validate_username};
use orbit_orm::{Database, Error, Model, OrbitModel, Transaction, Value, raw};
use serde_json::json;

use crate::ledger::{self, LedgerError, SITE_MAX, SourceKind, site_key};
use crate::wxr::{Author, Wxr};

/// What the pass did. Counts are per author; `fallback` lists the authors who mapped to the admin.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct UserPass {
    /// Users created.
    pub imported: usize,
    /// Authors the ledger already maps to an existing user. Not touched.
    pub already_imported: usize,
    /// Authors mapped to an existing user with the same login. Not changed.
    pub mapped_existing: usize,
    /// Authors the ledger mapped to a user that was deleted, and that were created again.
    pub reimported: usize,
    /// The user ID of each author, by login. Authors that fell back map to the admin.
    pub authors: HashMap<String, i64>,
    /// Authors who mapped to the importing admin, with the reason.
    pub fallback: Vec<UserNote>,
}

/// One author in the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserNote {
    /// The `wp:author_id`.
    pub source_id: i64,
    /// The login, as the file has it.
    pub login: String,
    /// Why, in words the report prints.
    pub reason: String,
}

/// Why the pass stopped. Per-author refusals are not errors: they go in [`UserPass::fallback`].
#[derive(Debug)]
pub enum UsersError {
    /// The ledger could not be read or written, or the site address is too long for it.
    Ledger(LedgerError),
    /// The database refused a query.
    Database(Error),
    /// The random secret or its hash could not be made.
    Secret(String),
}

impl From<LedgerError> for UsersError {
    fn from(err: LedgerError) -> Self {
        Self::Ledger(err)
    }
}

impl From<Error> for UsersError {
    fn from(err: Error) -> Self {
        Self::Database(err)
    }
}

impl std::fmt::Display for UsersError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ledger(e) => e.fmt(f),
            Self::Database(e) => write!(f, "the database refused the users: {e}"),
            Self::Secret(e) => write!(f, "a password could not be made for a new user: {e}"),
        }
    }
}

impl std::error::Error for UsersError {}

/// The `users` table, as Ignite's panel creates it (`ignite-panel/src/migrations/create_users.rs`).
/// Only the columns the importer writes are named; the rest take their defaults, as Ignite's own
/// `create_user` leaves them. The fields name the columns for the derive; they are never read.
#[derive(Debug, Clone, OrbitModel)]
#[allow(dead_code)]
#[orbit(table = "users")]
struct IgniteUser {
    /// The primary key.
    pub id: i64,
    /// The login (`user_login`).
    #[orbit(fillable)]
    pub name: String,
    /// The login email. Unique.
    #[orbit(fillable)]
    pub email: String,
    /// The argon2 hash in PHC string form.
    #[orbit(fillable)]
    pub password_hash: String,
}

/// Imports the authors of `wxr` for the site `site`. `admin` is the importing admin, the user that
/// takes the posts of an author who cannot be created.
///
/// # Errors
///
/// The ledger or the database failed, or the site address is too long for the ledger. An author
/// that cannot be created is listed as a fallback instead of failing the run.
pub async fn import_users(
    db: &Database,
    site: &str,
    wxr: &Wxr,
    admin: i64,
) -> Result<UserPass, UsersError> {
    if site_key(site).chars().count() > SITE_MAX {
        return Err(UsersError::Ledger(LedgerError::SiteTooLong {
            max: SITE_MAX,
        }));
    }
    let mut pass = UserPass::default();
    for author in &wxr.authors {
        import_author(db, site, author, admin, &mut pass).await?;
    }
    Ok(pass)
}

async fn import_author(
    db: &Database,
    site: &str,
    author: &Author,
    admin: i64,
    pass: &mut UserPass,
) -> Result<(), UsersError> {
    let login = author.login.as_str();
    let mut deleted = false;
    if let Some(local) = ledger::find(db, SourceKind::User, site, author.author_id).await? {
        if user_exists(db, local).await? {
            pass.already_imported += 1;
            pass.authors.insert(login.to_string(), local);
            return Ok(());
        }
        // The mapped user was deleted: the author is imported again, and the mapping moves.
        deleted = true;
    }

    if let Some(existing) = user_by_login(db, login).await? {
        if deleted {
            ledger::relink(db, SourceKind::User, site, author.author_id, existing).await?;
        } else {
            ledger::record(db, SourceKind::User, site, author.author_id, existing).await?;
        }
        pass.mapped_existing += 1;
        pass.authors.insert(login.to_string(), existing);
        return Ok(());
    }

    if let Some(reason) = refusal(db, author).await? {
        pass.fallback.push(UserNote {
            source_id: author.author_id,
            login: login.to_string(),
            reason: reason.to_string(),
        });
        pass.authors.insert(login.to_string(), admin);
        return Ok(());
    }

    let id = create(db, site, author, deleted).await?;
    if deleted {
        pass.reimported += 1;
    } else {
        pass.imported += 1;
    }
    pass.authors.insert(login.to_string(), id);
    Ok(())
}

/// Why `author` cannot be created, or `None` when it can.
async fn refusal(db: &Database, author: &Author) -> Result<Option<&'static str>, Error> {
    if !validate_username(&author.login) {
        return Ok(Some("the login is not a valid username"));
    }
    if !is_email(&author.email) {
        return Ok(Some("the email is missing or not valid"));
    }
    if email_taken(db, &author.email).await? {
        return Ok(Some("the email is already used by another user"));
    }
    Ok(None)
}

/// Creates the user, its profile, its meta and its ledger row in one transaction. `relink` moves
/// an existing mapping to the new user instead of adding one.
async fn create(
    db: &Database,
    site: &str,
    author: &Author,
    relink: bool,
) -> Result<i64, UsersError> {
    let hash = unusable_password()?;
    let id = db
        .transaction(async |tx| {
            let id = IgniteUser::query()
                .insert(
                    &mut *tx,
                    &[
                        ("name", author.login.as_str().into()),
                        ("email", author.email.as_str().into()),
                        ("password_hash", hash.as_str().into()),
                    ],
                )
                .await? as i64;
            create_profile(id, tx).await?;
            write_meta(tx, id, author).await?;
            map_in(tx, site, author.author_id, id, relink).await?;
            Ok::<i64, Error>(id)
        })
        .await?;
    Ok(id)
}

/// The first name, last name and display name as user meta, each stored as a JSON string. Blank
/// values are not written; the profile shows the login for a missing display name.
async fn write_meta(tx: &mut Transaction, user_id: i64, author: &Author) -> Result<(), Error> {
    let rows = [
        (DISPLAY_NAME, author.display_name.as_str()),
        ("first_name", author.first_name.as_str()),
        ("last_name", author.last_name.as_str()),
    ];
    for (key, value) in rows {
        if value.trim().is_empty() {
            continue;
        }
        let json = serde_json::to_string(&json!(value)).expect("a string is valid JSON");
        raw::execute(
            &mut *tx,
            "INSERT INTO user_meta (user_id, meta_key, meta_value) VALUES (?, ?, ?)",
            &[
                Value::Int(user_id),
                Value::from(key),
                Value::from(json.as_str()),
            ],
        )
        .await?;
    }
    Ok(())
}

/// Writes the ledger row for the new user in `tx`, or moves the existing one when `relink`.
async fn map_in(
    tx: &mut Transaction,
    site: &str,
    source_id: i64,
    local_id: i64,
    relink: bool,
) -> Result<(), Error> {
    let site = site_key(site);
    if relink {
        raw::execute(
            &mut *tx,
            "UPDATE wp2mc_import_map SET local_id = ? \
             WHERE source_kind = ? AND source_site = ? AND source_id = ?",
            &[
                Value::Int(local_id),
                Value::from(SourceKind::User.as_str()),
                Value::from(site.as_str()),
                Value::Int(source_id),
            ],
        )
        .await?;
    } else {
        raw::execute(
            &mut *tx,
            "INSERT INTO wp2mc_import_map (source_kind, source_site, source_id, local_id, created_at) \
             VALUES (?, ?, ?, ?, ?)",
            &[
                Value::from(SourceKind::User.as_str()),
                Value::from(site.as_str()),
                Value::Int(source_id),
                Value::Int(local_id),
                Value::DateTime(chrono::Utc::now().naive_utc()),
            ],
        )
        .await?;
    }
    Ok(())
}

/// The argon2 hash of a random 32-byte secret, as hex. The secret is dropped here and never kept,
/// so no one can sign in with the password until an admin sends a reset.
fn unusable_password() -> Result<String, UsersError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| UsersError::Secret(e.to_string()))?;
    let secret: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    ignite_core::hash_password(&secret).map_err(|e| UsersError::Secret(e.to_string()))
}

async fn user_exists(db: &Database, id: i64) -> Result<bool, Error> {
    let row: Option<(i64,)> =
        raw::fetch_optional(db, "SELECT id FROM users WHERE id = ?", &[Value::Int(id)]).await?;
    Ok(row.is_some())
}

async fn user_by_login(db: &Database, login: &str) -> Result<Option<i64>, Error> {
    let row: Option<(i64,)> = raw::fetch_optional(
        db,
        "SELECT id FROM users WHERE name = ?",
        &[Value::from(login)],
    )
    .await?;
    Ok(row.map(|(id,)| id))
}

async fn email_taken(db: &Database, email: &str) -> Result<bool, Error> {
    let row: Option<(i64,)> = raw::fetch_optional(
        db,
        "SELECT id FROM users WHERE email = ?",
        &[Value::from(email)],
    )
    .await?;
    Ok(row.is_some())
}
