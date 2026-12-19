//! The newsletters' queries: written in the admin (`admin_newsletters.rs`),
//! sent by the worker (`worker.rs`) as an email of its own for each reader,
//! whose random id is the code in its unsubscribe link.

use std::collections::HashSet;

use jiff_sqlx::Timestamp;
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

use crate::db;

/// Tries of an email before it's left failed, until someone presses "try
/// again". Fewer and further apart than an order's: the likeliest reasons
/// are an address that isn't there and the email provider's limit.
pub const MAX_ATTEMPTS: i32 = 5;
/// Minutes between the tries
pub const RETRY_MINUTES: i32 = 15;

#[derive(Debug, Clone, FromRow)]
pub struct Newsletter {
    pub id: Uuid,
    pub subject: String,
    pub text: String,
    pub created_at: Timestamp,
    pub last_modified_at: Timestamp,
    /// When its sending was started; a draft until then
    pub sent_at: Option<Timestamp>,
    pub stopped_at: Option<Timestamp>,
}

const COLUMNS: &str = "id, subject, text, created_at, last_modified_at, sent_at, stopped_at";

/// How the sending goes
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromRow)]
pub struct Progress {
    pub sent: i64,
    pub waiting: i64,
    pub failed: i64,
    /// Left the newsletter through its link
    pub left_through: i64,
}

/// An email that didn't go, and why
#[derive(Debug, FromRow)]
pub struct Failure {
    pub email: String,
    pub last_error: Option<String>,
}

/// An email for the worker to send
#[derive(Debug, FromRow)]
pub struct DueEmail {
    /// The unsubscribe link's code
    pub id: Uuid,
    pub email: String,
    pub is_test: bool,
    pub subject: String,
    pub text: String,
}

/// The newsletters: the drafts first, then the sent ones, newest first
pub async fn all(db: &PgPool) -> sqlx::Result<Vec<Newsletter>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM newsletters ORDER BY sent_at DESC NULLS FIRST, created_at DESC"
    )))
    .fetch_all(db)
    .await
}

pub async fn find(db: &PgPool, id: Uuid) -> sqlx::Result<Option<Newsletter>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM newsletters WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// A new draft
pub async fn create(db: &PgPool, subject: &str, text: &str) -> sqlx::Result<Uuid> {
    sqlx::query_scalar("INSERT INTO newsletters (subject, text) VALUES ($1, $2) RETURNING id")
        .bind(subject)
        .bind(text)
        .fetch_one(db)
        .await
}

/// Changes a draft; false if it was sent meanwhile
pub async fn update(db: &PgPool, id: Uuid, subject: &str, text: &str) -> sqlx::Result<bool> {
    let updated = sqlx::query(
        "UPDATE newsletters SET subject = $2, text = $3, last_modified_at = NOW()
         WHERE id = $1 AND sent_at IS NULL",
    )
    .bind(id)
    .bind(subject)
    .bind(text)
    .execute(db)
    .await?;
    Ok(updated.rows_affected() == 1)
}

/// Deletes a draft; false if it was sent
pub async fn delete(db: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    let deleted = sqlx::query("DELETE FROM newsletters WHERE id = $1 AND sent_at IS NULL")
        .bind(id)
        .execute(db)
        .await?;
    Ok(deleted.rows_affected() == 1)
}

/// The addresses the newsletter goes to: each once, as each order saves the
/// customer again, compared as everywhere (`db::same_email`)
pub(crate) async fn readers_in(conn: &mut PgConnection) -> sqlx::Result<Vec<String>> {
    let emails: Vec<String> = sqlx::query_scalar(
        "SELECT email FROM customers WHERE subscribed_at IS NOT NULL ORDER BY subscribed_at, id",
    )
    .fetch_all(conn)
    .await?;
    let mut seen = HashSet::new();
    Ok(emails
        .into_iter()
        .map(|email| email.trim().to_string())
        .filter(|email| !email.is_empty() && seen.insert(email.to_lowercase()))
        .collect())
}

pub async fn reader_count(db: &PgPool) -> sqlx::Result<usize> {
    let mut conn = db.acquire().await?;
    Ok(readers_in(&mut conn).await?.len())
}

/// Wakes the worker, as an order does
async fn wake_worker(conn: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_notify('job_available_email_order_jobs', '')")
        .execute(conn)
        .await
        .map(drop)
}

/// Emails the newsletter as it is to one address, for a look at it
pub async fn queue_test(db: &PgPool, id: Uuid, email: &str) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query(
        "INSERT INTO newsletter_emails (newsletter_id, email, is_test) VALUES ($1, $2, true)",
    )
    .bind(id)
    .bind(email)
    .execute(&mut *tx)
    .await?;
    wake_worker(&mut tx).await?;
    tx.commit().await
}

/// Starts sending the draft: an email for each reader. The number of them,
/// or None if it was sent already or changed after `seen`, the
/// last_modified_at of what the sender looked at.
pub async fn start(
    db: &PgPool,
    id: Uuid,
    user: Uuid,
    seen: Timestamp,
) -> sqlx::Result<Option<usize>> {
    let mut tx = db.begin().await?;
    let started = sqlx::query(
        "UPDATE newsletters SET sent_at = NOW(), sent_by = $2
         WHERE id = $1 AND sent_at IS NULL AND last_modified_at = $3",
    )
    .bind(id)
    .bind(user)
    .bind(seen)
    .execute(&mut *tx)
    .await?;
    if started.rows_affected() == 0 {
        return Ok(None);
    }
    let readers = readers_in(&mut tx).await?;
    sqlx::query(
        "INSERT INTO newsletter_emails (newsletter_id, email) SELECT $1, unnest($2::text[])",
    )
    .bind(id)
    .bind(&readers)
    .execute(&mut *tx)
    .await?;
    wake_worker(&mut tx).await?;
    tx.commit().await?;
    Ok(Some(readers.len()))
}

/// Stops the sending: the emails still waiting aren't sent, until it goes on
pub async fn stop(db: &PgPool, id: Uuid) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE newsletters SET stopped_at = NOW()
         WHERE id = $1 AND sent_at IS NOT NULL AND stopped_at IS NULL",
    )
    .bind(id)
    .execute(db)
    .await
    .map(drop)
}

/// Goes on with a stopped sending
pub async fn resume(db: &PgPool, id: Uuid) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("UPDATE newsletters SET stopped_at = NULL WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    wake_worker(&mut tx).await?;
    tx.commit().await
}

/// Tries the failed emails again
pub async fn retry_failed(db: &PgPool, id: Uuid) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query(
        "UPDATE newsletter_emails SET attempts = 0, tried_at = NULL
         WHERE newsletter_id = $1 AND NOT is_test AND sent_at IS NULL AND attempts >= $2",
    )
    .bind(id)
    .bind(MAX_ATTEMPTS)
    .execute(&mut *tx)
    .await?;
    wake_worker(&mut tx).await?;
    tx.commit().await
}

/// How the sending goes, with the numbers of the emails already deleted
pub async fn progress(db: &PgPool, id: Uuid) -> sqlx::Result<Progress> {
    sqlx::query_as(
        "SELECT old_sent + count(e.id) FILTER (WHERE e.sent_at IS NOT NULL) AS sent,
                count(e.id) FILTER (WHERE e.sent_at IS NULL AND e.attempts < $2) AS waiting,
                old_failed + count(e.id) FILTER (WHERE e.sent_at IS NULL AND e.attempts >= $2) AS failed,
                old_left + count(e.id) FILTER (WHERE e.left_at IS NOT NULL) AS left_through
         FROM newsletters n
         LEFT JOIN newsletter_emails e ON e.newsletter_id = n.id AND NOT e.is_test
         WHERE n.id = $1 GROUP BY n.id",
    )
    .bind(id)
    .bind(MAX_ATTEMPTS)
    .fetch_one(db)
    .await
}

/// The emails that failed, also those that will be tried again
pub async fn failures(db: &PgPool, id: Uuid) -> sqlx::Result<Vec<Failure>> {
    sqlx::query_as(
        "SELECT email, last_error FROM newsletter_emails
         WHERE newsletter_id = $1 AND NOT is_test AND sent_at IS NULL AND last_error IS NOT NULL
         ORDER BY email",
    )
    .bind(id)
    .fetch_all(db)
    .await
}

/// The latest test email, to tell whether it went: its address, when it was
/// asked for and sent, and the error
#[derive(Debug, FromRow)]
pub struct Test {
    pub email: String,
    pub created_at: Timestamp,
    pub sent_at: Option<Timestamp>,
    pub last_error: Option<String>,
}

pub async fn latest_test(db: &PgPool, id: Uuid) -> sqlx::Result<Option<Test>> {
    sqlx::query_as(
        "SELECT email, created_at, sent_at, last_error FROM newsletter_emails
         WHERE newsletter_id = $1 AND is_test ORDER BY created_at DESC LIMIT 1",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Emails that may go now or later: tests, and those of newsletters being
/// sent
const PENDING: &str = "e.sent_at IS NULL AND e.attempts < $1
    AND (e.is_test OR (n.sent_at IS NOT NULL AND n.stopped_at IS NULL))";
/// When the email may be tried (again)
const RETRY_AT: &str = "COALESCE(e.tried_at + make_interval(mins => $2), '-infinity'::timestamptz)";
/// When the next reader's email may go, so that only so many go in an hour.
/// From the database, so a restarted worker keeps the pace.
const PACE_AT: &str = "COALESCE((SELECT max(tried_at) FROM newsletter_emails WHERE NOT is_test)
    + make_interval(secs => 3600 / $3::float8), '-infinity'::timestamptz)";

/// Takes the next email that may go now, counting its try: tests first and
/// at once, then the readers' at most `per_hour` an hour, those not tried
/// yet first
pub async fn next_email(db: &PgPool, per_hour: u32) -> sqlx::Result<Option<DueEmail>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE newsletter_emails SET attempts = attempts + 1, tried_at = NOW()
         FROM newsletters
         WHERE newsletters.id = newsletter_id AND newsletter_emails.id = (
             SELECT e.id FROM newsletter_emails e JOIN newsletters n ON n.id = e.newsletter_id
             WHERE {PENDING} AND {RETRY_AT} <= NOW() AND (e.is_test OR {PACE_AT} <= NOW())
             ORDER BY e.is_test DESC, e.tried_at NULLS FIRST, e.created_at, lower(e.email)
             LIMIT 1 FOR UPDATE OF e SKIP LOCKED)
         RETURNING newsletter_emails.id, email, is_test, subject, text"
    )))
    .bind(MAX_ATTEMPTS)
    .bind(RETRY_MINUTES)
    .bind(f64::from(per_hour))
    .fetch_optional(db)
    .await
}

/// Seconds until the next email may go, 0 if it may now; None if none waits
pub async fn next_in(db: &PgPool, per_hour: u32) -> sqlx::Result<Option<f64>> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT EXTRACT(EPOCH FROM min(GREATEST(
             NOW(), {RETRY_AT}, CASE WHEN e.is_test THEN NOW() ELSE {PACE_AT} END)) - NOW())::float8
         FROM newsletter_emails e JOIN newsletters n ON n.id = e.newsletter_id
         WHERE {PENDING}"
    )))
    .bind(MAX_ATTEMPTS)
    .bind(RETRY_MINUTES)
    .bind(f64::from(per_hour))
    .fetch_one(db)
    .await
}

/// Whether the address still gets the newsletter
pub async fn is_reader(db: &PgPool, email: &str) -> sqlx::Result<bool> {
    let mut conn = db.acquire().await?;
    Ok(readers_in(&mut conn)
        .await?
        .iter()
        .any(|reader| db::same_email(reader, email)))
}

/// The email went (`error` None), or failed
pub async fn tried(db: &PgPool, id: Uuid, error: Option<&str>) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE newsletter_emails
         SET sent_at = CASE WHEN $2::text IS NULL THEN NOW() END, last_error = $2
         WHERE id = $1",
    )
    .bind(id)
    .bind(error)
    .execute(db)
    .await
    .map(drop)
}

/// An email not to be sent, as its reader left before their turn
pub async fn drop_email(db: &PgPool, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM newsletter_emails WHERE id = $1")
        .bind(id)
        .execute(db)
        .await
        .map(drop)
}

/// Takes the reader off the newsletter with their email's code; false if
/// there's no such email (any more)
pub async fn leave(db: &PgPool, code: Uuid) -> sqlx::Result<bool> {
    let mut tx = db.begin().await?;
    let email: Option<String> = sqlx::query_scalar(
        "UPDATE newsletter_emails SET left_at = COALESCE(left_at, NOW())
         WHERE id = $1 RETURNING email",
    )
    .bind(code)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(email) = email else {
        return Ok(false);
    };
    db::unsubscribe_in(&mut tx, &email).await?;
    tx.commit().await?;
    Ok(true)
}

/// Deletes the emails of the newsletters sent over a year ago, and the tests
/// that old, as the privacy notice says; the newsletters keep the numbers.
/// The number deleted.
pub async fn purge(db: &PgPool) -> sqlx::Result<u64> {
    let mut tx = db.begin().await?;
    sqlx::query(
        "UPDATE newsletters n SET
             old_sent = old_sent + e.sent, old_failed = old_failed + e.failed,
             old_left = old_left + e.left_through
         FROM (SELECT newsletter_id,
                      count(*) FILTER (WHERE sent_at IS NOT NULL) AS sent,
                      count(*) FILTER (WHERE sent_at IS NULL) AS failed,
                      count(*) FILTER (WHERE left_at IS NOT NULL) AS left_through
               FROM newsletter_emails
               WHERE NOT is_test AND created_at < NOW() - interval '1 year'
               GROUP BY newsletter_id) e
         WHERE n.id = e.newsletter_id",
    )
    .execute(&mut *tx)
    .await?;
    let deleted =
        sqlx::query("DELETE FROM newsletter_emails WHERE created_at < NOW() - interval '1 year'")
            .execute(&mut *tx)
            .await?
            .rows_affected();
    tx.commit().await?;
    Ok(deleted)
}

/// A newsletter sent to someone, for the copy of what we have of them
#[derive(Debug, FromRow)]
pub struct SentTo {
    pub email: String,
    pub subject: String,
    pub is_test: bool,
    pub created_at: Timestamp,
    pub sent_at: Option<Timestamp>,
    pub left_at: Option<Timestamp>,
    pub last_error: Option<String>,
}

/// The emails to any of the addresses
pub async fn sent_to(conn: &mut PgConnection, emails: &[String]) -> sqlx::Result<Vec<SentTo>> {
    let mut all: Vec<SentTo> = sqlx::query_as(
        "SELECT email, subject, is_test, e.created_at, e.sent_at, left_at, last_error
         FROM newsletter_emails e JOIN newsletters n ON n.id = newsletter_id
         ORDER BY e.created_at, e.id",
    )
    .fetch_all(conn)
    .await?;
    all.retain(|sent| is_one_of(&sent.email, emails));
    Ok(all)
}

/// Deletes the emails to any of the addresses, for someone who asks to be
/// erased. The newsletters' numbers lose them too.
pub async fn erase(conn: &mut PgConnection, emails: &[String]) -> sqlx::Result<()> {
    let all: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, email FROM newsletter_emails")
        .fetch_all(&mut *conn)
        .await?;
    let theirs: Vec<Uuid> = all
        .into_iter()
        .filter(|(_, email)| is_one_of(email, emails))
        .map(|(id, _)| id)
        .collect();
    sqlx::query("DELETE FROM newsletter_emails WHERE id = ANY($1)")
        .bind(&theirs)
        .execute(conn)
        .await
        .map(drop)
}

fn is_one_of(email: &str, emails: &[String]) -> bool {
    !email.trim().is_empty() && emails.iter().any(|other| db::same_email(other, email))
}
