//! The admin's login and logout, the IHP app's `Admin/Controller/Sessions.hs`
//! with IHP's `IHP.AuthSupport.Controller.Sessions`, its welcome page,
//! `Admin/Controller/Static.hs`, and what the admin's pages share: the
//! layout, the breadcrumb and the login and permission checks. The rest of the admin is still the IHP
//! app's: they share IHP's session cookie (`session.rs`), so a login here
//! lets one into the IHP app's admin pages, and their flash messages show
//! here.
//!
//! As in IHP, a login is locked for an hour after 10 wrong passwords in a
//! row, and the login page is shown even to someone logged in. Unlike IHP,
//! a locked login, an unknown address and a wrong password get the same
//! answer, in the same time, so the login page doesn't tell which
//! addresses have a login.
//!
//! Each login is a row in `user_sessions`, which the cookie names: logging
//! out deletes it and changing the password deletes the user's others, so
//! a copied cookie stops working. A session lasts 30 days from the login.

use std::sync::Arc;

use axum::extract::rejection::FormRejection;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use jiff_sqlx::Timestamp;
use maud::{DOCTYPE, Markup, html};

use crate::db::{self, AdminUser, Roles};
use crate::permission::Permission;
use crate::session::{FLASH_ERROR, FLASH_SUCCESS, REDIRECT_AFTER_LOGIN, Session};
use crate::{AppState, Params, Result, password};

pub const NEW_SESSION: &str = "/admin/NewSession";
/// The admin's start page, where a demo login goes
pub const WELCOME: &str = "/admin/Welcome";
pub const END_OTHER_SESSIONS: &str = "/admin/EndOtherSessions";
/// Where a login goes when it wasn't sent to the login page from an admin
/// page, e.g. after logging out: the admin's start page, not the shop's
/// front page as the IHP app's `afterLoginRedirectPath`
const AFTER_LOGIN: &str = WELCOME;

/// A demo's logins, one per role, that anyone can use from its login page
/// (the IHP app's `Application/Demo.hs`)
pub struct DemoLogin {
    pub role: &'static str,
    pub label: &'static str,
    pub email: &'static str,
    pub roles: Roles,
}

pub const DEMO_LOGINS: [DemoLogin; 3] = [
    DemoLogin {
        role: "admin",
        label: "Admin",
        email: "admin@demo.invalid",
        roles: Roles {
            admin: true,
            deliverer: false,
            promoter: false,
        },
    },
    DemoLogin {
        role: "orders",
        label: "Delivery person",
        email: "orders@demo.invalid",
        roles: Roles {
            admin: false,
            deliverer: true,
            promoter: false,
        },
    },
    DemoLogin {
        role: "promoter",
        label: "Promoter",
        email: "promoter@demo.invalid",
        roles: Roles {
            admin: false,
            deliverer: false,
            promoter: true,
        },
    },
];

/// A response with the session's changes saved
pub(crate) fn with_session(
    state: &AppState,
    session: &Session,
    response: impl IntoResponse,
) -> Response {
    let mut response = response.into_response();
    session.set_cookie(
        &state.session_key,
        state.secure_cookies,
        response.headers_mut(),
    );
    response
}

/// IHP's `redirectTo`, a 302
/// A demo's refusal to change its producers, products or pickup points,
/// which everyone using the demo sees on its order form: back to `list`,
/// saying why
pub(crate) fn refused_on_demo(state: &AppState, mut session: Session, list: &str) -> Response {
    session.set_text(
        FLASH_ERROR,
        "The demo's producers, products and pickup points can't be changed, as everyone using the demo sees them.",
    );
    with_session(state, &session, found(list))
}

pub(crate) fn found(to: &str) -> impl IntoResponse + use<> {
    (StatusCode::FOUND, [(header::LOCATION, to.to_string())])
}

/// IHP's `redirectToPathSeeOther`, a 303
fn see_other(to: &str) -> impl IntoResponse + use<> {
    (StatusCode::SEE_OTHER, [(header::LOCATION, to.to_string())])
}

/// The admin's layout (`Admin/View/Layout.hs`) with the flash messages the
/// session has, which it then clears
pub(crate) fn page(state: &AppState, mut session: Session, content: &Markup) -> Response {
    let success = session.take_text(FLASH_SUCCESS);
    let error = session.take_text(FLASH_ERROR);
    let site = &state.site;
    let title = if site.demo {
        "[Demo] Manage Bosco Falconeria"
    } else {
        "Manage Bosco Falconeria"
    };
    let asset = |path: &str| site.asset(path);
    let markup = html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width";
                @if site.demo {
                    meta name="robots" content="noindex, nofollow";
                }
                link rel="stylesheet" href=(asset("/static/app.css"));
                // External links in a new tab; the js-delete links and local times
                script src=(asset("/static/app.js")) defer {}
                script src=(asset("/static/admin.js")) defer {}
                @if site.development() {
                    script src="/static/dev-reload.js" defer {}
                }
                title { (title) }
            }
            body {
                @if site.demo {
                    div.demo-banner role="note" {
                        "This is a demo admin. Everyone using the demo sees your changes, and none of the orders are real."
                    }
                    div.demo-ribbon aria-hidden="true" { "DEMO" }
                }
                main class="container admin-container" {
                    @if let Some(text) = success {
                        div role="status" class="bg-green-100 border border-green-500 text-green-900 px-4 py-3 rounded relative" { (text) }
                    }
                    @if let Some(text) = error {
                        div role="alert" class="bg-red-100 border border-red-400 text-red-700 px-4 py-3 rounded relative" { (text) }
                    }
                    (content)
                }
            }
        }
    };
    with_session(state, &session, markup)
}

/// `Admin/View/Sessions/New.hs`
fn login_form(demo: bool) -> Markup {
    html! {
        div.h-100 #sessions-new {
            div class="d-flex align-items-center" {
                div class="w-100 max-w-full" {
                    div style="max-width: 400px" class="mx-auto mb-5" {
                        h2 { "Please log in" }
                        @if demo {
                            div.demo-logins {
                                p { "Try it without an account, as an admin or as a delivery person who only sees orders:" }
                                div.demo-login-buttons {
                                    @for login in &DEMO_LOGINS {
                                        form method="POST" action={ "/admin/DemoLogin?role=" (login.role) } {
                                            button type="submit" class="btn-small" { (login.label) }
                                        }
                                    }
                                }
                            }
                        }
                        form method="POST" action="/admin/CreateSession" {
                            div.form-group {
                                input name="email" value="" type="email" class="form-control" placeholder="Email" aria-label="Email" autocomplete="username" required autofocus;
                            }
                            div.form-group {
                                input name="password" type="password" class="form-control" placeholder="Password" aria-label="Password" autocomplete="current-password";
                            }
                            button type="submit" class="btn btn-primary btn-block" { "Login" }
                        }
                    }
                }
            }
        }
    }
}

pub async fn new_session(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let session = Session::from_headers(&state.session_key, &headers);
    page(&state, session, &login_form(state.site.demo))
}

/// The password is right: bcrypt, or the IHP app's 130 000 rounds of
/// SHA-256, off the threads that answer requests
async fn verify(given: &str, stored: &str) -> bool {
    let (given, stored) = (given.to_string(), stored.to_string());
    tokio::task::spawn_blocking(move || password::verify(&given, &stored))
        .await
        .unwrap_or(false)
}

/// A hash of no one's password, checked for an unknown address or a locked
/// login, so they take as long as a wrong password
static NO_ONES: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system's random numbers");
    let password: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    password::hash(&password)
});

/// Logs in with an email and password, as IHP's `createSessionAction`,
/// with its message for a wrong password
pub async fn create_session(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Form(params): Form<Params>,
) -> Result<Response> {
    let (Some(email), Some(given)) = (params.get("email"), params.get("password")) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let mut session = Session::from_headers(&state.session_key, &headers);
    let refused = |mut session: Session| {
        session.set_text(FLASH_ERROR, "Invalid Credentials");
        with_session(&state, &session, found(NEW_SESSION))
    };
    let Some(user) = db::user_by_email(&state.db, email).await? else {
        verify(given, &NO_ONES).await;
        return Ok(refused(session));
    };
    if !db::login_attempt(&state.db, user.id).await? {
        verify(given, &NO_ONES).await;
        tracing::info!(user = %user.id, "a password to a locked login");
        return Ok(refused(session));
    }
    if !verify(given, &user.password_hash).await {
        tracing::info!(user = %user.id, "a wrong password");
        return Ok(refused(session));
    }
    // An IHP app's hash becomes bcrypt now that the password is at hand
    if password::needs_rehash(&user.password_hash) {
        let given = given.clone();
        let hash = tokio::task::spawn_blocking(move || password::hash(&given))
            .await
            .map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
        db::set_password_hash(&state.db, user.id, &hash).await?;
        tracing::info!(user = %user.id, "rehashed their password with bcrypt");
    }
    let session_id = db::start_session(&state.db, user.id).await?;
    session.login(user.id, session_id);
    db::login_succeeded(&state.db, user.id).await?;
    tracing::info!(user = %user.id, "logged in");
    let to = session
        .take_text(REDIRECT_AFTER_LOGIN)
        .unwrap_or_else(|| AFTER_LOGIN.to_string());
    Ok(with_session(&state, &session, see_other(&to)))
}

/// Logs out: the session ends in the database too, so a copy of the cookie
/// stops working. The admin's logout link sends a POST with `_method=DELETE`,
/// as IHP's `js-delete` links do, which IHP takes as a DELETE.
pub async fn delete_session(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response> {
    let mut session = Session::from_headers(&state.session_key, &headers);
    if let Some(id) = session.session_id() {
        db::end_session(&state.db, id).await?;
    }
    session.logout();
    Ok(with_session(&state, &session, see_other(NEW_SESSION)))
}

/// A POST that IHP takes as a DELETE: one with `_method=DELETE` in its
/// form. Without a form, or another method, it's a POST, which a DELETE
/// action refuses with 405.
pub fn is_delete(form: std::result::Result<Form<Params>, FormRejection>) -> bool {
    form.is_ok_and(|Form(params)| params.get("_method").map(String::as_str) == Some("DELETE"))
}

pub async fn delete_session_by_post(
    state: State<Arc<AppState>>,
    headers: HeaderMap,
    form: std::result::Result<Form<Params>, FormRejection>,
) -> Result<Response> {
    if is_delete(form) {
        delete_session(state, headers).await
    } else {
        Ok(StatusCode::METHOD_NOT_ALLOWED.into_response())
    }
}

/// On a demo, logs in as one of its logins without a password
pub async fn demo_login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<Params>,
) -> Result<Response> {
    let Some(role) = params.get("role") else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let login = DEMO_LOGINS.iter().find(|login| login.role == role);
    let (true, Some(login)) = (state.site.demo, login) else {
        return Ok(crate::not_found(State(state), headers).await);
    };
    let user = db::ensure_demo_user(&state.db, login.email, login.roles, || {
        // Random, and never shown: the buttons log in without it
        let mut bytes = [0u8; 24];
        getrandom::fill(&mut bytes).expect("the system's random numbers");
        password::hash(&bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
    })
    .await?;
    let session_id = db::start_session(&state.db, user).await?;
    let mut session = Session::from_headers(&state.session_key, &headers);
    session.login(user, session_id);
    tracing::info!(user = %user, role = login.role, "logged in to the demo");
    Ok(with_session(&state, &session, found(WELCOME)))
}

/// The logged-in user, with their session: one whose session the database
/// still has, so not one logged out, nor one from before the password was
/// changed, nor an IHP login. Or, for someone not logged in,
/// the login page, which will come back here, as IHP's `ensureIsUser`
pub async fn require_user(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<std::result::Result<(AdminUser, Session), Response>> {
    let mut session = Session::from_headers(&state.session_key, headers);
    if let (Some(id), Some(session_id)) = (session.user_id(), session.session_id())
        && let Some(user) = db::admin_user(&state.db, id, session_id).await?
    {
        return Ok(Ok((user, session)));
    }
    session.set_text(FLASH_SUCCESS, "Please log in to access this page");
    let here = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
    session.set_text(REDIRECT_AFTER_LOGIN, here);
    Ok(Err(with_session(state, &session, found(NEW_SESSION))))
}

/// The menu: what each link needs, its text and address, A to Z
const MENU: &[(Permission, &str, &str)] = &[
    (
        Permission::SeeOrderedProducts,
        "All ordered products",
        "/admin/OrderedProducts",
    ),
    (Permission::ManageShop, "Customers", "/admin/Customers"),
    (
        Permission::SeeEmailLists,
        "Emails for delivery info",
        "/admin/EmailsForDeliveryInfo",
    ),
    (
        Permission::SeeEmailLists,
        "Emails for the newsletter",
        "/admin/EmailsForNewsLetter",
    ),
    (
        Permission::SendNewsletters,
        "Newsletters",
        crate::admin_newsletters::LIST,
    ),
    (Permission::SeeOrders, "Orders", "/admin/Orders"),
    (
        Permission::SeeOrders,
        "Packing list",
        crate::admin_packing::PATH,
    ),
    (
        Permission::ManagePublishedTexts,
        "Payment instructions",
        "/admin/PaymentInstructions",
    ),
    (
        Permission::ManageShop,
        "Pickup points",
        "/admin/PickupPoints",
    ),
    (
        Permission::ManagePublishedTexts,
        "Privacy notices",
        "/admin/PrivacyNotices",
    ),
    (Permission::EditShopTexts, "Producers", "/admin/Producers"),
    (Permission::EditShopTexts, "Products", "/admin/Products"),
    (
        Permission::ManagePublishedTexts,
        "Welcome messages",
        "/admin/WelcomeMessages",
    ),
];

/// Whether the user is one of a demo's logins, which every visitor shares
fn is_demo_login(user: &AdminUser) -> bool {
    DEMO_LOGINS.iter().any(|login| login.email == user.email)
}

/// `Admin/View/Static/Welcome.hs`: the links the user's roles allow, and
/// when the user is also logged in on other browsers, since when
/// (`other_sessions`, oldest first)
fn welcome_page(user: &AdminUser, other_sessions: &[Timestamp]) -> Markup {
    // A demo's logins have no password to change
    let demo_user = is_demo_login(user);
    html! {
        a class="js-delete js-delete-no-confirm back-button float-right p-2" href="/admin/DeleteSession" { "Logout" }
        @if !demo_user {
            a class="float-right p-2" href="/admin/NewPassword" { "Change password" }
        }
        ol.my-4 {
            @for (permission, label, url) in MENU {
                @if user.roles.can(*permission) {
                    li { a href=(url) { (label) } }
                }
            }
            @if !user.roles.any() {
                li { "Your login has no role yet: ask an admin for one." }
            }
        }
        @if let Some(first) = other_sessions.first() {
            div #other-logins .my-4 {
                p {
                    @if other_sessions.len() == 1 {
                        "You're also logged in on another device or browser, since "
                    } @else {
                        "You're also logged in on " (other_sessions.len())
                        " other devices or browsers, the first since "
                    }
                    (crate::admin_orders::date_time(*first)) "."
                }
                form method="POST" action=(END_OTHER_SESSIONS) {
                    // In the red of the logout link above
                    button.btn-small.danger type="submit" { "Log out of the other devices" }
                }
            }
        }
    }
}

/// Logs the user out on their other browsers, e.g. a computer at the
/// pickup point, and keeps this one logged in. A demo's logins are every
/// visitor's, so one visitor can't log the others out.
pub async fn end_other_sessions(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response> {
    let (user, mut session) = match require_user(&state, &headers, &uri).await? {
        Ok(found) => found,
        Err(to_login) => return Ok(to_login),
    };
    if is_demo_login(&user) {
        session.set_text(
            FLASH_ERROR,
            "The demo logins are everyone's: they stay logged in",
        );
        return Ok(with_session(&state, &session, found(WELCOME)));
    }
    // require_user made sure there's this one
    let this = session.session_id().ok_or(sqlx::Error::RowNotFound)?;
    let ended = db::end_other_sessions(&state.db, user.id, this).await?;
    tracing::info!(user = %user.id, ended, "logged out on their other devices");
    session.set_text(FLASH_SUCCESS, "Logged out of the other devices");
    Ok(with_session(&state, &session, found(WELCOME)))
}

pub async fn welcome(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response> {
    let (user, session) = match require_user(&state, &headers, &uri).await? {
        Ok(found) => found,
        Err(to_login) => return Ok(to_login),
    };
    // A demo's logins are every visitor's, whose logins aren't theirs to end
    let other_sessions = match session.session_id() {
        Some(this) if !is_demo_login(&user) => db::other_sessions(&state.db, user.id, this).await?,
        _ => Vec::new(),
    };
    Ok(page(&state, session, &welcome_page(&user, &other_sessions)))
}

/// The logged-in user if they may do this; the login page for someone not
/// logged in, and "access denied" for a user who may not
/// (`requirePermission`)
pub async fn require_permission(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    permission: Permission,
) -> Result<std::result::Result<(AdminUser, Session), Response>> {
    let (user, session) = match require_user(state, headers, uri).await? {
        Ok(found) => found,
        Err(to_login) => return Ok(Err(to_login)),
    };
    if !user.roles.can(permission) {
        tracing::info!(user = %user.id, ?permission, "access denied");
        return Ok(Err(access_denied(state, session)));
    }
    Ok(Ok((user, session)))
}

/// What a page's script gets in place of `require_permission`'s response:
/// in words, and without the login page or coming back to this address
pub fn for_script(response: &Response) -> Response {
    if response.status() == StatusCode::FORBIDDEN {
        (StatusCode::FORBIDDEN, "Your login may not do this.").into_response()
    } else {
        let why = "You have been logged out. Copy your text, then log in again.";
        (StatusCode::UNAUTHORIZED, why).into_response()
    }
}

/// The page for someone whose login may not see what they asked for
pub fn access_denied(state: &AppState, session: Session) -> Response {
    let content = html! {
        h1 { "Access denied" }
        p { "Your login may not see this page." }
        p { a href=(WELCOME) { "Back to the start" } }
    };
    let mut response = page(state, session, &content);
    *response.status_mut() = StatusCode::FORBIDDEN;
    response
}

/// A step of a page's breadcrumb, a link or the page itself
pub struct Crumb<'a> {
    label: Markup,
    url: Option<&'a str>,
}

impl<'a> Crumb<'a> {
    pub fn link(label: &str, url: &'a str) -> Self {
        Self {
            label: html! { (label) },
            url: Some(url),
        }
    }

    /// A link whose label is markup, e.g. a time
    pub fn markup_link(label: Markup, url: &'a str) -> Self {
        Self {
            label,
            url: Some(url),
        }
    }

    pub fn text(label: impl maud::Render) -> Self {
        Self {
            label: html! { (label) },
            url: None,
        }
    }
}

/// IHP's Tailwind breadcrumb (`renderBreadcrumb`): a chevron after each
/// step but the last
pub fn breadcrumb(crumbs: &[Crumb]) -> Markup {
    html! {
        nav class="breadcrumbs bg-white my-4" aria-label="Breadcrumb" {
            ol class="flex flex-wrap items-center gap-x-2" role="list" {
                @for (i, crumb) in crumbs.iter().enumerate() {
                    @let last = i == crumbs.len() - 1;
                    li class={ "flex flex-row space-x-2 text-gray-600 items-center" @if last { " active" } } {
                        @if let Some(url) = crumb.url {
                            a class="hover:text-gray-700" href=(url) { (crumb.label) }
                        } @else {
                            (crumb.label)
                        }
                        @if !last {
                            svg xmlns="http://www.w3.org/2000/svg" class="flex-shrink-0 h-4 w-4 text-gray-500" fill="none" viewBox="0 0 24 24" stroke="currentColor" {
                                path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M9 5l7 7-7 7" {}
                            }
                        }
                    }
                }
            }
        }
    }
}
