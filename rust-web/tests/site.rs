//! The public site against a real PostgreSQL: each test gets a database of
//! its own (`sqlx::test`) with IHP's base schema and the IHP app's
//! `db/Schema.sql`, so the tables are the ones the IHP app uses.
//! Mostly the IHP app's own tests of `Web/` (Test/Web), ported. Run with
//! `./test.sh`, which starts a throwaway PostgreSQL.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response, StatusCode, header};
use bosco_web::l10n::Locale;
use bosco_web::{AppState, Site, app};
use http_body_util::BodyExt;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What IHP put in a database before the app's schema
const IHP_SCHEMA: &str = include_str!("../../db/IHPSchema.sql");

async fn schema(db: &PgPool) -> TestResult {
    sqlx::raw_sql(IHP_SCHEMA).execute(db).await?;
    sqlx::raw_sql(include_str!("../../db/Schema.sql"))
        .execute(db)
        .await?;
    Ok(())
}

fn site(db: PgPool, demo: bool) -> Router {
    site_with(db, demo, false)
}

/// `secure_cookies` as with an https base URL
fn site_with(db: PgPool, demo: bool, secure_cookies: bool) -> Router {
    app(Arc::new(AppState {
        db,
        site: Site {
            locale: Locale::Fi,
            demo,
            asset_version: None,
            base_url: None,
            privacy_link: false,
        },
        static_dir: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../static")),
        session_key: bosco_web::session::Key::from_bytes(&[0; 96]).unwrap(),
        secure_cookies,
        emails_enabled: true,
    }))
}

struct Catalog {
    oil: Uuid,
    honey: Uuid,
    chocolate: Uuid,
    quetzal: Uuid,
}

/// An open shop: Bosco Falconeria's oil and honey, and Quetzal's chocolate
async fn shop(db: &PgPool) -> Result<Catalog, Box<dyn std::error::Error>> {
    schema(db).await?;
    welcome(db, "Tervetuloa **tilaamaan**", true).await?;
    let bosco = producer(db, "Bosco Falconeria", "Sisilia").await?;
    let quetzal = producer(db, "Quetzal", "Modica").await?;
    Ok(Catalog {
        oil: product(db, bosco, "Oliiviöljyä", "3 l", 5100).await?,
        honey: product(db, bosco, "Hunajaa", "250 g", 1010).await?,
        chocolate: product(db, quetzal, "Chilisuklaa", "60 g", 410).await?,
        quetzal,
    })
}

async fn welcome(db: &PgPool, text: &str, open: bool) -> TestResult {
    sqlx::query("INSERT INTO welcome_messages (text, is_ordering_enabled) VALUES ($1, $2)")
        .bind(text)
        .bind(open)
        .execute(db)
        .await?;
    Ok(())
}

async fn producer(db: &PgPool, name: &str, description: &str) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO producers (name, subject, description) VALUES ($1, '', $2) RETURNING id",
    )
    .bind(name)
    .bind(description)
    .fetch_one(db)
    .await
}

async fn product(
    db: &PgPool,
    producer: Uuid,
    name: &str,
    package: &str,
    price: i32,
) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO products (producer_id, name, description, package, price)
         VALUES ($1, $2, '', $3, $4) RETURNING id",
    )
    .bind(producer)
    .bind(name)
    .bind(package)
    .bind(price)
    .fetch_one(db)
    .await
}

async fn count(db: &PgPool, sql: &'static str) -> sqlx::Result<i64> {
    sqlx::query_scalar(sql).fetch_one(db).await
}

async fn get(app: &Router, uri: &str) -> Result<Response<Body>, Box<dyn std::error::Error>> {
    Ok(app
        .clone()
        .oneshot(Request::get(uri).body(Body::empty())?)
        .await?)
}

async fn get_with_cookie(
    app: &Router,
    uri: &str,
    cookie: &str,
) -> Result<Response<Body>, Box<dyn std::error::Error>> {
    Ok(app
        .clone()
        .oneshot(
            Request::get(uri)
                .header(header::COOKIE, cookie)
                .body(Body::empty())?,
        )
        .await?)
}

async fn post(
    app: &Router,
    uri: &str,
    fields: &[(&str, &str)],
) -> Result<Response<Body>, Box<dyn std::error::Error>> {
    let body = fields
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    Ok(app
        .clone()
        .oneshot(
            Request::post(uri)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))?,
        )
        .await?)
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            b' ' => "+".to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

async fn body(response: Response<Body>) -> Result<String, Box<dyn std::error::Error>> {
    Ok(String::from_utf8(
        response.into_body().collect().await?.to_bytes().to_vec(),
    )?)
}

fn location(response: &Response<Body>) -> &str {
    response
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

/// The flash cookie a redirect sets, as the browser sends it back
fn flash_cookie(response: &Response<Body>) -> String {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|c| c.starts_with("flash="))
        .and_then(|c| c.split(';').next())
        .unwrap_or("")
        .to_string()
}

/// A complete order's fields, with `changes` instead of the defaults
fn order_fields<'a>(
    email: &'a str,
    changes: &[(&'a str, &'a str)],
    quantities: &'a [(String, String)],
) -> Vec<(&'a str, &'a str)> {
    let mut fields: HashMap<&str, &str> = [
        ("firstName", "Maija"),
        ("lastName", "Virtanen"),
        ("billingName", ""),
        ("phone", "040 123 4567"),
        ("streetAddress", "Testikatu 1"),
        ("postalCode", "00100"),
        ("city", "Helsinki"),
        ("contact_me_by_fax_only", ""),
    ]
    .into_iter()
    .collect();
    fields.insert("email", email);
    fields.extend(changes.iter().copied());
    let mut fields: Vec<_> = fields.into_iter().collect();
    fields.extend(quantities.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    fields
}

fn quantities(lines: &[(Uuid, i64)]) -> Vec<(String, String)> {
    lines
        .iter()
        .map(|(id, q)| (id.to_string(), q.to_string()))
        .collect()
}

async fn order(
    app: &Router,
    email: &str,
    changes: &[(&str, &str)],
    lines: &[(Uuid, i64)],
) -> Result<Response<Body>, Box<dyn std::error::Error>> {
    let quantities = quantities(lines);
    post(
        app,
        "/CreateOrder",
        &order_fields(email, changes, &quantities),
    )
    .await
}

async fn customers_with(db: &PgPool, email: &str) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM customers WHERE email = $1")
        .bind(email)
        .fetch_one(db)
        .await
}

async fn ordered_quantities(db: &PgPool, email: &str) -> sqlx::Result<Vec<(Uuid, i32, i32)>> {
    sqlx::query_as(
        "SELECT product_id, quantity, unit_price FROM ordered_products
         JOIN orders ON orders.id = order_id JOIN customers ON customers.id = customer_id
         WHERE email = $1 ORDER BY quantity",
    )
    .bind(email)
    .fetch_all(db)
    .await
}

// The front page

#[sqlx::test(migrations = false)]
async fn front_page_shows_the_welcome_message_and_the_order_button(db: PgPool) -> TestResult {
    shop(&db).await?;
    let app = site(db.clone(), false);
    let page = body(get(&app, "/").await?).await?;
    assert!(page.contains("<strong>tilaamaan</strong>"), "{page}");
    assert!(page.contains(r#"href="/NewOrder""#));
    assert!(page.contains(r#"<html lang="fi">"#));
    assert!(page.contains("<title>Bosco Falconeria Öljytilaus</title>"));
    // In development, without a version; no scripts on the public pages
    // but the one that reloads them on changes (dev_reload)
    assert!(page.contains(r#"<link rel="stylesheet" href="/static/app.css">"#));
    assert_eq!(page.matches("<script").count(), 1, "{page}");
    assert!(page.contains(r#"<script src="/static/dev-reload.js" defer>"#));
    // Only a demo invites everyone to its admin
    assert!(!page.contains("/admin/NewSession"), "{page}");

    welcome(&db, "Tilaukset on suljettu", false).await?;
    let page = body(get(&app, "/Orders").await?).await?;
    assert!(page.contains("Tilaukset on suljettu"));
    assert!(!page.contains(r#"href="/NewOrder""#));
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_demo_says_so_and_shows_a_fake_account(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    sqlx::query("INSERT INTO payment_instructions (text) VALUES ('FI12 3456 7890')")
        .execute(&db)
        .await?;
    let app = site(db.clone(), true);
    let page = body(get(&app, "/").await?).await?;
    assert!(page.contains("<title>[Demo] Bosco Falconeria Öljytilaus</title>"));
    assert!(page.contains("noindex, nofollow"));
    assert!(page.contains("demo-ribbon"));
    assert!(page.contains(
        r#"Kokeile myös <a href="/admin/NewSession">hallintaa</a>: kirjaudu yhdellä napsautuksella ylläpitäjänä, jakelijana tai markkinoijana."#
    ), "{page}");

    let response = order(&app, "demo@example.com", &[], &[(catalog.oil, 1)]).await?;
    let invoice = body(get(&app, location(&response)).await?).await?;
    assert!(invoice.contains("FI00 0000 0000 0000 00"));
    assert!(!invoice.contains("FI12 3456 7890"));
    assert!(invoice.contains("Esittelylasku – älä maksa."));
    Ok(())
}

// The order form

#[sqlx::test(migrations = false)]
async fn order_form_lists_bosco_first_then_the_others(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    let disabled = producer(&db, "Aaltonen", "").await?;
    sqlx::query("UPDATE producers SET enabled = false WHERE id = $1")
        .bind(disabled)
        .execute(&db)
        .await?;
    let app = site(db, false);
    let form = body(get(&app, "/NewOrder").await?).await?;
    let bosco = form.find("Bosco Falconeria").ok_or("no Bosco")?;
    let quetzal = form.find(">Quetzal</h2>").ok_or("no Quetzal")?;
    assert!(bosco < quetzal);
    assert!(!form.contains("Aaltonen"));
    // Products A to Z within a producer, each with its quantity field
    let honey = form.find("Hunajaa").ok_or("no honey")?;
    let oil = form.find("Oliiviöljyä").ok_or("no oil")?;
    assert!(honey < oil);
    assert!(form.contains(&format!(r#"name="{}""#, catalog.chocolate)));
    assert!(form.contains("51\u{a0}€"));
    assert!(form.contains("10,10\u{a0}€"));
    assert!(form.contains(r#"name="contact_me_by_fax_only""#));
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn order_form_link_opened_while_ordering_is_closed_goes_to_the_front_page(
    db: PgPool,
) -> TestResult {
    schema(&db).await?;
    welcome(&db, "Tilaukset on suljettu", false).await?;
    let app = site(db, false);
    let opened = get(&app, "/NewOrder").await?;
    assert_eq!(opened.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&opened), "/");
    let front = body(get_with_cookie(&app, "/", &flash_cookie(&opened)).await?).await?;
    assert!(front.contains("Tilaaminen ei ole tällä hetkellä mahdollista"));
    // Once: the front page clears it
    Ok(())
}

// Sending an order

#[sqlx::test(migrations = false)]
async fn saves_the_customer_order_lines_and_email_job_together(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    let app = site(db.clone(), false);
    let response = order(
        &app,
        "saved@example.com",
        &[
            ("firstName", " Anna-Liisa "),
            ("billingName", " Oliivi Oy, 1234567-8 "),
        ],
        &[(catalog.oil, 1), (catalog.honey, 3)],
    )
    .await?;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert!(location(&response).starts_with("/ShowOrder?orderId="));

    let (first, last, reverse, billing): (String, String, String, String) = sqlx::query_as(
        "SELECT first_name, last_name, reverse_name, billing_name FROM customers WHERE email = 'saved@example.com'",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(
        (
            first.as_str(),
            last.as_str(),
            reverse.as_str(),
            billing.as_str()
        ),
        (
            "Anna-Liisa",
            "Virtanen",
            "virtanen anna-liisa",
            "Oliivi Oy, 1234567-8"
        )
    );
    // At the prices of the moment
    assert_eq!(
        ordered_quantities(&db, "saved@example.com").await?,
        [(catalog.oil, 1, 5100), (catalog.honey, 3, 1010)]
    );
    let job: String = sqlx::query_scalar("SELECT status::text FROM email_order_jobs")
        .fetch_one(&db)
        .await?;
    assert_eq!(job, "job_status_not_started", "the IHP worker sends it");

    // The invoice, with the notice that the order was sent
    let invoice = get_with_cookie(&app, location(&response), &flash_cookie(&response)).await?;
    let clears = invoice
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let invoice = body(invoice).await?;
    assert!(invoice.contains("Tilaus lähetetty"));
    assert!(clears.contains("Max-Age=0"));
    assert!(invoice.contains("<p>Oliivi Oy, 1234567-8</p><p>Anna-Liisa Virtanen</p>"));
    assert!(invoice.contains("<p>Testikatu 1</p>"));
    assert!(invoice.contains("<p>00100 Helsinki</p>"));
    assert!(invoice.contains("81,30\u{a0}€"), "51 € + 3 × 10,10 €");
    assert!(invoice.contains("Lasku on lähetetty myös sähköpostiinne."));
    assert!(!invoice.contains("<p></p>"));
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn saves_nothing_when_saving_an_order_line_fails(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    sqlx::query(
        "ALTER TABLE ordered_products ADD CONSTRAINT test_fail_lines CHECK (quantity <> 13)",
    )
    .execute(&db)
    .await?;
    let app = site(db.clone(), false);
    let response = order(
        &app,
        "transaction@example.com",
        &[],
        &[(catalog.oil, 1), (catalog.honey, 13)],
    )
    .await?;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(customers_with(&db, "transaction@example.com").await?, 0);
    assert_eq!(count(&db, "SELECT count(*) FROM orders").await?, 0);
    assert_eq!(
        count(&db, "SELECT count(*) FROM email_order_jobs").await?,
        0
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn accepts_an_order_without_a_last_name(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    let app = site(db.clone(), false);
    order(
        &app,
        "onename@example.com",
        &[("lastName", "")],
        &[(catalog.oil, 1)],
    )
    .await?;
    assert_eq!(
        ordered_quantities(&db, "onename@example.com").await?.len(),
        1
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn refuses_an_incomplete_address_and_keeps_what_was_filled_in(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    let app = site(db.clone(), false);
    for (field, value, message) in [
        ("streetAddress", "", "Tämä kenttä vaaditaan"),
        ("postalCode", "", "Postinumerossa on viisi numeroa"),
        ("postalCode", "1234", "Postinumerossa on viisi numeroa"),
        (
            "postalCode",
            "00100 Helsinki",
            "Postinumerossa on viisi numeroa",
        ),
        ("city", " ", "Tämä kenttä vaaditaan"),
        ("phone", "123", "Puhelinnumero on virheellinen"),
        ("firstName", "", "Tämä kenttä vaaditaan"),
    ] {
        let email = format!("refused-{field}@example.com");
        let response = order(&app, &email, &[(field, value)], &[(catalog.oil, 2)]).await?;
        assert_eq!(response.status(), StatusCode::OK, "{field} {value:?}");
        let form = body(response).await?;
        assert!(form.contains(message), "{field} {value:?}");
        assert!(form.contains("is-invalid"));
        // The page opens at the field, which says what's wrong
        assert!(
            form.contains(&format!(
                r#"aria-invalid="true" aria-describedby="customer_{field}_error" autofocus>"#
            )),
            "{form}"
        );
        assert_eq!(form.matches("autofocus").count(), 1, "{form}");
        assert!(form.contains(&format!(r#"id="customer_{field}_error">{message}"#)));
        assert!(form.contains("<title>Tilauslomake – Bosco Falconeria Öljytilaus</title>"));
        // The other details and the quantities stay
        assert!(form.contains(&format!(r#"value="{email}""#)));
        assert!(form.contains(&format!(r#"name="{}" value="2""#, catalog.oil)));
        assert_eq!(customers_with(&db, &email).await?, 0);
    }
    let form = body(order(&app, "not an email", &[], &[(catalog.oil, 1)]).await?).await?;
    assert!(form.contains("Sähköposti on virheellinen"));
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn refuses_an_order_with_no_products(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    let app = site(db.clone(), false);
    for lines in [vec![], vec![(catalog.oil, 0), (catalog.honey, -2)]] {
        let form = body(order(&app, "empty@example.com", &[], &lines).await?).await?;
        assert!(form.contains("Valitse vähintään yksi tuote."));
    }
    // Untouched quantity fields are sent empty
    let empty = [(catalog.oil.to_string(), String::new())];
    let form = body(
        post(
            &app,
            "/CreateOrder",
            &order_fields("empty@example.com", &[], &empty),
        )
        .await?,
    )
    .await?;
    assert!(form.contains("Valitse vähintään yksi tuote."));
    assert_eq!(customers_with(&db, "empty@example.com").await?, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn refuses_a_quantity_that_is_not_a_whole_number(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    let app = site(db.clone(), false);
    let lines = [(catalog.oil.to_string(), "1.5".to_string())];
    let response = post(
        &app,
        "/CreateOrder",
        &order_fields("half@example.com", &[], &lines),
    )
    .await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(customers_with(&db, "half@example.com").await?, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn refuses_huge_quantities_and_overlong_fields(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    let app = site(db.clone(), false);
    let huge = [(catalog.oil.to_string(), "1000".to_string())];
    let response = post(
        &app,
        "/CreateOrder",
        &order_fields("huge@example.com", &[], &huge),
    )
    .await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let most = [(catalog.oil.to_string(), "999".to_string())];
    let response = post(
        &app,
        "/CreateOrder",
        &order_fields("most@example.com", &[], &most),
    )
    .await?;
    assert_ne!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(customers_with(&db, "most@example.com").await?, 1);

    let long = "x".repeat(301);
    let fields = order_fields(
        "long@example.com",
        &[("streetAddress", long.as_str())],
        &most,
    );
    let response = post(&app, "/CreateOrder", &fields).await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(customers_with(&db, "long@example.com").await?, 0);
    let response = post(
        &app,
        "/CreateEmail",
        &[("firstName", long.as_str()), ("email", "long@example.com")],
    )
    .await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(customers_with(&db, "long@example.com").await?, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn refuses_the_order_when_an_ordered_product_or_its_producer_was_disabled(
    db: PgPool,
) -> TestResult {
    let catalog = shop(&db).await?;
    let app = site(db.clone(), false);
    sqlx::query("UPDATE products SET enabled = false WHERE id = $1")
        .bind(catalog.honey)
        .execute(&db)
        .await?;
    let form = body(
        order(
            &app,
            "late@example.com",
            &[],
            &[(catalog.oil, 1), (catalog.honey, 2)],
        )
        .await?,
    )
    .await?;
    assert!(form.contains("eivät ole enää tilattavissa"));
    assert!(form.contains("<li>Hunajaa (250 g)</li>"));
    assert!(
        form.contains(&format!(r#"name="{}" value="1""#, catalog.oil)),
        "the other quantities stay"
    );
    assert!(
        !form.contains("Valitse vähintään yksi tuote"),
        "one notice at a time"
    );

    sqlx::query("UPDATE producers SET enabled = false WHERE id = $1")
        .bind(catalog.quetzal)
        .execute(&db)
        .await?;
    let form = body(order(&app, "late@example.com", &[], &[(catalog.chocolate, 1)]).await?).await?;
    assert!(form.contains("<li>Chilisuklaa (60 g)</li>"));
    assert_eq!(customers_with(&db, "late@example.com").await?, 0);

    // A disabled product that wasn't ordered is no reason to refuse
    order(&app, "fine@example.com", &[], &[(catalog.oil, 1)]).await?;
    assert_eq!(ordered_quantities(&db, "fine@example.com").await?.len(), 1);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn tells_the_customer_when_ordering_closed_before_they_sent_the_order(
    db: PgPool,
) -> TestResult {
    let catalog = shop(&db).await?;
    welcome(&db, "Tilaukset on suljettu", false).await?;
    let app = site(db.clone(), false);
    let sent = order(&app, "late@example.com", &[], &[(catalog.oil, 1)]).await?;
    assert_eq!(location(&sent), "/");
    let front = body(get_with_cookie(&app, "/", &flash_cookie(&sent)).await?).await?;
    assert!(front.contains("Tilaustasi ei lähetetty, koska tilaukset on suljettu."));
    assert!(front.contains("bg-red-100"));
    assert_eq!(customers_with(&db, "late@example.com").await?, 0);
    Ok(())
}

// The invoice

#[sqlx::test(migrations = false)]
async fn says_on_the_invoice_when_it_has_been_paid_or_cancelled(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    sqlx::query("INSERT INTO payment_instructions (text) VALUES ('Tilille **FI12 3456**')")
        .execute(&db)
        .await?;
    let app = site(db.clone(), false);
    let sent = order(&app, "invoice@example.com", &[], &[(catalog.oil, 1)]).await?;
    let url = location(&sent).to_string();
    let open = body(get(&app, &url).await?).await?;
    assert!(open.contains("<h2>Maksuohjeet</h2>"));
    assert!(open.contains("<strong>FI12 3456</strong>"));

    sqlx::query("UPDATE orders SET paid_at = now()")
        .execute(&db)
        .await?;
    let paid = body(get(&app, &url).await?).await?;
    assert!(paid.contains("Lasku on maksettu."));
    assert!(!paid.contains("Maksuohjeet"));

    sqlx::query("UPDATE orders SET cancelled_at = now()")
        .execute(&db)
        .await?;
    let cancelled = body(get(&app, &url).await?).await?;
    assert!(
        cancelled.contains("Lasku on mitätöity."),
        "cancelled wins over paid"
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn an_unknown_order_or_page_is_not_found(db: PgPool) -> TestResult {
    schema(&db).await?;
    let app = site(db, false);
    for uri in [
        &format!("/ShowOrder?orderId={}", Uuid::nil()),
        "/ShowOrder?orderId=nonsense",
        "/ShowOrder",
        "/no-such-page",
    ] {
        let response = get(&app, uri).await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
        assert!(body(response).await?.contains("Sivua ei löytynyt"));
    }
    // No public way to cancel an order
    let response = post(&app, "/UpdateCancelOrder", &[]).await?;
    assert_ne!(response.status(), StatusCode::OK);
    Ok(())
}

/// In development the pages reload themselves when the site restarts or a
/// static file changes (dev_reload)
#[sqlx::test(migrations = false)]
async fn answers_the_dev_pages_reload_check(db: PgPool) -> TestResult {
    schema(&db).await?;
    let app = site(db, false);
    let first = get(&app, "/dev/reload").await?;
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(first.headers()[header::CACHE_CONTROL], "no-store");
    let first = body(first).await?;
    assert_eq!(body(get(&app, "/dev/reload").await?).await?, first);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn serves_the_ihp_apps_static_files(db: PgPool) -> TestResult {
    schema(&db).await?;
    let app = site(db, false);
    let logo = get(&app, "/img/logo.jpg").await?;
    assert_eq!(logo.status(), StatusCode::OK);
    Ok(())
}

// The newsletter

#[sqlx::test(migrations = false)]
async fn a_newsletter_sign_up_waits_for_its_confirmation(db: PgPool) -> TestResult {
    schema(&db).await?;
    let app = site(db.clone(), false);
    let form = body(get(&app, "/NewEmail").await?).await?;
    assert!(form.contains(r#"name="contact_me_by_fax_only""#));

    let response = post(
        &app,
        "/CreateEmail",
        &[
            ("firstName", " Uutis "),
            ("lastName", "Tilaaja"),
            ("email", "uutiset@example.com"),
            ("phone", "smuggled"),
            ("contact_me_by_fax_only", ""),
        ],
    )
    .await?;
    assert_eq!(location(&response), "/");
    let front = body(get_with_cookie(&app, "/", &flash_cookie(&response)).await?).await?;
    assert!(front.contains("Lähetimme sähköpostin"));
    // Not on the newsletter before it's confirmed
    assert_eq!(count(&db, "SELECT count(*) FROM customers").await?, 0);
    let id: Uuid = sqlx::query_scalar("SELECT id FROM newsletter_signups")
        .fetch_one(&db)
        .await?;
    // Sent again at once: still one sign-up, one email
    post(
        &app,
        "/CreateEmail",
        &[("firstName", "Uutis"), ("email", "UUTISET@example.com")],
    )
    .await?;
    assert_eq!(
        count(&db, "SELECT count(*) FROM newsletter_signups").await?,
        1
    );

    // The email's link opens a page with a button, which confirms
    let page = body(get(&app, &format!("/ConfirmNewsletter?id={id}")).await?).await?;
    assert!(
        page.contains(&format!(r#"name="id" value="{id}""#)),
        "{page}"
    );
    assert_eq!(count(&db, "SELECT count(*) FROM customers").await?, 0);
    let id = id.to_string();
    let response = post(&app, "/ConfirmNewsletter", &[("id", id.as_str())]).await?;
    assert_eq!(flash_cookie(&response), "flash=newsletter-confirmed");
    let (first, reverse, phone): (String, String, String) = sqlx::query_as(
        "SELECT first_name, reverse_name, phone FROM customers WHERE email = 'uutiset@example.com'",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(
        (first.as_str(), reverse.as_str(), phone.as_str()),
        ("Uutis", "tilaaja uutis", "")
    );
    assert_eq!(subscribed(&db, "uutiset@example.com").await?, [true]);
    assert_eq!(
        count(&db, "SELECT count(*) FROM newsletter_signups").await?,
        0
    );
    // A link works once
    let response = post(&app, "/ConfirmNewsletter", &[("id", id.as_str())]).await?;
    assert_eq!(flash_cookie(&response), "flash=newsletter-link-expired");
    let response = post(&app, "/ConfirmNewsletter", &[("id", "nonsense")]).await?;
    assert_eq!(flash_cookie(&response), "flash=newsletter-link-expired");

    // ...and for a week
    sqlx::query(
        "INSERT INTO newsletter_signups (first_name, last_name, email, created_at)
         VALUES ('Vanha', '', 'vanha@example.com', NOW() - interval '8 days')",
    )
    .execute(&db)
    .await?;
    let old: Uuid = sqlx::query_scalar("SELECT id FROM newsletter_signups")
        .fetch_one(&db)
        .await?;
    let old = old.to_string();
    let response = post(&app, "/ConfirmNewsletter", &[("id", old.as_str())]).await?;
    assert_eq!(flash_cookie(&response), "flash=newsletter-link-expired");
    assert_eq!(
        subscribed(&db, "vanha@example.com").await?,
        Vec::<bool>::new()
    );

    let form = body(
        post(
            &app,
            "/CreateEmail",
            &[("firstName", ""), ("email", "nope")],
        )
        .await?,
    )
    .await?;
    assert!(form.contains("Tämä kenttä vaaditaan"));
    assert!(form.contains("Sähköposti on virheellinen"));
    Ok(())
}

// Forms filled in by a bot

#[sqlx::test(migrations = false)]
async fn thanks_a_bot_but_saves_nothing(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    let app = site(db.clone(), false);
    let response = order(
        &app,
        "botti@example.com",
        &[("contact_me_by_fax_only", "http://spam.example.com")],
        &[(catalog.oil, 2)],
    )
    .await?;
    assert_eq!(location(&response), "/");
    assert_eq!(flash_cookie(&response), "flash=order-sent");
    let response = post(
        &app,
        "/CreateEmail",
        &[
            ("firstName", "Botti"),
            ("email", "uutisbotti@example.com"),
            ("contact_me_by_fax_only", "x"),
        ],
    )
    .await?;
    assert_eq!(location(&response), "/");
    assert_eq!(count(&db, "SELECT count(*) FROM customers").await?, 0);
    assert_eq!(
        count(&db, "SELECT count(*) FROM newsletter_signups").await?,
        0
    );
    assert_eq!(
        count(&db, "SELECT count(*) FROM email_order_jobs").await?,
        0
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn ignores_a_flash_cookie_it_did_not_set(db: PgPool) -> TestResult {
    schema(&db).await?;
    let app = site(db, false);
    let page = body(get_with_cookie(&app, "/", "flash=<script>").await?).await?;
    assert!(!page.contains("<script>"));
    assert!(!page.contains("bg-green-100"));
    Ok(())
}

/// Whether each customer with the email gets the newsletter, oldest first
async fn subscribed(db: &PgPool, email: &str) -> sqlx::Result<Vec<bool>> {
    sqlx::query_scalar(
        "SELECT subscribed_at IS NOT NULL FROM customers WHERE email = $1 ORDER BY created_at",
    )
    .bind(email)
    .fetch_all(db)
    .await
}

#[sqlx::test(migrations = false)]
async fn the_order_forms_newsletter_box_is_ticked_to_begin_with(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    let app = site(db.clone(), false);
    let form = body(get(&app, "/NewOrder").await?).await?;
    assert!(
        form.contains(r#"name="newsletter" id="customer_newsletter" value="on" checked"#),
        "{form}"
    );
    // Kept as it was sent when the form is shown again
    let form =
        body(order(&app, "x@example.com", &[("city", "")], &[(catalog.oil, 1)]).await?).await?;
    assert!(
        form.contains(r#"id="customer_newsletter" value="on">"#),
        "{form}"
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn an_order_subscribes_with_the_box_and_unsubscribes_without_it(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    let app = site(db.clone(), false);
    let email = "maija@example.com";
    order(&app, email, &[("newsletter", "on")], &[(catalog.oil, 1)]).await?;
    order(&app, email, &[("newsletter", "on")], &[(catalog.honey, 1)]).await?;
    assert_eq!(subscribed(&db, email).await?, [true, true]);
    // Unticked: off the newsletter, also for the earlier orders
    order(&app, email, &[], &[(catalog.oil, 1)]).await?;
    assert_eq!(subscribed(&db, email).await?, [false, false, false]);
    // Customers with orders keep their details for the accounts
    let named = count(
        &db,
        "SELECT count(*) FROM customers WHERE first_name = 'Maija'",
    )
    .await?;
    assert_eq!(named, 3);
    let left: i64 = count(
        &db,
        "SELECT count(*) FROM customers WHERE unsubscribed_at IS NOT NULL",
    )
    .await?;
    assert_eq!(left, 2);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn unsubscribes_an_email_whatever_its_case(db: PgPool) -> TestResult {
    schema(&db).await?;
    sqlx::query(
        "INSERT INTO customers (first_name, email, phone, reverse_name, subscribed_at)
         VALUES ('Maija', 'Maija@Example.com', '040', 'maija', NOW()),
                ('Maija', 'maija@example.com', '040', 'maija', NOW()),
                ('Pekka', 'pekka@example.com', '040', 'pekka', NOW())",
    )
    .execute(&db)
    .await?;
    let app = site(db.clone(), false);
    let front = body(get(&app, "/").await?).await?;
    assert!(front.contains(r#"href="/Unsubscribe""#));
    let form = body(get(&app, "/Unsubscribe").await?).await?;
    assert!(form.contains(r#"name="contact_me_by_fax_only""#));

    let response = post(&app, "/Unsubscribe", &[("email", " MAIJA@example.com ")]).await?;
    assert_eq!(location(&response), "/");
    let front = body(get_with_cookie(&app, "/", &flash_cookie(&response)).await?).await?;
    assert!(front.contains("Uutiskirjettä ei enää lähetetä tähän osoitteeseen."));
    let still: Vec<String> =
        sqlx::query_scalar("SELECT email FROM customers WHERE subscribed_at IS NOT NULL")
            .fetch_all(&db)
            .await?;
    assert_eq!(still, ["pekka@example.com"]);
    // Only on the newsletter, never ordered: only the note that they left
    let left: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT email, first_name, phone, reverse_name FROM customers
         WHERE unsubscribed_at IS NOT NULL ORDER BY email COLLATE \"C\"",
    )
    .fetch_all(&db)
    .await?;
    assert_eq!(
        left,
        [
            (
                "Maija@Example.com".into(),
                String::new(),
                String::new(),
                String::new()
            ),
            (
                "maija@example.com".into(),
                String::new(),
                String::new(),
                String::new()
            ),
        ]
    );

    // An email not on the list gets the same answer, so the form doesn't
    // tell who gets the newsletter
    let response = post(&app, "/Unsubscribe", &[("email", "ketaan@example.com")]).await?;
    assert_eq!(flash_cookie(&response), "flash=unsubscribed");
    let form = body(post(&app, "/Unsubscribe", &[("email", "nope")]).await?).await?;
    assert!(form.contains("Sähköposti on virheellinen"));
    // A bot changes nothing
    post(
        &app,
        "/Unsubscribe",
        &[
            ("email", "pekka@example.com"),
            ("contact_me_by_fax_only", "x"),
        ],
    )
    .await?;
    assert_eq!(subscribed(&db, "pekka@example.com").await?, [true]);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn every_page_has_the_farms_copyright(db: PgPool) -> TestResult {
    shop(&db).await?;
    let app = site(db, false);
    for uri in ["/", "/NewOrder", "/NewEmail", "/Unsubscribe"] {
        let page = body(get(&app, uri).await?).await?;
        assert!(
            page.contains(r#"<footer class="site-footer"><span>© 2022–"#),
            "{uri}"
        );
    }
    Ok(())
}

// The privacy notice

/// Once the admin has published a privacy notice, every page and form
/// links to it; before, none does, though /PrivacyNotice shows the default
/// text for the admin to start from
#[sqlx::test(migrations = false)]
async fn every_page_and_form_links_to_a_published_privacy_notice(db: PgPool) -> TestResult {
    shop(&db).await?;
    let app = site(db.clone(), false);
    let pages = ["/", "/NewOrder", "/NewEmail", "/Unsubscribe", "/ei-ole"];
    for uri in pages {
        let page = body(get(&app, uri).await?).await?;
        assert!(!page.contains("/PrivacyNotice"), "{uri}");
    }
    let form = body(get(&app, "/NewOrder").await?).await?;
    assert!(!form.contains("Miten käsittelemme tietojasi:"));
    let front = body(get(&app, "/").await?).await?;
    assert!(front.contains(" Bosco Falconeria</span></footer>"));

    sqlx::query("INSERT INTO privacy_notices (text) VALUES ('Näin')")
        .execute(&db)
        .await?;
    for uri in pages {
        let page = body(get(&app, uri).await?).await?;
        assert!(page.contains(r#"href="/PrivacyNotice""#), "{uri}");
    }
    let form = body(get(&app, "/NewOrder").await?).await?;
    assert!(form.contains("Miten käsittelemme tietojasi:"));
    let front = body(get(&app, "/").await?).await?;
    assert!(front.contains(
        r#" Bosco Falconeria</span><a href="/PrivacyNotice">Tietosuojaseloste</a></footer>"#
    ));
    Ok(())
}

/// A demo shows its fixed notice, so it always links to it
#[sqlx::test(migrations = false)]
async fn a_demo_links_to_its_privacy_notice(db: PgPool) -> TestResult {
    shop(&db).await?;
    let front = body(get(&site(db, true), "/").await?).await?;
    assert!(front.contains(r#"<a href="/PrivacyNotice">Tietosuojaseloste</a></footer>"#));
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn shows_the_newest_privacy_notice_or_else_the_default(db: PgPool) -> TestResult {
    schema(&db).await?;
    let app = site(db.clone(), false);
    let page = body(get(&app, "/PrivacyNotice").await?).await?;
    assert!(page.contains("<h1>Tietosuojaseloste</h1>"));
    assert!(page.contains("<h2>Rekisterinpitäjä</h2>"), "{page}");
    assert!(page.contains(r#"<a href="/Unsubscribe">Peru uutiskirjeen tilaus</a>"#));
    assert!(!page.contains("Päivitetty"));
    sqlx::query(
        "INSERT INTO privacy_notices (text, published_at)
         VALUES ('Vanha', '2026-01-01 12:00:00+00'), ('**Uusi**', '2026-11-17 12:00:00+00')",
    )
    .execute(&db)
    .await?;
    let page = body(get(&app, "/PrivacyNotice").await?).await?;
    assert!(page.contains("Päivitetty 17.11.2026"), "{page}");
    assert!(page.contains("<strong>Uusi</strong>"));
    assert!(!page.contains("Vanha"));
    // A demo shows the default, whatever is stored
    let demo = body(get(&site(db, true), "/PrivacyNotice").await?).await?;
    assert!(demo.contains("<h2>Rekisterinpitäjä</h2>"));
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn refuses_changes_sent_from_other_sites(db: PgPool) -> TestResult {
    schema(&db).await?;
    let app = site(db.clone(), false);
    let subscribe = |fetch_site: &'static str| {
        Request::post("/CreateEmail")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("sec-fetch-site", fetch_site)
            .body(Body::from(
                "firstName=Uutis&lastName=Tilaaja&email=uutiset%40example.com&contact_me_by_fax_only=",
            ))
    };
    // A sibling subdomain, e.g. a demo, is the same site but not the same
    // origin: refused like any other site.
    for elsewhere in ["same-site", "cross-site"] {
        let response = app.clone().oneshot(subscribe(elsewhere)?).await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{elsewhere}");
    }
    let signups = "SELECT count(*) FROM newsletter_signups";
    assert_eq!(count(&db, signups).await?, 0);
    let response = app.clone().oneshot(subscribe("same-origin")?).await?;
    assert_ne!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(count(&db, signups).await?, 1);
    // Reading is fine from anywhere, e.g. a link from another site.
    let page = app
        .clone()
        .oneshot(
            Request::get("/")
                .header("sec-fetch-site", "cross-site")
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(page.status(), StatusCode::OK);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn keeps_every_page_out_of_other_sites_frames(db: PgPool) -> TestResult {
    schema(&db).await?;
    let app = site(db, false);
    for path in ["/", "/admin/NewSession", "/static/app.css", "/ei-ole"] {
        let page = get(&app, path).await?;
        let header = |name| {
            page.headers()
                .get(name)
                .map(|value| value.to_str().unwrap())
        };
        assert_eq!(
            header(header::CONTENT_SECURITY_POLICY),
            Some(bosco_web::CONTENT_SECURITY_POLICY),
            "{path}"
        );
        assert_eq!(header(header::X_FRAME_OPTIONS), Some("DENY"), "{path}");
        assert_eq!(
            header(header::X_CONTENT_TYPE_OPTIONS),
            Some("nosniff"),
            "{path}"
        );
        assert_eq!(
            header(header::REFERRER_POLICY),
            Some("strict-origin-when-cross-origin"),
            "{path}"
        );
        assert_eq!(header(header::STRICT_TRANSPORT_SECURITY), None, "over http");
    }
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn asks_for_https_only_over_https(db: PgPool) -> TestResult {
    schema(&db).await?;
    let page = get(&site_with(db, false, true), "/").await?;
    assert_eq!(
        page.headers()[header::STRICT_TRANSPORT_SECURITY],
        "max-age=31536000"
    );
    assert_eq!(
        page.headers()
            .get_all(header::X_CONTENT_TYPE_OPTIONS)
            .iter()
            .count(),
        1
    );
    Ok(())
}

// Pickup points

async fn pickup_point(db: &PgPool, name: &str, details: &str) -> sqlx::Result<Uuid> {
    sqlx::query_scalar("INSERT INTO pickup_points (name, details) VALUES ($1, $2) RETURNING id")
        .bind(name)
        .bind(details)
        .fetch_one(db)
        .await
}

#[sqlx::test(migrations = false)]
async fn the_customer_chooses_a_pickup_point(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    let app = site(db.clone(), false);
    // Without any, the form doesn't ask and the invoice doesn't say
    let form = body(get(&app, "/NewOrder").await?).await?;
    assert!(!form.contains("pickupPoint"), "{form}");
    let response = order(&app, "none@example.com", &[], &[(catalog.oil, 1)]).await?;
    let invoice = body(get(&app, location(&response)).await?).await?;
    assert!(!invoice.contains("Noutopaikka"));

    let turku = pickup_point(&db, "Turku", "Katu 1\r\nSoita").await?;
    let helsinki = pickup_point(&db, "Helsinki", "").await?;
    let form = body(get(&app, "/NewOrder").await?).await?;
    assert!(form.contains("Mistä noudat tilauksesi?"));
    let at = |id: Uuid| form.find(&id.to_string());
    assert!(at(helsinki).ok_or("no Helsinki")? < at(turku).ok_or("no Turku")?);
    assert!(!form.contains(&format!(r#"value="{turku}" required checked"#)));
    assert!(!form.contains(&format!(r#"value="{helsinki}" required checked"#)));

    // Nothing chosen: nothing saved
    let email = "turku@example.com";
    let page = body(order(&app, email, &[], &[(catalog.oil, 1)]).await?).await?;
    assert!(page.contains("Valitse noutopaikka."), "{page}");
    assert_eq!(customers_with(&db, email).await?, 0);

    // The choice is kept while something else is fixed
    let chosen = turku.to_string();
    let changes = [("pickupPoint", chosen.as_str()), ("city", "")];
    let page = body(order(&app, email, &changes, &[(catalog.oil, 1)]).await?).await?;
    assert!(
        page.contains(&format!(r#"value="{turku}" required checked"#)),
        "{page}"
    );
    let response = order(&app, email, &changes[..1], &[(catalog.oil, 1)]).await?;
    let invoice = body(get(&app, location(&response)).await?).await?;
    assert!(
        invoice
            .contains(r#"<h2>Noutopaikka</h2><p id="pickup-point">Turku<br>Katu 1<br>Soita</p>"#),
        "{invoice}"
    );
    Ok(())
}

/// With one point there's nothing to choose, but it's shown; and a point
/// closed while the form was filled in isn't changed to another unseen
#[sqlx::test(migrations = false)]
async fn a_single_pickup_point_is_shown(db: PgPool) -> TestResult {
    let catalog = shop(&db).await?;
    let turku = pickup_point(&db, "Turku", "").await?;
    let app = site(db.clone(), false);
    let form = body(get(&app, "/NewOrder").await?).await?;
    let hidden = |id: Uuid| format!(r#"<input type="hidden" name="pickupPoint" value="{id}">"#);
    assert!(form.contains(&hidden(turku)) && !form.contains("type=\"radio\""));

    let helsinki = pickup_point(&db, "Helsinki", "").await?;
    sqlx::query("UPDATE pickup_points SET enabled = false WHERE id = $1")
        .bind(turku)
        .execute(&db)
        .await?;
    let email = "late@example.com";
    let chosen = turku.to_string();
    let changes = [("pickupPoint", chosen.as_str())];
    let page = body(order(&app, email, &changes, &[(catalog.oil, 1)]).await?).await?;
    assert!(page.contains("Noutopaikat ovat muuttuneet."), "{page}");
    assert!(page.contains(&hidden(helsinki)));
    assert_eq!(customers_with(&db, email).await?, 0);

    let chosen = helsinki.to_string();
    let changes = [("pickupPoint", chosen.as_str())];
    let response = order(&app, email, &changes, &[(catalog.oil, 1)]).await?;
    let invoice = body(get(&app, location(&response)).await?).await?;
    assert!(invoice.contains(r#"<p id="pickup-point">Helsinki</p>"#));
    Ok(())
}

/// The link of a newsletter's email: its page takes a press of the button,
/// and a mail program's own button leaves at once, also from another site
#[sqlx::test(migrations = false)]
async fn a_newsletter_emails_link_takes_its_reader_off(db: PgPool) -> TestResult {
    schema(&db).await?;
    let newsletter = bosco_web::newsletters::create(
        &db,
        &bosco_web::newsletters::Letter {
            to: bosco_web::newsletters::Audience::Readers,
            reply_to: "kirjoittaja@example.com",
            subject: "Sato",
            text: "![Puu](/pictures/1.jpg)",
        },
    )
    .await?;
    let mut codes = Vec::new();
    for email in ["a@example.com", "b@example.com"] {
        sqlx::query("INSERT INTO customers (email, phone, subscribed_at) VALUES ($1, '', NOW())")
            .bind(email)
            .execute(&db)
            .await?;
        let code: Uuid = sqlx::query_scalar(
            "INSERT INTO newsletter_emails (newsletter_id, email) VALUES ($1, $2) RETURNING id",
        )
        .bind(newsletter)
        .bind(email)
        .fetch_one(&db)
        .await?;
        codes.push(format!("/LeaveNewsletter?code={code}"));
    }
    let app = site(db.clone(), false);
    let readers = "SELECT count(*) FROM customers WHERE subscribed_at IS NOT NULL";

    // Opening the link changes nothing, as mail services open links too
    let page = body(get(&app, &codes[0]).await?).await?;
    assert!(
        page.contains(&format!(r#"action="{}""#, codes[0])),
        "{page}"
    );
    assert!(!page.contains("a@example.com"));
    assert_eq!(count(&db, readers).await?, 2);
    let response = post(&app, &codes[0], &[("page", "1")]).await?;
    assert_eq!(flash_cookie(&response), "flash=unsubscribed");
    assert_eq!(count(&db, readers).await?, 1);

    // RFC 8058's request, in both of its form types
    for (kind, sent) in [
        (
            "application/x-www-form-urlencoded",
            "List-Unsubscribe=One-Click",
        ),
        (
            "multipart/form-data; boundary=x",
            "--x\r\nContent-Disposition: form-data; name=\"List-Unsubscribe\"\r\n\r\nOne-Click\r\n--x--\r\n",
        ),
    ] {
        let request = Request::builder()
            .method("POST")
            .uri(&codes[1])
            .header("content-type", kind)
            .header("sec-fetch-site", "cross-site")
            .body(Body::from(sent))?;
        let response = app.clone().oneshot(request).await?;
        assert_eq!(response.status(), StatusCode::OK, "{kind}");
    }
    assert_eq!(count(&db, readers).await?, 0);

    // Unknown codes go to the form that asks the address
    for uri in ["/LeaveNewsletter", "/LeaveNewsletter?code=x"] {
        let response = get(&app, uri).await?;
        assert_eq!(response.headers()["location"], "/Unsubscribe", "{uri}");
    }
    let unknown = format!("/LeaveNewsletter?code={}", Uuid::nil());
    let response = post(&app, &unknown, &[("page", "1")]).await?;
    assert_eq!(response.headers()["location"], "/Unsubscribe");
    let response = post(&app, &unknown, &[("List-Unsubscribe", "One-Click")]).await?;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    Ok(())
}
