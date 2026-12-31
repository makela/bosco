//! The email worker, the IHP app's `Web/Job/EmailOrder.hs` and IHP's job
//! queue: it sends the order email of each job in `email_order_jobs`, which
//! orders put there (both the IHP app's and the Rust site's).
//!
//! It works the table as IHP's job runner does, so either can take a job,
//! and both could run at once:
//! - a job is taken with `FOR UPDATE SKIP LOCKED`, marked running and
//!   locked by this worker, and its attempt counted
//! - a failed one is tried again 30 seconds later, 10 times in all, and is
//!   then left failed, with the error in `last_error`
//! - one left running for 10 minutes (its worker stopped midway) is tried
//!   again, or marked failed after a day
//! - new jobs wake the worker through IHP's trigger and channel
//!   (`job_available_email_order_jobs`), and it looks for jobs every minute
//!   too, in case it missed a notice

use std::future::Future;
use std::time::Duration;

use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::stub::AsyncStubTransport;
use lettre::{AsyncSendmailTransport, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use sqlx::PgPool;
use sqlx::postgres::PgListener;
use uuid::Uuid;

use crate::db;
use crate::l10n::Locale;
use crate::mail::{Addresses, newsletter_confirmation, newsletter_mail, order_mail};
use crate::newsletters;

/// Tries of a job before it's left failed, IHP's default
pub const MAX_ATTEMPTS: i32 = 10;
/// Seconds between tries, IHP's default
pub const RETRY_AFTER: i32 = 30;
/// Seconds a job may stay running before it's taken as abandoned, IHP's
/// default
pub const STALE_AFTER: i32 = 600;
/// The newsletter's pace unless the instance sets another
pub const NEWSLETTERS_PER_HOUR: u32 = 100;
/// How often to look for jobs without a notice, IHP's default
const POLL: Duration = Duration::from_secs(60);
const CHANNEL: &str = "job_available_email_order_jobs";

/// How the emails go out
pub enum Mailer {
    Smtp(AsyncSmtpTransport<Tokio1Executor>),
    /// The local sendmail, as the IHP app without SMTP_HOST (development)
    Sendmail(AsyncSendmailTransport<Tokio1Executor>),
    /// They don't: the worker only logs them (SEND_EMAILS=0)
    Off,
    /// For tests: keeps them, or fails as told
    Stub(AsyncStubTransport),
}

/// How the SMTP connection is secured, as the module's smtp.encryption
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encryption {
    StartTls,
    Tls,
    None,
}

impl Encryption {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "starttls" => Ok(Self::StartTls),
            "tls" => Ok(Self::Tls),
            "none" => Ok(Self::None),
            other => Err(format!(
                "SMTP_ENCRYPTION should be starttls, tls or none, got {other}"
            )),
        }
    }
}

impl Mailer {
    pub fn smtp(
        host: &str,
        port: u16,
        encryption: Encryption,
        login: Option<(String, String)>,
    ) -> Result<Self, lettre::transport::smtp::Error> {
        let builder = match encryption {
            Encryption::StartTls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host)?,
            Encryption::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(host)?,
            Encryption::None => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host),
        };
        let builder = builder.port(port);
        let builder = match login {
            Some((user, password)) => builder.credentials(Credentials::new(user, password)),
            None => builder,
        };
        Ok(Self::Smtp(builder.build()))
    }

    pub fn sendmail() -> Self {
        Self::Sendmail(AsyncSendmailTransport::new())
    }

    async fn send(&self, message: Message) -> Result<(), String> {
        match self {
            Self::Smtp(smtp) => smtp
                .send(message)
                .await
                .map(drop)
                .map_err(|e| e.to_string()),
            Self::Sendmail(sendmail) => sendmail.send(message).await.map_err(|e| e.to_string()),
            Self::Stub(stub) => stub.send(message).await.map_err(|e| e.to_string()),
            Self::Off => Ok(()),
        }
    }
}

pub struct Worker {
    pub db: PgPool,
    pub locale: Locale,
    pub mailer: Mailer,
    /// Who the emails are from, and where replies go
    pub addresses: Addresses,
    /// Marks the jobs this worker has taken (`locked_by`)
    pub id: Uuid,
    /// The site's address, for the newsletter confirmation links
    /// (`IHP_BASEURL`)
    pub site_url: String,
    /// The newsletter's emails in an hour at most, so that the email provider
    /// doesn't block the account, which sends the orders too
    /// (`NEWSLETTER_PER_HOUR`)
    pub newsletters_per_hour: u32,
}

/// An email's error for the log without the address, which mail servers
/// repeat in their answers. The admin sees it whole.
fn without_address(error: &str, address: &str) -> String {
    let address = address.trim();
    if address.is_empty() {
        return error.to_string();
    }
    error
        .replace(address, "(address)")
        .replace(&address.to_lowercase(), "(address)")
}

/// What became of a job
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Succeeded,
    /// Failed, to be tried again
    Retry(String),
    /// Failed for the last time
    Failed(String),
}

impl Worker {
    pub fn new(db: PgPool, locale: Locale, mailer: Mailer) -> Self {
        Self {
            db,
            locale,
            mailer,
            addresses: Addresses::default(),
            id: Uuid::new_v4(),
            site_url: "http://localhost:8003".to_string(),
            newsletters_per_hour: NEWSLETTERS_PER_HOUR,
        }
    }

    /// Takes the next job that is due, if any, and does it
    pub async fn run_next(&self) -> sqlx::Result<Option<(Uuid, Outcome)>> {
        let Some((job, order_id, attempts)): Option<(Uuid, Uuid, i32)> = sqlx::query_as(
            "UPDATE email_order_jobs
             SET status = 'job_status_running', locked_at = NOW(), locked_by = $1,
                 attempts_count = attempts_count + 1
             WHERE id IN (
                 SELECT id FROM email_order_jobs
                 WHERE (status = 'job_status_not_started' OR status = 'job_status_retry')
                   AND locked_by IS NULL AND run_at <= NOW()
                 ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED)
             RETURNING id, order_id, attempts_count",
        )
        .bind(self.id)
        .fetch_optional(&self.db)
        .await?
        else {
            return Ok(None);
        };

        let outcome = match self.perform(order_id).await {
            Ok(()) => {
                sqlx::query(
                    "UPDATE email_order_jobs
                     SET status = 'job_status_succeeded', locked_by = NULL, updated_at = NOW()
                     WHERE id = $1",
                )
                .bind(job)
                .execute(&self.db)
                .await?;
                tracing::info!(%job, %order_id, "sent the order email");
                Outcome::Succeeded
            }
            Err(error) => {
                let retry = attempts < MAX_ATTEMPTS;
                sqlx::query(
                    "UPDATE email_order_jobs
                     SET status = $2::job_status, locked_by = NULL, updated_at = NOW(),
                         last_error = $3,
                         run_at = CASE WHEN $4 THEN NOW() + make_interval(secs => $5)
                                       ELSE run_at END
                     WHERE id = $1",
                )
                .bind(job)
                .bind(if retry {
                    "job_status_retry"
                } else {
                    "job_status_failed"
                })
                .bind(&error)
                .bind(retry)
                .bind(f64::from(RETRY_AFTER))
                .execute(&self.db)
                .await?;
                tracing::warn!(%job, %order_id, attempts, retry, "the order email failed: {error}");
                if retry {
                    Outcome::Retry(error)
                } else {
                    Outcome::Failed(error)
                }
            }
        };
        Ok(Some((job, outcome)))
    }

    /// Sends the order's email
    async fn perform(&self, order_id: Uuid) -> Result<(), String> {
        let invoice = db::invoice(&self.db, order_id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no order {order_id}"))?;
        let instruction = db::payment_instruction(&self.db)
            .await
            .map_err(|e| e.to_string())?;
        if let Mailer::Off = self.mailer {
            tracing::info!("Emails are off for this instance: not sending order {order_id}");
            return Ok(());
        }
        let message = order_mail(
            &self.addresses,
            self.locale,
            &invoice,
            instruction.as_deref(),
        )?;
        self.mailer.send(message).await
    }

    /// Jobs left running by a worker that stopped: tried again, or, after a
    /// day, marked failed
    pub async fn recover_stale(&self) -> sqlx::Result<()> {
        sqlx::query(
            "UPDATE email_order_jobs
             SET status = 'job_status_retry', locked_by = NULL, locked_at = NULL, run_at = NOW()
             WHERE status = 'job_status_running'
               AND locked_at < NOW() - make_interval(secs => $1)
               AND locked_at > NOW() - interval '1 day'",
        )
        .bind(f64::from(STALE_AFTER))
        .execute(&self.db)
        .await?;
        sqlx::query(
            "UPDATE email_order_jobs
             SET status = 'job_status_failed', locked_by = NULL, locked_at = NULL,
                 last_error = 'Stale job: worker likely crashed'
             WHERE status = 'job_status_running' AND locked_at < NOW() - interval '1 day'",
        )
        .execute(&self.db)
        .await?;
        Ok(())
    }

    /// Emails the next newsletter sign-up's confirmation link, if one is
    /// due; whether there was one
    pub async fn confirm_next_signup(&self) -> sqlx::Result<bool> {
        let Some(signup) = db::next_signup(&self.db).await? else {
            return Ok(false);
        };
        let link = format!(
            "{}/ConfirmNewsletter?id={}",
            self.site_url.trim_end_matches('/'),
            signup.id
        );
        let sent = if let Mailer::Off = self.mailer {
            tracing::info!(
                "Emails are off for this instance: not sending a sign-up's confirmation"
            );
            Ok(())
        } else {
            match newsletter_confirmation(&self.addresses, self.locale, &signup, &link) {
                Ok(message) => self.mailer.send(message).await,
                Err(error) => Err(error),
            }
        };
        // The id is the link's code, so it isn't logged
        match &sent {
            Ok(()) => tracing::info!("sent a newsletter confirmation"),
            Err(error) => {
                let error = without_address(error, &signup.email);
                tracing::warn!("a newsletter confirmation failed: {error}");
            }
        }
        db::signup_tried(&self.db, signup.id, sent.err().as_deref()).await?;
        Ok(true)
    }

    /// Sends the next of a newsletter's emails, if one may go now; whether
    /// there was one. A reader who left before their turn gets none, nor one
    /// whose order was delivered or cancelled.
    pub async fn send_next_newsletter(&self) -> sqlx::Result<bool> {
        let Some(email) = newsletters::next_email(&self.db, self.newsletters_per_hour).await?
        else {
            return Ok(false);
        };
        if !email.is_test && !newsletters::is_recipient(&self.db, &email).await? {
            newsletters::drop_email(&self.db, email.id).await?;
            return Ok(true);
        }
        let sent = if let Mailer::Off = self.mailer {
            tracing::info!("Emails are off for this instance: not sending a newsletter");
            Ok(())
        } else {
            match newsletter_mail(&self.addresses, self.locale, &self.site_url, &email) {
                Ok(message) => self.mailer.send(message).await,
                Err(error) => Err(error),
            }
        };
        // The id is the link's code, so it isn't logged
        match &sent {
            Ok(()) => tracing::info!(test = email.is_test, "sent a newsletter's email"),
            Err(error) => {
                let error = without_address(error, &email.email);
                tracing::warn!("a newsletter's email failed: {error}");
            }
        }
        newsletters::tried(&self.db, email.id, sent.err().as_deref()).await?;
        Ok(true)
    }

    /// When to look at the newsletters again: at their next email's time, or
    /// with the next look for jobs
    async fn newsletter_wait(&self) -> Duration {
        match newsletters::next_in(&self.db, self.newsletters_per_hour).await {
            Ok(Some(seconds)) => Duration::from_secs_f64(seconds.clamp(0.05, POLL.as_secs_f64())),
            Ok(None) => POLL,
            Err(error) => {
                tracing::error!("looking for newsletters: {error}");
                POLL
            }
        }
    }

    /// Does every job that is due, and sends the sign-ups' confirmations
    async fn run_due(&self) {
        loop {
            match self.run_next().await {
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(error) => {
                    tracing::error!("taking a job: {error}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    return;
                }
            }
        }
        loop {
            match self.confirm_next_signup().await {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => {
                    tracing::error!("taking a sign-up: {error}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    return;
                }
            }
        }
    }

    /// Works the queue until `shutdown`, finishing the job at hand first
    pub async fn run(self, shutdown: impl Future<Output = ()>) -> sqlx::Result<()> {
        // IHP's trigger, the same as its worker installs, so orders wake this
        // one even where IHP's worker has never run
        if let Err(error) = sqlx::raw_sql(NOTIFY_TRIGGER).execute(&self.db).await {
            tracing::warn!("couldn't install the job trigger, looking every minute: {error}");
        }
        let mut listener = PgListener::connect_with(&self.db).await?;
        listener.listen(CHANNEL).await?;
        tracing::info!(worker = %self.id, "waiting for jobs");

        let mut poll = tokio::time::interval(POLL);
        let mut stale = tokio::time::interval(Duration::from_secs((STALE_AFTER / 2) as u64));
        tokio::pin!(shutdown);
        loop {
            self.run_due().await;
            // One at a time, so that an order's email never waits for more
            // than one of them
            let sent = match self.send_next_newsletter().await {
                Ok(sent) => sent,
                Err(error) => {
                    tracing::error!("taking a newsletter's email: {error}");
                    false
                }
            };
            let wait = if sent {
                Duration::ZERO
            } else {
                self.newsletter_wait().await
            };
            tokio::select! {
                () = &mut shutdown => return Ok(()),
                notice = listener.recv() => {
                    if let Err(error) = notice {
                        tracing::error!("listening for jobs: {error}");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
                _ = poll.tick() => {}
                () = tokio::time::sleep(wait) => {}
                _ = stale.tick() => {
                    if let Err(error) = self.recover_stale().await {
                        tracing::error!("recovering stale jobs: {error}");
                    }
                    if let Err(error) = db::purge_signups(&self.db).await {
                        tracing::error!("deleting expired sign-ups: {error}");
                    }
                }
            }
        }
    }
}

/// IHP's `createNotificationTriggerSQL` for this table, word for word
const NOTIFY_TRIGGER: &str = r#"DO $$
BEGIN
    CREATE OR REPLACE FUNCTION notify_job_queued_email_order_jobs() RETURNS TRIGGER AS $BODY$BEGIN
    PERFORM pg_notify('job_available_email_order_jobs', '');
    RETURN new;
END;
$BODY$ language plpgsql;
    DROP TRIGGER IF EXISTS did_insert_job_email_order_jobs ON email_order_jobs;
    CREATE TRIGGER did_insert_job_email_order_jobs AFTER INSERT ON "email_order_jobs" FOR EACH ROW WHEN (NEW.status = 'job_status_not_started' OR NEW.status = 'job_status_retry') EXECUTE PROCEDURE notify_job_queued_email_order_jobs();
    DROP TRIGGER IF EXISTS did_update_job_email_order_jobs ON email_order_jobs;
    CREATE TRIGGER did_update_job_email_order_jobs AFTER UPDATE ON "email_order_jobs" FOR EACH ROW WHEN (NEW.status = 'job_status_not_started' OR NEW.status = 'job_status_retry') EXECUTE PROCEDURE notify_job_queued_email_order_jobs();
EXCEPTION
    WHEN SQLSTATE 'XX000' THEN null; -- 'tuple concurrently updated': another connection installed it first
END; $$"#;

#[cfg(test)]
mod tests {
    use super::without_address;

    #[test]
    fn the_log_doesnt_have_the_address() {
        assert_eq!(
            without_address(
                "550 <Anna@example.com>: anna@example.com unknown",
                " Anna@example.com"
            ),
            "550 <(address)>: (address) unknown"
        );
        assert_eq!(without_address("timed out", ""), "timed out");
    }
}
