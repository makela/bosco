//! The email worker against a real PostgreSQL, as in `site.rs`: a job is
//! worked as IHP's job runner works it. Run with `./test.sh`.

use std::time::Duration;

use bosco_web::db::{self, NewCustomer, Product};
use bosco_web::l10n::Locale;
use bosco_web::newsletters;
use bosco_web::worker::{MAX_ATTEMPTS, Mailer, Outcome, Worker};
use lettre::transport::stub::AsyncStubTransport;
use sqlx::PgPool;
use uuid::Uuid;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What IHP put in a database before the app's schema
const IHP_SCHEMA: &str = include_str!("../../db/IHPSchema.sql");

/// The schema, a product and payment instructions
async fn shop(db: &PgPool) -> Result<Product, Box<dyn std::error::Error>> {
    sqlx::raw_sql(IHP_SCHEMA).execute(db).await?;
    sqlx::raw_sql(include_str!("../../db/Schema.sql"))
        .execute(db)
        .await?;
    let producer: Uuid = sqlx::query_scalar(
        "INSERT INTO producers (name, subject, description)
         VALUES ('Bosco Falconeria', '', '') RETURNING id",
    )
    .fetch_one(db)
    .await?;
    sqlx::query("INSERT INTO payment_instructions (text) VALUES ('Pay to FI12 3456')")
        .execute(db)
        .await?;
    Ok(sqlx::query_as(
        "INSERT INTO products (producer_id, name, description, package, price)
         VALUES ($1, 'Olive oil', '', '3 l', 5100)
         RETURNING id, producer_id, name, description, package, price, ordering",
    )
    .bind(producer)
    .fetch_one(db)
    .await?)
}

/// An order, made as the site makes them, with its email job
async fn order(db: &PgPool, product: &Product) -> sqlx::Result<Uuid> {
    let customer = NewCustomer {
        first_name: "Anna".into(),
        last_name: "Virtanen".into(),
        email: "anna@example.com".into(),
        phone: "040 123 4567".into(),
        street_address: "Testikatu 1".into(),
        postal_code: "00100".into(),
        city: "Helsinki".into(),
        ..NewCustomer::default()
    };
    db::create_order(db, &customer, &[(product, 2)], None, true).await
}

#[derive(Debug, sqlx::FromRow)]
struct Job {
    id: Uuid,
    status: String,
    attempts_count: i32,
    locked_by: Option<Uuid>,
    last_error: Option<String>,
    /// Seconds from now to run_at
    due_in: f64,
}

async fn jobs(db: &PgPool) -> sqlx::Result<Vec<Job>> {
    sqlx::query_as(
        "SELECT id, status::text, attempts_count, locked_by, last_error,
                EXTRACT(EPOCH FROM run_at - NOW())::float8 AS due_in
         FROM email_order_jobs ORDER BY created_at",
    )
    .fetch_all(db)
    .await
}

fn worker(db: &PgPool, mailer: Mailer) -> Worker {
    Worker::new(db.clone(), Locale::En, mailer)
}

#[sqlx::test(migrations = false)]
async fn sends_the_order_email(db: PgPool) -> TestResult {
    let product = shop(&db).await?;
    order(&db, &product).await?;
    let stub = AsyncStubTransport::new_ok();
    let worker = worker(&db, Mailer::Stub(stub.clone()));

    let (job, outcome) = worker.run_next().await?.ok_or("no job")?;
    assert_eq!(outcome, Outcome::Succeeded);
    let [done] = &jobs(&db).await?[..] else {
        panic!("one job")
    };
    assert_eq!(done.id, job);
    assert_eq!(done.status, "job_status_succeeded");
    assert_eq!(done.attempts_count, 1);
    assert_eq!(done.locked_by, None);

    let sent = stub.messages().await;
    let [(envelope, message)] = &sent[..] else {
        panic!("one email")
    };
    assert_eq!(envelope.to()[0].to_string(), "anna@example.com");
    assert!(message.contains("Subject: Bosco Falconeria Olive Oil Order"));
    assert!(message.contains("Pay to FI12 3456"), "{message}");

    assert!(worker.run_next().await?.is_none(), "nothing left");
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn emails_a_newsletter_sign_ups_confirmation_link(db: PgPool) -> TestResult {
    shop(&db).await?;
    let signup = |email: &'static str| bosco_web::db::NewCustomer {
        first_name: "Uutis".into(),
        last_name: "Tilaaja".into(),
        email: email.into(),
        newsletter: true,
        ..Default::default()
    };
    bosco_web::db::create_signup(&db, &signup("uutiset@example.com")).await?;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM newsletter_signups")
        .fetch_one(&db)
        .await?;
    let stub = AsyncStubTransport::new_ok();
    let mut sender = worker(&db, Mailer::Stub(stub.clone()));
    sender.site_url = "https://tilaus.example.fi/".into();
    assert!(sender.confirm_next_signup().await?);
    assert!(!sender.confirm_next_signup().await?, "sent once");
    let sent = stub.messages().await;
    let [(envelope, message)] = &sent[..] else {
        panic!("one email")
    };
    assert_eq!(envelope.to()[0].to_string(), "uutiset@example.com");
    // The name could be anything, written to a stranger
    assert!(!message.contains("Tilaaja"), "{message}");
    // Quoted-printable, as mail programs decode it
    let message = message
        .replace("=\r\n", "")
        .replace("=\n", "")
        .replace("=3D", "=");
    assert!(
        message.contains("Subject: Confirm the newsletter"),
        "{message}"
    );
    assert!(
        message.contains(&format!(
            "https://tilaus.example.fi/ConfirmNewsletter?id={id}"
        )),
        "{message}"
    );
    assert!(message.contains("If you didn't sign up"), "{message}");

    // A failed one is tried again 30 seconds later
    bosco_web::db::create_signup(&db, &signup("toinen@example.com")).await?;
    let failing = worker(&db, Mailer::Stub(AsyncStubTransport::new_error()));
    assert!(failing.confirm_next_signup().await?);
    assert!(!failing.confirm_next_signup().await?, "not at once");
    let (attempts, error): (i32, Option<String>) = sqlx::query_as(
        "SELECT attempts, last_error FROM newsletter_signups WHERE email = 'toinen@example.com'",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(attempts, 1);
    assert!(error.is_some());
    sqlx::query("UPDATE newsletter_signups SET tried_at = NOW() - interval '31 seconds'")
        .execute(&db)
        .await?;
    assert!(failing.confirm_next_signup().await?);
    // then after longer and longer, for two days
    let again = |attempts: i32, minutes: i32| {
        let (db, failing) = (&db, &failing);
        async move {
            sqlx::query(
                "UPDATE newsletter_signups SET attempts = $1,
                     tried_at = NOW() - make_interval(mins => $2) WHERE sent_at IS NULL",
            )
            .bind(attempts)
            .bind(minutes)
            .execute(db)
            .await?;
            failing.confirm_next_signup().await
        }
    };
    assert!(!again(2, 1).await?);
    assert!(again(2, 3).await?);
    assert!(!again(9, 11 * 60).await?);
    assert!(again(9, 12 * 60 + 1).await?);
    assert!(!again(10, 24 * 60).await?, "given up");

    // A week later the sign-ups go
    sqlx::query("UPDATE newsletter_signups SET created_at = NOW() - interval '7 days 1 minute'")
        .execute(&db)
        .await?;
    assert_eq!(bosco_web::db::purge_signups(&db).await?, 2);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn takes_the_oldest_job_first(db: PgPool) -> TestResult {
    let product = shop(&db).await?;
    let first = order(&db, &product).await?;
    order(&db, &product).await?;
    let worker = worker(&db, Mailer::Stub(AsyncStubTransport::new_ok()));
    let (job, _) = worker.run_next().await?.ok_or("no job")?;
    let order_id: Uuid = sqlx::query_scalar("SELECT order_id FROM email_order_jobs WHERE id = $1")
        .bind(job)
        .fetch_one(&db)
        .await?;
    assert_eq!(order_id, first);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_failed_email_is_tried_again_30_seconds_later(db: PgPool) -> TestResult {
    let product = shop(&db).await?;
    order(&db, &product).await?;
    let worker = worker(&db, Mailer::Stub(AsyncStubTransport::new_error()));

    let (_, outcome) = worker.run_next().await?.ok_or("no job")?;
    assert_eq!(outcome, Outcome::Retry("stub error".into()));
    let [job] = &jobs(&db).await?[..] else {
        panic!("one job")
    };
    assert_eq!(job.status, "job_status_retry");
    assert_eq!(job.last_error.as_deref(), Some("stub error"));
    assert_eq!(job.locked_by, None);
    assert!((25.0..=30.0).contains(&job.due_in), "due in {}", job.due_in);
    assert!(worker.run_next().await?.is_none(), "not due yet");
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn gives_up_after_10_tries(db: PgPool) -> TestResult {
    let product = shop(&db).await?;
    order(&db, &product).await?;
    sqlx::query("UPDATE email_order_jobs SET status = 'job_status_retry', attempts_count = $1")
        .bind(MAX_ATTEMPTS - 1)
        .execute(&db)
        .await?;
    let worker = worker(&db, Mailer::Stub(AsyncStubTransport::new_error()));

    let (_, outcome) = worker.run_next().await?.ok_or("no job")?;
    assert_eq!(outcome, Outcome::Failed("stub error".into()));
    let [job] = &jobs(&db).await?[..] else {
        panic!("one job")
    };
    assert_eq!(job.status, "job_status_failed");
    assert_eq!(job.attempts_count, 10);
    assert!(worker.run_next().await?.is_none());
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn with_emails_off_only_logs_it(db: PgPool) -> TestResult {
    let product = shop(&db).await?;
    order(&db, &product).await?;
    let (_, outcome) = worker(&db, Mailer::Off).run_next().await?.ok_or("no job")?;
    assert_eq!(outcome, Outcome::Succeeded);
    assert_eq!(jobs(&db).await?[0].status, "job_status_succeeded");
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn leaves_a_job_another_worker_has(db: PgPool) -> TestResult {
    let product = shop(&db).await?;
    order(&db, &product).await?;
    sqlx::query(
        "UPDATE email_order_jobs
         SET status = 'job_status_running', locked_by = $1, locked_at = NOW()",
    )
    .bind(Uuid::from_u128(1))
    .execute(&db)
    .await?;
    let worker = worker(&db, Mailer::Stub(AsyncStubTransport::new_ok()));
    assert!(worker.run_next().await?.is_none());
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn takes_back_jobs_a_stopped_worker_left(db: PgPool) -> TestResult {
    let product = shop(&db).await?;
    let recent = order(&db, &product).await?;
    let stale = order(&db, &product).await?;
    let ancient = order(&db, &product).await?;
    for (order_id, locked) in [
        (recent, "1 minute"),
        (stale, "11 minutes"),
        (ancient, "2 days"),
    ] {
        sqlx::query(
            "UPDATE email_order_jobs
             SET status = 'job_status_running', locked_by = $2,
                 locked_at = NOW() - $3::interval
             WHERE order_id = $1",
        )
        .bind(order_id)
        .bind(Uuid::from_u128(1))
        .bind(locked)
        .execute(&db)
        .await?;
    }
    worker(&db, Mailer::Off).recover_stale().await?;

    let statuses: Vec<String> =
        sqlx::query_scalar("SELECT status::text FROM email_order_jobs ORDER BY created_at")
            .fetch_all(&db)
            .await?;
    assert_eq!(
        statuses,
        [
            "job_status_running",
            "job_status_retry",
            "job_status_failed"
        ]
    );
    Ok(())
}

/// The worker running, as the service runs it: a new order wakes it at once
/// through IHP's trigger, not at its next look a minute later
#[sqlx::test(migrations = false)]
async fn a_new_order_wakes_the_worker(db: PgPool) -> TestResult {
    let product = shop(&db).await?;
    let stub = AsyncStubTransport::new_ok();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(worker(&db, Mailer::Stub(stub.clone())).run(async {
        let _ = stopped.await;
    }));
    // Waits until it listens, which is when it has installed the trigger
    for _ in 0..50 {
        let listening: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE query LIKE 'LISTEN%')",
        )
        .fetch_one(&db)
        .await?;
        if listening {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    order(&db, &product).await?;
    for _ in 0..50 {
        if jobs(&db).await?[0].status == "job_status_succeeded" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(jobs(&db).await?[0].status, "job_status_succeeded");
    assert_eq!(stub.messages().await.len(), 1);

    stop.send(()).map_err(|()| "stopped already")?;
    running.await??;
    Ok(())
}

/// A newsletter on its way to these readers
async fn newsletter(db: &PgPool, emails: &[&str]) -> Result<Uuid, Box<dyn std::error::Error>> {
    let user: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash) VALUES ('boss@example.com', 'x') RETURNING id",
    )
    .fetch_one(db)
    .await?;
    for email in emails {
        sqlx::query("INSERT INTO customers (email, phone, subscribed_at) VALUES ($1, '', NOW())")
            .bind(email)
            .execute(db)
            .await?;
    }
    let text = "Oliivit **kypsyvat**\n\n![Puu](/pictures/1.jpg)";
    let id = newsletters::create(
        db,
        &bosco_web::newsletters::Letter {
            to: bosco_web::newsletters::Audience::Readers,
            reply_to: "kirjoittaja@example.com",
            subject: "Sadonkorjuu",
            text,
        },
    )
    .await?;
    let draft = newsletters::find(db, id).await?.ok_or("no draft")?;
    let count = newsletters::start(db, id, user, draft.last_modified_at).await?;
    assert_eq!(count, Some(emails.len()));
    Ok(id)
}

/// As if this many minutes had gone since the emails were tried
async fn minutes_later(db: &PgPool, minutes: i32) -> sqlx::Result<()> {
    sqlx::query("UPDATE newsletter_emails SET tried_at = tried_at - make_interval(mins => $1)")
        .bind(minutes)
        .execute(db)
        .await
        .map(drop)
}

/// A script that signs up address after address doesn't get them all emailed
#[sqlx::test(migrations = false)]
async fn only_so_many_sign_ups_are_emailed_in_an_hour(db: PgPool) -> TestResult {
    shop(&db).await?;
    for i in 0..=db::SIGNUPS_PER_HOUR {
        let customer = NewCustomer {
            first_name: "Uutis".into(),
            email: format!("{i}@example.com"),
            ..NewCustomer::default()
        };
        // The second within a day isn't taken
        db::create_signup(&db, &customer).await?;
        db::create_signup(&db, &customer).await?;
    }
    let stub = AsyncStubTransport::new_ok();
    let sender = worker(&db, Mailer::Stub(stub.clone()));
    let all = usize::try_from(db::SIGNUPS_PER_HOUR)?;
    while sender.confirm_next_signup().await? {}
    assert_eq!(stub.messages().await.len(), all);
    // The last one's turn comes
    sqlx::query("UPDATE newsletter_signups SET tried_at = tried_at - interval '61 minutes'")
        .execute(&db)
        .await?;
    while sender.confirm_next_signup().await? {}
    assert_eq!(stub.messages().await.len(), all + 1);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn each_reader_gets_the_newsletter_with_their_own_link(db: PgPool) -> TestResult {
    shop(&db).await?;
    let id = newsletter(&db, &["a@example.com", "b@example.com"]).await?;
    let stub = AsyncStubTransport::new_ok();
    let mut sender = worker(&db, Mailer::Stub(stub.clone()));
    sender.site_url = "https://tilaus.example.fi/".into();
    sender.newsletters_per_hour = 60;

    assert!(sender.send_next_newsletter().await?);
    // The next a minute later, by another worker too
    assert!(!sender.send_next_newsletter().await?, "too soon");
    let wait = newsletters::next_in(&db, 60).await?.ok_or("none waits")?;
    assert!((50.0..=60.0).contains(&wait), "{wait}");
    // But a test goes at once
    newsletters::queue_test(&db, id, "boss@example.com").await?;
    assert_eq!(newsletters::next_in(&db, 60).await?, Some(0.0));
    assert!(sender.send_next_newsletter().await?);
    minutes_later(&db, 1).await?;
    assert!(sender.send_next_newsletter().await?);
    minutes_later(&db, 60).await?;
    assert!(!sender.send_next_newsletter().await?, "all sent");
    assert_eq!(newsletters::next_in(&db, 60).await?, None);

    let sent = stub.messages().await;
    let to: Vec<String> = sent.iter().map(|(e, _)| e.to()[0].to_string()).collect();
    assert_eq!(to, ["a@example.com", "boss@example.com", "b@example.com"]);
    let mut codes = Vec::new();
    for (envelope, message) in &sent {
        let code: Uuid = sqlx::query_scalar("SELECT id FROM newsletter_emails WHERE email = $1")
            .bind(envelope.to()[0].to_string())
            .fetch_one(&db)
            .await?;
        let link = format!("https://tilaus.example.fi/LeaveNewsletter?code={code}");
        // Unfolded, as mail programs read the headers
        let headers = message
            .split("\r\n\r\n")
            .next()
            .unwrap_or_default()
            .replace("\r\n ", " ")
            .replace("  ", " ");
        assert!(headers.contains("Subject: Sadonkorjuu"), "{headers}");
        assert!(
            headers.contains(&format!("List-Unsubscribe: <{link}>")),
            "{headers}"
        );
        assert!(headers.contains("List-Unsubscribe-Post: List-Unsubscribe=One-Click"));
        let body = message.replace("=\r\n", "").replace("=3D", "=");
        assert!(body.contains(&format!("href=\"{link}\"")), "{body}");
        assert!(body.contains(&format!("newsletter: {link}")), "{body}");
        assert!(body.contains("<strong>kypsyvat</strong>"), "{body}");
        assert!(
            body.contains("src=\"https://tilaus.example.fi/pictures/1.jpg\""),
            "{body}"
        );
        codes.push(code);
    }
    codes.dedup();
    assert_eq!(codes.len(), 3);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn one_who_left_meanwhile_or_a_stop_gets_no_newsletter(db: PgPool) -> TestResult {
    shop(&db).await?;
    let id = newsletter(&db, &["a@example.com", "B@example.com", "c@example.com"]).await?;
    db::unsubscribe(&db, "a@example.com").await?;
    let stub = AsyncStubTransport::new_ok();
    let sender = worker(&db, Mailer::Stub(stub.clone()));
    assert!(sender.send_next_newsletter().await?);
    assert!(stub.messages().await.is_empty(), "a left");
    assert!(sender.send_next_newsletter().await?, "b without a wait");
    assert_eq!(stub.messages().await.len(), 1);

    newsletters::stop(&db, id).await?;
    minutes_later(&db, 60).await?;
    assert!(!sender.send_next_newsletter().await?, "stopped");
    assert_eq!(newsletters::next_in(&db, 100).await?, None);
    newsletters::resume(&db, id).await?;
    assert!(sender.send_next_newsletter().await?);
    let progress = newsletters::progress(&db, id).await?;
    assert_eq!(
        (progress.sent, progress.waiting, progress.failed),
        (2, 0, 0)
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_failed_newsletter_email_waits_and_the_others_go_first(db: PgPool) -> TestResult {
    shop(&db).await?;
    let id = newsletter(&db, &["a@example.com", "b@example.com"]).await?;
    let failing = worker(&db, Mailer::Stub(AsyncStubTransport::new_error()));
    assert!(failing.send_next_newsletter().await?);
    minutes_later(&db, 1).await?;
    let stub = AsyncStubTransport::new_ok();
    let working = worker(&db, Mailer::Stub(stub.clone()));
    assert!(working.send_next_newsletter().await?);
    assert_eq!(
        stub.messages().await[0].0.to()[0].to_string(),
        "b@example.com"
    );
    minutes_later(&db, 5).await?;
    assert!(!failing.send_next_newsletter().await?, "15 minutes apart");
    for _ in 1..newsletters::MAX_ATTEMPTS {
        minutes_later(&db, 15).await?;
        assert!(failing.send_next_newsletter().await?);
    }
    minutes_later(&db, 15).await?;
    assert!(!failing.send_next_newsletter().await?, "given up");
    assert_eq!(newsletters::progress(&db, id).await?.failed, 1);
    let failures = newsletters::failures(&db, id).await?;
    assert_eq!(failures[0].email, "a@example.com");
    assert_eq!(failures[0].last_error.as_deref(), Some("stub error"));
    newsletters::retry_failed(&db, id).await?;
    assert!(working.send_next_newsletter().await?);
    let progress = newsletters::progress(&db, id).await?;
    assert_eq!((progress.sent, progress.failed), (2, 0));
    Ok(())
}

/// The worker itself: woken by the order and the newsletter, the order first
#[sqlx::test(migrations = false)]
async fn the_running_worker_sends_orders_before_the_newsletter(db: PgPool) -> TestResult {
    let product = shop(&db).await?;
    newsletter(&db, &["a@example.com", "b@example.com"]).await?;
    order(&db, &product).await?;
    let stub = AsyncStubTransport::new_ok();
    let mut sender = worker(&db, Mailer::Stub(stub.clone()));
    sender.newsletters_per_hour = 36_000; // ten a second
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(sender.run(async {
        let _ = stopped.await;
    }));
    for _ in 0..200 {
        if stub.messages().await.len() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let _ = stop.send(());
    running.await??;
    let sent = stub.messages().await;
    let to: Vec<String> = sent.iter().map(|(e, _)| e.to()[0].to_string()).collect();
    assert_eq!(to, ["anna@example.com", "a@example.com", "b@example.com"]);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_year_later_only_the_newsletters_numbers_are_left(db: PgPool) -> TestResult {
    shop(&db).await?;
    let id = newsletter(&db, &["a@example.com", "b@example.com"]).await?;
    let sender = worker(&db, Mailer::Stub(AsyncStubTransport::new_ok()));
    assert!(sender.send_next_newsletter().await?);
    let code: Uuid =
        sqlx::query_scalar("SELECT id FROM newsletter_emails WHERE sent_at IS NOT NULL")
            .fetch_one(&db)
            .await?;
    assert!(newsletters::leave(&db, code).await?);
    assert_eq!(newsletters::purge(&db).await?, 0);
    newsletters::stop(&db, id).await?;
    sqlx::query("UPDATE newsletter_emails SET created_at = NOW() - interval '367 days'")
        .execute(&db)
        .await?;
    assert_eq!(newsletters::purge(&db).await?, 2);
    assert_eq!(newsletters::purge(&db).await?, 0);
    let progress = newsletters::progress(&db, id).await?;
    assert_eq!(
        (progress.sent, progress.failed, progress.left_through),
        (1, 1, 1)
    );
    assert!(!newsletters::leave(&db, code).await?, "the link is old");
    Ok(())
}

/// One about the orders has no unsubscribe link, and doesn't go to one whose
/// order was delivered before their turn
#[sqlx::test(migrations = false)]
async fn a_letter_about_the_orders_goes_to_those_still_waiting(db: PgPool) -> TestResult {
    let product = shop(&db).await?;
    let first = order(&db, &product).await?;
    // One of an earlier season, never marked as delivered, brings no letter
    let forgotten = order(&db, &product).await?;
    sqlx::query("UPDATE orders SET ordered_at = NOW() - interval '2 years' WHERE id = $1")
        .bind(forgotten)
        .execute(&db)
        .await?;
    let user: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash) VALUES ('boss@example.com', 'x') RETURNING id",
    )
    .fetch_one(&db)
    .await?;
    // On no newsletter
    db::unsubscribe(&db, "anna@example.com").await?;
    let stub = AsyncStubTransport::new_ok();
    let sender = worker(&db, Mailer::Stub(stub.clone()));
    for delivered in [false, true] {
        let to = newsletters::Audience::Orderers(None);
        let id = newsletters::create(
            &db,
            &bosco_web::newsletters::Letter {
                to,
                reply_to: "kirjoittaja@example.com",
                subject: "Toimitus",
                text: "Huomenna",
            },
        )
        .await?;
        let draft = newsletters::find(&db, id).await?.ok_or("no draft")?;
        let count = newsletters::start(&db, id, user, draft.last_modified_at).await?;
        assert_eq!(count, Some(1));
        if delivered {
            sqlx::query("UPDATE orders SET delivered_at = NOW() WHERE id = $1")
                .bind(first)
                .execute(&db)
                .await?;
        } else {
            // A new season's first order doesn't stop the letter
            let next = order(&db, &product).await?;
            sqlx::query(
                "UPDATE orders SET ordered_at = NOW() + interval '1 year', delivered_at = NOW()
                 WHERE id = $1",
            )
            .bind(next)
            .execute(&db)
            .await?;
        }
        minutes_later(&db, 60).await?;
        assert!(sender.send_next_newsletter().await?);
        assert_eq!(stub.messages().await.len(), 1);
        sqlx::query("DELETE FROM email_order_jobs")
            .execute(&db)
            .await?;
        sqlx::query("DELETE FROM ordered_products WHERE order_id IN (SELECT id FROM orders WHERE ordered_at > NOW())")
            .execute(&db)
            .await?;
        sqlx::query("DELETE FROM orders WHERE ordered_at > NOW()")
            .execute(&db)
            .await?;
    }
    let message = stub.messages().await[0].1.clone();
    assert!(message.contains("you have ordered"), "{message}");
    assert!(!message.contains("nsubscribe"), "{message}");
    Ok(())
}

/// Replies go where the letter says, its writer's address; a letter written
/// before letters had one uses the instance's MAIL_REPLY_TO. The letter comes
/// from the site's own address either way.
#[sqlx::test(migrations = false)]
async fn replies_go_to_the_letters_writer(db: PgPool) -> TestResult {
    let product = shop(&db).await?;
    order(&db, &product).await?;
    let user: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash) VALUES ('boss@example.com', 'x') RETURNING id",
    )
    .fetch_one(&db)
    .await?;
    let stub = AsyncStubTransport::new_ok();
    let mut sender = worker(&db, Mailer::Stub(stub.clone()));
    sender.addresses = bosco_web::mail::Addresses::parse(
        Some("Bosco <tilaus@example.fi>"),
        Some("tila@example.fi"),
    )?;
    for written in ["Promoottori <kirjoittaja@example.com>", ""] {
        let id = newsletters::create(
            &db,
            &newsletters::Letter {
                to: newsletters::Audience::Orderers(None),
                reply_to: written,
                subject: "Toimitus",
                text: "Huomenna",
            },
        )
        .await?;
        if written.is_empty() {
            sqlx::query("UPDATE newsletters SET reply_to = NULL WHERE id = $1")
                .bind(id)
                .execute(&db)
                .await?;
        }
        let draft = newsletters::find(&db, id).await?.ok_or("no draft")?;
        newsletters::start(&db, id, user, draft.last_modified_at).await?;
        minutes_later(&db, 60).await?;
        assert!(sender.send_next_newsletter().await?);
    }
    let headers: Vec<String> = stub
        .messages()
        .await
        .into_iter()
        .map(|(_, message)| {
            message
                .split("\r\n\r\n")
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    let [writers, old] = &headers[..] else {
        panic!("two letters: {headers:?}")
    };
    for headers in [writers, old] {
        assert!(
            headers.contains("From: Bosco <tilaus@example.fi>"),
            "{headers}"
        );
    }
    assert!(
        writers.contains("Reply-To: Promoottori <kirjoittaja@example.com>"),
        "{writers}"
    );
    assert!(old.contains("Reply-To: tila@example.fi"), "{old}");
    Ok(())
}
