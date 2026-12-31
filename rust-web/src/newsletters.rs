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

/// Who gets a letter
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// Everyone on the newsletter
    Readers,
    /// Those whose order waits for its delivery, at one pickup point or
    /// anywhere. It's about their order, so they get it whether they are on
    /// the newsletter or not, and it has no unsubscribe link.
    Orderers(Option<Uuid>),
}

impl Audience {
    fn new(to_orderers: bool, pickup_point_id: Option<Uuid>) -> Self {
        if to_orderers {
            Self::Orderers(pickup_point_id)
        } else {
            Self::Readers
        }
    }

    /// The columns to_orderers and pickup_point_id
    fn columns(self) -> (bool, Option<Uuid>) {
        match self {
            Self::Readers => (false, None),
            Self::Orderers(point) => (true, point),
        }
    }
}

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
    to_orderers: bool,
    pickup_point_id: Option<Uuid>,
    /// The pickup point's name, when it's for one's orders
    pub pickup_point: Option<String>,
    /// Where replies go; for a letter written before it had one, the
    /// instance's MAIL_REPLY_TO
    pub reply_to: Option<String>,
}

impl Newsletter {
    pub fn audience(&self) -> Audience {
        Audience::new(self.to_orderers, self.pickup_point_id)
    }
}

const COLUMNS: &str = "id, subject, text, created_at, last_modified_at, sent_at, stopped_at,
    to_orderers, pickup_point_id, reply_to,
    (SELECT name FROM pickup_points WHERE pickup_points.id = pickup_point_id) AS pickup_point";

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
    to_orderers: bool,
    pickup_point_id: Option<Uuid>,
    /// Where replies go, see `Newsletter::reply_to`
    pub reply_to: Option<String>,
    /// When the letter was sent to them, to wait for its turn
    created_at: Timestamp,
}

impl DueEmail {
    pub fn audience(&self) -> Audience {
        Audience::new(self.to_orderers, self.pickup_point_id)
    }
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

/// What a draft has: whom it's for, where replies go, and what it says
pub struct Letter<'a> {
    pub to: Audience,
    pub reply_to: &'a str,
    pub subject: &'a str,
    pub text: &'a str,
}

/// A new draft
pub async fn create(db: &PgPool, letter: &Letter<'_>) -> sqlx::Result<Uuid> {
    let (to_orderers, point) = letter.to.columns();
    sqlx::query_scalar(
        "INSERT INTO newsletters (subject, text, to_orderers, pickup_point_id, reply_to)
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(letter.subject)
    .bind(letter.text)
    .bind(to_orderers)
    .bind(point)
    .bind(letter.reply_to)
    .fetch_one(db)
    .await
}

/// Changes a draft; false if it was sent meanwhile
pub async fn update(db: &PgPool, id: Uuid, letter: &Letter<'_>) -> sqlx::Result<bool> {
    let (to_orderers, point) = letter.to.columns();
    let updated = sqlx::query(
        "UPDATE newsletters SET subject = $2, text = $3, to_orderers = $4, pickup_point_id = $5,
             reply_to = $6, last_modified_at = NOW()
         WHERE id = $1 AND sent_at IS NULL",
    )
    .bind(id)
    .bind(letter.subject)
    .bind(letter.text)
    .bind(to_orderers)
    .bind(point)
    .bind(letter.reply_to)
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
    Ok(each_once(emails))
}

/// The orders waiting for their delivery `o`, of the customers `c`, at the
/// pickup point $1 or anywhere; only of the latest season: the year of the
/// newest order, in UTC, as the admin counts the years, so an old order never
/// marked as delivered doesn't count. At the time $2, if given: a letter goes
/// on to those it was sent to also after a new season's first order.
const WAITING: &str = "orders o JOIN customers c ON c.id = o.customer_id
    WHERE o.cancelled_at IS NULL AND o.delivered_at IS NULL
      AND ($1::uuid IS NULL OR o.pickup_point_id = $1)
      AND date_trunc('year', o.ordered_at AT TIME ZONE 'UTC') =
          (SELECT date_trunc('year', max(ordered_at) AT TIME ZONE 'UTC')
           FROM orders WHERE cancelled_at IS NULL
             AND ($2::timestamptz IS NULL OR ordered_at <= $2))";

async fn orderers_in(
    conn: &mut PgConnection,
    point: Option<Uuid>,
    at: Option<Timestamp>,
) -> sqlx::Result<Vec<String>> {
    let emails: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT c.email FROM {WAITING} ORDER BY o.ordered_at, o.id"
    )))
    .bind(point)
    .bind(at)
    .fetch_all(conn)
    .await?;
    Ok(each_once(emails))
}

/// The addresses a letter goes to now
async fn recipients_in(conn: &mut PgConnection, to: Audience) -> sqlx::Result<Vec<String>> {
    match to {
        Audience::Readers => readers_in(conn).await,
        Audience::Orderers(point) => orderers_in(conn, point, None).await,
    }
}

/// How many get a letter sent now
pub async fn recipient_count(db: &PgPool, to: Audience) -> sqlx::Result<usize> {
    let mut conn = db.acquire().await?;
    Ok(recipients_in(&mut conn, to).await?.len())
}

/// The addresses as first written, each once
fn each_once(emails: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    emails
        .into_iter()
        .map(|email| email.trim().to_string())
        .filter(|email| !email.is_empty() && seen.insert(email.to_lowercase()))
        .collect()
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

/// Starts sending the draft: an email for each of its recipients. The number of them,
/// or None if it was sent already or changed after `seen`, the
/// last_modified_at of what the sender looked at.
pub async fn start(
    db: &PgPool,
    id: Uuid,
    user: Uuid,
    seen: Timestamp,
) -> sqlx::Result<Option<usize>> {
    let mut tx = db.begin().await?;
    let started: Option<(bool, Option<Uuid>)> = sqlx::query_as(
        "UPDATE newsletters SET sent_at = NOW(), sent_by = $2
         WHERE id = $1 AND sent_at IS NULL AND last_modified_at = $3
         RETURNING to_orderers, pickup_point_id",
    )
    .bind(id)
    .bind(user)
    .bind(seen)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((to_orderers, point)) = started else {
        return Ok(None);
    };
    let readers = recipients_in(&mut tx, Audience::new(to_orderers, point)).await?;
    queue(&mut tx, id, &readers).await?;
    tx.commit().await?;
    Ok(Some(readers.len()))
}

/// For how many days a sent letter can still be sent to those who came after
/// it: an old one may not hold any more, and its emails are deleted in a year
pub const LATER_DAYS: i32 = 30;

/// The addresses the letter would go to now but hasn't been sent to: joined
/// the newsletter, or ordered, after it was sent. None for a draft, a stopped
/// or an old one. Those whose email failed aren't among them, see
/// `retry_failed`.
async fn later_in(conn: &mut PgConnection, id: Uuid) -> sqlx::Result<Vec<String>> {
    let to: Option<(bool, Option<Uuid>)> = sqlx::query_as(
        "SELECT to_orderers, pickup_point_id FROM newsletters
         WHERE id = $1 AND stopped_at IS NULL AND sent_at > NOW() - make_interval(days => $2)",
    )
    .bind(id)
    .bind(LATER_DAYS)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((to_orderers, point)) = to else {
        return Ok(Vec::new());
    };
    let had: Vec<String> = sqlx::query_scalar(
        "SELECT email FROM newsletter_emails WHERE newsletter_id = $1 AND NOT is_test",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let had: HashSet<String> = had
        .iter()
        .map(|email| email.trim().to_lowercase())
        .collect();
    let mut later = recipients_in(conn, Audience::new(to_orderers, point)).await?;
    later.retain(|email| !had.contains(&email.to_lowercase()));
    Ok(later)
}

/// How many have come after the letter was sent
pub async fn later_count(db: &PgPool, id: Uuid) -> sqlx::Result<usize> {
    let mut conn = db.acquire().await?;
    Ok(later_in(&mut conn, id).await?.len())
}

/// Sends a sent letter also to those who came after it. The number of them.
pub async fn send_to_later(db: &PgPool, id: Uuid) -> sqlx::Result<usize> {
    let mut tx = db.begin().await?;
    // Pressed twice, the second waits here and finds nobody new
    sqlx::query("SELECT id FROM newsletters WHERE id = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let later = later_in(&mut tx, id).await?;
    queue(&mut tx, id, &later).await?;
    tx.commit().await?;
    Ok(later.len())
}

/// An email of the letter for each address, for the worker to send
async fn queue(conn: &mut PgConnection, id: Uuid, emails: &[String]) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO newsletter_emails (newsletter_id, email) SELECT $1, unnest($2::text[])",
    )
    .bind(id)
    .bind(emails)
    .execute(&mut *conn)
    .await?;
    wake_worker(conn).await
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
         RETURNING newsletter_emails.id, email, is_test, subject, text, to_orderers,
                   pickup_point_id, reply_to, newsletter_emails.created_at"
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

/// Whether the email's reader still gets it: is on the newsletter, or has an
/// order waiting, of the season it was sent in
pub async fn is_recipient(db: &PgPool, email: &DueEmail) -> sqlx::Result<bool> {
    let mut conn = db.acquire().await?;
    let now = match email.audience() {
        Audience::Readers => readers_in(&mut conn).await?,
        Audience::Orderers(point) => orderers_in(&mut conn, point, Some(email.created_at)).await?,
    };
    Ok(now
        .iter()
        .any(|reader| db::same_email(reader, &email.email)))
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
    /// About their order, not the newsletter
    pub to_orderers: bool,
    pub is_test: bool,
    pub created_at: Timestamp,
    pub sent_at: Option<Timestamp>,
    pub left_at: Option<Timestamp>,
    pub last_error: Option<String>,
}

/// The emails to any of the addresses
pub async fn sent_to(conn: &mut PgConnection, emails: &[String]) -> sqlx::Result<Vec<SentTo>> {
    let mut all: Vec<SentTo> = sqlx::query_as(
        "SELECT email, subject, to_orderers, is_test, e.created_at, e.sent_at, left_at, last_error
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
