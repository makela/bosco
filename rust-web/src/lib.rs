//! Bosco's public site: the IHP app's `Web/` (the welcome message, the order
//! form, the order's invoice, the newsletter form and the page to leave the
//! newsletter) in Rust, on the same
//! PostgreSQL database. The URLs are IHP's, so links in sent emails and
//! bookmarks keep working. Of the admin, the login and logout are here
//! (`admin.rs`), with IHP's session cookie; the rest is the IHP app's. The
//! email worker is `bosco-worker` (`worker.rs`), or the IHP app's.

pub mod admin;
pub mod admin_customers;
pub mod admin_forms;
pub mod admin_newsletters;
pub mod admin_orders;
pub mod admin_packing;
pub mod admin_password;
pub mod admin_pickup_points;
pub mod admin_producers;
pub mod admin_products;
pub mod admin_texts;
pub mod db;
pub mod demo_data;
pub mod dev_reload;
pub mod l10n;
pub mod mail;
pub mod newsletters;
pub mod password;
pub mod permission;
pub mod pictures;
pub mod privacy;
pub mod query;
pub mod session;
pub mod settings;
pub mod skein_mac;
pub mod static_files;
pub mod validate;
pub mod views;
pub mod worker;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post};
use maud::Markup;
use sqlx::PgPool;
use tower_http::trace::TraceLayer;
use uuid::Uuid;

use crate::db::NewCustomer;
use crate::l10n::{Locale, Text};
use crate::views::{CustomerForm, HONEYPOT, OrderForm, Pickup};

/// What's the same on every page of an instance
#[derive(Debug, Clone)]
pub struct Site {
    pub locale: Locale,
    /// A public demo (`APP_DEMO`): banners, "[Demo]" titles, not indexed,
    /// and invoices with a fake account
    pub demo: bool,
    /// The instance's address, `IHP_BASEURL`, e.g. `https://example.com`:
    /// the pages' og:url; none without it
    pub base_url: Option<String>,
    /// The static files' version in production, in the stylesheet's and
    /// scripts' addresses (`/static/app.css?v=…`); none in development
    pub asset_version: Option<String>,
    /// Whether the pages link to the privacy notice: once the admin has
    /// published one, or always in a demo. Set for each page
    /// (`public_site`); false in the instance's settings.
    pub privacy_link: bool,
}

impl Site {
    /// Development has no asset version: production's module always sets
    /// one. Its pages reload themselves on changes (`dev_reload`).
    pub fn development(&self) -> bool {
        self.asset_version.is_none()
    }

    /// A static file's address, with the version when there's one, e.g.
    /// `/static/app.css?v=…`, which browsers may then keep for a year
    pub fn asset(&self, path: &str) -> String {
        match &self.asset_version {
            Some(version) => format!("{path}?v={version}"),
            None => path.to_string(),
        }
    }
}

pub struct AppState {
    pub db: PgPool,
    pub site: Site,
    /// The static files: `static/` in development, built by
    /// nix/rust-static.nix in production
    pub static_dir: PathBuf,
    /// The key of IHP's session cookie, the IHP app's
    pub session_key: session::Key,
    /// Whether the session cookie is only sent over HTTPS, as IHP does when
    /// its base URL is https
    pub secure_cookies: bool,
    /// Whether the instance sends emails (`SEND_EMAILS`), which the admin's
    /// order pages tell
    pub emails_enabled: bool,
}

/// The notice the next page shows once, like IHP's flash messages. Kept in
/// a cookie by its name, so nothing a visitor writes ends up in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flash {
    OrderSent,
    DetailsSaved,
    OrderingNotOpen,
    OrderingClosed,
    Unsubscribed,
    NewsletterCheckEmail,
    NewsletterConfirmed,
    NewsletterLinkExpired,
}

const FLASH_COOKIE: &str = "flash";

impl Flash {
    const ALL: [Self; 8] = [
        Self::OrderSent,
        Self::DetailsSaved,
        Self::OrderingNotOpen,
        Self::OrderingClosed,
        Self::Unsubscribed,
        Self::NewsletterCheckEmail,
        Self::NewsletterConfirmed,
        Self::NewsletterLinkExpired,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::OrderSent => "order-sent",
            Self::DetailsSaved => "details-saved",
            Self::OrderingNotOpen => "ordering-not-open",
            Self::OrderingClosed => "ordering-closed",
            Self::Unsubscribed => "unsubscribed",
            Self::NewsletterCheckEmail => "newsletter-check-email",
            Self::NewsletterConfirmed => "newsletter-confirmed",
            Self::NewsletterLinkExpired => "newsletter-link-expired",
        }
    }

    pub fn text(self) -> Text {
        match self {
            Self::OrderSent => Text::OrderSent,
            Self::DetailsSaved => Text::DetailsSaved,
            Self::OrderingNotOpen => Text::OrderingNotOpen,
            Self::OrderingClosed => Text::OrderingClosed,
            Self::Unsubscribed => Text::Unsubscribed,
            Self::NewsletterCheckEmail => Text::NewsletterCheckEmail,
            Self::NewsletterConfirmed => Text::NewsletterConfirmed,
            Self::NewsletterLinkExpired => Text::NewsletterLinkExpired,
        }
    }

    pub fn is_error(self) -> bool {
        matches!(
            self,
            Self::OrderingNotOpen | Self::OrderingClosed | Self::NewsletterLinkExpired
        )
    }

    fn from_headers(headers: &HeaderMap) -> Option<Self> {
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|cookies| cookies.split(';'))
            .filter_map(|cookie| cookie.trim().strip_prefix("flash="))
            .find_map(|key| Self::ALL.into_iter().find(|flash| flash.key() == key))
    }
}

/// A database error: logged, and the visitor gets a plain 500
pub struct AppError(sqlx::Error);

impl From<sqlx::Error> for AppError {
    fn from(error: sqlx::Error) -> Self {
        Self(error)
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        tracing::error!("database: {}", self.0);
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    }
}

type Result<T> = std::result::Result<T, AppError>;
pub(crate) type Params = HashMap<String, String>;
/// A form field's name and its check
type FieldCheck = (&'static str, fn(&str) -> validate::Check);

/// The site as a public page shows it: with links to the privacy notice
/// once the admin has published one (a demo always shows its fixed one).
/// Until then /PrivacyNotice shows the default text, for the admin to start
/// from, but no page links to it.
async fn public_site(state: &AppState) -> Site {
    let mut site = state.site.clone();
    site.privacy_link = site.demo
        || db::privacy_notice_published(&state.db)
            .await
            .unwrap_or_else(|error| {
                tracing::error!("database: {error}");
                false
            });
    site
}

/// A page in the layout, with the notice the previous request left, which
/// it then clears
fn page(
    site: &Site,
    headers: &HeaderMap,
    status: StatusCode,
    title: Option<Text>,
    content: &Markup,
) -> Response {
    let flash = Flash::from_headers(headers);
    let mut response = (status, views::layout(site, flash, title, content)).into_response();
    if flash.is_some() {
        response.headers_mut().append(
            header::SET_COOKIE,
            HeaderValue::from_static("flash=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax"),
        );
    }
    response
}

/// Goes to `to`, which shows `flash` once
fn redirect_with(flash: Flash, to: &str) -> Response {
    let mut response = Redirect::to(to).into_response();
    let cookie = format!(
        "{FLASH_COOKIE}={}; Path=/; HttpOnly; SameSite=Lax",
        flash.key()
    );
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

/// A bot filled in the field people don't see. It is answered as if the
/// form was sent, so that it doesn't simply try again otherwise, and
/// nothing is saved.
fn is_spam(params: &Params, path: &str) -> bool {
    let spam = params
        .get(HONEYPOT)
        .is_some_and(|value| !value.trim().is_empty());
    if spam {
        tracing::info!("Ignored a form filled in by a bot: {path}");
    }
    spam
}

fn param(params: &Params, name: &str) -> String {
    params.get(name).cloned().unwrap_or_default()
}

/// The customer's fields of a form, the name and address trimmed, as the
/// IHP app does; the email and phone as they were written. The newsletter
/// box is sent only when it's ticked.
pub(crate) fn customer_from(params: &Params) -> NewCustomer {
    let trimmed = |name: &str| param(params, name).trim().to_string();
    NewCustomer {
        first_name: trimmed("firstName"),
        last_name: trimmed("lastName"),
        billing_name: trimmed("billingName"),
        email: param(params, "email"),
        phone: param(params, "phone"),
        street_address: trimmed("streetAddress"),
        postal_code: trimmed("postalCode"),
        city: trimmed("city"),
        newsletter: params.contains_key("newsletter"),
    }
}

/// The fields' checks, the first failing one of each field
pub(crate) fn check(customer: NewCustomer, checks: &[FieldCheck]) -> CustomerForm {
    let mut errors = HashMap::new();
    for (name, check) in checks {
        let value = match *name {
            "firstName" => &customer.first_name,
            "email" => &customer.email,
            "phone" => &customer.phone,
            "streetAddress" => &customer.street_address,
            "postalCode" => &customer.postal_code,
            _ => &customer.city,
        };
        if let Err(text) = check(value) {
            errors.entry(*name).or_insert(text);
        }
    }
    CustomerForm { customer, errors }
}

/// The quantities ordered: a product's is in the field named by its id.
/// Empty is 0, as in the IHP app; None (a 400) for anything else but a
/// whole number.
pub(crate) fn quantities(params: &Params, products: &[db::Product]) -> Option<HashMap<Uuid, i64>> {
    let mut quantities = HashMap::new();
    for product in products {
        match params.get(&product.id.to_string()).map(String::as_str) {
            None | Some("") => {}
            Some(value) => {
                let quantity = value.parse::<i64>().ok()?;
                if quantity > MAX_QUANTITY {
                    return None;
                }
                quantities.insert(product.id, quantity);
            }
        }
    }
    Some(quantities)
}

/// The most pieces of a product in one order: more is no real order (and
/// the database's column would overflow)
pub const MAX_QUANTITY: i64 = 999;

/// The longest value a public form's field may have: a name or an address
/// is far shorter, and the order's email repeats them
const MAX_FIELD_LENGTH: usize = 300;

/// Whether a public form came with a field longer than any real one
fn too_long(params: &Params) -> bool {
    params
        .values()
        .any(|value| value.chars().count() > MAX_FIELD_LENGTH)
}

/// The pickup point of a sent order form, checked against those open now
pub(crate) fn pickup_from(open: Vec<db::PickupPoint>, params: &Params) -> Pickup {
    Pickup::sent(open, params.get("pickupPoint").map(String::as_str))
}

/// An order needs the whole address; the last name is optional, for the few
/// who have only one name
pub(crate) const ORDER_CHECKS: &[FieldCheck] = &[
    ("firstName", validate::required),
    ("email", validate::email),
    ("phone", validate::phone),
    ("streetAddress", validate::required),
    ("postalCode", validate::postal_code),
    ("city", validate::required),
];

const SUBSCRIBE_CHECKS: &[FieldCheck] = &[
    ("firstName", validate::required),
    ("email", validate::email),
];

async fn index(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Result<Response> {
    let site = public_site(&state).await;
    let message = db::last_welcome_message(&state.db).await?;
    let content = views::index(&site, message.as_ref());
    Ok(page(&site, &headers, StatusCode::OK, None, &content))
}

async fn ordering_open(state: &AppState) -> Result<bool> {
    Ok(db::last_welcome_message(&state.db)
        .await?
        .is_some_and(|message| message.is_ordering_enabled))
}

async fn new_order(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Result<Response> {
    let site = public_site(&state).await;
    // Old links to the order form keep working after ordering closes
    if !ordering_open(&state).await? {
        return Ok(redirect_with(Flash::OrderingNotOpen, "/"));
    }
    let (producers, products) = db::catalog(&state.db).await?;
    let content = views::order_form(
        &site,
        &OrderForm {
            action: "/CreateOrder",
            producers: &producers,
            products: &products,
            quantities: &HashMap::new(),
            form: &CustomerForm::new_order(),
            pickup: &Pickup::new(db::open_pickup_points(&state.db).await?),
            unavailable: &[],
            no_products_selected: false,
        },
    );
    Ok(page(
        &site,
        &headers,
        StatusCode::OK,
        Some(Text::OrderForm),
        &content,
    ))
}

/// Saves the order and shows its invoice. If any of the products ordered
/// can't be ordered any more (they were disabled while the customer filled
/// in the form), or none were ordered at all, nothing is saved and the form
/// says why.
async fn create_order(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Form(params): Form<Params>,
) -> Result<Response> {
    let site = public_site(&state).await;
    // A bot's order can't be shown like a person's, which has an invoice, so
    // it is thanked on the front page
    if is_spam(&params, "/CreateOrder") {
        return Ok(redirect_with(Flash::OrderSent, "/"));
    }
    if too_long(&params) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    // Ordering can close while the customer is still filling in the form
    if !ordering_open(&state).await? {
        return Ok(redirect_with(Flash::OrderingClosed, "/"));
    }
    let (producers, products) = db::catalog(&state.db).await?;
    let all_products = db::all_products(&state.db).await?;

    let Some(quantities) = quantities(&params, &all_products) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let ordered = |id: &Uuid| quantities.get(id).is_some_and(|&q| q > 0);
    let lines: Vec<_> = products
        .iter()
        .filter(|p| ordered(&p.id))
        .map(|p| (p, quantities[&p.id]))
        .collect();
    let unavailable: Vec<_> = all_products
        .iter()
        .filter(|p| ordered(&p.id) && !products.iter().any(|o| o.id == p.id))
        .cloned()
        .collect();
    // Only one notice at a time: unavailable products explain an empty order
    let no_products_selected = lines.is_empty() && unavailable.is_empty();

    let form = check(customer_from(&params), ORDER_CHECKS);
    let pickup = pickup_from(db::open_pickup_points(&state.db).await?, &params);
    if !form.errors.is_empty()
        || pickup.error.is_some()
        || !unavailable.is_empty()
        || no_products_selected
    {
        let shown: HashMap<Uuid, i64> = lines.iter().map(|(p, q)| (p.id, *q)).collect();
        let content = views::order_form(
            &site,
            &OrderForm {
                action: "/CreateOrder",
                producers: &producers,
                products: &products,
                quantities: &shown,
                form: &form,
                pickup: &pickup,
                unavailable: &unavailable,
                no_products_selected,
            },
        );
        return Ok(page(
            &site,
            &headers,
            StatusCode::OK,
            Some(Text::OrderForm),
            &content,
        ));
    }
    let order_id = db::create_order(&state.db, &form.customer, &lines, pickup.chosen, true).await?;
    Ok(redirect_with(
        Flash::OrderSent,
        &format!("/ShowOrder?orderId={order_id}"),
    ))
}

async fn show_order(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<Params>,
) -> Result<Response> {
    let site = public_site(&state).await;
    let order_id = params
        .get("orderId")
        .and_then(|id| Uuid::parse_str(id).ok());
    let invoice = match order_id {
        Some(id) => db::invoice(&state.db, id).await?,
        None => None,
    };
    let Some(invoice) = invoice else {
        return Ok(not_found(State(state), headers).await);
    };
    // A demo's invoices show only a fake account, whatever the database has
    let instruction = if state.site.demo {
        Some(views::DEMO_PAYMENT_DETAILS.to_string())
    } else {
        db::payment_instruction(&state.db).await?
    };
    let content = views::invoice(&site, &invoice, instruction.as_deref());
    Ok(page(
        &site,
        &headers,
        StatusCode::OK,
        Some(Text::Invoice),
        &content,
    ))
}

async fn new_email(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let site = public_site(&state).await;
    let content = views::subscribe_form(&site, &CustomerForm::default());
    page(
        &site,
        &headers,
        StatusCode::OK,
        Some(Text::SubscribeToNewsLetter),
        &content,
    )
}

async fn create_email(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Form(params): Form<Params>,
) -> Result<Response> {
    let site = public_site(&state).await;
    if is_spam(&params, "/CreateEmail") {
        return Ok(redirect_with(Flash::DetailsSaved, "/"));
    }
    if too_long(&params) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let params: Params = params
        .into_iter()
        .filter(|(name, _)| matches!(name.as_str(), "firstName" | "lastName" | "email"))
        .collect();
    let mut form = check(customer_from(&params), SUBSCRIBE_CHECKS);
    form.customer.newsletter = true;
    if !form.errors.is_empty() {
        let content = views::subscribe_form(&site, &form);
        return Ok(page(
            &site,
            &headers,
            StatusCode::OK,
            Some(Text::SubscribeToNewsLetter),
            &content,
        ));
    }
    // Double opt-in: the address is on the newsletter once its owner
    // confirms with the emailed link. A demo sends no emails.
    if state.site.demo {
        db::create_subscriber(&state.db, &form.customer).await?;
        return Ok(redirect_with(Flash::DetailsSaved, "/"));
    }
    db::create_signup(&state.db, &form.customer).await?;
    Ok(redirect_with(Flash::NewsletterCheckEmail, "/"))
}

/// The page the confirmation email's link opens: confirming takes a press
/// of its button, as mail services open the links in emails to check them
async fn confirm_newsletter_page(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<Params>,
) -> Response {
    let site = public_site(&state).await;
    let id = query.get("id").cloned().unwrap_or_default();
    let content = views::confirm_newsletter_form(&site, &id);
    page(
        &site,
        &headers,
        StatusCode::OK,
        Some(Text::NewsletterConfirm),
        &content,
    )
}

async fn confirm_newsletter(
    State(state): State<Arc<AppState>>,
    Form(params): Form<Params>,
) -> Result<Response> {
    let id = params
        .get("id")
        .and_then(|id| Uuid::parse_str(id.trim()).ok());
    let confirmed = match id {
        Some(id) => db::confirm_signup(&state.db, id).await?.is_some(),
        None => false,
    };
    Ok(if confirmed {
        tracing::info!("A newsletter sign-up confirmed");
        redirect_with(Flash::NewsletterConfirmed, "/")
    } else {
        redirect_with(Flash::NewsletterLinkExpired, "/")
    })
}

/// The newest privacy notice the admin published, or the default text
async fn privacy_notice(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response> {
    let site = public_site(&state).await;
    let notice = if state.site.demo {
        None
    } else {
        db::privacy_notice(&state.db).await?
    };
    let content = match &notice {
        Some((text, published_at)) => views::privacy_notice(&site, text, Some(*published_at)),
        None => views::privacy_notice(&site, privacy::default_text(site.locale), None),
    };
    Ok(page(
        &site,
        &headers,
        StatusCode::OK,
        Some(Text::PrivacyNotice),
        &content,
    ))
}

async fn new_unsubscribe(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let site = public_site(&state).await;
    let content = views::unsubscribe_form(&site, "", None);
    page(
        &site,
        &headers,
        StatusCode::OK,
        Some(Text::Unsubscribe),
        &content,
    )
}

/// Takes the email off the newsletter. The answer is the same whether it
/// was on it or not, so the form doesn't tell who gets the newsletter.
async fn unsubscribe(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Form(params): Form<Params>,
) -> Result<Response> {
    let site = public_site(&state).await;
    if is_spam(&params, "/Unsubscribe") {
        return Ok(redirect_with(Flash::Unsubscribed, "/"));
    }
    let email = param(&params, "email").trim().to_string();
    if let Err(error) = validate::email(&email) {
        let content = views::unsubscribe_form(&site, &email, Some(error));
        return Ok(page(
            &site,
            &headers,
            StatusCode::OK,
            Some(Text::Unsubscribe),
            &content,
        ));
    }
    let count = db::unsubscribe(&state.db, &email).await?;
    tracing::info!("unsubscribed {count} customers from the newsletter");
    Ok(redirect_with(Flash::Unsubscribed, "/"))
}

/// Where a newsletter email's unsubscribe link goes, with its code
pub const LEAVE: &str = "/LeaveNewsletter";

/// The page the link opens: leaving takes a press of its button, as mail
/// services open the links in emails to check them
async fn leave_page(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<Params>,
) -> Response {
    let site = public_site(&state).await;
    let code = query
        .get("code")
        .and_then(|code| Uuid::parse_str(code).ok());
    let Some(code) = code else {
        return Redirect::to("/Unsubscribe").into_response();
    };
    page(
        &site,
        &headers,
        StatusCode::OK,
        Some(Text::Unsubscribe),
        &views::leave_form(&site, code),
    )
}

/// Leaves the newsletter with an email's code: from the page's button, or
/// from the mail program's own (RFC 8058), whose request has no cookie, may
/// be of either form type and wants no redirect. The code of an email
/// deleted since goes to the form that asks the address.
async fn leave(
    State(state): State<Arc<AppState>>,
    Query(query): Query<Params>,
    body: axum::body::Bytes,
) -> Result<Response> {
    let code = query
        .get("code")
        .and_then(|code| Uuid::parse_str(code).ok());
    let left = match code {
        Some(code) => newsletters::leave(&state.db, code).await?,
        None => false,
    };
    if left {
        tracing::info!("left the newsletter through an email's link");
    }
    let from_page = &body[..] == b"page=1";
    Ok(match (from_page, left) {
        (true, true) => redirect_with(Flash::Unsubscribed, "/"),
        (true, false) => Redirect::to("/Unsubscribe").into_response(),
        (false, true) => "Unsubscribed".into_response(),
        (false, false) => (StatusCode::NOT_FOUND, "Unknown or expired link").into_response(),
    })
}

pub(crate) async fn not_found(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let site = public_site(&state).await;
    let content = views::not_found(&site);
    page(
        &site,
        &headers,
        StatusCode::NOT_FOUND,
        Some(Text::PageNotFoundTitle),
        &content,
    )
}

/// A static file (`static_files.rs`), or else not found
async fn static_or_not_found(
    State(state): State<Arc<AppState>>,
    uri: axum::http::Uri,
    headers: HeaderMap,
) -> Response {
    match static_files::serve(&state.static_dir, &uri, &headers).await {
        Some(file) => file,
        None => not_found(State(state), headers).await,
    }
}

/// Headers for every response, unless it has its own: no page of the site
/// in another's frame, where a visitor could be made to click the admin's
/// buttons unseen (`frame-ancestors`, and `X-Frame-Options` for older
/// browsers); scripts only from the site's own files, not written in a page
/// or in a link (`script-src`), so that text someone got onto a page can't
/// run as script; content only of the type it says; only the site's address,
/// not the page's, to other sites; and, over HTTPS, HTTPS only from then on
/// (this host only: not its subdomains, which may be other servers)
pub const CONTENT_SECURITY_POLICY: &str =
    "frame-ancestors 'none'; script-src 'self'; object-src 'none'; base-uri 'none'";

/// Refuses requests that change something when the browser says they come
/// from another site: a page elsewhere, or a sibling subdomain such as a demo
/// or a test site, which the cookie's SameSite=Lax doesn't keep out, can't
/// send the admin's forms with an admin's cookie. Browsers tell it in
/// `Sec-Fetch-Site`, older ones in `Origin`; a request with neither (not
/// from a browser's page) has no cookie of a visitor to misuse.
async fn same_site_writes(
    State(state): State<Arc<AppState>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let reading = matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    );
    // A webmail's unsubscribe button may send from its own page. It needs no
    // cookie: the code in the address is enough.
    let leaving = request.uri().path() == LEAVE;
    if !reading && !leaving && from_elsewhere(request.headers(), state.site.base_url.as_deref()) {
        tracing::warn!(path = %request.uri().path(), "Refused a request from another site");
        return (StatusCode::FORBIDDEN, "Forbidden: sent from another site").into_response();
    }
    next.run(request).await
}

fn from_elsewhere(headers: &HeaderMap, base_url: Option<&str>) -> bool {
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    match header("sec-fetch-site") {
        Some(site) => !matches!(site, "same-origin" | "none"),
        None => match (header("origin"), base_url) {
            (Some(origin), Some(base)) => origin != base.trim_end_matches('/'),
            _ => false,
        },
    }
}

async fn security_headers(
    State(state): State<Arc<AppState>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    let mut set = |name, value| {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    };
    set(header::CONTENT_SECURITY_POLICY, CONTENT_SECURITY_POLICY);
    set(header::X_FRAME_OPTIONS, "DENY");
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(header::REFERRER_POLICY, "strict-origin-when-cross-origin");
    if state.secure_cookies {
        set(header::STRICT_TRANSPORT_SECURITY, "max-age=31536000");
    }
    response
}

/// All the site's routes. Other addresses are the IHP app's static files,
/// the logo, the stylesheets and the scripts, there and under /static/ as
/// IHP serves them, or else not found.
pub fn app(state: Arc<AppState>) -> Router {
    let router = Router::new()
        .route("/", get(index))
        .route("/Orders", get(index))
        .route("/NewOrder", get(new_order))
        .route("/CreateOrder", post(create_order))
        .route("/ShowOrder", get(show_order))
        .route("/NewEmail", get(new_email))
        .route("/CreateEmail", post(create_email))
        .route("/Unsubscribe", get(new_unsubscribe).post(unsubscribe))
        .route(LEAVE, get(leave_page).post(leave))
        .route(
            "/ConfirmNewsletter",
            get(confirm_newsletter_page).post(confirm_newsletter),
        )
        .route("/PrivacyNotice", get(privacy_notice))
        .route("/pictures/{file}", get(pictures::show))
        .route(admin_texts::CREATE_PICTURE, post(pictures::create))
        .route(admin_texts::PREVIEW, post(admin_texts::preview))
        // The methods IHP's AutoRoute takes for each
        .route(
            admin::NEW_SESSION,
            get(admin::new_session).post(admin::new_session),
        )
        .route("/admin/", get(admin::welcome).post(admin::welcome))
        .route(admin::WELCOME, get(admin::welcome).post(admin::welcome))
        .route(
            "/admin/Orders",
            get(admin_orders::orders).post(admin_orders::orders),
        )
        .route(
            "/admin/Customers",
            get(admin_customers::list).post(admin_customers::list),
        )
        .route(
            "/admin/NewCustomer",
            get(admin_customers::new).post(admin_customers::new),
        )
        .route(
            "/admin/ShowCustomer",
            get(admin_customers::show).post(admin_customers::show),
        )
        .route(
            "/admin/EditCustomer",
            get(admin_customers::edit).post(admin_customers::edit),
        )
        .route("/admin/CreateCustomer", post(admin_customers::create))
        .route(
            "/admin/UpdateCustomer",
            post(admin_customers::update).patch(admin_customers::update),
        )
        .route(
            "/admin/DeleteCustomer",
            delete(admin_customers::delete).post(admin_customers::delete_by_post),
        )
        .route(
            "/admin/CustomerData",
            get(admin_customers::data).post(admin_customers::data),
        )
        .route(
            "/admin/EraseCustomer",
            get(admin_customers::erase_form).post(admin_customers::erase),
        )
        .route(
            "/admin/EmailsForDeliveryInfo",
            get(admin_customers::delivery_emails).post(admin_customers::delivery_emails),
        )
        .route(
            "/admin/EmailsForNewsLetter",
            get(admin_customers::newsletter_emails).post(admin_customers::newsletter_emails),
        )
        .route(
            "/admin/UpdateNewsletterCustomer",
            post(admin_customers::update_newsletter),
        )
        .route(
            "/admin/Producers",
            get(admin_producers::list).post(admin_producers::list),
        )
        .route(
            "/admin/NewProducer",
            get(admin_producers::new).post(admin_producers::new),
        )
        .route(
            "/admin/ShowProducer",
            get(admin_producers::show).post(admin_producers::show),
        )
        .route(
            "/admin/EditProducer",
            get(admin_producers::edit).post(admin_producers::edit),
        )
        .route("/admin/CreateProducer", post(admin_producers::create))
        .route(
            "/admin/UpdateProducer",
            post(admin_producers::update).patch(admin_producers::update),
        )
        .route(
            "/admin/DeleteProducer",
            delete(admin_producers::delete).post(admin_producers::delete_by_post),
        )
        .route(
            "/admin/Products",
            get(admin_products::list).post(admin_products::list),
        )
        .route(
            "/admin/NewProduct",
            get(admin_products::new).post(admin_products::new),
        )
        .route(
            "/admin/ShowProduct",
            get(admin_products::show).post(admin_products::show),
        )
        .route(
            "/admin/EditProduct",
            get(admin_products::edit).post(admin_products::edit),
        )
        .route("/admin/CreateProduct", post(admin_products::create))
        .route(
            "/admin/UpdateProduct",
            post(admin_products::update).patch(admin_products::update),
        )
        .route(
            "/admin/DeleteProduct",
            delete(admin_products::delete).post(admin_products::delete_by_post),
        )
        .route(
            "/admin/PickupPoints",
            get(admin_pickup_points::list).post(admin_pickup_points::list),
        )
        .route(
            "/admin/NewPickupPoint",
            get(admin_pickup_points::new).post(admin_pickup_points::new),
        )
        .route(
            "/admin/EditPickupPoint",
            get(admin_pickup_points::edit).post(admin_pickup_points::edit),
        )
        .route(
            "/admin/CreatePickupPoint",
            post(admin_pickup_points::create),
        )
        .route(
            "/admin/UpdatePickupPoint",
            post(admin_pickup_points::update).patch(admin_pickup_points::update),
        )
        .route(
            "/admin/DeletePickupPoint",
            delete(admin_pickup_points::delete).post(admin_pickup_points::delete_by_post),
        )
        .route(
            "/admin/NewPassword",
            get(admin_password::new).post(admin_password::new),
        )
        .route(
            "/admin/UpdatePassword",
            post(admin_password::update).patch(admin_password::update),
        )
        .route(
            "/admin/NewOrder",
            get(admin_orders::new_order).post(admin_orders::new_order),
        )
        .route("/admin/CreateOrder", post(admin_orders::create_order))
        .route(
            "/admin/OrderedProducts",
            get(admin_orders::ordered_products).post(admin_orders::ordered_products),
        )
        .route(
            admin_packing::PATH,
            get(admin_packing::packing_list).post(admin_packing::packing_list),
        )
        .route(
            "/admin/ShowOrder",
            get(admin_orders::show_order).post(admin_orders::show_order),
        )
        .route(
            "/admin/UpdatePickupPointOrder",
            post(admin_orders::update_pickup_point).patch(admin_orders::update_pickup_point),
        )
        .route(
            "/admin/UpdateMarkPaidOrder",
            post(admin_orders::mark_paid).patch(admin_orders::mark_paid),
        )
        .route(
            "/admin/UpdateInvoiceOrder",
            post(admin_orders::mark_invoiced).patch(admin_orders::mark_invoiced),
        )
        .route(
            "/admin/UpdateDeliverOrder",
            post(admin_orders::mark_delivered).patch(admin_orders::mark_delivered),
        )
        .route(
            "/admin/UpdateUndeliverOrder",
            post(admin_orders::mark_undelivered).patch(admin_orders::mark_undelivered),
        )
        .route(
            "/admin/UpdateSendInvoiceOrder",
            post(admin_orders::send_invoice).patch(admin_orders::send_invoice),
        )
        .route(
            "/admin/DeleteCancelOrder",
            delete(admin_orders::cancel).post(admin_orders::cancel_by_post),
        )
        .route("/admin/CreateSession", post(admin::create_session))
        .route(admin::END_OTHER_SESSIONS, post(admin::end_other_sessions))
        .route(
            "/admin/DeleteSession",
            delete(admin::delete_session).post(admin::delete_session_by_post),
        )
        .route(
            "/admin/DemoLogin",
            get(admin::demo_login).post(admin::demo_login),
        );
    let router = if state.site.development() {
        router.merge(dev_reload::routes())
    } else {
        router
    };
    admin_texts::routes(admin_newsletters::routes(router))
        .fallback(static_or_not_found)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            same_site_writes,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            security_headers,
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_requests_from_other_sites() {
        let headers = |pairs: &[(&'static str, &'static str)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in pairs {
                headers.insert(*name, HeaderValue::from_static(value));
            }
            headers
        };
        let base = Some("https://tilaus.example.fi");
        let fetch = |site| headers(&[("sec-fetch-site", site)]);
        assert!(!from_elsewhere(&fetch("same-origin"), base));
        assert!(!from_elsewhere(&fetch("none"), base));
        assert!(from_elsewhere(&fetch("same-site"), base));
        assert!(from_elsewhere(&fetch("cross-site"), base));
        // Older browsers only tell the origin.
        let origin = |origin| headers(&[("origin", origin)]);
        assert!(!from_elsewhere(&origin("https://tilaus.example.fi"), base));
        assert!(from_elsewhere(
            &origin("https://demo.tilaus.example.fi"),
            base
        ));
        assert!(!from_elsewhere(&origin("https://other.example"), None));
        // Not from a browser's page.
        assert!(!from_elsewhere(&HeaderMap::new(), base));
    }
}
