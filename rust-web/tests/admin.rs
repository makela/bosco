//! The admin's login and logout against a real PostgreSQL, as in `site.rs`:
//! what IHP's sessions controller does, with IHP's session cookie. Run with
//! `./test.sh`.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode, header};
use bosco_web::l10n::Locale;
use bosco_web::session::{self, FLASH_ERROR, FLASH_SUCCESS, Key, REDIRECT_AFTER_LOGIN, Session};
use bosco_web::{AppState, Site, app};
use http_body_util::BodyExt;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What IHP put in a database before the app's schema
const IHP_SCHEMA: &str = include_str!("../../db/IHPSchema.sql");

/// "salasana", hashed by IHP (pwstore-fast)
const SALASANA: &str =
    "sha256|17|MDEyMzQ1Njc4OWFiY2RlZg==|pjd4FtSmTigPFEAxWJsMLlyZhWffudNA3BVqtAMHHmg=";

fn key() -> Key {
    Key::from_bytes(&(0..96).collect::<Vec<u8>>()).unwrap()
}

/// The schema and an admin, Admin@Example.com with the password "salasana"
async fn admin(db: &PgPool) -> Result<Uuid, Box<dyn std::error::Error>> {
    sqlx::raw_sql(IHP_SCHEMA).execute(db).await?;
    sqlx::raw_sql(include_str!("../../db/Schema.sql"))
        .execute(db)
        .await?;
    Ok(sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_admin)
         VALUES ('Admin@Example.com', $1, true) RETURNING id",
    )
    .bind(SALASANA)
    .fetch_one(db)
    .await?)
}

fn site(db: PgPool, demo: bool) -> Router {
    app(Arc::new(AppState {
        db,
        site: Site {
            locale: Locale::Fi,
            demo,
            asset_version: Some("v1".into()),
            base_url: None,
            privacy_link: false,
        },
        static_dir: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../static")),
        session_key: key(),
        secure_cookies: false,
        emails_enabled: true,
    }))
}

/// A request, with the session as its cookie
async fn send(
    app: &Router,
    method: Method,
    uri: &str,
    session: &Session,
    form: &[(&str, &str)],
) -> Result<Response<Body>, Box<dyn std::error::Error>> {
    let body = form
        .iter()
        .map(|(name, value)| format!("{name}={}", value.replace('@', "%40")))
        .collect::<Vec<_>>()
        .join("&");
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(
            header::COOKIE,
            format!("{}={}", session::COOKIE, session.encrypt(&key())),
        )
        .body(Body::from(body))?;
    Ok(app.clone().oneshot(request).await?)
}

async fn login(
    app: &Router,
    session: &Session,
    email: &str,
    password: &str,
) -> Result<Response<Body>, Box<dyn std::error::Error>> {
    send(
        app,
        Method::POST,
        "/admin/CreateSession",
        session,
        &[("email", email), ("password", password)],
    )
    .await
}

/// The session the response saved; `before` if it saved none
fn session_after(response: &Response<Body>, before: &Session) -> Session {
    let Some(set) = response.headers().get(header::SET_COOKIE) else {
        return before.clone();
    };
    let value = set.to_str().unwrap().split(';').next().unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE, HeaderValue::from_str(value).unwrap());
    Session::from_headers(&key(), &headers)
}

fn location(response: &Response<Body>) -> &str {
    response.headers()[header::LOCATION].to_str().unwrap()
}

async fn text(response: Response<Body>) -> Result<String, Box<dyn std::error::Error>> {
    Ok(String::from_utf8(
        response.into_body().collect().await?.to_bytes().to_vec(),
    )?)
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Login {
    failed_login_attempts: i32,
    locked: bool,
}

async fn state_of(db: &PgPool, user: Uuid) -> sqlx::Result<Login> {
    sqlx::query_as(
        "SELECT failed_login_attempts, locked_at IS NOT NULL AS locked FROM users WHERE id = $1",
    )
    .bind(user)
    .fetch_one(db)
    .await
}

/// A login as the user, with a session in the database, as a login with
/// the password makes
async fn logged_in(db: &PgPool, user: Uuid) -> sqlx::Result<Session> {
    let id = sqlx::query_scalar("INSERT INTO user_sessions (user_id) VALUES ($1) RETURNING id")
        .bind(user)
        .fetch_one(db)
        .await?;
    let mut session = Session::default();
    session.login(user, id);
    Ok(session)
}

/// Whether the session gets into the admin
async fn gets_in(app: &Router, session: &Session) -> Result<bool, Box<dyn std::error::Error>> {
    let response = send(app, Method::GET, "/admin/Welcome", session, &[]).await?;
    Ok(response.status() == StatusCode::OK)
}

#[sqlx::test(migrations = false)]
async fn the_login_page(db: PgPool) -> TestResult {
    admin(&db).await?;
    let db2 = db.clone();
    let response = send(
        &site(db, false),
        Method::GET,
        "/admin/NewSession",
        &Session::default(),
        &[],
    )
    .await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    let page = text(response).await?;
    assert!(page.contains("<title>Manage Bosco Falconeria</title>"));
    assert!(page.contains(r#"<link rel="stylesheet" href="/static/app.css?v=v1">"#));
    assert!(page.contains(r#"<script src="/static/app.js?v=v1" defer></script>"#));
    assert!(page.contains(r#"<script src="/static/admin.js?v=v1" defer></script>"#));
    assert!(!page.contains("prod.js"), "{page}");
    // With a version, as in production: no reloading on changes (dev_reload)
    assert!(!page.contains("dev-reload"), "{page}");
    assert!(page.contains(r#"<form method="POST" action="/admin/CreateSession">"#));
    assert!(page.contains(
        r#"<input name="email" value="" type="email" class="form-control" placeholder="Email" aria-label="Email" autocomplete="username" required autofocus>"#
    ));
    assert!(!page.contains("demo"), "{page}");
    let reload = send(
        &site(db2, false),
        Method::GET,
        "/dev/reload",
        &Session::default(),
        &[],
    )
    .await?;
    assert_eq!(reload.status(), StatusCode::NOT_FOUND);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_demos_login_page_has_its_logins(db: PgPool) -> TestResult {
    admin(&db).await?;
    let response = send(
        &site(db, true),
        Method::GET,
        "/admin/NewSession",
        &Session::default(),
        &[],
    )
    .await?;
    let page = text(response).await?;
    assert!(page.contains("<title>[Demo] Manage Bosco Falconeria</title>"));
    assert!(page.contains(r#"<meta name="robots" content="noindex, nofollow">"#));
    assert!(page.contains(r#"<div class="demo-ribbon" aria-hidden="true">DEMO</div>"#));
    assert!(page.contains(
        r#"<form method="POST" action="/admin/DemoLogin?role=orders"><button type="submit" class="btn-small">Delivery person</button></form>"#
    ));
    Ok(())
}

/// IHP sends to the login page with a message, which shows once
#[sqlx::test(migrations = false)]
async fn shows_the_ihp_apps_message_once(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db, false);
    let mut session = Session::default();
    session.set_text(FLASH_SUCCESS, "Please log in to access this page");
    let response = send(&app, Method::GET, "/admin/NewSession", &session, &[]).await?;
    let after = session_after(&response, &session);
    assert!(text(response).await?.contains(
        r#"<div role="status" class="bg-green-100 border border-green-500 text-green-900 px-4 py-3 rounded relative">Please log in to access this page</div>"#
    ));
    assert_eq!(after.get_text(FLASH_SUCCESS), None);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn logs_in_whatever_the_emails_case(db: PgPool) -> TestResult {
    let user = admin(&db).await?;
    sqlx::query("UPDATE users SET failed_login_attempts = 3")
        .execute(&db)
        .await?;
    let app = site(db.clone(), false);
    let response = login(&app, &Session::default(), "admin@EXAMPLE.com", "salasana").await?;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    // The admin's start page, when no admin page sent here
    assert_eq!(location(&response), "/admin/Welcome");
    let session = session_after(&response, &Session::default());
    assert_eq!(session.user_id(), Some(user));
    assert_eq!(
        state_of(&db, user).await?,
        Login {
            failed_login_attempts: 0,
            locked: false
        }
    );
    Ok(())
}

/// The admin page IHP sent to the login page is where the login goes
#[sqlx::test(migrations = false)]
async fn goes_back_to_the_page_asked_for(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db, false);
    let mut session = Session::default();
    session.set_text(REDIRECT_AFTER_LOGIN, "/admin/Orders?page=2");
    let response = login(&app, &session, "admin@example.com", "salasana").await?;
    assert_eq!(location(&response), "/admin/Orders?page=2");
    let after = session_after(&response, &session);
    assert_eq!(after.get_text(REDIRECT_AFTER_LOGIN), None);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_wrong_password_is_counted(db: PgPool) -> TestResult {
    let user = admin(&db).await?;
    let app = site(db.clone(), false);
    let response = login(&app, &Session::default(), "admin@example.com", "Salasana").await?;
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(location(&response), "/admin/NewSession");
    let session = session_after(&response, &Session::default());
    assert_eq!(session.user_id(), None);
    assert_eq!(
        session.get_text(FLASH_ERROR).as_deref(),
        Some("Invalid Credentials")
    );
    assert_eq!(
        state_of(&db, user).await?,
        Login {
            failed_login_attempts: 1,
            locked: false
        }
    );

    // The message on the login page
    let response = send(&app, Method::GET, "/admin/NewSession", &session, &[]).await?;
    assert!(text(response).await?.contains(
        r#"<div role="alert" class="bg-red-100 border border-red-400 text-red-700 px-4 py-3 rounded relative">Invalid Credentials</div>"#
    ));
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn an_unknown_email_is_the_same_message(db: PgPool) -> TestResult {
    admin(&db).await?;
    let response = login(
        &site(db, false),
        &Session::default(),
        "nobody@example.com",
        "salasana",
    )
    .await?;
    assert_eq!(response.status(), StatusCode::FOUND);
    let session = session_after(&response, &Session::default());
    assert_eq!(
        session.get_text(FLASH_ERROR).as_deref(),
        Some("Invalid Credentials")
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn locks_for_an_hour_after_10_wrong_passwords(db: PgPool) -> TestResult {
    let user = admin(&db).await?;
    let app = site(db.clone(), false);
    for _ in 0..9 {
        login(&app, &Session::default(), "admin@example.com", "wrong").await?;
    }
    assert_eq!(
        state_of(&db, user).await?,
        Login {
            failed_login_attempts: 9,
            locked: false
        }
    );
    login(&app, &Session::default(), "admin@example.com", "wrong").await?;
    assert_eq!(
        state_of(&db, user).await?,
        Login {
            failed_login_attempts: 10,
            locked: true
        }
    );

    // Even the right password gets the answer of a wrong one, so the page
    // doesn't tell a guesser that the login is there, and isn't counted
    let response = login(&app, &Session::default(), "admin@example.com", "salasana").await?;
    assert_eq!(response.status(), StatusCode::FOUND);
    let session = session_after(&response, &Session::default());
    assert_eq!(session.user_id(), None);
    assert_eq!(
        session.get_text(FLASH_ERROR).as_deref(),
        Some("Invalid Credentials")
    );
    assert_eq!(
        state_of(&db, user).await?,
        Login {
            failed_login_attempts: 10,
            locked: true
        }
    );

    // An hour later the right one logs in; a wrong one would lock again at
    // once, as in IHP, the count being past 10
    sqlx::query("UPDATE users SET locked_at = NOW() - interval '61 minutes'")
        .execute(&db)
        .await?;
    login(&app, &Session::default(), "admin@example.com", "wrong").await?;
    assert_eq!(
        state_of(&db, user).await?,
        Login {
            failed_login_attempts: 11,
            locked: true
        }
    );
    sqlx::query("UPDATE users SET locked_at = NOW() - interval '61 minutes'")
        .execute(&db)
        .await?;
    let response = login(&app, &Session::default(), "admin@example.com", "salasana").await?;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(state_of(&db, user).await?.failed_login_attempts, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn counts_guesses_sent_at_once_before_checking_them(db: PgPool) -> TestResult {
    let user = admin(&db).await?;
    let app = site(db.clone(), false);
    let guesses: Vec<_> = (0..15)
        .map(|i| {
            let app = app.clone();
            tokio::spawn(async move {
                let guess = format!("arvaus{i}");
                login(&app, &Session::default(), "admin@example.com", &guess)
                    .await
                    .map(|response| response.status())
                    .map_err(|e| e.to_string())
            })
        })
        .collect();
    for guess in guesses {
        assert_eq!(guess.await??, StatusCode::FOUND);
    }
    assert_eq!(
        state_of(&db, user).await?,
        Login {
            failed_login_attempts: 10,
            locked: true
        },
        "the ones past the tenth weren't checked"
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn without_a_password_is_a_bad_request(db: PgPool) -> TestResult {
    admin(&db).await?;
    let response = send(
        &site(db, false),
        Method::POST,
        "/admin/CreateSession",
        &Session::default(),
        &[("email", "admin@example.com")],
    )
    .await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    Ok(())
}

/// The admin's logout link POSTs `_method=DELETE`; the rest of the session
/// stays
#[sqlx::test(migrations = false)]
async fn logs_out(db: PgPool) -> TestResult {
    let user = admin(&db).await?;
    let app = site(db.clone(), false);
    let mut session = logged_in(&db, user).await?;
    session.set_text(b"other", "kept");
    for (method, form) in [
        (Method::POST, &[("_method", "DELETE")][..]),
        (Method::DELETE, &[]),
    ] {
        let response = send(&app, method, "/admin/DeleteSession", &session, form).await?;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(location(&response), "/admin/NewSession");
        let after = session_after(&response, &session);
        assert_eq!(after.user_id(), None);
        assert_eq!(after.get_text(b"other").as_deref(), Some("kept"));
    }
    // A copy of the cookie from before is no login any more
    assert!(!gets_in(&app, &session).await?);
    for method in [Method::GET, Method::POST] {
        let response = send(&app, method, "/admin/DeleteSession", &session, &[]).await?;
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    }
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_demo_logs_in_with_a_button(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), true);
    let response = send(
        &app,
        Method::POST,
        "/admin/DemoLogin?role=orders",
        &Session::default(),
        &[],
    )
    .await?;
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(location(&response), "/admin/Welcome");
    let session = session_after(&response, &Session::default());
    let (id, hash, admin, deliverer): (Uuid, String, bool, bool) = sqlx::query_as(
        "SELECT id, password_hash, is_admin, is_deliverer FROM users WHERE email = 'orders@demo.invalid'",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(session.user_id(), Some(id));
    assert!(hash.starts_with("$2b$12$"));
    assert!(!admin && deliverer);

    // Its roles back, and unlocked, whatever was done to it
    sqlx::query(
        "UPDATE users SET is_deliverer = false, is_admin = true, locked_at = NOW(),
                          failed_login_attempts = 12
         WHERE id = $1",
    )
    .bind(id)
    .execute(&db)
    .await?;
    let response = send(
        &app,
        Method::POST,
        "/admin/DemoLogin?role=orders",
        &Session::default(),
        &[],
    )
    .await?;
    assert_eq!(
        session_after(&response, &Session::default()).user_id(),
        Some(id)
    );
    let row: (bool, bool, bool, i32) = sqlx::query_as(
        "SELECT is_admin, is_deliverer, locked_at IS NULL, failed_login_attempts FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&db)
    .await?;
    assert_eq!(row, (false, true, true, 0));
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn only_a_demo_has_demo_logins(db: PgPool) -> TestResult {
    admin(&db).await?;
    for (demo, uri, status) in [
        (false, "/admin/DemoLogin?role=admin", StatusCode::NOT_FOUND),
        (true, "/admin/DemoLogin?role=root", StatusCode::NOT_FOUND),
        (true, "/admin/DemoLogin", StatusCode::BAD_REQUEST),
    ] {
        let response = send(
            &site(db.clone(), demo),
            Method::POST,
            uri,
            &Session::default(),
            &[],
        )
        .await?;
        assert_eq!(response.status(), status, "{uri}");
        assert!(response.headers().get(header::SET_COOKIE).is_none());
    }
    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&db)
        .await?;
    assert_eq!(users, 1);
    Ok(())
}

/// A login with these roles, as the session has it after logging in
async fn user_with(
    db: &PgPool,
    email: &str,
    roles: (bool, bool, bool),
) -> Result<Session, Box<dyn std::error::Error>> {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_admin, is_deliverer, is_promoter)
         VALUES ($1, 'x', $2, $3, $4) RETURNING id",
    )
    .bind(email)
    .bind(roles.0)
    .bind(roles.1)
    .bind(roles.2)
    .fetch_one(db)
    .await?;
    Ok(logged_in(db, id).await?)
}

/// The menu's links on the welcome page
fn links(page: &str) -> Vec<&str> {
    page.split("<li><a href=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .collect()
}

#[sqlx::test(migrations = false)]
async fn the_welcome_page_shows_what_the_roles_allow(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let all = [
        "/admin/OrderedProducts",
        "/admin/Customers",
        "/admin/Newsletters",
        "/admin/Orders",
        "/admin/PackingList",
        "/admin/PaymentInstructions",
        "/admin/PickupPoints",
        "/admin/PrivacyNotices",
        "/admin/Producers",
        "/admin/Products",
        "/admin/WelcomeMessages",
    ];
    for (email, roles, expected) in [
        ("boss@example.com", (true, false, false), &all[..]),
        (
            "driver@example.com",
            (false, true, false),
            &["/admin/Orders", "/admin/PackingList"][..],
        ),
        (
            "promo@example.com",
            (false, false, true),
            &[
                "/admin/OrderedProducts",
                "/admin/Newsletters",
                "/admin/Orders",
                "/admin/PackingList",
                "/admin/PaymentInstructions",
                "/admin/PrivacyNotices",
                "/admin/Producers",
                "/admin/Products",
                "/admin/WelcomeMessages",
            ][..],
        ),
        ("nobody@example.com", (false, false, false), &[][..]),
    ] {
        let session = user_with(&db, email, roles).await?;
        for uri in ["/admin/", "/admin/Welcome"] {
            let response = send(&app, Method::GET, uri, &session, &[]).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let page = text(response).await?;
            assert_eq!(links(&page), expected, "{email} {uri}");
            assert!(page.contains(
                r#"<a class="js-delete js-delete-no-confirm back-button float-right p-2" href="/admin/DeleteSession">Logout</a>"#
            ));
            assert!(page.contains(r#"href="/admin/NewPassword">Change password</a>"#));
            assert_eq!(
                page.contains("<li>Your login has no role yet: ask an admin for one.</li>"),
                expected.is_empty(),
                "{email}"
            );
        }
    }
    Ok(())
}

/// A demo's logins have no password to change
#[sqlx::test(migrations = false)]
async fn a_demo_login_has_no_password_to_change(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), true);
    let response = send(
        &app,
        Method::POST,
        "/admin/DemoLogin?role=admin",
        &Session::default(),
        &[],
    )
    .await?;
    let session = session_after(&response, &Session::default());
    let page = text(send(&app, Method::GET, "/admin/Welcome", &session, &[]).await?).await?;
    assert!(page.contains(">Logout</a>"));
    assert!(!page.contains("Change password"), "{page}");
    assert!(page.contains(r#"<div class="demo-ribbon""#));
    Ok(())
}

/// As IHP's `ensureIsUser`: to the login page, with a message, and back
/// here after logging in
#[sqlx::test(migrations = false)]
async fn the_welcome_page_needs_a_login(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let response = send(
        &app,
        Method::GET,
        "/admin/Welcome?x=1",
        &Session::default(),
        &[],
    )
    .await?;
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(location(&response), "/admin/NewSession");
    let session = session_after(&response, &Session::default());
    assert_eq!(
        session.get_text(FLASH_SUCCESS).as_deref(),
        Some("Please log in to access this page")
    );
    let response = login(&app, &session, "admin@example.com", "salasana").await?;
    assert_eq!(location(&response), "/admin/Welcome?x=1");

    // A login that was deleted since is no login
    let mut gone = Session::default();
    gone.login(Uuid::from_u128(7), Uuid::from_u128(8));
    let response = send(&app, Method::GET, "/admin/", &gone, &[]).await?;
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(location(&response), "/admin/NewSession");
    let after = session_after(&response, &gone);
    assert_eq!(
        after.get_text(REDIRECT_AFTER_LOGIN).as_deref(),
        Some("/admin/")
    );
    Ok(())
}

/// An order of the customer at that time, with a line of the given price,
/// handled as given
async fn listed_order(
    db: &PgPool,
    first_name: &str,
    ordered_at: &str,
    price: i32,
    handled: &str,
) -> sqlx::Result<Uuid> {
    let customer: Uuid = sqlx::query_scalar(
        "INSERT INTO customers (first_name, last_name, email, phone, street_address,
                                postal_code, city, reverse_name)
         VALUES ($1, 'Aalto', 'x@example.com', '040', 'Katu 1', '00100', 'Helsinki',
                 'aalto ' || lower($1))
         RETURNING id",
    )
    .bind(first_name)
    .fetch_one(db)
    .await?;
    let order: Uuid = sqlx::query_scalar(
        "INSERT INTO orders (customer_id, ordered_at) VALUES ($1, $2::timestamptz) RETURNING id",
    )
    .bind(customer)
    .bind(ordered_at)
    .fetch_one(db)
    .await?;
    let handle = match handled {
        "paid_at" => "UPDATE orders SET paid_at = NOW() WHERE id = $1",
        "invoiced_at" => "UPDATE orders SET invoiced_at = NOW() WHERE id = $1",
        "cancelled_at" => "UPDATE orders SET cancelled_at = NOW() WHERE id = $1",
        _ => "SELECT $1::uuid",
    };
    sqlx::query(handle).bind(order).execute(db).await?;
    let producer: Uuid = sqlx::query_scalar(
        "INSERT INTO producers (name, subject, description) VALUES ('P', '', '') RETURNING id",
    )
    .fetch_one(db)
    .await?;
    let product: Uuid = sqlx::query_scalar(
        "INSERT INTO products (producer_id, name, description, package, price)
         VALUES ($1, 'Oil', '', '1 l', $2) RETURNING id",
    )
    .bind(producer)
    .bind(price)
    .fetch_one(db)
    .await?;
    sqlx::query(
        "INSERT INTO ordered_products (order_id, product_id, quantity, unit_price)
         VALUES ($1, $2, 2, $3)",
    )
    .bind(order)
    .bind(product)
    .bind(price)
    .execute(db)
    .await?;
    Ok(order)
}

/// The list's customers, in its order
fn customers(page: &str) -> Vec<String> {
    page.split("</a></td><td>")
        .skip(1)
        .filter_map(|rest| rest.split("</td>").next())
        .map(str::to_string)
        .collect()
}

#[sqlx::test(migrations = false)]
async fn lists_a_years_orders(db: PgPool) -> TestResult {
    admin(&db).await?;
    let session = user_with(&db, "boss@example.com", (true, false, false)).await?;
    listed_order(&db, "Old", "2025-06-01 12:00:00+00", 1000, "").await?;
    let cecilia = listed_order(&db, "Cecilia", "2026-01-15 12:00:00+00", 300, "").await?;
    listed_order(&db, "Bertta", "2026-02-01 12:00:00+00", 500, "paid_at").await?;
    listed_order(&db, "Aino", "2026-03-01 12:00:00+00", 100, "invoiced_at").await?;
    listed_order(&db, "Gone", "2026-04-01 12:00:00+00", 100, "cancelled_at").await?;
    let app = site(db.clone(), false);
    let page = |uri: &'static str| {
        let app = app.clone();
        let session = session.clone();
        async move { text(send(&app, Method::GET, uri, &session, &[]).await?).await }
    };

    // The last year with orders, by name; cancelled ones left out
    let list = page("/admin/Orders").await?;
    assert_eq!(
        customers(&list),
        ["Aino Aalto", "Bertta Aalto", "Cecilia Aalto"]
    );
    assert!(list.contains("<p>3 orders</p>"));
    assert!(list.contains("<option>2025</option><option selected=\"selected\">2026</option>"));
    // Prices, and the button for the unpaid ones
    assert!(list.contains("<td>10\u{a0}€</td>"), "{list}");
    assert!(list.contains(&format!(
        r#"<form method="POST" action="/admin/UpdateMarkPaidOrder?orderId={cecilia}">"#
    )));
    assert_eq!(list.matches(r#"value="Mark as paid""#).count(), 2);
    assert!(list.contains(r#"aria-label="Mark as paid: Cecilia Aalto""#));
    assert!(list.contains(r#"href="/admin/NewOrder">New</a>"#));

    let old = page("/admin/Orders?year=2025").await?;
    assert_eq!(customers(&old), ["Old Aalto"]);
    assert!(old.contains("<p>1 order</p>"));
    assert_eq!(
        customers(&page("/admin/Orders?ordering=price&orderDir=descending").await?),
        ["Bertta Aalto", "Cecilia Aalto", "Aino Aalto"]
    );
    assert_eq!(
        customers(&page("/admin/Orders?excludePaid=on&excludeInvoiced=on").await?),
        ["Cecilia Aalto"]
    );
    assert_eq!(
        customers(&page("/admin/Orders?q=%20BERTTA").await?),
        ["Bertta Aalto"]
    );
    // By the city too, which the list shows
    assert!(list.contains("<td>Cecilia Aalto</td><td>Helsinki</td>"));
    sqlx::query("UPDATE customers SET city = 'Turku' WHERE first_name = 'Cecilia'")
        .execute(&db)
        .await?;
    assert_eq!(
        customers(&page("/admin/Orders?q=turku").await?),
        ["Cecilia Aalto"]
    );
    let none = page("/admin/Orders?year=1999").await?;
    assert!(none.contains("<p>0 orders</p>") && !none.contains("<table"));
    let response = send(&app, Method::GET, "/admin/Orders?year=abc", &session, &[]).await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    Ok(())
}

/// A delivery person sees the orders but can't mark them paid; a login
/// without a role may not see them; someone not logged in logs in first
#[sqlx::test(migrations = false)]
async fn the_orders_are_for_those_who_may_see_them(db: PgPool) -> TestResult {
    admin(&db).await?;
    listed_order(&db, "Cecilia", "2026-01-15 12:00:00+00", 300, "").await?;
    let app = site(db.clone(), false);

    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let list = text(send(&app, Method::GET, "/admin/Orders", &driver, &[]).await?).await?;
    assert_eq!(customers(&list), ["Cecilia Aalto"]);
    assert!(!list.contains("Mark as paid"));
    assert!(list.contains(r#"href="/admin/NewOrder">New</a>"#));

    let promoter = user_with(&db, "promo@example.com", (false, false, true)).await?;
    let list = text(send(&app, Method::GET, "/admin/Orders", &promoter, &[]).await?).await?;
    assert!(!list.contains("NewOrder") && !list.contains("Mark as paid"));

    let nobody = user_with(&db, "nobody@example.com", (false, false, false)).await?;
    let response = send(&app, Method::GET, "/admin/Orders", &nobody, &[]).await?;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(text(response).await?.contains("<h1>Access denied</h1>"));

    let response = send(
        &app,
        Method::GET,
        "/admin/Orders?q=x",
        &Session::default(),
        &[],
    )
    .await?;
    assert_eq!(response.status(), StatusCode::FOUND);
    let session = session_after(&response, &Session::default());
    assert_eq!(
        session.get_text(REDIRECT_AFTER_LOGIN).as_deref(),
        Some("/admin/Orders?q=x")
    );
    Ok(())
}

/// The forms and links of an order page's next steps
fn steps(page: &str) -> Vec<&str> {
    [
        "Send invoice",
        "Mark as invoiced",
        "Mark as paid",
        "Mark as delivered",
        "Cancel order",
    ]
    .into_iter()
    .filter(|step| {
        page.contains(&format!("value=\"{step}\"")) || page.contains(&format!(">{step}</a>"))
    })
    .collect()
}

#[sqlx::test(migrations = false)]
async fn an_orders_page_has_the_steps_the_roles_allow(db: PgPool) -> TestResult {
    admin(&db).await?;
    let order = listed_order(&db, "Cecilia", "2026-01-15 12:00:00+00", 300, "").await?;
    let app = site(db.clone(), false);
    let uri = format!("/admin/ShowOrder?orderId={order}");
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let page = |session: Session| {
        let (app, uri) = (app.clone(), uri.clone());
        async move { text(send(&app, Method::GET, &uri, &session, &[]).await?).await }
    };

    let shown = page(boss.clone()).await?;
    assert!(
        shown.contains("<p>Cecilia Aalto</p><p>x@example.com</p>"),
        "{shown}"
    );
    assert!(shown.contains(r#"<td class="normal" lang="fi">Oil (1 l)</td><td>2</td>"#));
    assert!(shown.contains(r#"<a class="hover:text-gray-700" href="/admin/Orders">Orders</a>"#));
    assert!(shown.contains(r#"<p id="email-history">The invoice hasn't been emailed.</p>"#));
    assert_eq!(
        steps(&shown),
        [
            "Send invoice",
            "Mark as invoiced",
            "Mark as paid",
            "Mark as delivered",
            "Cancel order"
        ]
    );
    assert_eq!(steps(&page(driver.clone()).await?), ["Mark as delivered"]);

    // Paid: no more paying or cancelling; the emails as they went
    sqlx::query("UPDATE orders SET paid_at = NOW()")
        .execute(&db)
        .await?;
    sqlx::query(
        "INSERT INTO email_order_jobs (order_id, status, last_error)
         VALUES ($1, 'job_status_succeeded', NULL), ($1, 'job_status_retry', 'SMTP <down>')",
    )
    .bind(order)
    .execute(&db)
    .await?;
    let shown = page(boss.clone()).await?;
    assert_eq!(
        steps(&shown),
        ["Send invoice", "Mark as invoiced", "Mark as delivered"]
    );
    assert!(shown.contains("<h2>Invoice emails</h2><ul><li>Emailed <time"));
    assert!(shown.contains("</time>, trying again: SMTP &lt;down&gt;</li>"));
    assert!(!shown.contains("Emails are off"));

    sqlx::query("UPDATE orders SET cancelled_at = NOW()")
        .execute(&db)
        .await?;
    let shown = page(boss).await?;
    assert_eq!(steps(&shown), Vec::<&str>::new());
    assert!(shown.contains("<p>Cancelled <time"));
    Ok(())
}

/// Each button: the row, the message, and where it goes
#[sqlx::test(migrations = false)]
async fn the_buttons_mark_the_order(db: PgPool) -> TestResult {
    admin(&db).await?;
    let order = listed_order(&db, "Cecilia", "2026-01-15 12:00:00+00", 300, "").await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let show = format!("/admin/ShowOrder?orderId={order}");
    let done = |column: &'static str| {
        let db = db.clone();
        async move {
            let sql = match column {
                "invoiced" => "SELECT invoiced_at IS NOT NULL FROM orders",
                "paid" => "SELECT paid_at IS NOT NULL FROM orders",
                "delivered" => "SELECT delivered_at IS NOT NULL FROM orders",
                _ => "SELECT cancelled_at IS NOT NULL FROM orders",
            };
            sqlx::query_scalar::<_, bool>(sql).fetch_one(&db).await
        }
    };
    let press = |method: Method, action: &str, form: &'static [(&'static str, &'static str)]| {
        let (app, boss) = (app.clone(), boss.clone());
        let uri = format!("/admin/{action}?orderId={order}");
        async move { send(&app, method, &uri, &boss, form).await }
    };

    let response = press(Method::POST, "UpdateInvoiceOrder", &[]).await?;
    assert_eq!(
        (response.status(), location(&response)),
        (StatusCode::FOUND, show.as_str())
    );
    assert_eq!(
        session_after(&response, &boss)
            .get_text(FLASH_SUCCESS)
            .as_deref(),
        Some("Order invoiced")
    );
    assert!(done("invoiced").await?);

    let response = press(Method::POST, "UpdateMarkPaidOrder", &[]).await?;
    assert_eq!(location(&response), "/admin/Orders");
    assert!(done("paid").await?);

    let response = press(Method::POST, "UpdateDeliverOrder", &[]).await?;
    assert_eq!(location(&response), show);
    assert!(done("delivered").await?);
    // By mistake: taken back, and done again
    let page = text(press(Method::GET, "ShowOrder", &[]).await?).await?;
    assert!(page.contains("Mark as not delivered"), "{page}");
    let response = press(Method::POST, "UpdateUndeliverOrder", &[]).await?;
    assert_eq!(location(&response), show);
    assert!(!done("delivered").await?);
    let response = press(Method::POST, "UpdateUndeliverOrder", &[]).await?;
    assert_eq!(
        session_after(&response, &boss)
            .get_text(FLASH_ERROR)
            .as_deref(),
        Some("The order isn't marked as delivered, or it's cancelled")
    );
    press(Method::POST, "UpdateDeliverOrder", &[]).await?;
    assert!(done("delivered").await?);

    let response = press(Method::POST, "UpdateSendInvoiceOrder", &[]).await?;
    assert_eq!(location(&response), show);
    assert_eq!(
        session_after(&response, &boss)
            .get_text(FLASH_SUCCESS)
            .as_deref(),
        Some("Invoice queued for sending to x@example.com")
    );
    let jobs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM email_order_jobs WHERE status = 'job_status_not_started'",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(jobs, 1);

    // A second press, e.g. from an old page, changes nothing
    let paid_at: Option<jiff_sqlx::Timestamp> = sqlx::query_scalar("SELECT paid_at FROM orders")
        .fetch_one(&db)
        .await?;
    let response = press(Method::POST, "UpdateMarkPaidOrder", &[]).await?;
    assert_eq!(location(&response), show);
    assert_eq!(
        session_after(&response, &boss)
            .get_text(FLASH_ERROR)
            .as_deref(),
        Some("The order is already paid, or cancelled")
    );
    let again: Option<jiff_sqlx::Timestamp> = sqlx::query_scalar("SELECT paid_at FROM orders")
        .fetch_one(&db)
        .await?;
    assert_eq!(again, paid_at);
    // A paid order isn't cancelled
    let response = press(Method::POST, "DeleteCancelOrder", &[("_method", "DELETE")]).await?;
    assert_eq!(location(&response), show);
    assert!(!done("cancelled").await?);
    sqlx::query("UPDATE orders SET paid_at = NULL")
        .execute(&db)
        .await?;

    // Cancelling is a DELETE, from the page's js-delete link
    let response = press(Method::POST, "DeleteCancelOrder", &[]).await?;
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert!(!done("cancelled").await?);
    let response = press(Method::POST, "DeleteCancelOrder", &[("_method", "DELETE")]).await?;
    assert_eq!(location(&response), "/admin/Orders");
    assert_eq!(
        session_after(&response, &boss)
            .get_text(FLASH_SUCCESS)
            .as_deref(),
        Some("Order cancelled")
    );
    assert!(done("cancelled").await?);

    // A cancelled order's invoice isn't sent
    let response = press(Method::POST, "UpdateSendInvoiceOrder", &[]).await?;
    assert_eq!(
        session_after(&response, &boss)
            .get_text(FLASH_ERROR)
            .as_deref(),
        Some("A cancelled order's invoice can't be sent")
    );
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM email_order_jobs")
        .fetch_one(&db)
        .await?;
    assert_eq!(jobs, 1);
    // Nor is it marked any further
    for step in ["UpdateInvoiceOrder", "UpdateMarkPaidOrder"] {
        sqlx::query("UPDATE orders SET invoiced_at = NULL, paid_at = NULL")
            .execute(&db)
            .await?;
        press(Method::POST, step, &[]).await?;
        assert!(!done("invoiced").await? && !done("paid").await?, "{step}");
    }
    Ok(())
}

/// Marking paid from the list goes back to the list as it was
#[sqlx::test(migrations = false)]
async fn marking_paid_goes_back_to_the_page_it_was_on(db: PgPool) -> TestResult {
    admin(&db).await?;
    let order = listed_order(&db, "Cecilia", "2026-01-15 12:00:00+00", 300, "").await?;
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let request = Request::post(format!("/admin/UpdateMarkPaidOrder?orderId={order}"))
        .header(
            header::COOKIE,
            format!("{}={}", session::COOKIE, boss.encrypt(&key())),
        )
        .header(
            header::REFERER,
            "https://tilaus.example.fi/admin/Orders?year=2026&q=cec",
        )
        .body(Body::empty())?;
    let response = site(db, false).oneshot(request).await?;
    assert_eq!(location(&response), "/admin/Orders?year=2026&q=cec");
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn the_order_pages_check_who_and_what(db: PgPool) -> TestResult {
    admin(&db).await?;
    let order = listed_order(&db, "Cecilia", "2026-01-15 12:00:00+00", 300, "").await?;
    let app = site(db.clone(), false);
    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let unknown = Uuid::from_u128(9);
    for (session, method, uri, status) in [
        (
            &boss,
            Method::GET,
            "/admin/ShowOrder".to_string(),
            StatusCode::BAD_REQUEST,
        ),
        (
            &boss,
            Method::GET,
            "/admin/ShowOrder?orderId=xyz".to_string(),
            StatusCode::BAD_REQUEST,
        ),
        (
            &boss,
            Method::GET,
            format!("/admin/ShowOrder?orderId={unknown}"),
            StatusCode::NOT_FOUND,
        ),
        (
            &boss,
            Method::POST,
            format!("/admin/UpdateMarkPaidOrder?orderId={unknown}"),
            StatusCode::NOT_FOUND,
        ),
        (
            &boss,
            Method::GET,
            format!("/admin/UpdateMarkPaidOrder?orderId={order}"),
            StatusCode::METHOD_NOT_ALLOWED,
        ),
        (
            &driver,
            Method::POST,
            format!("/admin/UpdateMarkPaidOrder?orderId={order}"),
            StatusCode::FORBIDDEN,
        ),
        (
            &driver,
            Method::POST,
            format!("/admin/UpdateInvoiceOrder?orderId={order}"),
            StatusCode::FORBIDDEN,
        ),
        (
            &driver,
            Method::POST,
            format!("/admin/UpdateSendInvoiceOrder?orderId={order}"),
            StatusCode::FORBIDDEN,
        ),
        (
            &driver,
            Method::DELETE,
            format!("/admin/DeleteCancelOrder?orderId={order}"),
            StatusCode::FORBIDDEN,
        ),
        (
            &driver,
            Method::POST,
            format!("/admin/UpdateDeliverOrder?orderId={order}"),
            StatusCode::FOUND,
        ),
    ] {
        let response = send(&app, method, &uri, session, &[]).await?;
        assert_eq!(response.status(), status, "{uri}");
    }
    let row: (bool, bool, bool, bool, i64) = sqlx::query_as(
        "SELECT invoiced_at IS NULL, paid_at IS NULL, cancelled_at IS NULL, delivered_at IS NOT NULL,
                (SELECT COUNT(*) FROM email_order_jobs) FROM orders",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(
        row,
        (true, true, true, true, 0),
        "only the delivery was marked"
    );
    Ok(())
}

/// The customer's fields of the order form, filled in
const CUSTOMER: [(&str, &str); 8] = [
    ("firstName", " Matti "),
    ("lastName", "Meikäläinen"),
    ("billingName", ""),
    ("email", "matti%40example.com"),
    ("phone", "040 123 4567"),
    ("streetAddress", "Katu 1"),
    ("postalCode", "00100"),
    ("city", "Helsinki"),
];

/// A disabled product of a disabled producer, which the admin can still
/// take an order of
async fn disabled_product(db: &PgPool) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "WITH p AS (INSERT INTO producers (name, subject, description, enabled)
                    VALUES ('Zeta Oy', '', '', false) RETURNING id)
         INSERT INTO products (producer_id, name, description, package, price, enabled)
         SELECT id, 'Zetaöljy', '', '1 l', 1500, false FROM p RETURNING id",
    )
    .fetch_one(db)
    .await
}

#[sqlx::test(migrations = false)]
async fn the_admin_takes_an_order_of_anything_without_an_email(db: PgPool) -> TestResult {
    admin(&db).await?;
    let zeta = disabled_product(&db).await?;
    let app = site(db.clone(), false);
    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;

    let form = text(send(&app, Method::GET, "/admin/NewOrder", &driver, &[]).await?).await?;
    assert!(form.contains(r#"<form method="POST" action="/admin/CreateOrder">"#));
    assert!(form.contains(">Zeta Oy</h2>") && form.contains(&format!(r#"name="{zeta}""#)));
    assert!(
        form.contains("<title>Manage Bosco Falconeria</title>"),
        "the admin's layout"
    );

    let quantity = zeta.to_string();
    let mut fields: Vec<(&str, &str)> = CUSTOMER.to_vec();
    fields.push((&quantity, "2"));
    let response = send(&app, Method::POST, "/admin/CreateOrder", &driver, &fields).await?;
    assert_eq!(response.status(), StatusCode::FOUND);
    let (order, first_name, lines, jobs): (Uuid, String, i64, i64) = sqlx::query_as(
        "SELECT orders.id, first_name,
                (SELECT SUM(quantity * unit_price) FROM ordered_products WHERE order_id = orders.id),
                (SELECT COUNT(*) FROM email_order_jobs)
         FROM orders JOIN customers ON customers.id = orders.customer_id",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(
        location(&response),
        format!("/admin/ShowOrder?orderId={order}")
    );
    assert_eq!(
        session_after(&response, &driver)
            .get_text(FLASH_SUCCESS)
            .as_deref(),
        Some("Order created")
    );
    assert_eq!((first_name.as_str(), lines, jobs), ("Matti", 3000, 0));
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn the_admins_order_form_says_what_is_missing(db: PgPool) -> TestResult {
    admin(&db).await?;
    let zeta = disabled_product(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let quantity = zeta.to_string();

    // No products: the form again, filled in, saying so
    let mut fields: Vec<(&str, &str)> = CUSTOMER.to_vec();
    fields.push((&quantity, "0"));
    let response = send(&app, Method::POST, "/admin/CreateOrder", &boss, &fields).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let page = text(response).await?;
    assert!(
        page.contains(r#"<div class="unavailable-notice" role="alert" tabindex="-1" autofocus>"#)
    );
    assert!(page.contains(r#"value="Meikäläinen""#));

    // A missing name: the form again, with the quantity kept
    let mut fields: Vec<(&str, &str)> = CUSTOMER
        .iter()
        .filter(|(k, _)| *k != "firstName")
        .copied()
        .collect();
    fields.push((&quantity, "2"));
    let page = text(send(&app, Method::POST, "/admin/CreateOrder", &boss, &fields).await?).await?;
    assert!(page.contains("is-invalid"));
    assert!(page.contains(&format!(r#"name="{zeta}" value="2""#)));

    let mut fields: Vec<(&str, &str)> = CUSTOMER.to_vec();
    fields.push((&quantity, "abc"));
    let response = send(&app, Method::POST, "/admin/CreateOrder", &boss, &fields).await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let promoter = user_with(&db, "promo@example.com", (false, false, true)).await?;
    for (method, uri) in [
        (Method::GET, "/admin/NewOrder"),
        (Method::POST, "/admin/CreateOrder"),
    ] {
        let response = send(&app, method, uri, &promoter, &CUSTOMER).await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let orders: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM orders")
        .fetch_one(&db)
        .await?;
    assert_eq!(orders, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn all_ordered_products_per_year(db: PgPool) -> TestResult {
    admin(&db).await?;
    listed_order(&db, "Old", "2024-06-01 12:00:00+00", 1000, "").await?;
    listed_order(&db, "New", "2026-02-01 12:00:00+00", 500, "").await?;
    listed_order(&db, "Gone", "2026-03-01 12:00:00+00", 700, "cancelled_at").await?;
    // Of the same product, ordered in two years
    sqlx::query(
        "INSERT INTO ordered_products (order_id, product_id, quantity, unit_price)
         SELECT o.id, p.id, 5, 100 FROM orders o, products p
         WHERE o.ordered_at > '2026-01-01' AND o.cancelled_at IS NULL AND p.price = 1000",
    )
    .execute(&db)
    .await?;
    let app = site(db.clone(), false);
    let promoter = user_with(&db, "promo@example.com", (false, false, true)).await?;
    let page =
        text(send(&app, Method::GET, "/admin/OrderedProducts", &promoter, &[]).await?).await?;
    // Newest year first, a year without orders too; the cancelled order's
    // product isn't there
    assert!(
        page.contains("<tr><th></th><th>2026</th><th>2025</th><th>2024</th></tr>"),
        "{page}"
    );
    assert!(page.contains("<tr><td>Oil (1 l)</td><td>5</td><td>0</td><td>2</td></tr>"));
    assert!(page.contains("<tr><td>Oil (1 l)</td><td>2</td><td>0</td><td>0</td></tr>"));
    assert_eq!(page.matches("<td>Oil (1 l)</td>").count(), 2);
    assert_eq!(
        page.matches(r#"<th colspan="4">P</th>"#).count(),
        2,
        "one per producer"
    );

    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let response = send(&app, Method::GET, "/admin/OrderedProducts", &driver, &[]).await?;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn welcome_messages_are_written_changed_and_deleted(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;

    // A new one opens ordering unless unticked; the checkbox comes before
    // its hidden "off"
    let form = text(send(&app, Method::GET, "/admin/NewWelcomeMessage", &boss, &[]).await?).await?;
    assert!(form.contains(r#"id="welcomeMessage_isOrderingEnabled" checked="checked"><input type="hidden" name="isOrderingEnabled" value="off">"#));
    assert!(form.contains(">Create welcome message</button>"));
    let response = send(
        &app,
        Method::POST,
        "/admin/CreateWelcomeMessage",
        &boss,
        &[
            ("text", "Tervetuloa"),
            ("isOrderingEnabled", "on"),
            ("isOrderingEnabled", "off"),
        ],
    )
    .await?;
    let (id, open): (Uuid, bool) =
        sqlx::query_as("SELECT id, is_ordering_enabled FROM welcome_messages")
            .fetch_one(&db)
            .await?;
    assert!(open);
    assert_eq!(
        location(&response),
        format!("/admin/ShowWelcomeMessage?welcomeMessageId={id}")
    );
    assert_eq!(
        session_after(&response, &boss)
            .get_text(FLASH_SUCCESS)
            .as_deref(),
        Some("Welcome message created")
    );

    // Unticked, it sends only "off"; the text stays when not sent
    let update = format!("/admin/UpdateWelcomeMessage?welcomeMessageId={id}");
    send(
        &app,
        Method::POST,
        &update,
        &boss,
        &[("isOrderingEnabled", "off")],
    )
    .await?;
    let row: (String, bool) =
        sqlx::query_as("SELECT text, is_ordering_enabled FROM welcome_messages")
            .fetch_one(&db)
            .await?;
    assert_eq!(row, ("Tervetuloa".to_string(), false));

    let shown = text(
        send(
            &app,
            Method::GET,
            &format!("/admin/ShowWelcomeMessage?welcomeMessageId={id}"),
            &boss,
            &[],
        )
        .await?,
    )
    .await?;
    assert!(shown.contains("<p>Tervetuloa</p>"));
    let edit = text(
        send(
            &app,
            Method::GET,
            &format!("/admin/EditWelcomeMessage?welcomeMessageId={id}"),
            &boss,
            &[],
        )
        .await?,
    )
    .await?;
    assert!(edit.contains(r#"class="js-delete back-button">Delete</a>"#));
    assert!(
        !edit.contains(r#"hover:text-gray-700" href="/admin/DeleteWelcomeMessage"#),
        "one link, not two"
    );
    assert!(edit.contains(">Save</button>"));

    let delete = format!("/admin/DeleteWelcomeMessage?welcomeMessageId={id}");
    let response = send(&app, Method::POST, &delete, &boss, &[("_method", "DELETE")]).await?;
    assert_eq!(location(&response), "/admin/WelcomeMessages");
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM welcome_messages")
        .fetch_one(&db)
        .await?;
    assert_eq!(left, 0);
    Ok(())
}

/// The lists are on one page, however long, newest first; IHP's paged
/// them by 50
#[sqlx::test(migrations = false)]
async fn long_lists_are_on_one_page(db: PgPool) -> TestResult {
    admin(&db).await?;
    sqlx::query(
        "INSERT INTO welcome_messages (text, published_at)
         SELECT 'Viesti ' || n, '2025-01-01'::timestamptz + n * interval '1 day'
         FROM generate_series(1, 55) n",
    )
    .execute(&db)
    .await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    for uri in [
        "/admin/WelcomeMessages",
        "/admin/WelcomeMessages?page=2",
        "/admin/WelcomeMessages?page=x",
    ] {
        let list = text(send(&app, Method::GET, uri, &boss, &[]).await?).await?;
        assert_eq!(list.matches("ShowWelcomeMessage").count(), 55, "{uri}");
        assert!(!list.contains("maxItemsSelect"));
        let newest = list.find(r#"datetime="2025-02-25T00:00:00Z""#).unwrap();
        let oldest = list.find(r#"datetime="2025-01-02T00:00:00Z""#).unwrap();
        assert!(newest < oldest);
    }
    Ok(())
}

/// On a demo only ordering opens and closes: the welcome text and the
/// payment details stay
#[sqlx::test(migrations = false)]
async fn a_demo_keeps_its_catalog_and_pickup_points(db: PgPool) -> TestResult {
    admin(&db).await?;
    let producer: Uuid = sqlx::query_scalar(
        "INSERT INTO producers (name, subject, description) VALUES ('Tila', '', 'Hyvä') RETURNING id",
    )
    .fetch_one(&db)
    .await?;
    let app = site(db.clone(), true);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    for (uri, list) in [
        ("/admin/CreateProducer".to_string(), "/admin/Producers"),
        (
            format!("/admin/UpdateProducer?producerId={producer}"),
            "/admin/Producers",
        ),
        (
            format!("/admin/DeleteProducer?producerId={producer}"),
            "/admin/Producers",
        ),
        ("/admin/CreateProduct".to_string(), "/admin/Products"),
        (
            "/admin/CreatePickupPoint".to_string(),
            "/admin/PickupPoints",
        ),
    ] {
        let fields = [
            ("name", "[Katso](https://example.com)"),
            ("_method", "DELETE"),
        ];
        let fields = if uri.contains("Delete") {
            &fields[1..]
        } else {
            &fields[..1]
        };
        let response = send(&app, Method::POST, &uri, &boss, fields).await?;
        assert_eq!(location(&response), list, "{uri}");
        assert!(
            session_after(&response, &boss)
                .get_text(FLASH_ERROR)
                .is_some(),
            "{uri}"
        );
    }
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM producers")
        .fetch_all(&db)
        .await?;
    assert_eq!(names, ["Tila"]);
    let others: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM products) + (SELECT count(*) FROM pickup_points)",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(others, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_demo_keeps_its_texts(db: PgPool) -> TestResult {
    admin(&db).await?;
    let welcome: Uuid = sqlx::query_scalar(
        "INSERT INTO welcome_messages (text, is_ordering_enabled) VALUES ('Demo', true) RETURNING id",
    )
    .fetch_one(&db)
    .await?;
    let payment: Uuid =
        sqlx::query_scalar("INSERT INTO payment_instructions (text) VALUES ('Fake') RETURNING id")
            .fetch_one(&db)
            .await?;
    let app = site(db.clone(), true);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;

    let update = format!("/admin/UpdateWelcomeMessage?welcomeMessageId={welcome}");
    send(
        &app,
        Method::POST,
        &update,
        &boss,
        &[("text", "Oma tili"), ("isOrderingEnabled", "off")],
    )
    .await?;
    let row: (String, bool) =
        sqlx::query_as("SELECT text, is_ordering_enabled FROM welcome_messages")
            .fetch_one(&db)
            .await?;
    assert_eq!(row, ("Demo".to_string(), false));
    let edit = text(
        send(
            &app,
            Method::GET,
            &format!("/admin/EditWelcomeMessage?welcomeMessageId={welcome}"),
            &boss,
            &[],
        )
        .await?,
    )
    .await?;
    assert!(edit.contains(r#"disabled="disabled">Demo</textarea>"#));
    assert!(!edit.contains("js-delete"));

    for (method, uri) in [
        (Method::GET, "/admin/NewWelcomeMessage".to_string()),
        (Method::POST, "/admin/CreateWelcomeMessage".to_string()),
        (
            Method::DELETE,
            format!("/admin/DeleteWelcomeMessage?welcomeMessageId={welcome}"),
        ),
    ] {
        let response = send(&app, method, &uri, &boss, &[("text", "x")]).await?;
        assert_eq!(location(&response), "/admin/WelcomeMessages", "{uri}");
        assert!(
            session_after(&response, &boss)
                .get_text(FLASH_ERROR)
                .is_some()
        );
    }
    for (method, uri) in [
        (
            Method::GET,
            format!("/admin/EditPaymentInstruction?paymentInstructionId={payment}"),
        ),
        (
            Method::POST,
            format!("/admin/UpdatePaymentInstruction?paymentInstructionId={payment}"),
        ),
        (Method::POST, "/admin/CreatePaymentInstruction".to_string()),
    ] {
        let response = send(&app, method, &uri, &boss, &[("text", "Oma tili")]).await?;
        assert_eq!(location(&response), "/admin/PaymentInstructions", "{uri}");
    }
    let texts: Vec<String> = sqlx::query_scalar(
        "SELECT text FROM welcome_messages UNION ALL SELECT text FROM payment_instructions",
    )
    .fetch_all(&db)
    .await?;
    assert_eq!(texts, ["Demo", "Fake"]);
    Ok(())
}

/// Who changed the payment instructions and from what is kept: the account
/// on every invoice is in them. Also of deleted ones, on the list.
#[sqlx::test(migrations = false)]
async fn payment_instruction_changes_are_recorded(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let promoter = user_with(&db, "promo@example.com", (false, false, true)).await?;
    let iban = |text: &'static str| [("text", text)];
    let response = send(
        &app,
        Method::POST,
        "/admin/CreatePaymentInstruction",
        &boss,
        &iban("IBAN FI11 1111"),
    )
    .await?;
    let show = location(&response).to_string();
    let id = show.split('=').next_back().unwrap_or_default().to_string();
    send(
        &app,
        Method::POST,
        &format!("/admin/UpdatePaymentInstruction?paymentInstructionId={id}"),
        &promoter,
        &iban("IBAN FI66 6666"),
    )
    .await?;
    let page = text(send(&app, Method::GET, &show, &boss, &[]).await?).await?;
    let history = &page[page.find("Text changes").expect("a history")..];
    let promo = history.find("promo@example.com").unwrap();
    let created = history.find("boss@example.com").unwrap();
    assert!(promo < created, "newest first: {history}");
    assert!(history.contains("Was: IBAN FI11 1111") && history.contains("Now: IBAN FI66 6666"));

    send(
        &app,
        Method::DELETE,
        &format!("/admin/DeletePaymentInstruction?paymentInstructionId={id}"),
        &promoter,
        &[],
    )
    .await?;
    let list =
        text(send(&app, Method::GET, "/admin/PaymentInstructions", &boss, &[]).await?).await?;
    assert!(
        list.contains("Was: IBAN FI66 6666") && list.contains("Now: (empty)"),
        "{list}"
    );
    let changes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM text_changes WHERE payment_instruction_id IS NOT NULL",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(changes, 3);
    Ok(())
}

/// Promoters write the welcome messages, payment instructions and privacy
/// notices; delivery people none of them
#[sqlx::test(migrations = false)]
async fn promoters_manage_the_published_texts(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let promoter = user_with(&db, "promo@example.com", (false, false, true)).await?;
    for uri in [
        "/admin/WelcomeMessages",
        "/admin/NewPaymentInstruction",
        "/admin/PrivacyNotices",
    ] {
        let response = send(&app, Method::GET, uri, &promoter, &[]).await?;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
    }
    for (uri, shown) in [
        (
            "/admin/CreatePaymentInstruction",
            "/admin/ShowPaymentInstruction?",
        ),
        ("/admin/CreateWelcomeMessage", "/admin/ShowWelcomeMessage?"),
        ("/admin/CreatePrivacyNotice", "/admin/ShowPrivacyNotice?"),
    ] {
        let response = send(&app, Method::POST, uri, &promoter, &[("text", "Uusi")]).await?;
        assert!(location(&response).starts_with(shown), "{uri}");
    }
    let texts: Vec<String> = sqlx::query_scalar(
        "SELECT text FROM welcome_messages UNION ALL SELECT text FROM payment_instructions
         UNION ALL SELECT text FROM privacy_notices",
    )
    .fetch_all(&db)
    .await?;
    assert_eq!(texts, ["Uusi", "Uusi", "Uusi"]);

    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let response = send(&app, Method::GET, "/admin/WelcomeMessages", &driver, &[]).await?;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = send(
        &app,
        Method::GET,
        "/admin/ShowPaymentInstruction?paymentInstructionId=x",
        &promoter,
        &[],
    )
    .await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    Ok(())
}

/// A customer without orders, written before the name and address were
/// split
async fn old_customer(db: &PgPool) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO customers (first_name, last_name, email, phone, reverse_name, created_at,
                                name, address, street_address)
         VALUES ('Vanha', 'Asiakas', 'Vanha@Example.com', '040 123 4567', 'asiakas vanha',
                 '2019-01-01', 'Vanha Asiakas', 'Katu 9, Helsinki', 'Katu 9')
         RETURNING id",
    )
    .fetch_one(db)
    .await
}

#[sqlx::test(migrations = false)]
async fn customers_are_listed_once_per_name_and_email(db: PgPool) -> TestResult {
    admin(&db).await?;
    listed_order(&db, "Eeva", "2026-01-15 12:00:00+00", 300, "").await?;
    // An older customer of the same name and email in other case: the list
    // shows the newest. Another person of the same name is there too.
    sqlx::query(
        "INSERT INTO customers (first_name, last_name, email, phone, reverse_name, created_at)
         VALUES ('Eeva', 'Aalto', ' X@Example.com', '040', 'aalto eeva', '2020-01-01'),
                ('Eeva', 'Aalto', 'toinen@example.com', '050', 'aalto eeva', '2019-01-01')",
    )
    .execute(&db)
    .await?;
    old_customer(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let list = text(send(&app, Method::GET, "/admin/Customers", &boss, &[]).await?).await?;
    let eeva = list.find(">Eeva Aalto</a>").unwrap();
    let vanha = list.find(">Vanha Asiakas</a>").unwrap();
    assert!(eeva < vanha, "A to Z by the last name");
    assert_eq!(list.matches(">Eeva Aalto</a>").count(), 2);
    assert!(list.contains("<td>x@example.com</td>") && !list.contains("X@Example.com"));
    assert!(list.contains("<td>toinen@example.com</td>"));
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn those_who_left_the_newsletter_without_ordering_keep_only_the_email(
    db: PgPool,
) -> TestResult {
    admin(&db).await?;
    // Left before unsubscribing cleared the rest: the night's run does
    let left: Uuid = sqlx::query_scalar(
        "INSERT INTO customers (first_name, last_name, email, phone, reverse_name, unsubscribed_at)
         VALUES ('Lea', 'Lähtijä', 'lea@example.com', '040', 'lähtijä lea', NOW())
         RETURNING id",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(bosco_web::db::anonymize_due(&db).await?, 1);
    let mut marked = vec![String::new(); 11];
    marked[5] = "lea@example.com".into();
    assert_eq!(details(&db, left).await?, Some(marked));
    assert_eq!(bosco_web::db::anonymize_due(&db).await?, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn customers_are_added_changed_and_deleted(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;

    // Without an address, which the admin may leave out
    let response = send(
        &app,
        Method::POST,
        "/admin/CreateCustomer",
        &boss,
        &[
            ("firstName", " Ilman "),
            ("email", "i%40example.com"),
            ("phone", "040 123 4567"),
        ],
    )
    .await?;
    assert_eq!(response.status(), StatusCode::FOUND);
    let (id, first_name, reverse_name): (Uuid, String, String) =
        sqlx::query_as("SELECT id, first_name, reverse_name FROM customers")
            .fetch_one(&db)
            .await?;
    assert_eq!(
        (first_name.as_str(), reverse_name.as_str()),
        ("Ilman", "ilman")
    );
    assert_eq!(
        location(&response),
        format!("/admin/ShowCustomer?customerId={id}")
    );

    // What's wrong, under its field; nothing saved
    let page = text(
        send(
            &app,
            Method::POST,
            "/admin/CreateCustomer",
            &boss,
            &[("email", "x"), ("postalCode", "12")],
        )
        .await?,
    )
    .await?;
    assert!(
        page.contains(r#"<div class="text-red-700 text-sm italic" id="customer_firstName_error" lang="fi">Tämä kenttä vaaditaan</div>"#)
    );
    assert!(page.contains("Postinumerossa on viisi numeroa"));
    let customers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM customers")
        .fetch_one(&db)
        .await?;
    assert_eq!(customers, 1);

    // A change of the city alone keeps the rest
    let update = format!("/admin/UpdateCustomer?customerId={id}");
    let response = send(&app, Method::POST, &update, &boss, &[("city", "Turku")]).await?;
    assert_eq!(
        session_after(&response, &boss)
            .get_text(FLASH_SUCCESS)
            .as_deref(),
        Some("Customer updated")
    );
    let row: (String, String) = sqlx::query_as("SELECT email, city FROM customers")
        .fetch_one(&db)
        .await?;
    assert_eq!(row, ("i@example.com".to_string(), "Turku".to_string()));

    let delete = format!("/admin/DeleteCustomer?customerId={id}");
    let response = send(&app, Method::POST, &delete, &boss, &[("_method", "DELETE")]).await?;
    assert_eq!(location(&response), "/admin/Customers");
    let customers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM customers")
        .fetch_one(&db)
        .await?;
    assert_eq!(customers, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_customer_with_orders_stays(db: PgPool) -> TestResult {
    admin(&db).await?;
    let order = listed_order(&db, "Eeva", "2026-01-15 12:00:00+00", 300, "").await?;
    let id: Uuid = sqlx::query_scalar("SELECT customer_id FROM orders WHERE id = $1")
        .bind(order)
        .fetch_one(&db)
        .await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let response = send(
        &app,
        Method::DELETE,
        &format!("/admin/DeleteCustomer?customerId={id}"),
        &boss,
        &[],
    )
    .await?;
    assert_eq!(
        location(&response),
        format!("/admin/EditCustomer?customerId={id}")
    );
    assert_eq!(
        session_after(&response, &boss)
            .get_text(FLASH_ERROR)
            .as_deref(),
        Some("Customer “Eeva Aalto” cannot be deleted because they have orders.")
    );
    let customers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM customers")
        .fetch_one(&db)
        .await?;
    assert_eq!(customers, 1);

    // Its edit page shows the name and address as written before the split
    let old = old_customer(&db).await?;
    let edit = text(
        send(
            &app,
            Method::GET,
            &format!("/admin/EditCustomer?customerId={old}"),
            &boss,
            &[],
        )
        .await?,
    )
    .await?;
    assert!(edit.contains("<p>Name: Vanha Asiakas</p>"));
    assert!(edit.contains(r#"value="Katu 9""#));
    Ok(())
}

/// Who gets the newsletter, as the letters choose them
async fn newsletter_readers(db: &PgPool) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT DISTINCT lower(trim(email)) AS email FROM customers
         WHERE subscribed_at IS NOT NULL AND email <> '' ORDER BY email",
    )
    .fetch_all(db)
    .await
}

async fn a_producer(db: &PgPool, name: &str) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO producers (name, subject, description) VALUES ($1, 'Aihe', 'Kuvaus') RETURNING id",
    )
    .bind(name)
    .fetch_one(db)
    .await
}

#[sqlx::test(migrations = false)]
async fn producers_are_added_and_changed_with_their_history(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let response = send(
        &app,
        Method::POST,
        "/admin/CreateProducer",
        &boss,
        &[("name", "Uusi Oy"), ("enabled", "off")],
    )
    .await?;
    let (id, enabled): (Uuid, bool) = sqlx::query_as("SELECT id, enabled FROM producers")
        .fetch_one(&db)
        .await?;
    assert!(!enabled);
    assert_eq!(
        location(&response),
        format!("/admin/ShowProducer?producerId={id}")
    );

    // An admin's change of the name is in the history; of the rest, the texts
    let update = format!("/admin/UpdateProducer?producerId={id}");
    send(
        &app,
        Method::POST,
        &update,
        &boss,
        &[("name", "Toinen Oy"), ("enabled", "on"), ("enabled", "off")],
    )
    .await?;
    let shown = text(
        send(
            &app,
            Method::GET,
            &format!("/admin/ShowProducer?producerId={id}"),
            &boss,
            &[],
        )
        .await?,
    )
    .await?;
    assert!(
        shown.contains(" · boss@example.com · name</summary>"),
        "{shown}"
    );
    assert!(shown.contains("<p class=\"whitespace-pre-line\">Was: Uusi Oy</p>"));
    let (name, enabled): (String, bool) = sqlx::query_as("SELECT name, enabled FROM producers")
        .fetch_one(&db)
        .await?;
    assert_eq!((name.as_str(), enabled), ("Toinen Oy", true));

    // A promoter changes only the texts; the name and whether it's shown stay
    let promoter = user_with(&db, "promo@example.com", (false, false, true)).await?;
    let edit = text(
        send(
            &app,
            Method::GET,
            &format!("/admin/EditProducer?producerId={id}"),
            &promoter,
            &[],
        )
        .await?,
    )
    .await?;
    assert!(edit.contains("<p>Name: Toinen Oy</p>") && !edit.contains(r#"name="name""#));
    assert!(!edit.contains("js-delete"));
    send(
        &app,
        Method::POST,
        &update,
        &promoter,
        &[("name", "Ei"), ("subject", "Uusi"), ("enabled", "off")],
    )
    .await?;
    let row: (String, String, bool) =
        sqlx::query_as("SELECT name, subject, enabled FROM producers")
            .fetch_one(&db)
            .await?;
    assert_eq!(row, ("Toinen Oy".to_string(), "Uusi".to_string(), true));
    let changes: Vec<String> = sqlx::query_scalar(
        "SELECT field_name || ' by ' || email FROM text_changes JOIN users ON users.id = user_id
         ORDER BY text_changes.created_at",
    )
    .fetch_all(&db)
    .await?;
    assert_eq!(
        changes,
        ["name by boss@example.com", "subject by promo@example.com"]
    );

    for (method, uri) in [
        (Method::GET, "/admin/NewProducer".to_string()),
        (
            Method::DELETE,
            format!("/admin/DeleteProducer?producerId={id}"),
        ),
    ] {
        let response = send(&app, method, &uri, &promoter, &[]).await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri}");
    }
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_producer_with_products_stays(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let empty = a_producer(&db, "Tyhjä").await?;
    let full = a_producer(&db, "Täysi").await?;
    sqlx::query("INSERT INTO products (producer_id, name, description, package, price) VALUES ($1, 'P', '', '1 l', 100)")
        .bind(full)
        .execute(&db)
        .await?;
    let response = send(
        &app,
        Method::DELETE,
        &format!("/admin/DeleteProducer?producerId={full}"),
        &boss,
        &[],
    )
    .await?;
    assert_eq!(
        location(&response),
        format!("/admin/EditProducer?producerId={full}")
    );
    assert!(
        session_after(&response, &boss)
            .get_text(FLASH_ERROR)
            .is_some()
    );
    let response = send(
        &app,
        Method::POST,
        &format!("/admin/DeleteProducer?producerId={empty}"),
        &boss,
        &[("_method", "DELETE")],
    )
    .await?;
    assert_eq!(location(&response), "/admin/Producers");
    let left: Vec<String> = sqlx::query_scalar("SELECT name FROM producers")
        .fetch_all(&db)
        .await?;
    assert_eq!(left, ["Täysi"]);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn products_are_added_and_changed_with_their_history(db: PgPool) -> TestResult {
    admin(&db).await?;
    let quetzal = a_producer(&db, "Quetzal").await?;
    let bosco = a_producer(&db, "Bosco Falconeria").await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;

    // The producers to choose from, Bosco Falconeria first
    let form = text(send(&app, Method::GET, "/admin/NewProduct", &boss, &[]).await?).await?;
    assert!(
        form.find(">Bosco Falconeria</option>").unwrap() < form.find(">Quetzal</option>").unwrap()
    );
    assert!(form.contains(r#"<option value="" selected disabled>Please select</option>"#));

    // What isn't a whole number, or a producer, comes back to be fixed
    let quetzal_id = quetzal.to_string();
    let mut fields: Vec<(&str, &str)> = vec![
        ("producerId", &quetzal_id),
        ("name", "Suklaa"),
        ("package", "60 g"),
        ("price", "4,10"),
        ("ordering", "x"),
    ];
    let page =
        text(send(&app, Method::POST, "/admin/CreateProduct", &boss, &fields).await?).await?;
    assert!(page.contains(r#"value="4,10""#));
    assert_eq!(page.matches("is-invalid").count(), 2, "{page}");
    let products: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM products")
        .fetch_one(&db)
        .await?;
    assert_eq!(products, 0);

    fields.retain(|(name, _)| !matches!(*name, "price" | "ordering"));
    fields.extend([("price", "410"), ("ordering", ""), ("enabled", "off")]);
    let response = send(&app, Method::POST, "/admin/CreateProduct", &boss, &fields).await?;
    let (id, ordering, enabled): (Uuid, Option<i32>, bool) =
        sqlx::query_as("SELECT id, ordering, enabled FROM products")
            .fetch_one(&db)
            .await?;
    assert_eq!((ordering, enabled), (None, false));
    assert_eq!(
        location(&response),
        format!("/admin/ShowProduct?productId={id}")
    );

    // A promoter changes only the texts, and the change is kept
    let promoter = user_with(&db, "promo@example.com", (false, false, true)).await?;
    let bosco_id = bosco.to_string();
    let update = format!("/admin/UpdateProduct?productId={id}");
    send(
        &app,
        Method::POST,
        &update,
        &promoter,
        &[
            ("name", "Chilisuklaa"),
            ("price", "1"),
            ("producerId", &bosco_id),
        ],
    )
    .await?;
    let row: (String, i32, Uuid) = sqlx::query_as("SELECT name, price, producer_id FROM products")
        .fetch_one(&db)
        .await?;
    assert_eq!(row, ("Chilisuklaa".to_string(), 410, quetzal));
    let shown = text(
        send(
            &app,
            Method::GET,
            &format!("/admin/ShowProduct?productId={id}"),
            &promoter,
            &[],
        )
        .await?,
    )
    .await?;
    assert!(shown.contains(" · promo@example.com · name</summary>"));
    assert!(shown.contains("<p>4,10\u{a0}€ / 60 g</p>"));

    // The list, in the order form's order: Bosco Falconeria's first
    sqlx::query("INSERT INTO products (producer_id, name, description, package, price) VALUES ($1, 'Öljy', '', '3 l', 5100)")
        .bind(bosco)
        .execute(&db)
        .await?;
    let list = text(send(&app, Method::GET, "/admin/Products", &promoter, &[]).await?).await?;
    assert!(list.find(">Öljy</a>").unwrap() < list.find(">Chilisuklaa</a>").unwrap());
    assert!(!list.contains("NewProduct"));
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn an_ordered_product_stays(db: PgPool) -> TestResult {
    admin(&db).await?;
    let order = listed_order(&db, "Eeva", "2026-01-15 12:00:00+00", 300, "").await?;
    let ordered: Uuid =
        sqlx::query_scalar("SELECT product_id FROM ordered_products WHERE order_id = $1")
            .bind(order)
            .fetch_one(&db)
            .await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let response = send(
        &app,
        Method::DELETE,
        &format!("/admin/DeleteProduct?productId={ordered}"),
        &boss,
        &[],
    )
    .await?;
    assert_eq!(
        location(&response),
        format!("/admin/EditProduct?productId={ordered}")
    );
    assert!(
        session_after(&response, &boss)
            .get_text(FLASH_ERROR)
            .is_some()
    );
    let products: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM products")
        .fetch_one(&db)
        .await?;
    assert_eq!(products, 1);

    let promoter = user_with(&db, "promo@example.com", (false, false, true)).await?;
    for (method, uri) in [
        (Method::GET, "/admin/NewProduct".to_string()),
        (Method::POST, "/admin/CreateProduct".to_string()),
    ] {
        let response = send(&app, method, &uri, &promoter, &[]).await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri}");
    }
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn changing_ones_password(db: PgPool) -> TestResult {
    let user = admin(&db).await?;
    let app = site(db.clone(), false);
    let session = logged_in(&db, user).await?;
    // The same login elsewhere, which the new password logs out
    let elsewhere = logged_in(&db, user).await?;

    let form = text(send(&app, Method::GET, "/admin/NewPassword", &session, &[]).await?).await?;
    assert!(form.contains(r#"<form method="POST" action="/admin/UpdatePassword">"#));

    for (old, new, confirm, problem) in [
        (
            "wrong",
            "uusi salasana",
            "uusi salasana",
            "The old password isn't right.",
        ),
        (
            "salasana",
            "uusi salasana",
            "uusi salasanaa",
            "The new password and its confirmation differ.",
        ),
        (
            "salasana",
            "lyhyt",
            "lyhyt",
            "The new password must be 8 to 64 characters long.",
        ),
    ] {
        let response = send(
            &app,
            Method::POST,
            "/admin/UpdatePassword",
            &session,
            &[
                ("oldPassword", old),
                ("newPassword", new),
                ("confirmPassword", confirm),
            ],
        )
        .await?;
        assert_eq!(location(&response), "/admin/NewPassword");
        assert_eq!(
            session_after(&response, &session)
                .get_text(FLASH_ERROR)
                .as_deref(),
            Some(problem)
        );
    }
    let response = send(
        &app,
        Method::POST,
        "/admin/UpdatePassword",
        &session,
        &[
            ("oldPassword", "salasana"),
            ("newPassword", "uusi salasana"),
            ("confirmPassword", "uusi salasana"),
        ],
    )
    .await?;
    assert_eq!(location(&response), "/admin/Welcome");
    // This session goes on, the other ends
    let session = session_after(&response, &session);
    assert!(gets_in(&app, &session).await?);
    assert!(!gets_in(&app, &elsewhere).await?);
    // The new one logs in, the old one doesn't
    let response = login(
        &app,
        &Session::default(),
        "admin@example.com",
        "uusi salasana",
    )
    .await?;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let response = login(&app, &Session::default(), "admin@example.com", "salasana").await?;
    assert_eq!(response.status(), StatusCode::FOUND);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn logs_out_of_the_other_devices_from_the_start_page(db: PgPool) -> TestResult {
    let user = admin(&db).await?;
    let app = site(db.clone(), false);
    let session = logged_in(&db, user).await?;
    let page = text(send(&app, Method::GET, "/admin/Welcome", &session, &[]).await?).await?;
    assert!(!page.contains("other-logins"), "{page}");

    let phone = logged_in(&db, user).await?;
    let page = text(send(&app, Method::GET, "/admin/Welcome", &session, &[]).await?).await?;
    assert!(
        page.contains("You're also logged in on another device or browser, since <time"),
        "{page}"
    );
    assert!(page.contains(r#"<form method="POST" action="/admin/EndOtherSessions">"#));

    let laptop = logged_in(&db, user).await?;
    sqlx::query("UPDATE user_sessions SET created_at = '2026-12-03 08:00Z' WHERE id = $1")
        .bind(phone.session_id())
        .execute(&db)
        .await?;
    let page = text(send(&app, Method::GET, "/admin/Welcome", &session, &[]).await?).await?;
    assert!(
        page.contains(
            r#"You're also logged in on 2 other devices or browsers, the first since <time class="date-time" datetime="2026-12-03T08:00:00Z">03.12.2026, 08:00</time>."#
        ),
        "{page}"
    );

    // Another user's login isn't counted, nor ended
    let other: Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_deliverer)
         VALUES ('deliverer@example.com', $1, true) RETURNING id",
    )
    .bind(SALASANA)
    .fetch_one(&db)
    .await?;
    let someone_else = logged_in(&db, other).await?;

    let response = send(&app, Method::POST, "/admin/EndOtherSessions", &session, &[]).await?;
    assert_eq!(location(&response), "/admin/Welcome");
    assert_eq!(
        session_after(&response, &session)
            .get_text(FLASH_SUCCESS)
            .as_deref(),
        Some("Logged out of the other devices")
    );
    assert!(gets_in(&app, &session).await?, "this one");
    assert!(!gets_in(&app, &phone).await?, "the phone");
    assert!(!gets_in(&app, &laptop).await?, "the laptop");
    assert!(gets_in(&app, &someone_else).await?, "another user's");
    let page = text(send(&app, Method::GET, "/admin/Welcome", &session, &[]).await?).await?;
    assert!(!page.contains("other-logins"), "{page}");

    // Logged out, it leads to logging in, and ends nothing
    let response = send(
        &app,
        Method::POST,
        "/admin/EndOtherSessions",
        &Session::default(),
        &[],
    )
    .await?;
    assert!(
        location(&response).starts_with("/admin/NewSession"),
        "{}",
        location(&response)
    );
    assert!(gets_in(&app, &session).await?);
    Ok(())
}

/// Every visitor shares a demo's logins: one mustn't log the others out
#[sqlx::test(migrations = false)]
async fn a_demo_login_stays_logged_in_elsewhere(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), true);
    let mut visitors = Vec::new();
    for _ in 0..2 {
        let response = send(
            &app,
            Method::POST,
            "/admin/DemoLogin?role=admin",
            &Session::default(),
            &[],
        )
        .await?;
        visitors.push(session_after(&response, &Session::default()));
    }
    let page = text(send(&app, Method::GET, "/admin/Welcome", &visitors[0], &[]).await?).await?;
    assert!(!page.contains("other-logins"), "{page}");
    let response = send(
        &app,
        Method::POST,
        "/admin/EndOtherSessions",
        &visitors[0],
        &[],
    )
    .await?;
    assert_eq!(location(&response), "/admin/Welcome");
    assert!(
        session_after(&response, &visitors[0])
            .get_text(FLASH_ERROR)
            .is_some()
    );
    for visitor in &visitors {
        assert!(gets_in(&app, visitor).await?);
    }
    Ok(())
}

/// Everyone shares a demo's logins: one visitor mustn't lock out the rest
#[sqlx::test(migrations = false)]
async fn a_demo_logins_password_stays(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), true);
    let response = send(
        &app,
        Method::POST,
        "/admin/DemoLogin?role=admin",
        &Session::default(),
        &[],
    )
    .await?;
    let session = session_after(&response, &Session::default());
    let before: String =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE email = 'admin@demo.invalid'")
            .fetch_one(&db)
            .await?;
    for (method, uri) in [
        (Method::GET, "/admin/NewPassword"),
        (Method::POST, "/admin/UpdatePassword"),
    ] {
        let response = send(
            &app,
            method,
            uri,
            &session,
            &[("newPassword", "x"), ("confirmPassword", "x")],
        )
        .await?;
        assert_eq!(location(&response), "/admin/Welcome", "{uri}");
        assert!(
            session_after(&response, &session)
                .get_text(FLASH_ERROR)
                .is_some()
        );
    }
    let after: String =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE email = 'admin@demo.invalid'")
            .fetch_one(&db)
            .await?;
    assert_eq!(before, after);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn the_admin_unsubscribes_an_email_and_subscribes_it_again(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    // The same person ordered twice; another kept the newsletter
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO customers (first_name, email, phone, reverse_name, subscribed_at)
         VALUES ('Maija', 'maija@example.com', '040', 'maija', NOW()),
                ('Maija', ' Maija@Example.com', '040', 'maija', NOW()),
                ('Pekka', 'pekka@example.com', '040', 'pekka', NOW())
         RETURNING id",
    )
    .fetch_all(&db)
    .await?;
    let show = format!("/admin/ShowCustomer?customerId={}", ids[0]);
    let page = text(send(&app, Method::GET, &show, &boss, &[]).await?).await?;
    assert!(page.contains("Gets the newsletter since"), "{page}");

    let off = format!(
        "/admin/UpdateNewsletterCustomer?customerId={}&subscribe=0",
        ids[0]
    );
    let response = send(&app, Method::POST, &off, &boss, &[]).await?;
    assert_eq!(location(&response), show);
    let subscribed: Vec<bool> = sqlx::query_scalar(
        "SELECT subscribed_at IS NOT NULL FROM customers ORDER BY first_name, email",
    )
    .fetch_all(&db)
    .await?;
    assert_eq!(subscribed, [false, false, true]);
    let page = text(send(&app, Method::GET, &show, &boss, &[]).await?).await?;
    assert!(
        page.contains("Doesn't get the newsletter: unsubscribed"),
        "{page}"
    );

    let on = format!(
        "/admin/UpdateNewsletterCustomer?customerId={}&subscribe=1",
        ids[0]
    );
    send(&app, Method::POST, &on, &boss, &[]).await?;
    let subscribed: bool =
        sqlx::query_scalar("SELECT subscribed_at IS NOT NULL FROM customers WHERE id = $1")
            .bind(ids[0])
            .fetch_one(&db)
            .await?;
    assert!(subscribed);

    let bad = format!(
        "/admin/UpdateNewsletterCustomer?customerId={}&subscribe=x",
        ids[0]
    );
    let response = send(&app, Method::POST, &bad, &boss, &[]).await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_privacy_notice_starts_from_the_one_shown(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let list = text(send(&app, Method::GET, "/admin/PrivacyNotices", &boss, &[]).await?).await?;
    assert!(list.contains("for now the default text"), "{list}");
    // The first starts from the default text, in the site's language
    let form = text(send(&app, Method::GET, "/admin/NewPrivacyNotice", &boss, &[]).await?).await?;
    assert!(form.contains("## Rekisterinpitäjä"), "{form}");
    assert!(form.contains(">Create privacy notice</button>"));
    send(
        &app,
        Method::POST,
        "/admin/CreatePrivacyNotice",
        &boss,
        &[("text", "## Rekisterinpitäjä\n\nBosco Falconeria s.r.l.")],
    )
    .await?;
    // The next starts from that one
    let form = text(send(&app, Method::GET, "/admin/NewPrivacyNotice", &boss, &[]).await?).await?;
    assert!(form.contains("Bosco Falconeria s.r.l."), "{form}");
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_demos_privacy_notice_is_fixed(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), true);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let response = send(
        &app,
        Method::POST,
        "/admin/CreatePrivacyNotice",
        &boss,
        &[("text", "Visitor's own words")],
    )
    .await?;
    assert_eq!(location(&response), "/admin/PrivacyNotices");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM privacy_notices")
        .fetch_one(&db)
        .await?;
    assert_eq!(count, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn replaces_an_ihp_apps_hash_with_bcrypt_at_the_next_login(db: PgPool) -> TestResult {
    let user = admin(&db).await?;
    let app = site(db.clone(), false);
    let stored = || {
        sqlx::query_scalar::<_, String>("SELECT password_hash FROM users WHERE id = $1")
            .bind(user)
            .fetch_one(&db)
    };
    // A wrong password leaves it be
    login(&app, &Session::default(), "admin@example.com", "väärin").await?;
    assert_eq!(stored().await?, SALASANA);
    let response = login(&app, &Session::default(), "admin@example.com", "salasana").await?;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let bcrypt = stored().await?;
    assert!(bcrypt.starts_with("$2b$12$"), "{bcrypt}");
    assert!(bosco_web::password::verify("salasana", &bcrypt));
    // The password logs in as before
    let response = login(&app, &Session::default(), "admin@example.com", "salasana").await?;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(stored().await?, bcrypt, "not again");
    Ok(())
}

/// The cookie alone isn't the login: it names a session the database must
/// have, for 30 days from the login
#[sqlx::test(migrations = false)]
async fn a_login_is_a_session_in_the_database(db: PgPool) -> TestResult {
    let user = admin(&db).await?;
    let app = site(db.clone(), false);
    let response = login(&app, &Session::default(), "admin@example.com", "salasana").await?;
    let session = session_after(&response, &Session::default());
    assert!(gets_in(&app, &session).await?);
    let id = session.session_id().expect("a session");
    let stored: Uuid = sqlx::query_scalar("SELECT user_id FROM user_sessions WHERE id = $1")
        .bind(id)
        .fetch_one(&db)
        .await?;
    assert_eq!(stored, user);

    // An IHP login, the user's id alone
    let mut ihp = Session::default();
    ihp.set_text(session::LOGIN, &user.to_string());
    assert!(!gets_in(&app, &ihp).await?);
    // Another user's session
    let other = logged_in(&db, another_login(&db).await?).await?;
    let mut mixed = Session::default();
    mixed.login(user, other.session_id().expect("a session"));
    assert!(!gets_in(&app, &mixed).await?);

    // 30 days on it ends, and the next login clears it away
    sqlx::query("UPDATE user_sessions SET created_at = NOW() - INTERVAL '30 days 1 minute'")
        .execute(&db)
        .await?;
    assert!(!gets_in(&app, &session).await?);
    login(&app, &Session::default(), "admin@example.com", "salasana").await?;
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_sessions WHERE user_id = $1")
        .bind(user)
        .fetch_one(&db)
        .await?;
    assert_eq!(left, 1);
    Ok(())
}

/// Another login, with no roles
async fn another_login(db: &PgPool) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO users (email, password_hash) VALUES ('toinen@example.com', 'x') RETURNING id",
    )
    .fetch_one(db)
    .await
}

/// A customer with all their details, and an order at `ordered_at` (SQL)
/// unless it's None, with a failed email job naming their address
async fn customer_ordering(
    db: &PgPool,
    first_name: &str,
    email: &str,
    newsletter: &str,
    ordered_at: Option<&str>,
) -> sqlx::Result<Uuid> {
    let (subscribed, unsubscribed) = match newsletter {
        "subscribed" => ("NOW()", "NULL"),
        "unsubscribed" => ("NULL", "NOW()"),
        _ => ("NULL", "NULL"),
    };
    let sql = format!(
        "INSERT INTO customers (first_name, last_name, name, reverse_name, billing_name, email,
                                phone, address, street_address, postal_code, city, created_at,
                                subscribed_at, unsubscribed_at)
         VALUES ($1, 'Aalto', $1 || ' Aalto', 'aalto ' || lower($1), 'Firma Oy', $2,
                 '040 123', 'Katu 1, Helsinki', 'Katu 1', '00100', 'Helsinki',
                 COALESCE({}, NOW()), {subscribed}, {unsubscribed})
         RETURNING id",
        ordered_at.unwrap_or("NULL")
    );
    let customer: Uuid = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(first_name)
        .bind(email)
        .fetch_one(db)
        .await?;
    if let Some(ordered_at) = ordered_at {
        let sql = format!(
            "WITH o AS (INSERT INTO orders (customer_id, ordered_at, paid_at)
                        VALUES ($1, {ordered_at}, {ordered_at}) RETURNING id)
             INSERT INTO email_order_jobs (order_id, status, last_error)
             SELECT id, 'job_status_failed', 'no such address: ' || $2 FROM o"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(customer)
            .bind(email)
            .execute(db)
            .await?;
    }
    Ok(customer)
}

/// The customer's details, as the clearing leaves them
async fn details(db: &PgPool, id: Uuid) -> sqlx::Result<Option<Vec<String>>> {
    sqlx::query_scalar(
        "SELECT ARRAY[first_name, last_name, name, reverse_name, billing_name, email, phone,
                      address, street_address, postal_code, city]
         FROM customers WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

async fn job_errors(db: &PgPool, customer: Uuid) -> sqlx::Result<Vec<Option<String>>> {
    sqlx::query_scalar(
        "SELECT last_error FROM email_order_jobs JOIN orders ON orders.id = order_id
         WHERE customer_id = $1",
    )
    .bind(customer)
    .fetch_all(db)
    .await
}

/// The last day of the year that ended over 10 years ago, and the first of
/// the year after, which is still kept
const LAST_DUE: &str = "date_trunc('year', NOW()) - INTERVAL '10 years' - INTERVAL '1 day'";
const FIRST_KEPT: &str = "date_trunc('year', NOW()) - INTERVAL '10 years' + INTERVAL '1 hour'";

#[sqlx::test(migrations = false)]
async fn customers_past_the_accounting_period_are_cleared(db: PgPool) -> TestResult {
    admin(&db).await?;
    let old = customer_ordering(&db, "Olli", "olli@example.com", "", Some(LAST_DUE)).await?;
    let kept = customer_ordering(&db, "Kaisa", "kaisa@example.com", "", Some(FIRST_KEPT)).await?;
    let reader = customer_ordering(
        &db,
        "Lauri",
        "lauri@example.com",
        "subscribed",
        Some(LAST_DUE),
    )
    .await?;
    let left = customer_ordering(
        &db,
        "Leena",
        "leena@example.com",
        "unsubscribed",
        Some(LAST_DUE),
    )
    .await?;
    // A row from before, and a newer order of the same customer: the row of
    // the old order is cleared, the new one's isn't
    let newer = customer_ordering(&db, "Olli", "olli@example.com", "", Some("NOW()")).await?;
    // Without orders, by when it was made
    let signed_up = customer_ordering(&db, "Sari", "sari@example.com", "", None).await?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE customers SET created_at = {LAST_DUE} WHERE id = $1"
    )))
    .bind(signed_up)
    .execute(&db)
    .await?;

    assert_eq!(bosco_web::db::anonymize_due(&db).await?, 4);
    let empty = vec![String::new(); 11];
    assert_eq!(details(&db, old).await?, Some(empty.clone()));
    assert_eq!(details(&db, signed_up).await?, Some(empty.clone()));
    // The newsletter keeps the name and email, until they leave it
    let mut named = empty.clone();
    named[..4].clone_from_slice(&[
        "Lauri".into(),
        "Aalto".into(),
        "Lauri Aalto".into(),
        "aalto lauri".into(),
    ]);
    named[5] = "lauri@example.com".into();
    assert_eq!(details(&db, reader).await?, Some(named));
    // The record that it left keeps the email
    let mut marked = empty.clone();
    marked[5] = "leena@example.com".into();
    assert_eq!(details(&db, left).await?, Some(marked));
    for untouched in [kept, newer] {
        assert_eq!(details(&db, untouched).await?.unwrap()[6], "040 123");
    }
    assert_eq!(job_errors(&db, old).await?, [None]);
    assert_eq!(
        job_errors(&db, kept).await?,
        [Some("no such address: kaisa@example.com".to_string())]
    );
    // The orders and their amounts stay
    let orders: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM orders")
        .fetch_one(&db)
        .await?;
    assert_eq!(orders, 5);
    // The newsletter still has the reader
    assert!(
        newsletter_readers(&db)
            .await?
            .contains(&"lauri@example.com".to_string())
    );

    // Again, nothing is left to clear
    assert_eq!(bosco_web::db::anonymize_due(&db).await?, 0);
    // ...until the reader leaves the newsletter
    bosco_web::db::unsubscribe(&db, "lauri@example.com").await?;
    assert_eq!(bosco_web::db::anonymize_due(&db).await?, 1);
    assert_eq!(details(&db, reader).await?.unwrap()[0], "");

    // The cleared ones without a name aren't in the admin's list
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let list = text(send(&app, Method::GET, "/admin/Customers", &boss, &[]).await?).await?;
    assert!(list.contains(">Olli Aalto</a>") && list.contains(">Kaisa Aalto</a>"));
    assert!(!list.contains("leena@example.com"), "{list}");
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_customer_who_asks_is_erased(db: PgPool) -> TestResult {
    admin(&db).await?;
    let ordered =
        customer_ordering(&db, "Eeva", "eeva@example.com", "subscribed", Some("NOW()")).await?;
    // The same person, written otherwise, on the newsletter form
    let signed_up = customer_ordering(&db, "Eeva", " EEVA@example.com", "subscribed", None).await?;
    let other = customer_ordering(&db, "Ilkka", "ilkka@example.com", "subscribed", None).await?;
    // And a sign-up waiting for its confirmation
    sqlx::query(
        "INSERT INTO newsletter_signups (first_name, last_name, email)
         VALUES ('Eeva', '', 'Eeva@Example.com'), ('Ilkka', '', 'ilkka@example.com')",
    )
    .execute(&db)
    .await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;

    let show = format!("/admin/ShowCustomer?customerId={ordered}");
    let page = text(send(&app, Method::GET, &show, &boss, &[]).await?).await?;
    let data = bosco_web::db::person_data(&db, ordered).await?;
    let [signup] = &data.signups[..] else {
        panic!("one sign-up: {:?}", data.signups)
    };
    assert_eq!(signup.email, "Eeva@Example.com");
    let erase = format!("/admin/EraseCustomer?customerId={ordered}");
    assert!(page.contains(&format!(r#"href="{}""#, erase.replace('&', "&amp;"))));
    let form = text(send(&app, Method::GET, &erase, &boss, &[]).await?).await?;
    assert!(form.contains("1 without orders: deleted"), "{form}");
    assert!(form.contains("1 with orders: their email and phone are cleared"));
    assert!(form.contains(&format!(r#"<form method="POST" action="{erase}">"#)));
    // Nothing yet
    assert!(details(&db, signed_up).await?.is_some());

    let response = send(&app, Method::POST, &erase, &boss, &[]).await?;
    assert_eq!(location(&response), "/admin/Customers");
    assert_eq!(
        session_after(&response, &boss)
            .get_text(FLASH_SUCCESS)
            .as_deref(),
        Some("Customer erased")
    );
    assert_eq!(details(&db, signed_up).await?, None);
    let waiting: Vec<String> = sqlx::query_scalar("SELECT email FROM newsletter_signups")
        .fetch_all(&db)
        .await?;
    assert_eq!(waiting, ["ilkka@example.com"]);
    // The invoice's names and address stay for the accounts
    let left = details(&db, ordered).await?.unwrap();
    assert_eq!(
        &left[..5],
        ["Eeva", "Aalto", "Eeva Aalto", "aalto eeva", "Firma Oy"]
    );
    assert_eq!(&left[5..7], ["", ""]);
    assert_eq!(&left[8..], ["Katu 1", "00100", "Helsinki"]);
    let (subscribed, unsubscribed): (bool, bool) = sqlx::query_as(
        "SELECT subscribed_at IS NOT NULL, unsubscribed_at IS NOT NULL FROM customers WHERE id = $1",
    )
    .bind(ordered)
    .fetch_one(&db)
    .await?;
    assert!(!subscribed && unsubscribed);
    assert_eq!(job_errors(&db, ordered).await?, [None]);
    assert_eq!(newsletter_readers(&db).await?, ["ilkka@example.com"]);
    assert!(details(&db, other).await?.is_some());

    // Erasing again only touches this row, the email being gone
    let response = send(&app, Method::POST, &erase, &boss, &[]).await?;
    assert_eq!(location(&response), "/admin/Customers");
    assert!(details(&db, other).await?.is_some());

    // Only for those who manage the shop
    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let erase_other = format!("/admin/EraseCustomer?customerId={other}");
    for method in [Method::GET, Method::POST] {
        let response = send(&app, method, &erase_other, &driver, &[]).await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    assert!(details(&db, other).await?.is_some());
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn everything_we_have_of_a_customer(db: PgPool) -> TestResult {
    admin(&db).await?;
    let first = customer_ordering(
        &db,
        "Eeva",
        "eeva@example.com",
        "subscribed",
        Some("'2024-03-01 10:00:00+00'"),
    )
    .await?;
    // The same person ordering again, written otherwise
    let again = customer_ordering(
        &db,
        "Eeva",
        " EEVA@example.com",
        "",
        Some("'2025-03-01 10:00:00+00'"),
    )
    .await?;
    customer_ordering(&db, "Ilkka", "ilkka@example.com", "", Some("NOW()")).await?;
    let producer: Uuid = sqlx::query_scalar(
        "INSERT INTO producers (name, subject, description) VALUES ('P', '', '') RETURNING id",
    )
    .fetch_one(&db)
    .await?;
    sqlx::query(
        "WITH p AS (INSERT INTO products (producer_id, name, description, package, price)
                    VALUES ($1, 'Oliiviöljy', '', '3 l', 5100) RETURNING id)
         INSERT INTO ordered_products (order_id, product_id, quantity, unit_price)
         SELECT orders.id, p.id, 2, 5000 FROM orders, p WHERE customer_id = $2",
    )
    .bind(producer)
    .bind(again)
    .execute(&db)
    .await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;

    let show = format!("/admin/ShowCustomer?customerId={first}");
    let data = format!("/admin/CustomerData?customerId={first}");
    let page = text(send(&app, Method::GET, &show, &boss, &[]).await?).await?;
    assert!(page.contains(&format!(
        r#"<a href="{data}">Everything we have of them</a>"#
    )));
    let page = text(send(&app, Method::GET, &data, &boss, &[]).await?).await?;
    assert!(
        page.contains("Details 1 of 2") && page.contains("Details 2 of 2"),
        "{page}"
    );
    assert!(page.contains("eeva@example.com") && !page.contains("ilkka"));
    assert!(page.contains("2024-03-01 10:00 UTC") && page.contains("2025-03-01 10:00 UTC"));
    assert!(page.contains("subscribed since"));
    assert!(
        page.contains("2 × Oliiviöljy (3 l), 50\u{a0}€ each"),
        "{page}"
    );
    assert!(page.contains(">100\u{a0}€</td>"));
    assert!(page.contains("failed, ") && page.contains("no such address: eeva@example.com"));
    assert!(page.contains(&format!("{data}&amp;format=text")));

    let response = send(
        &app,
        Method::GET,
        &format!("{data}&format=text"),
        &boss,
        &[],
    )
    .await?;
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/plain; charset=utf-8"
    );
    let disposition = response.headers()[header::CONTENT_DISPOSITION]
        .to_str()?
        .to_string();
    assert!(
        disposition.starts_with("attachment; filename=\"customer-data-"),
        "{disposition}"
    );
    let file = text(response).await?;
    assert!(file.starts_with("What we have of Eeva Aalto, "), "{file}");
    assert!(
        file.contains("\nDetails 2 of 2\n  Saved: 2025-03-01 10:00 UTC\n"),
        "{file}"
    );
    assert!(file.contains("  Phone: 040 123\n"));
    assert!(
        file.contains("  Product: 2 × Oliiviöljy (3 l), 50\u{a0}€ each\n  Total: 100\u{a0}€\n")
    );
    assert!(file.contains("Not in the database, so not here: the server's technical logs"));

    // Only for those who manage the shop
    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let response = send(&app, Method::GET, &data, &driver, &[]).await?;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    Ok(())
}

async fn pickup_point(db: &PgPool, name: &str, enabled: bool) -> sqlx::Result<Uuid> {
    sqlx::query_scalar("INSERT INTO pickup_points (name, enabled) VALUES ($1, $2) RETURNING id")
        .bind(name)
        .bind(enabled)
        .fetch_one(db)
        .await
}

async fn point_of(db: &PgPool, order: Uuid) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar("SELECT pickup_point_id FROM orders WHERE id = $1")
        .bind(order)
        .fetch_one(db)
        .await
}

#[sqlx::test(migrations = false)]
async fn pickup_points_are_added_changed_and_deleted(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;

    let create = "/admin/CreatePickupPoint";
    let page = text(
        send(
            &app,
            Method::POST,
            create,
            &boss,
            &[("name", " "), ("details", "Katu 1")],
        )
        .await?,
    )
    .await?;
    assert!(page.contains("This field cannot be empty") && page.contains("Katu 1"));
    let fields = [
        ("name", " Turku "),
        ("details", "Katu 1%0D%0ASoita"),
        ("enabled", "on"),
        ("enabled", "off"),
    ];
    let response = send(&app, Method::POST, create, &boss, &fields).await?;
    assert_eq!(location(&response), "/admin/PickupPoints");
    let (id, name, details, enabled): (Uuid, String, String, bool) =
        sqlx::query_as("SELECT id, name, details, enabled FROM pickup_points")
            .fetch_one(&db)
            .await?;
    assert_eq!(
        (name.as_str(), details.as_str(), enabled),
        ("Turku", "Katu 1\r\nSoita", true)
    );
    let edit = format!("/admin/EditPickupPoint?pickupPointId={id}");
    let list = text(send(&app, Method::GET, "/admin/PickupPoints", &boss, &[]).await?).await?;
    assert!(
        list.contains(&format!(
            r#"<td><a href="{edit}">Turku</a></td><td>✓</td><td></td>"#
        )),
        "{list}"
    );
    let page = text(send(&app, Method::GET, &edit, &boss, &[]).await?).await?;
    assert!(page.contains(r#"value="Turku""#) && page.contains("Soita</textarea>"));

    // Closed, and the rest as it was
    let update = format!("/admin/UpdatePickupPoint?pickupPointId={id}");
    send(&app, Method::POST, &update, &boss, &[("enabled", "off")]).await?;
    let row: (String, bool) = sqlx::query_as("SELECT name, enabled FROM pickup_points")
        .fetch_one(&db)
        .await?;
    assert_eq!(row, ("Turku".to_string(), false));

    // With an order it stays; without, it goes
    let order = listed_order(&db, "Aino", "2026-01-15 12:00:00+00", 300, "").await?;
    sqlx::query("UPDATE orders SET pickup_point_id = $1")
        .bind(id)
        .execute(&db)
        .await?;
    let delete = format!("/admin/DeletePickupPoint?pickupPointId={id}");
    let response = send(&app, Method::DELETE, &delete, &boss, &[]).await?;
    assert_eq!(location(&response), edit);
    assert!(
        session_after(&response, &boss)
            .get_text(FLASH_ERROR)
            .is_some_and(|text| text.contains("because it has orders"))
    );
    assert_eq!(point_of(&db, order).await?, Some(id));
    sqlx::query("UPDATE orders SET pickup_point_id = NULL")
        .execute(&db)
        .await?;
    let response = send(&app, Method::POST, &delete, &boss, &[("_method", "DELETE")]).await?;
    assert_eq!(location(&response), "/admin/PickupPoints");
    let response = send(&app, Method::GET, &edit, &boss, &[]).await?;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // Only for those who manage the shop
    let other = user_with(&db, "other@example.com", (false, true, true)).await?;
    for (method, uri) in [
        (Method::GET, "/admin/PickupPoints"),
        (Method::GET, "/admin/NewPickupPoint"),
        (Method::GET, edit.as_str()),
        (Method::POST, create),
        (Method::POST, update.as_str()),
        (Method::DELETE, delete.as_str()),
    ] {
        let response = send(&app, method, uri, &other, &fields).await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri}");
    }
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn an_admin_moves_an_order_to_another_pickup_point(db: PgPool) -> TestResult {
    admin(&db).await?;
    let order = listed_order(&db, "Aino", "2026-01-15 12:00:00+00", 300, "").await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let show = format!("/admin/ShowOrder?orderId={order}");
    let page = text(send(&app, Method::GET, &show, &boss, &[]).await?).await?;
    assert!(!page.contains("Pickup point"), "{page}");

    pickup_point(&db, "Helsinki", true).await?;
    let turku = pickup_point(&db, "Turku", false).await?;
    let page = text(send(&app, Method::GET, &show, &boss, &[]).await?).await?;
    assert!(page.contains("Pickup point: not chosen"));
    assert!(page.contains("Turku (closed)</option>"), "{page}");

    let update = format!("/admin/UpdatePickupPointOrder?orderId={order}");
    let chosen = turku.to_string();
    let field = [("pickupPoint", chosen.as_str())];
    let response = send(&app, Method::POST, &update, &driver, &field).await?;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(point_of(&db, order).await?, None);
    let response = send(&app, Method::POST, &update, &boss, &field).await?;
    assert_eq!(location(&response), show);
    assert_eq!(point_of(&db, order).await?, Some(turku));
    // A deliverer sees it but has no choice to change it
    let page = text(send(&app, Method::GET, &show, &driver, &[]).await?).await?;
    assert!(page.contains("Pickup point: Turku") && !page.contains("UpdatePickupPointOrder"));

    let nowhere = Uuid::from_u128(7).to_string();
    for bad in ["", "nonsense", nowhere.as_str()] {
        let response = send(&app, Method::POST, &update, &boss, &[("pickupPoint", bad)]).await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    let update = format!("/admin/UpdatePickupPointOrder?orderId={nowhere}");
    let response = send(&app, Method::POST, &update, &boss, &field).await?;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn an_order_taken_in_the_admin_has_a_pickup_point(db: PgPool) -> TestResult {
    admin(&db).await?;
    let zeta = disabled_product(&db).await?.to_string();
    pickup_point(&db, "Helsinki", true).await?;
    let turku = pickup_point(&db, "Turku", true).await?.to_string();
    let app = site(db.clone(), false);
    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let mut fields: Vec<(&str, &str)> = CUSTOMER.to_vec();
    fields.push((&zeta, "2"));
    let create = "/admin/CreateOrder";
    let page = text(send(&app, Method::POST, create, &driver, &fields).await?).await?;
    assert!(page.contains("Valitse noutopaikka."), "{page}");
    fields.push(("pickupPoint", &turku));
    let response = send(&app, Method::POST, create, &driver, &fields).await?;
    assert_eq!(response.status(), StatusCode::FOUND);
    let points: Vec<Option<Uuid>> = sqlx::query_scalar("SELECT pickup_point_id FROM orders")
        .fetch_all(&db)
        .await?;
    assert_eq!(points, [Some(turku.parse()?)]);
    Ok(())
}

/// Two points with an order each, and an order without a point: the lists
/// can be narrowed to each
#[sqlx::test(migrations = false)]
async fn the_lists_by_pickup_point(db: PgPool) -> TestResult {
    admin(&db).await?;
    for (name, price) in [("Aino", 100), ("Bertta", 200), ("Cecilia", 300)] {
        listed_order(&db, name, "2026-02-01 12:00:00+00", price, "").await?;
        sqlx::query(
            "UPDATE customers SET email = lower($1) || '@example.com' WHERE first_name = $1",
        )
        .bind(name)
        .execute(&db)
        .await?;
    }
    listed_order(&db, "Gone", "2026-02-01 12:00:00+00", 400, "cancelled_at").await?;
    let app = site(db.clone(), false);
    let promoter = user_with(&db, "promo@example.com", (false, false, true)).await?;
    let page = |uri: String| {
        let app = app.clone();
        let session = promoter.clone();
        async move { text(send(&app, Method::GET, &uri, &session, &[]).await?).await }
    };
    // Without points, nothing of them
    for uri in ["/admin/Orders", "/admin/OrderedProducts"] {
        let page = page(uri.to_string()).await?;
        assert!(!page.to_lowercase().contains("pickup"), "{page}");
    }

    let helsinki = pickup_point(&db, "Helsinki", true).await?;
    let turku = pickup_point(&db, "Turku", false).await?;
    pickup_point(&db, "Oulu", true).await?;
    for (name, point) in [("Aino", helsinki), ("Bertta", turku), ("Gone", turku)] {
        sqlx::query(
            "UPDATE orders SET pickup_point_id = $1
             WHERE customer_id = (SELECT id FROM customers WHERE first_name = $2)",
        )
        .bind(point)
        .bind(name)
        .execute(&db)
        .await?;
    }
    let list = page("/admin/Orders".to_string()).await?;
    assert_eq!(
        customers(&list),
        ["Aino Aalto", "Bertta Aalto", "Cecilia Aalto"]
    );
    assert!(list.contains("<th>City</th><th>Pickup point</th>"));
    assert!(list.contains("<td>Bertta Aalto</td><td>Helsinki</td><td>Turku</td>"));
    assert!(list.contains("<td>Cecilia Aalto</td><td>Helsinki</td><td></td>"));
    let none = "none".to_string();
    for (point, name) in [
        (helsinki.to_string(), "Aino Aalto"),
        (turku.to_string(), "Bertta Aalto"),
        (none, "Cecilia Aalto"),
    ] {
        let list = page(format!("/admin/Orders?pickupPoint={point}")).await?;
        assert_eq!(customers(&list), [name]);
        assert!(
            list.contains(&format!(r#"<option value="{point}" selected="selected">"#)),
            "{list}"
        );
    }

    // A column for each point with orders that year
    let products = page("/admin/OrderedProducts".to_string()).await?;
    assert!(
        products.contains(
            "<tr><th></th><th>Helsinki</th><th>Turku</th><th>Not chosen</th><th>Total</th></tr>"
        ),
        "{products}"
    );
    for row in [[2, 0, 0, 2], [0, 2, 0, 2], [0, 0, 2, 2]] {
        let row = row.map(|n| format!("<td>{n}</td>")).concat();
        assert!(products.contains(&format!("<td>Oil (1 l)</td>{row}")));
    }
    let products = page("/admin/OrderedProducts?year=2025".to_string()).await?;
    assert!(products.contains("<p>No orders.</p>"));

    for uri in ["/admin/Orders"] {
        for bad in ["turku".to_string(), Uuid::from_u128(7).to_string()] {
            let uri = format!("{uri}?pickupPoint={bad}");
            let response = send(&app, Method::GET, &uri, &promoter, &[]).await?;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri}");
        }
    }
    Ok(())
}

async fn user_id(db: &PgPool, email: &str) -> sqlx::Result<Uuid> {
    sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(email)
        .fetch_one(db)
        .await
}

/// An order of `name` with a pickup point
/// Whether a page shows `text`, not counting attribute values: a random
/// order id may well have a phone number's digits in it
fn shows(page: &str, text: &str) -> bool {
    page.split('"')
        .step_by(2)
        .any(|outside| outside.contains(text))
}

async fn order_at(db: &PgPool, name: &str, point: Option<Uuid>) -> sqlx::Result<Uuid> {
    let order = listed_order(db, name, "2026-02-01 12:00:00+00", 100, "").await?;
    sqlx::query("UPDATE orders SET pickup_point_id = $2 WHERE id = $1")
        .bind(order)
        .bind(point)
        .execute(db)
        .await?;
    Ok(order)
}

#[sqlx::test(migrations = false)]
async fn a_pickup_points_deliverers_are_ticked(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let new = "/admin/NewPickupPoint";
    let page = text(send(&app, Method::GET, new, &boss, &[]).await?).await?;
    assert!(page.contains("no logins with the deliverer role"));

    user_with(&db, "anna@example.com", (false, true, false)).await?;
    user_with(&db, "promo@example.com", (false, false, true)).await?;
    let anna = user_id(&db, "anna@example.com").await?.to_string();
    let promo = user_id(&db, "promo@example.com").await?.to_string();
    let page = text(send(&app, Method::GET, new, &boss, &[]).await?).await?;
    let unticked = format!(r#"name="deliverer" value="{anna}">anna@example.com"#);
    let ticked = format!(r#"name="deliverer" value="{anna}" checked>anna@example.com"#);
    assert!(page.contains(&unticked), "{page}");
    assert!(
        !page.contains("promo@example.com"),
        "only those who deliver"
    );

    // The tick stays when the name has to be fixed
    let boxes = [
        ("deliverers", "on"),
        ("deliverer", anna.as_str()),
        ("deliverer", promo.as_str()),
    ];
    let create = "/admin/CreatePickupPoint";
    let page = text(send(&app, Method::POST, create, &boss, &boxes).await?).await?;
    assert!(page.contains(&ticked));
    let mut fields = boxes.to_vec();
    fields.push(("name", "Turku"));
    send(&app, Method::POST, create, &boss, &fields).await?;
    let assigned = || {
        let db = db.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT email FROM pickup_point_deliverers JOIN users ON users.id = user_id",
            )
            .fetch_all(&db)
            .await
        }
    };
    assert_eq!(assigned().await?, ["anna@example.com"]);
    let list = text(send(&app, Method::GET, "/admin/PickupPoints", &boss, &[]).await?).await?;
    assert!(list.contains("<td>✓</td><td>anna@example.com</td>"));

    let id: Uuid = sqlx::query_scalar("SELECT id FROM pickup_points")
        .fetch_one(&db)
        .await?;
    let edit = format!("/admin/EditPickupPoint?pickupPointId={id}");
    let page = text(send(&app, Method::GET, &edit, &boss, &[]).await?).await?;
    assert!(page.contains(&ticked));
    // A form without the boxes keeps them; with them all unticked, none
    let update = format!("/admin/UpdatePickupPoint?pickupPointId={id}");
    send(&app, Method::POST, &update, &boss, &[("details", "Katu 1")]).await?;
    assert_eq!(assigned().await?.len(), 1);
    send(&app, Method::POST, &update, &boss, &boxes[..1]).await?;
    assert!(assigned().await?.is_empty());
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_deliverer_has_only_their_points_orders(db: PgPool) -> TestResult {
    admin(&db).await?;
    let helsinki = pickup_point(&db, "Helsinki", true).await?;
    let turku = pickup_point(&db, "Turku", true).await?;
    let in_helsinki = order_at(&db, "Aino", Some(helsinki)).await?;
    let in_turku = order_at(&db, "Bertta", Some(turku)).await?;
    let nowhere = order_at(&db, "Cecilia", None).await?;
    let app = site(db.clone(), false);
    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let other = user_with(&db, "other@example.com", (false, true, false)).await?;
    let both = user_with(&db, "both@example.com", (false, true, true)).await?;
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let get = |uri: String, session: &Session| {
        let app = app.clone();
        let session = session.clone();
        async move { send(&app, Method::GET, &uri, &session, &[]).await }
    };
    let list = "/admin/Orders".to_string();
    let all = ["Aino Aalto", "Bertta Aalto", "Cecilia Aalto"];
    let show = |id: Uuid| format!("/admin/ShowOrder?orderId={id}");
    let deliver = |id: Uuid| format!("/admin/UpdateDeliverOrder?orderId={id}");

    // Nobody is assigned yet: as before
    assert_eq!(
        customers(&text(get(list.clone(), &driver).await?).await?),
        all
    );

    sqlx::query("INSERT INTO pickup_point_deliverers VALUES ($1, $2), ($1, $3)")
        .bind(turku)
        .bind(user_id(&db, "driver@example.com").await?)
        .bind(user_id(&db, "both@example.com").await?)
        .execute(&db)
        .await?;
    let page = text(get(list.clone(), &driver).await?).await?;
    assert_eq!(customers(&page), ["Bertta Aalto"]);
    assert!(!page.contains("Helsinki</option>") && !page.contains("not chosen"));
    let helsinkis = format!("/admin/Orders?pickupPoint={helsinki}");
    let response = get(helsinkis, &driver).await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let none = text(get("/admin/Orders?pickupPoint=none".into(), &driver).await?).await?;
    assert!(customers(&none).is_empty());
    let page = text(get(show(in_turku), &driver).await?).await?;
    assert!(page.contains("Mark as delivered"));
    for id in [in_helsinki, nowhere] {
        let response = get(show(id), &driver).await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(!text(response).await?.contains("x@example.com"));
        let response = send(&app, Method::POST, &deliver(id), &driver, &[]).await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let missing = deliver(Uuid::from_u128(7));
    let response = send(&app, Method::POST, &missing, &driver, &[]).await?;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // Without a point: no orders, and none to take
    let page = text(get(list.clone(), &other).await?).await?;
    assert!(page.contains("You have no pickup point yet") && customers(&page).is_empty());
    let response = get(show(in_turku), &other).await?;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let form = text(get("/admin/NewOrder".into(), &other).await?).await?;
    assert!(form.contains("You have no open pickup point") && !form.contains("CreateOrder"));

    // A promoter too sees them all, but delivers only their own
    assert_eq!(
        customers(&text(get(list.clone(), &both).await?).await?),
        all
    );
    let page = text(get(show(in_helsinki), &both).await?).await?;
    assert!(!page.contains("Mark as delivered"));
    let response = send(&app, Method::POST, &deliver(in_helsinki), &both, &[]).await?;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(customers(&text(get(list, &boss).await?).await?), all);

    for (id, session) in [(in_turku, &driver), (nowhere, &boss)] {
        let response = send(&app, Method::POST, &deliver(id), session, &[]).await?;
        assert_eq!(location(&response), show(id));
    }
    let delivered: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM orders WHERE delivered_at IS NOT NULL")
            .fetch_all(&db)
            .await?;
    assert!(delivered.len() == 2 && !delivered.contains(&in_helsinki));
    Ok(())
}

/// The orders not delivered yet, by pickup point: what to take there, and
/// who gets what
#[sqlx::test(migrations = false)]
async fn the_packing_list(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let get = |query: &str, session: &Session| {
        let (app, session) = (app.clone(), session.clone());
        let uri = format!("/admin/PackingList{query}");
        async move { send(&app, Method::GET, &uri, &session, &[]).await }
    };
    let page = text(get("", &boss).await?).await?;
    assert!(page.contains("There are none."), "{page}");

    // Before there are pickup points: one list, without a heading of where
    let nowhere = order_at(&db, "Cecilia", None).await?;
    let page = text(get("", &boss).await?).await?;
    assert!(page.contains("<h2>1 order</h2>"), "{page}");
    assert!(!page.to_lowercase().contains("pickup"), "{page}");

    let helsinki = pickup_point(&db, "Helsinki", true).await?;
    let turku = pickup_point(&db, "Turku", false).await?;
    let bertta = order_at(&db, "Bertta", Some(helsinki)).await?;
    let aino = order_at(&db, "Aino", Some(helsinki)).await?;
    let dora = order_at(&db, "Dora", Some(turku)).await?;
    let delivered = order_at(&db, "Eeva", Some(helsinki)).await?;
    let cancelled = order_at(&db, "Fanni", Some(helsinki)).await?;
    let earlier = order_at(&db, "Greta", Some(helsinki)).await?;
    for (change, id) in [
        ("delivered_at = NOW()", delivered),
        ("cancelled_at = NOW()", cancelled),
        ("ordered_at = '2025-12-01 12:00+00'", earlier),
        ("paid_at = NOW()", aino),
    ] {
        let change = format!("UPDATE orders SET {change} WHERE id = $1");
        sqlx::query(sqlx::AssertSqlSafe(change))
            .bind(id)
            .execute(&db)
            .await?;
    }
    // Aino has 3 of Bertta's oil too, in two lines
    sqlx::query(
        "INSERT INTO ordered_products (order_id, product_id, quantity, unit_price)
         SELECT $1, product_id, n, 100 FROM ordered_products, (VALUES (1), (2)) v(n)
         WHERE order_id = $2",
    )
    .bind(aino)
    .bind(bertta)
    .execute(&db)
    .await?;

    let page = text(get("", &boss).await?).await?;
    let sections: Vec<&str> = page.split("<section").skip(1).collect();
    let [at_helsinki, at_turku, not_chosen] = sections[..] else {
        panic!("three sections: {page}")
    };
    assert!(
        at_helsinki.contains("<h2>Helsinki: 2 orders</h2>"),
        "{page}"
    );
    assert!(
        at_turku.contains("<h2>Turku: 1 order</h2>")
            && at_turku.contains("<strong>Aalto, Dora</strong>")
    );
    assert!(
        not_chosen.contains("not chosen: 1 order")
            && not_chosen.contains("<strong>Aalto, Cecilia</strong>")
    );
    for gone in ["Eeva", "Fanni", "Greta"] {
        assert!(!page.contains(gone), "{gone}");
    }
    // By name, with what each gets, and who hasn't paid
    let (ainos, berttas) = at_helsinki
        .split_once("<strong>Aalto, Bertta</strong>")
        .ok_or("no Bertta")?;
    assert!(
        ainos.contains("<strong>Aalto, Aino</strong>") && !shows(&page, "040"),
        "{ainos}"
    );
    assert!(
        ainos.contains(
            "<strong>3</strong> × </div><div>Oil <span class=\"packing-size\">(1 l)</span></div>"
        ),
        "{ainos}"
    );
    assert!(
        berttas.contains(
            "<strong>2</strong> × </div><div>Oil <span class=\"packing-size\">(1 l)</span></div>"
        ),
        "{berttas}"
    );
    assert!(!ainos.contains("Not paid") && berttas.contains("Not paid: "));

    let page = text(get(&format!("?pickupPoint={turku}&year=2026"), &boss).await?).await?;
    assert!(page.contains("Dora") && !page.contains("Aino"), "{page}");
    let page = text(get("?year=2025", &boss).await?).await?;
    assert!(page.contains("Greta") && !page.contains("Aino"), "{page}");

    // A deliverer has only their own points'
    sqlx::query("INSERT INTO pickup_point_deliverers VALUES ($1, $2)")
        .bind(turku)
        .bind(user_id(&db, "driver@example.com").await?)
        .execute(&db)
        .await?;
    let page = text(get("", &driver).await?).await?;
    assert!(page.contains("Dora") && !page.contains("Aino"), "{page}");
    assert!(!page.contains("Cecilia"), "{nowhere}: {page}");
    // They mark them delivered there, and not others'; a promoter none
    let promoter = user_with(&db, "promo@example.com", (false, false, true)).await?;
    let seen = text(get("", &promoter).await?).await?;
    assert!(
        seen.contains("Dora") && !seen.contains("UpdateDeliverOrder"),
        "{seen}"
    );
    let press = |action: &str, id: Uuid, session: &Session| {
        let request = Request::post(format!("/admin/{action}?orderId={id}"))
            .header("X-In-Place", "1")
            .header(
                header::COOKIE,
                format!("{}={}", session::COOKIE, session.encrypt(&key())),
            )
            .body(Body::empty());
        let app = app.clone();
        async move { Ok::<_, Box<dyn std::error::Error>>(app.oneshot(request?).await?.status()) }
    };
    assert!(
        page.contains(&format!("UpdateDeliverOrder?orderId={dora}")),
        "{page}"
    );
    for (action, id, session, expected) in [
        ("UpdateDeliverOrder", dora, &driver, StatusCode::NO_CONTENT),
        ("UpdateDeliverOrder", dora, &driver, StatusCode::CONFLICT),
        (
            "UpdateUndeliverOrder",
            dora,
            &promoter,
            StatusCode::FORBIDDEN,
        ),
        (
            "UpdateUndeliverOrder",
            dora,
            &driver,
            StatusCode::NO_CONTENT,
        ),
        ("UpdateUndeliverOrder", dora, &driver, StatusCode::CONFLICT),
        ("UpdateDeliverOrder", aino, &driver, StatusCode::FORBIDDEN),
        (
            "UpdateUndeliverOrder",
            delivered,
            &driver,
            StatusCode::FORBIDDEN,
        ),
        ("UpdateDeliverOrder", dora, &driver, StatusCode::NO_CONTENT),
        (
            "UpdateDeliverOrder",
            dora,
            &Session::default(),
            StatusCode::FOUND,
        ),
    ] {
        assert_eq!(press(action, id, session).await?, expected, "{action} {id}");
    }
    let page = text(get("", &driver).await?).await?;
    assert!(page.contains("There are none."), "{page}");
    assert_eq!(
        get(&format!("?pickupPoint={helsinki}"), &driver)
            .await?
            .status(),
        StatusCode::BAD_REQUEST
    );
    let nobody = user_with(&db, "nobody@example.com", (false, false, false)).await?;
    assert_eq!(get("", &nobody).await?.status(), StatusCode::FORBIDDEN);
    let other = user_with(&db, "other@example.com", (false, true, false)).await?;
    let page = text(get("", &other).await?).await?;
    assert!(
        page.contains("You have no") && !page.contains("Aalto"),
        "{page}"
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_deliverer_takes_orders_for_their_points(db: PgPool) -> TestResult {
    admin(&db).await?;
    let zeta = disabled_product(&db).await?.to_string();
    let helsinki = pickup_point(&db, "Helsinki", true).await?.to_string();
    let turku = pickup_point(&db, "Turku", true).await?;
    let app = site(db.clone(), false);
    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    sqlx::query("INSERT INTO pickup_point_deliverers VALUES ($1, $2)")
        .bind(turku)
        .bind(user_id(&db, "driver@example.com").await?)
        .execute(&db)
        .await?;
    let form = text(send(&app, Method::GET, "/admin/NewOrder", &driver, &[]).await?).await?;
    assert!(form.contains(&format!(
        r#"<input type="hidden" name="pickupPoint" value="{turku}">"#
    )));
    assert!(!form.contains(&helsinki));
    let create = "/admin/CreateOrder";
    let mut fields: Vec<(&str, &str)> = CUSTOMER.to_vec();
    fields.push((&zeta, "2"));
    fields.push(("pickupPoint", &helsinki));
    let response = send(&app, Method::POST, create, &driver, &fields).await?;
    assert_eq!(response.status(), StatusCode::OK, "the form again");
    let chosen = turku.to_string();
    fields.pop();
    fields.push(("pickupPoint", &chosen));
    let response = send(&app, Method::POST, create, &driver, &fields).await?;
    let response = send(&app, Method::GET, location(&response), &driver, &[]).await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(text(response).await?.contains("Pickup point: Turku"));
    Ok(())
}

/// A PNG, `see_through` or not
fn png(see_through: bool) -> Vec<u8> {
    let alpha = if see_through { 90 } else { 255 };
    let picture = image::RgbaImage::from_pixel(30, 20, image::Rgba([9, 99, 9, alpha]));
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

async fn upload(
    app: &Router,
    session: &Session,
    content: Vec<u8>,
) -> Result<(StatusCode, String), Box<dyn std::error::Error>> {
    let request = Request::post("/admin/CreatePicture")
        .header(
            header::COOKIE,
            format!("{}={}", session::COOKIE, session.encrypt(&key())),
        )
        .body(Body::from(content))?;
    let response = app.clone().oneshot(request).await?;
    Ok((response.status(), text(response).await?))
}

#[sqlx::test(migrations = false)]
async fn pictures_are_added_to_welcome_messages(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let promoter = user_with(&db, "promo@example.com", (false, false, true)).await?;
    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let form = "/admin/NewWelcomeMessage";
    let page = text(send(&app, Method::GET, form, &promoter, &[]).await?).await?;
    assert!(page.contains(r#"data-address="/admin/CreatePicture" hidden>"#));
    let payment = "/admin/NewPaymentInstruction";
    let page = text(send(&app, Method::GET, payment, &promoter, &[]).await?).await?;
    assert!(!page.contains("CreatePicture"));

    let (status, address) = upload(&app, &promoter, png(false)).await?;
    assert_eq!(status, StatusCode::CREATED);
    assert!(address.starts_with("/pictures/") && address.ends_with(".jpg"));
    let (_, clear) = upload(&app, &promoter, png(true)).await?;
    assert!(clear.ends_with(".png"));

    // Anyone sees it, and may keep it
    let anyone = Session::default();
    let response = send(&app, Method::GET, &address, &anyone, &[]).await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(
        response.headers()[header::X_CONTENT_TYPE_OPTIONS],
        "nosniff"
    );
    assert!(
        response.headers()[header::CACHE_CONTROL]
            .to_str()?
            .contains("immutable")
    );
    let content = response.into_body().collect().await?.to_bytes();
    assert!(content.starts_with(&[0xFF, 0xD8, 0xFF]));
    for missing in [
        format!("/pictures/{}.jpg", Uuid::nil()),
        "/pictures/x".into(),
    ] {
        let response = send(&app, Method::GET, &missing, &anyone, &[]).await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    // Not a picture, too big, not allowed, logged out
    let (status, why) = upload(&app, &promoter, b"<svg>".to_vec()).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(why.contains("must be a JPEG"));
    let big = vec![0; bosco_web::pictures::MAX_BYTES + 1];
    let (status, _) = upload(&app, &promoter, big).await?;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let (status, _) = upload(&app, &driver, png(false)).await?;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, why) = upload(&app, &anyone, png(false)).await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(why.contains("logged out"));
    let (status, _) = upload(&site(db.clone(), true), &promoter, png(false)).await?;
    assert_eq!(status, StatusCode::FORBIDDEN, "a demo");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pictures")
        .fetch_one(&db)
        .await?;
    assert_eq!(count, 2);

    // The preview is as on the front page
    let message = format!("![Puu]({address})");
    let shown = format!(r#"<p class="picture"><img src="{address}" alt="Puu" /></p>"#);
    let preview = "/admin/PreviewWelcomeMessage";
    let fields = [("text", message.as_str())];
    let response = send(&app, Method::POST, preview, &promoter, &fields).await?;
    assert_eq!(text(response).await?.trim(), shown);
    let response = send(&app, Method::POST, preview, &anyone, &fields).await?;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let create = "/admin/CreateWelcomeMessage";
    send(&app, Method::POST, create, &promoter, &fields).await?;
    let front = text(send(&app, Method::GET, "/", &anyone, &[]).await?).await?;
    assert!(front.contains(&shown));
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn pictures_go_a_day_after_their_last_use(db: PgPool) -> TestResult {
    admin(&db).await?;
    let used = bosco_web::db::create_picture(&db, "image/jpeg", b"1").await?;
    let unused = bosco_web::db::create_picture(&db, "image/jpeg", b"2").await?;
    let message = format!("![](/pictures/{used}.jpg)");
    sqlx::query("INSERT INTO welcome_messages (text) VALUES ($1)")
        .bind(message)
        .execute(&db)
        .await?;
    let a_day_passes = || {
        sqlx::query("UPDATE pictures SET unused_since = unused_since - INTERVAL '25 hours'")
            .execute(&db)
    };
    let left = || {
        sqlx::query_as::<_, (Uuid, bool)>("SELECT id, unused_since IS NOT NULL FROM pictures")
            .fetch_all(&db)
    };
    let clean = || bosco_web::db::delete_unused_pictures(&db);

    // Both just added: an unsaved message may have the unused one
    assert_eq!(clean().await?, 0);
    assert_eq!(left().await?.len(), 2);
    a_day_passes().await?;
    assert_eq!(clean().await?, 1);
    assert_eq!(left().await?, [(used, false)], "not {unused}");

    // Taken out of the text: a day to put it back
    sqlx::query("DELETE FROM welcome_messages")
        .execute(&db)
        .await?;
    assert_eq!(clean().await?, 0);
    assert_eq!(left().await?, [(used, true)]);
    a_day_passes().await?;
    assert_eq!(clean().await?, 1);
    assert!(left().await?.is_empty());
    Ok(())
}

/// The newsletter written last
async fn newsletter(db: &PgPool) -> sqlx::Result<Uuid> {
    sqlx::query_scalar("SELECT id FROM newsletters ORDER BY created_at DESC LIMIT 1")
        .fetch_one(db)
        .await
}

async fn readers(db: &PgPool, emails: &[&str]) -> sqlx::Result<()> {
    for email in emails {
        sqlx::query(
            "INSERT INTO customers (first_name, email, phone, subscribed_at)
             VALUES ('Lukija', $1, '', NOW())",
        )
        .bind(email)
        .execute(db)
        .await?;
    }
    Ok(())
}

/// The hidden field of the page before sending
fn seen(page: &str) -> &str {
    page.split(r#"name="seen" value=""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_default()
}

#[sqlx::test(migrations = false)]
async fn a_newsletter_is_written_tested_and_sent_once(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let promoter = user_with(&db, "promo@example.com", (false, false, true)).await?;
    // The same reader twice, as each order saves the customer again
    readers(
        &db,
        &["anna@example.com", " Anna@Example.com", "b@example.com"],
    )
    .await?;
    let get = |uri: String| {
        let (app, promoter) = (app.clone(), promoter.clone());
        async move { text(send(&app, Method::GET, &uri, &promoter, &[]).await?).await }
    };
    let post = |uri: String, form: Vec<(&'static str, String)>| {
        let (app, promoter) = (app.clone(), promoter.clone());
        async move {
            let form: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
            send(&app, Method::POST, &uri, &promoter, &form).await
        }
    };
    let draft = |subject: &str, text: &str| {
        vec![
            ("to", "newsletter".to_string()),
            ("reply_to", "Promo <promo@example.com>".to_string()),
            ("subject", subject.to_string()),
            ("text", text.to_string()),
        ]
    };

    // Replies go to the writer's login email at first
    let page = get("/admin/NewNewsletter".into()).await?;
    assert!(
        page.contains(r#"name="reply_to" id="newsletter_reply_to" required maxlength="200" value="promo@example.com""#),
        "{page}"
    );

    // Both are needed, and what was written stays in the form
    let refused = post("/admin/CreateNewsletter".into(), draft("", "Hei")).await?;
    assert_eq!(refused.status(), StatusCode::OK);
    let page = text(refused).await?;
    assert!(page.contains("Write a subject") && page.contains(">Hei</textarea>"));
    assert!(!page.contains("Write the text") && !page.contains("Choose who gets it"));
    let nobody = vec![
        ("reply_to", "promo@example.com".to_string()),
        ("subject", "Sato".to_string()),
        ("text", "Hei".to_string()),
    ];
    let page = text(post("/admin/CreateNewsletter".into(), nobody).await?).await?;
    assert!(page.contains("Choose who gets it"), "{page}");
    assert!(!page.contains(" checked"), "{page}");
    assert!(!page.contains("Write the email address"), "{page}");
    for wrong in ["", "promo", "a@b@example.com"] {
        let mut form = draft("Sato", "Hei");
        form[1].1 = wrong.to_string();
        let page = text(post("/admin/CreateNewsletter".into(), form).await?).await?;
        assert!(
            page.contains("Write the email address replies go to"),
            "{wrong}: {page}"
        );
    }

    post(
        "/admin/CreateNewsletter".into(),
        draft("Sato", "Oliivit+**kypsyvat**"),
    )
    .await?;
    let id = newsletter(&db).await?;
    let show = format!("/admin/ShowNewsletter?newsletterId={id}");
    let page = get(show.clone()).await?;
    assert!(page.contains("<strong>kypsyvat</strong>"), "{page}");
    assert!(page.contains("Send a test to promo@example.com"));
    assert!(
        page.contains("Replies go to: <strong>Promo &lt;promo@example.com&gt;</strong>"),
        "{page}"
    );
    assert!(
        get("/admin/Newsletters".into())
            .await?
            .contains("On the newsletter: 2 people")
    );

    post(format!("/admin/TestNewsletter?newsletterId={id}"), vec![]).await?;
    let queued: Vec<(String, bool)> =
        sqlx::query_as("SELECT email, is_test FROM newsletter_emails")
            .fetch_all(&db)
            .await?;
    assert_eq!(queued, [("promo@example.com".to_string(), true)]);
    assert!(get(show.clone()).await?.contains("waiting, reload"));

    // What was changed after the last look isn't sent
    let confirm = format!("/admin/SendNewsletter?newsletterId={id}");
    let page = get(confirm.clone()).await?;
    assert!(page.contains("Send to 2 people"), "{page}");
    assert!(page.contains("Replies go to: <strong>Promo"), "{page}");
    let old = seen(&page).to_string();
    post(
        format!("/admin/UpdateNewsletter?newsletterId={id}"),
        draft("Sato", "Uusi"),
    )
    .await?;
    post(confirm.clone(), vec![("seen", old)]).await?;
    let readers_queued = "SELECT count(*) FROM newsletter_emails WHERE NOT is_test";
    let count: i64 = sqlx::query_scalar(readers_queued).fetch_one(&db).await?;
    assert_eq!(count, 0);

    let now = seen(&get(confirm.clone()).await?).to_string();
    // Twice: the second does nothing
    post(confirm.clone(), vec![("seen", now.clone())]).await?;
    post(confirm.clone(), vec![("seen", now)]).await?;
    let count: i64 = sqlx::query_scalar(readers_queued).fetch_one(&db).await?;
    assert_eq!(count, 2);

    // Sent, it stays as it is
    post(
        format!("/admin/UpdateNewsletter?newsletterId={id}"),
        draft("Muu", "Muu"),
    )
    .await?;
    let delete = format!("/admin/DeleteNewsletter?newsletterId={id}");
    send(&app, Method::DELETE, &delete, &promoter, &[]).await?;
    let kept: (String, String) = sqlx::query_as("SELECT subject, text FROM newsletters")
        .fetch_one(&db)
        .await?;
    assert_eq!(kept, ("Sato".into(), "Uusi".into()));

    // Those who join later can be sent it too, once: not one who has got it
    let later = format!("/admin/SendLaterNewsletter?newsletterId={id}");
    assert!(!get(show.clone()).await?.contains("since this was sent"));
    post(later.clone(), vec![]).await?;
    readers(
        &db,
        &["ANNA@example.com", "new@example.com", "promo@example.com"],
    )
    .await?;
    let page = get(show.clone()).await?;
    assert!(
        page.contains("2 people have joined the newsletter since this was sent."),
        "{page}"
    );
    // Not when it's stopped, nor when it's old
    for (change, back) in [
        ("stopped_at = NOW()", "stopped_at = NULL"),
        ("sent_at = NOW() - interval '31 days'", "sent_at = NOW()"),
    ] {
        let set = |to| sqlx::AssertSqlSafe(format!("UPDATE newsletters SET {to}"));
        sqlx::query(set(change)).execute(&db).await?;
        assert!(!get(show.clone()).await?.contains("since this was sent"));
        post(later.clone(), vec![]).await?;
        sqlx::query(set(back)).execute(&db).await?;
    }
    let count: i64 = sqlx::query_scalar(readers_queued).fetch_one(&db).await?;
    assert_eq!(count, 2);
    post(later.clone(), vec![]).await?;
    post(later, vec![]).await?;
    let queued: Vec<String> = sqlx::query_scalar(
        "SELECT email FROM newsletter_emails WHERE NOT is_test ORDER BY created_at DESC, email LIMIT 2",
    )
    .fetch_all(&db)
    .await?;
    assert_eq!(queued, ["new@example.com", "promo@example.com"]);
    let count: i64 = sqlx::query_scalar(readers_queued).fetch_one(&db).await?;
    assert_eq!(count, 4);
    assert!(!get(show.clone()).await?.contains("since this was sent"));

    post(format!("/admin/StopNewsletter?newsletterId={id}"), vec![]).await?;
    let page = get(show.clone()).await?;
    assert!(page.contains("Go on sending") && page.contains("Stopped"));
    post(format!("/admin/ResumeNewsletter?newsletterId={id}"), vec![]).await?;
    assert!(get(show).await?.contains("Stop sending"));
    post(format!("/admin/CopyNewsletter?newsletterId={id}"), vec![]).await?;
    let copy = newsletter(&db).await?;
    assert_ne!(copy, id);
    // To the copier at first, whoever wrote the letter
    let reply_to: Option<String> =
        sqlx::query_scalar("SELECT reply_to FROM newsletters WHERE id = $1")
            .bind(copy)
            .fetch_one(&db)
            .await?;
    assert_eq!(reply_to.as_deref(), Some("promo@example.com"));
    send(
        &app,
        Method::DELETE,
        &format!("/admin/DeleteNewsletter?newsletterId={copy}"),
        &promoter,
        &[],
    )
    .await?;
    assert_eq!(newsletter(&db).await?, id, "a draft can be deleted");
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn newsletters_are_not_for_deliverers_nor_written_in_a_demo(db: PgPool) -> TestResult {
    admin(&db).await?;
    let driver = user_with(&db, "driver@example.com", (false, true, false)).await?;
    let app = site(db.clone(), false);
    for uri in ["/admin/Newsletters", "/admin/NewNewsletter"] {
        let response = send(&app, Method::GET, uri, &driver, &[]).await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri}");
    }
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    let demo = site(db.clone(), true);
    let response = send(
        &demo,
        Method::POST,
        "/admin/CreateNewsletter",
        &boss,
        &[("subject", "Hei"), ("text", "Hei")],
    )
    .await?;
    assert_eq!(location(&response), "/admin/Newsletters");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM newsletters")
        .fetch_one(&db)
        .await?;
    assert_eq!(count, 0);

    // Its examples can be looked at, but their buttons do nothing
    readers(&db, &["anna@example.com"]).await?;
    let id = bosco_web::newsletters::create(
        &db,
        &bosco_web::newsletters::Letter {
            to: bosco_web::newsletters::Audience::Readers,
            reply_to: "kirjoittaja@example.com",
            subject: "Sato",
            text: "Hei",
        },
    )
    .await?;
    let show = format!("/admin/ShowNewsletter?newsletterId={id}");
    for action in ["Show", "Email", "Send"] {
        let uri = format!("/admin/{action}Newsletter?newsletterId={id}");
        let response = send(&demo, Method::GET, &uri, &boss, &[]).await?;
        assert_eq!(response.status(), StatusCode::OK, "{action}");
    }
    let page = text(
        send(
            &demo,
            Method::GET,
            &format!("/admin/SendNewsletter?newsletterId={id}"),
            &boss,
            &[],
        )
        .await?,
    )
    .await?;
    let form = [("seen", seen(&page))];
    for action in ["Test", "Send", "Stop", "Resume", "Retry", "Copy", "Update"] {
        let uri = format!("/admin/{action}Newsletter?newsletterId={id}");
        let response = send(&demo, Method::POST, &uri, &boss, &form).await?;
        assert_eq!(location(&response), show, "{action}");
    }
    let (count, emails): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM newsletters), (SELECT count(*) FROM newsletter_emails)",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!((count, emails), (1, 0));
    let sent = bosco_web::newsletters::find(&db, id).await?.ok_or("none")?;
    assert!(sent.sent_at.is_none());
    Ok(())
}

/// The email's view: what is sent, where no link is anyone's and nothing
/// written can run
#[sqlx::test(migrations = false)]
async fn the_email_can_be_seen_before_sending(db: PgPool) -> TestResult {
    let boss = admin(&db).await?;
    let app = site(db.clone(), false);
    let session = logged_in(&db, boss).await?;
    let written = "Hei **lukija** \"><script>alert(1)</script>";
    let id = bosco_web::newsletters::create(
        &db,
        &bosco_web::newsletters::Letter {
            to: bosco_web::newsletters::Audience::Readers,
            reply_to: "kirjoittaja@example.com",
            subject: "Sato",
            text: written,
        },
    )
    .await?;
    let uri = format!("/admin/EmailNewsletter?newsletterId={id}");
    let page = text(send(&app, Method::GET, &uri, &session, &[]).await?).await?;
    assert!(page.contains(r#"sandbox="" srcdoc=""#), "{page}");
    assert!(page.contains("&lt;strong&gt;lukija&lt;/strong&gt;"));
    assert!(page.contains("Peru uutiskirjeen tilaus: /LeaveNewsletter?code=00000000-"));
    assert!(!page.contains("<script>alert"), "{page}");
    Ok(())
}

/// The copy of someone's data tells the newsletters sent to them, and
/// erasing them deletes those
#[sqlx::test(migrations = false)]
async fn newsletters_sent_to_a_customer_are_theirs_to_see_and_erase(db: PgPool) -> TestResult {
    let boss = admin(&db).await?;
    readers(&db, &["anna@example.com", "b@example.com"]).await?;
    let id = bosco_web::newsletters::create(
        &db,
        &bosco_web::newsletters::Letter {
            to: bosco_web::newsletters::Audience::Readers,
            reply_to: "kirjoittaja@example.com",
            subject: "Sadonkorjuu",
            text: "Hei",
        },
    )
    .await?;
    let draft = bosco_web::newsletters::find(&db, id).await?.ok_or("none")?;
    bosco_web::newsletters::start(&db, id, boss, draft.last_modified_at).await?;
    let anna: Uuid =
        sqlx::query_scalar("SELECT id FROM customers WHERE email = 'anna@example.com'")
            .fetch_one(&db)
            .await?;
    let app = site(db.clone(), false);
    let session = logged_in(&db, boss).await?;
    let uri = format!("/admin/CustomerData?customerId={anna}");
    let page = text(send(&app, Method::GET, &uri, &session, &[]).await?).await?;
    assert!(page.contains("Newsletter: Sadonkorjuu"), "{page}");
    let uri = format!("/admin/EraseCustomer?customerId={anna}");
    send(&app, Method::POST, &uri, &session, &[]).await?;
    let left: Vec<String> = sqlx::query_scalar("SELECT email FROM newsletter_emails")
        .fetch_all(&db)
        .await?;
    assert_eq!(left, ["b@example.com"]);
    Ok(())
}

/// A letter about the orders goes to those still waiting, at the pickup
/// point, whether they are on the newsletter or not
#[sqlx::test(migrations = false)]
async fn a_letter_to_those_waiting_for_their_order(db: PgPool) -> TestResult {
    admin(&db).await?;
    let app = site(db.clone(), false);
    let boss = user_with(&db, "boss@example.com", (true, false, false)).await?;
    readers(&db, &["lukija@example.com"]).await?;
    let mut points = Vec::new();
    for name in ["Helsinki", "Turku"] {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO pickup_points (name, details) VALUES ($1, '') RETURNING id",
        )
        .bind(name)
        .fetch_one(&db)
        .await?;
        points.push(id);
    }
    for (email, at, point, state) in [
        ("h@example.com", "2026-11-01 12:00+00", 0, ""),
        ("t@example.com", "2026-12-01 12:00+00", 1, ""),
        // The same again, and one erased since
        ("T@example.com", "2026-12-02 12:00+00", 1, ""),
        ("", "2026-12-03 12:00+00", 1, ""),
        ("got@example.com", "2026-12-01 12:00+00", 1, "delivered"),
        ("no@example.com", "2026-12-01 12:00+00", 1, "cancelled"),
        ("old@example.com", "2025-12-01 12:00+00", 1, ""),
    ] {
        let customer: Uuid =
            sqlx::query_scalar("INSERT INTO customers (email, phone) VALUES ($1, '') RETURNING id")
                .bind(email)
                .fetch_one(&db)
                .await?;
        sqlx::query(
            "INSERT INTO orders (customer_id, ordered_at, pickup_point_id, delivered_at, cancelled_at)
             VALUES ($1, $2::timestamptz, $3, CASE WHEN $4 = 'delivered' THEN NOW() END,
                     CASE WHEN $4 = 'cancelled' THEN NOW() END)",
        )
        .bind(customer)
        .bind(at)
        .bind(points[point])
        .bind(state)
        .execute(&db)
        .await?;
    }
    let turku = points[1].to_string();
    for (to, count) in [
        ("newsletter", "1 person"),
        ("orders", "2 people"),
        (&turku, "1 person"),
    ] {
        let form = [
            ("to", to),
            ("reply_to", "boss@example.com"),
            ("subject", "Toimitus"),
            ("text", "Hei"),
        ];
        send(&app, Method::POST, "/admin/CreateNewsletter", &boss, &form).await?;
        let uri = format!(
            "/admin/SendNewsletter?newsletterId={}",
            newsletter(&db).await?
        );
        let page = text(send(&app, Method::GET, &uri, &boss, &[]).await?).await?;
        assert!(page.contains(&format!("Send to {count}")), "{to}: {page}");
    }
    let id = newsletter(&db).await?;
    let uri = format!("/admin/ShowNewsletter?newsletterId={id}");
    let page = text(send(&app, Method::GET, &uri, &boss, &[]).await?).await?;
    assert!(page.contains("pickup point Turku"), "{page}");
    let uri = format!("/admin/EmailNewsletter?newsletterId={id}");
    let page = text(send(&app, Method::GET, &uri, &boss, &[]).await?).await?;
    assert!(page.contains("koska olet tilannut") && !page.contains("LeaveNewsletter"));
    let uri = format!("/admin/SendNewsletter?newsletterId={id}");
    let page = text(send(&app, Method::GET, &uri, &boss, &[]).await?).await?;
    send(&app, Method::POST, &uri, &boss, &[("seen", seen(&page))]).await?;
    let queued: Vec<String> = sqlx::query_scalar("SELECT email FROM newsletter_emails")
        .fetch_all(&db)
        .await?;
    assert_eq!(queued, ["t@example.com"]);

    // One more orders for Turku, another for Helsinki
    sqlx::query(
        "WITH new AS (INSERT INTO customers (email, phone)
                      VALUES ('late@example.com', ''), ('far@example.com', '') RETURNING id, email)
         INSERT INTO orders (customer_id, ordered_at, pickup_point_id)
         SELECT id, '2026-12-04 12:00+00', CASE email WHEN 'late@example.com' THEN $1 ELSE $2 END
         FROM new",
    )
    .bind(points[1])
    .bind(points[0])
    .execute(&db)
    .await?;
    let uri = format!("/admin/ShowNewsletter?newsletterId={id}");
    let page = text(send(&app, Method::GET, &uri, &boss, &[]).await?).await?;
    assert!(
        page.contains("1 person waiting for their order has not been sent this"),
        "{page}"
    );
    let uri = format!("/admin/SendLaterNewsletter?newsletterId={id}");
    send(&app, Method::POST, &uri, &boss, &[]).await?;
    let queued: Vec<String> =
        sqlx::query_scalar("SELECT email FROM newsletter_emails ORDER BY created_at")
            .fetch_all(&db)
            .await?;
    assert_eq!(queued, ["t@example.com", "late@example.com"]);
    assert!(!bosco_web::db::delete_pickup_point(&db, points[1]).await?);
    Ok(())
}

/// The letters' record of a deleted customer goes with them, unless another
/// row has the same address
#[sqlx::test(migrations = false)]
async fn a_deleted_customers_letters_go_too(db: PgPool) -> TestResult {
    admin(&db).await?;
    let one = customer_ordering(&db, "Eeva", "eeva@example.com", "subscribed", None).await?;
    let two = customer_ordering(&db, "Eeva", "EEVA@example.com", "", None).await?;
    sqlx::query(
        "WITH letter AS (INSERT INTO newsletters (subject, text) VALUES ('a', 'b') RETURNING id)
         INSERT INTO newsletter_emails (newsletter_id, email)
         SELECT id, unnest(ARRAY['eeva@example.com', 'ilkka@example.com']) FROM letter",
    )
    .execute(&db)
    .await?;
    for (id, left) in [(one, 2), (two, 1)] {
        assert!(bosco_web::db::delete_customer(&db, id).await?);
        let emails: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM newsletter_emails")
            .fetch_one(&db)
            .await?;
        assert_eq!(emails, left);
    }
    Ok(())
}
