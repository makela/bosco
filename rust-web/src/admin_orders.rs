//! The admin's orders, the IHP app's `Admin/Controller/Orders.hs`. Once
//! pickup points have deliverers, a deliverer sees, takes and delivers only
//! the orders of their own points (`db::Reach`).
//!
//! - the list, `/admin/Orders` (`Admin/View/Orders/Index.hs`): a year's
//!   orders that weren't cancelled, searched by the customer's name
//!   or city, of one pickup point if chosen, sorted, and less those already
//!   invoiced, paid or delivered if asked
//! - an order's page, `/admin/ShowOrder` (`Admin/View/Orders/Show.hs`): its
//!   invoice, where it's collected, the buttons for its next steps that the user's roles allow,
//!   and when its invoice was emailed
//! - the buttons' actions: mark it invoiced, paid or delivered, cancel it,
//!   and email the invoice again
//! - moving it to another pickup point
//!
//! - a new order taken in the admin, `/admin/NewOrder`: the public order
//!   form, with every product, also those that can't be ordered now, and
//!   without an email to the customer
//! - all ordered products, `/admin/OrderedProducts`
//!   (`Admin/View/Orders/OrderedProducts.hs`): how many of each product
//!   were ordered each year, and how many are collected at each pickup
//!   point, for one year

use std::sync::Arc;

use axum::extract::rejection::FormRejection;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use maud::{Markup, html};

use crate::admin::{self, Crumb};
use crate::db::{self, AdminUser, AtPoint, EmailJob, ListedOrder, Reach, Step, Unhandled};
use crate::permission::Permission;
use crate::session::{FLASH_ERROR, FLASH_SUCCESS};
use crate::views::{
    CustomerForm, OrderForm, Pickup, customer_block, invoice_rows, money, order_form,
};
use crate::{AppState, Params, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderBy {
    Name,
    OrderedAt,
    Price,
}

/// What the list shows, from the query string as IHP reads it: the first
/// of a repeated parameter; an empty one is as if it weren't there
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    /// None: the last year with orders
    pub year: Option<i32>,
    pub q: String,
    pub order_by: OrderBy,
    pub descending: bool,
    pub exclude: (bool, bool, bool),
    pub at: AtPoint,
}

impl Filter {
    /// None when the year isn't a whole number, or the pickup point neither
    /// "none" nor an id
    pub fn parse(params: &[(String, String)]) -> Option<Self> {
        let get = |name: &str| {
            params
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
                .filter(|value| !value.is_empty())
        };
        // IHP's ParamReader Bool: "on", as checkboxes send it, or "true"
        let flag = |name| get(name).is_some_and(|v| v == "on" || v.eq_ignore_ascii_case("true"));
        let year = match get("year") {
            None => None,
            Some(text) if text.starts_with('+') => return None,
            Some(text) => Some(text.parse().ok()?),
        };
        let at = match get("pickupPoint") {
            None => AtPoint::Any,
            Some("none") => AtPoint::NotChosen,
            Some(id) => AtPoint::Point(uuid::Uuid::parse_str(id).ok()?),
        };
        Some(Self {
            year,
            at,
            q: get("q").unwrap_or_default().to_string(),
            order_by: match get("ordering") {
                Some("price") => OrderBy::Price,
                Some("ordered at") => OrderBy::OrderedAt,
                _ => OrderBy::Name,
            },
            descending: get("orderDir") == Some("descending"),
            exclude: (
                flag("excludeInvoiced"),
                flag("excludePaid"),
                flag("excludeDelivered"),
            ),
        })
    }

    /// Whether the pickup point asked for, if any, is one there is
    pub fn knows_point(&self, points: &[db::PickupPoint]) -> bool {
        match self.at {
            AtPoint::Point(id) => points.iter().any(|point| point.id == id),
            AtPoint::Any | AtPoint::NotChosen => true,
        }
    }
}

/// `matchesSearch`: the search, trimmed, anywhere in the text, whatever
/// the case; an empty search matches everything
fn matches(q: &str, text: &str) -> bool {
    let q = q.trim();
    q.is_empty() || text.to_lowercase().contains(&q.to_lowercase())
}

/// The orders the list shows, in its order. Searched and sorted here, as
/// in the IHP app: a year's orders are a few hundred at most. Descending is
/// ascending reversed, ties included, as there.
pub fn arrange(orders: Vec<ListedOrder>, filter: &Filter) -> Vec<ListedOrder> {
    let mut orders: Vec<ListedOrder> = orders
        .into_iter()
        .filter(|order| {
            [
                db::words(&[&order.first_name, &order.last_name]),
                order.reverse_name.clone(),
                order.billing_name.clone(),
                order.city.clone(),
            ]
            .iter()
            .any(|text| matches(&filter.q, text))
        })
        .collect();
    match filter.order_by {
        OrderBy::Name => orders.sort_by(|a, b| a.reverse_name.cmp(&b.reverse_name)),
        OrderBy::OrderedAt => orders.sort_by_key(|order| order.ordered_at),
        OrderBy::Price => orders.sort_by_key(|order| order.price),
    }
    if filter.descending {
        orders.reverse();
    }
    orders
}

/// IHP's `dateTime`: the time in UTC, which its scripts show in the
/// browser's time zone
pub fn date_time(at: impl Into<Timestamp>) -> Markup {
    let at = at.into();
    let micros = at.subsec_microsecond();
    let fraction = if micros == 0 {
        String::new()
    } else {
        format!(".{micros:06}").trim_end_matches('0').to_string()
    };
    let iso = format!("{}{fraction}Z", at.strftime("%Y-%m-%dT%H:%M:%S"));
    html! { time class="date-time" datetime=(iso) { (at.strftime("%d.%m.%Y, %H:%M")) } }
}

/// The years to choose from, the one shown selected; choosing one sends
/// the form (`renderYearSelect`)
pub fn year_select(years: std::ops::RangeInclusive<i32>, shown: i32) -> Markup {
    html! {
        label {
            "Year "
            select.js-submit-on-change name="year" {
                @for year in years {
                    option selected=[selected(year == shown)] { (year) }
                }
            }
        }
    }
}

/// The pickup points to choose from, also closed ones, the one shown
/// selected; choosing one sends the form. Orders without a point are a
/// choice for those who see them. Nothing without pickup points.
pub fn point_select(points: &[db::PickupPoint], shown: AtPoint, every_order: bool) -> Markup {
    html! {
        @if !points.is_empty() {
            label {
                "Pickup point "
                select.js-submit-on-change name="pickupPoint" {
                    option value="" selected=[selected(shown == AtPoint::Any)] { "all" }
                    @for point in points {
                        option value=(point.id) selected=[selected(shown == AtPoint::Point(point.id))] {
                            (point.name) @if !point.enabled { " (closed)" }
                        }
                    }
                    @if every_order {
                        option value="none" selected=[selected(shown == AtPoint::NotChosen)] { "not chosen" }
                    }
                }
            }
        }
    }
}

fn selected(on: bool) -> Option<&'static str> {
    on.then_some("selected")
}

struct ListView<'a> {
    orders: &'a [ListedOrder],
    filter: &'a Filter,
    year: i32,
    years: std::ops::RangeInclusive<i32>,
    /// Every pickup point: without any, the list doesn't mention them
    points: &'a [db::PickupPoint],
    /// Not only those of the user's points
    every_order: bool,
    can_manage: bool,
    can_create: bool,
}

/// For a deliverer without a pickup point, when others have one
pub(crate) fn no_point_page(title: &str) -> Markup {
    html! {
        (admin::breadcrumb(&[Crumb::link("Home", admin::WELCOME), Crumb::text(title)]))
        p { "You have no open pickup point: ask an admin for one." }
    }
}

/// The name of an order's pickup point; nothing for an order without one
fn point_name(points: &[db::PickupPoint], id: Option<uuid::Uuid>) -> &str {
    points
        .iter()
        .find(|point| Some(point.id) == id)
        .map_or("", |point| &point.name)
}

fn list_page(state: &AppState, view: &ListView) -> Markup {
    let filter = view.filter;
    let (invoiced, paid, delivered) = filter.exclude;
    let mut crumbs = vec![Crumb::link("Home", admin::WELCOME), Crumb::text("Orders")];
    if view.can_create {
        crumbs.push(Crumb::link("New", "/admin/NewOrder"));
    }
    let checkbox = |name: &str, on: bool, label: &str| {
        html! {
            label {
                input.js-submit-on-change type="checkbox" name=(name) checked=[on.then_some("checked")];
                (label)
            }
        }
    };
    html! {
        (admin::breadcrumb(&crumbs))
        form method="GET" action="/admin/Orders" {
            (year_select(view.years.clone(), view.year))
            (point_select(view.points, filter.at, view.every_order))
            label {
                "Sort by "
                select.js-submit-on-change name="ordering" {
                    option selected=[selected(filter.order_by == OrderBy::Name)] { "customer" }
                    option selected=[selected(filter.order_by == OrderBy::OrderedAt)] { "ordered at" }
                    option selected=[selected(filter.order_by == OrderBy::Price)] { "price" }
                }
            }
            label {
                "Sort direction "
                select.js-submit-on-change name="orderDir" {
                    option selected=[selected(!filter.descending)] { "ascending" }
                    option selected=[selected(filter.descending)] { "descending" }
                }
            }
            br;
            (checkbox("excludeInvoiced", invoiced, "Exclude invoiced orders"))
            br;
            (checkbox("excludePaid", paid, "Exclude paid orders"))
            br;
            (checkbox("excludeDelivered", delivered, "Exclude delivered orders"))
            input type="search" placeholder="Name or city" aria-label="Search by name or city" name="q" value=(filter.q);
        }
        p {
            (view.orders.len())
            @if view.orders.len() == 1 { " order" } @else { " orders" }
        }
        @if !view.orders.is_empty() {
            div.table-responsive {
                table.table {
                    thead {
                        tr {
                            th { "Ordered" } th { "Customer" } th { "City" }
                            @if !view.points.is_empty() { th { "Pickup point" } }
                            th { "Invoiced" }
                            th { "Price" } th { "Paid" } th { "Delivered" }
                        }
                    }
                    tbody {
                        @for order in view.orders {
                            tr {
                                td { a href={ "/admin/ShowOrder?orderId=" (order.id) } { (date_time(order.ordered_at)) } }
                                td { (db::words(&[&order.first_name, &order.last_name])) }
                                td { (order.city) }
                                @if !view.points.is_empty() {
                                    td { (point_name(view.points, order.pickup_point_id)) }
                                }
                                td { @if let Some(at) = order.invoiced_at { (date_time(at)) } }
                                td { (money(state.site.locale, order.price)) }
                                td {
                                    @if let Some(at) = order.paid_at {
                                        (date_time(at))
                                    } @else if view.can_manage {
                                        form method="POST" action={ "/admin/UpdateMarkPaidOrder?orderId=" (order.id) } {
                                            input type="submit" class="btn-small" value="Mark as paid"
                                                aria-label={ "Mark as paid: " (db::words(&[&order.first_name, &order.last_name])) };
                                        }
                                    }
                                }
                                td { @if let Some(at) = order.delivered_at { (date_time(at)) } }
                            }
                        }
                    }
                }
            }
        }
    }
}

pub async fn orders(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Response> {
    let (user, session) =
        match admin::require_permission(&state, &headers, &uri, Permission::SeeOrders).await? {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
    let Some(filter) = Filter::parse(&params) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let years = db::order_years(&state.db).await?;
    let year = filter.year.unwrap_or(*years.end());
    let exclude = Unhandled {
        invoiced: filter.exclude.0,
        paid: filter.exclude.1,
        delivered: filter.exclude.2,
    };
    let sees = db::sees(&state.db, &user).await?;
    if sees == Reach::Points(Vec::new()) {
        let content = html! {
            (admin::breadcrumb(&[Crumb::link("Home", admin::WELCOME), Crumb::text("Orders")]))
            p { "You have no pickup point yet: ask an admin for one." }
        };
        return Ok(admin::page(&state, session, &content));
    }
    let points = sees.of(db::pickup_points(&state.db).await?);
    if !filter.knows_point(&points) {
        return Ok(bad_request());
    }
    let mut orders = db::orders_of_year(&state.db, year, exclude, filter.at).await?;
    orders.retain(|order| sees.has(order.pickup_point_id));
    let orders = arrange(orders, &filter);
    let content = list_page(
        &state,
        &ListView {
            orders: &orders,
            filter: &filter,
            year,
            years,
            points: &points,
            every_order: sees == Reach::All,
            can_manage: user.roles.can(Permission::ManageOrders),
            can_create: user.roles.can(Permission::CreateOrders),
        },
    );
    Ok(admin::page(&state, session, &content))
}

/// The order an address is about, `?orderId=…`, as IHP's router reads it:
/// None (a 400) when it's missing or not an id
fn order_id(params: &[(String, String)]) -> Option<uuid::Uuid> {
    let (_, id) = params.iter().find(|(key, _)| key == "orderId")?;
    uuid::Uuid::parse_str(id).ok()
}

fn bad_request() -> Response {
    StatusCode::BAD_REQUEST.into_response()
}

/// `renderEmailHistory`: when the invoice was emailed, and how it went
fn email_history(emails_enabled: bool, jobs: &[EmailJob]) -> Markup {
    if jobs.is_empty() {
        return html! { p #email-history { "The invoice hasn't been emailed." } };
    }
    html! {
        div #email-history {
            h2 { "Invoice emails" }
            @if !emails_enabled {
                p { "Emails are off for this instance, so none of these was actually sent." }
            }
            ul {
                @for job in jobs {
                    @let error = job.last_error.as_deref().unwrap_or_default();
                    @let (label, at, detail) = match job.status.as_str() {
                        "job_status_succeeded" => ("Emailed", job.updated_at, String::new()),
                        "job_status_failed" => ("Failed", job.updated_at, format!(": {error}")),
                        "job_status_timed_out" => ("Timed out", job.updated_at, String::new()),
                        "job_status_retry" => ("Failed", job.updated_at, format!(", trying again: {error}")),
                        "job_status_running" => ("Sending, queued", job.created_at, String::new()),
                        _ => ("Queued", job.created_at, String::new()),
                    };
                    li { (label) " " (date_time(at)) (detail) }
                }
            }
        }
    }
}

struct OrderView<'a> {
    id: uuid::Uuid,
    invoice: &'a db::Invoice,
    jobs: &'a [EmailJob],
    /// Every pickup point, also closed ones
    points: &'a [db::PickupPoint],
    roles: db::Roles,
    /// May mark it delivered
    can_deliver: bool,
}

/// Where the order is collected, and for those who manage orders a choice
/// to move it, also to a closed point. Nothing without pickup points.
fn pickup_section(view: &OrderView, can_move: bool) -> Markup {
    let current = view.invoice.pickup_point.as_ref();
    html! {
        @if !view.points.is_empty() {
            p #pickup-point { "Pickup point: " (current.map_or("not chosen", |point| &point.name)) }
            @if can_move {
                form.order-steps method="POST" action={ "/admin/UpdatePickupPointOrder?orderId=" (view.id) } {
                    select name="pickupPoint" aria-label="Pickup point" required {
                        @if current.is_none() { option value="" selected disabled { "Please select" } }
                        @for point in view.points {
                            option value=(point.id) selected[current.is_some_and(|c| c.id == point.id)] {
                                (point.name) @if !point.enabled { " (closed)" }
                            }
                        }
                    }
                    input type="submit" class="btn-small" value="Change pickup point";
                }
            }
        }
    }
}

fn order_page(state: &AppState, view: &OrderView) -> Markup {
    let order = &view.invoice.order;
    let id = view.id;
    let manage = view.roles.can(Permission::ManageOrders);
    let button = |action: &str, label: &str| {
        html! {
            form method="POST" action={ "/admin/" (action) "?orderId=" (id) } {
                input type="submit" class="btn-small" value=(label);
            }
        }
    };
    html! {
        (admin::breadcrumb(&[
            Crumb::link("Home", admin::WELCOME),
            Crumb::link("Orders", "/admin/Orders"),
            Crumb::text(date_time(order.ordered_at)),
        ]))
        (customer_block(&order.customer))
        table {
            tbody { (invoice_rows(&state.site, view.invoice)) }
        }
        (pickup_section(view, manage && order.cancelled_at.is_none()))
        @if let Some(at) = order.cancelled_at {
            p { "Cancelled " (date_time(at)) }
        } @else {
            div.order-steps {
                @if manage { (button("UpdateSendInvoiceOrder", "Send invoice")) }
                @if manage && order.invoiced_at.is_none() { (button("UpdateInvoiceOrder", "Mark as invoiced")) }
                @if manage && order.paid_at.is_none() { (button("UpdateMarkPaidOrder", "Mark as paid")) }
                @if view.can_deliver && order.delivered_at.is_none() {
                    (button("UpdateDeliverOrder", "Mark as delivered"))
                }
                @if view.can_deliver && order.delivered_at.is_some() {
                    (button("UpdateUndeliverOrder", "Mark as not delivered"))
                }
                @if manage && order.paid_at.is_none() {
                    a href={ "/admin/DeleteCancelOrder?orderId=" (id) } class="js-delete btn-small danger" { "Cancel order" }
                }
            }
        }
        (email_history(state.emails_enabled, view.jobs))
    }
}

pub async fn show_order(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Response> {
    let Some(id) = order_id(&params) else {
        return Ok(bad_request());
    };
    let (user, session) =
        match admin::require_permission(&state, &headers, &uri, Permission::SeeOrders).await? {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
    let Some(invoice) = db::invoice(&state.db, id).await? else {
        return Ok(crate::not_found(State(state), headers).await);
    };
    let point = invoice.pickup_point.as_ref().map(|point| point.id);
    if !db::sees(&state.db, &user).await?.has(point) {
        tracing::info!(user = %user.id, order = %id, "access denied: another point's order");
        return Ok(admin::access_denied(&state, session));
    }
    let can_deliver = user.roles.can(Permission::MarkDelivered)
        && db::delivers(&state.db, &user).await?.has(point);
    let jobs = db::email_jobs(&state.db, id).await?;
    let points = db::pickup_points(&state.db).await?;
    let content = order_page(
        &state,
        &OrderView {
            id,
            invoice: &invoice,
            jobs: &jobs,
            points: &points,
            roles: user.roles,
            can_deliver,
        },
    );
    Ok(admin::page(&state, session, &content))
}

fn show_path(id: uuid::Uuid) -> String {
    format!("/admin/ShowOrder?orderId={id}")
}

/// The path and query of the page the button was on, for going back to
/// it: the list as it was, with its year, filters and sorting. Only the
/// path, so it stays on this site.
fn referer_path(headers: &HeaderMap) -> Option<String> {
    let referer = headers.get(axum::http::header::REFERER)?.to_str().ok()?;
    let uri: Uri = referer.parse().ok()?;
    let path = uri.path_and_query()?.as_str();
    path.starts_with('/').then(|| path.to_string())
}

/// Sent by the packing list's script, which shows the result itself: the
/// answer is a 204, or what went wrong as text, instead of the next page
const IN_PLACE: &str = "x-in-place";

/// One of the buttons: the user may do it, the order is marked, and the
/// next page says so
async fn step(
    state: Arc<AppState>,
    headers: HeaderMap,
    uri: Uri,
    params: &[(String, String)],
    step: Step,
) -> Result<Response> {
    let Some(id) = order_id(params) else {
        return Ok(bad_request());
    };
    let permission = match step {
        Step::Delivered | Step::Undelivered => Permission::MarkDelivered,
        _ => Permission::ManageOrders,
    };
    let (user, mut session) =
        match admin::require_permission(&state, &headers, &uri, permission).await? {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
    if matches!(step, Step::Delivered | Step::Undelivered) {
        let Some(point) = db::point_of_order(&state.db, id).await? else {
            return Ok(crate::not_found(State(state), headers).await);
        };
        if !db::delivers(&state.db, &user).await?.has(point) {
            tracing::info!(user = %user.id, order = %id, "access denied: another point's order");
            return Ok(admin::access_denied(&state, session));
        }
    }
    match db::mark(&state.db, id, step).await? {
        db::Marked::Done => {}
        db::Marked::NoSuchOrder => return Ok(crate::not_found(State(state), headers).await),
        db::Marked::AlreadyDone => {
            let why = match step {
                Step::Invoiced => "The order is already invoiced, or cancelled",
                Step::Paid => "The order is already paid, or cancelled",
                Step::Delivered => "The order is already delivered, or cancelled",
                Step::Undelivered => "The order isn't marked as delivered, or it's cancelled",
                Step::Cancelled => "The order is already cancelled, or paid and so not cancelled",
            };
            if headers.contains_key(IN_PLACE) {
                return Ok((StatusCode::CONFLICT, why).into_response());
            }
            session.set_text(FLASH_ERROR, why);
            return Ok(admin::with_session(
                &state,
                &session,
                admin::found(&show_path(id)),
            ));
        }
    }
    tracing::info!(user = %user.id, order = %id, ?step, "marked the order");
    if headers.contains_key(IN_PLACE) {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let (message, to) = match step {
        Step::Invoiced => ("Order invoiced", show_path(id)),
        // Back to the list as it was, or to the order's page
        Step::Paid => (
            "Order paid",
            referer_path(&headers).unwrap_or_else(|| "/admin/Orders".to_string()),
        ),
        Step::Delivered => ("Order delivered", show_path(id)),
        Step::Undelivered => ("Order marked as not delivered", show_path(id)),
        Step::Cancelled => ("Order cancelled", "/admin/Orders".to_string()),
    };
    session.set_text(FLASH_SUCCESS, message);
    Ok(admin::with_session(&state, &session, admin::found(&to)))
}

pub async fn mark_paid(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Response> {
    step(state, headers, uri, &params, Step::Paid).await
}

pub async fn mark_invoiced(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Response> {
    step(state, headers, uri, &params, Step::Invoiced).await
}

pub async fn mark_delivered(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Response> {
    step(state, headers, uri, &params, Step::Delivered).await
}

pub async fn mark_undelivered(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Response> {
    step(state, headers, uri, &params, Step::Undelivered).await
}

/// Cancelling is a DELETE, which the order page's link sends as a POST
/// with `_method=DELETE`, as IHP's `js-delete` links do
pub async fn cancel(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Response> {
    step(state, headers, uri, &params, Step::Cancelled).await
}

pub async fn cancel_by_post(
    state: State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    query: Query<Vec<(String, String)>>,
    form: std::result::Result<Form<Params>, FormRejection>,
) -> Result<Response> {
    if !admin::is_delete(form) {
        return Ok(StatusCode::METHOD_NOT_ALLOWED.into_response());
    }
    cancel(state, headers, uri, query).await
}

/// Emails the invoice to the customer again, e.g. after their email
/// address was corrected: a job for the worker, as on ordering
pub async fn send_invoice(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Response> {
    let Some(id) = order_id(&params) else {
        return Ok(bad_request());
    };
    let (user, mut session) =
        match admin::require_permission(&state, &headers, &uri, Permission::ManageOrders).await? {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
    let Some((email, cancelled)) = db::order_email(&state.db, id).await? else {
        return Ok(crate::not_found(State(state), headers).await);
    };
    if cancelled {
        session.set_text(FLASH_ERROR, "A cancelled order's invoice can't be sent");
    } else {
        db::queue_invoice_email(&state.db, id).await?;
        tracing::info!(user = %user.id, order = %id, "queued the invoice to be emailed again");
        session.set_text(
            FLASH_SUCCESS,
            &format!("Invoice queued for sending to {email}"),
        );
    }
    Ok(admin::with_session(
        &state,
        &session,
        admin::found(&show_path(id)),
    ))
}

/// Moves the order to another pickup point, e.g. when the customer asks.
/// They aren't told: the invoice, with the new point, can be emailed again.
pub async fn update_pickup_point(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
    form: std::result::Result<Form<Params>, FormRejection>,
) -> Result<Response> {
    let fields = form.map(|Form(fields)| fields).unwrap_or_default();
    let point = fields
        .get("pickupPoint")
        .and_then(|id| uuid::Uuid::parse_str(id).ok());
    let (Some(id), Some(point)) = (order_id(&params), point) else {
        return Ok(bad_request());
    };
    let (user, mut session) =
        match admin::require_permission(&state, &headers, &uri, Permission::ManageOrders).await? {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
    let Some(point) = db::pickup_point(&state.db, point).await? else {
        return Ok(bad_request());
    };
    // Not moved: no such order, or a cancelled one
    if !db::set_pickup_point(&state.db, id, point.id).await? {
        if db::point_of_order(&state.db, id).await?.is_none() {
            return Ok(crate::not_found(State(state), headers).await);
        }
        session.set_text(FLASH_ERROR, "A cancelled order isn't moved");
        return Ok(admin::with_session(
            &state,
            &session,
            admin::found(&show_path(id)),
        ));
    }
    tracing::info!(user = %user.id, order = %id, pickup_point = %point.id, "moved the order");
    session.set_text(
        FLASH_SUCCESS,
        &format!(
            "Pickup point changed to {}. Send the invoice again to tell the customer.",
            point.name
        ),
    );
    Ok(admin::with_session(
        &state,
        &session,
        admin::found(&show_path(id)),
    ))
}

struct NewOrder<'a> {
    producers: &'a [db::Producer],
    products: &'a [db::Product],
    quantities: &'a std::collections::HashMap<uuid::Uuid, i64>,
    form: &'a CustomerForm,
    pickup: &'a Pickup,
    no_products_selected: bool,
}

/// The public order form in the admin's layout, sent to the admin. It's in
/// the site's language, the admin in English.
fn new_order_page(state: &AppState, order: &NewOrder) -> Markup {
    let form = order_form(
        &state.site,
        &OrderForm {
            action: "/admin/CreateOrder",
            producers: order.producers,
            products: order.products,
            quantities: order.quantities,
            form: order.form,
            pickup: order.pickup,
            unavailable: &[],
            no_products_selected: order.no_products_selected,
        },
    );
    html! { div lang=(state.site.locale.code()) { (form) } }
}

/// The open points the user may take an order for; None for a deliverer
/// with none of their own, whose order nobody would deliver
async fn points_to_order(
    state: &AppState,
    user: &AdminUser,
) -> Result<Option<Vec<db::PickupPoint>>> {
    let delivers = db::delivers(&state.db, user).await?;
    let points = delivers.of(db::open_pickup_points(&state.db).await?);
    Ok((delivers == Reach::All || !points.is_empty()).then_some(points))
}

pub async fn new_order(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response> {
    let (user, session) =
        match admin::require_permission(&state, &headers, &uri, Permission::CreateOrders).await? {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
    let Some(points) = points_to_order(&state, &user).await? else {
        return Ok(admin::page(&state, session, &no_point_page("New order")));
    };
    let (producers, products) = db::whole_catalog(&state.db).await?;
    let content = new_order_page(
        &state,
        &NewOrder {
            producers: &producers,
            products: &products,
            quantities: &Default::default(),
            form: &CustomerForm::new_order(),
            pickup: &Pickup::new(points),
            no_products_selected: false,
        },
    );
    Ok(admin::page(&state, session, &content))
}

/// Saves an order taken in the admin, e.g. on the phone: any product, even
/// one that can't be ordered now, and whether ordering is open or not. No
/// email: the customer didn't fill in the form themselves.
pub async fn create_order(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    form: std::result::Result<Form<Params>, FormRejection>,
) -> Result<Response> {
    let (user, mut session) =
        match admin::require_permission(&state, &headers, &uri, Permission::CreateOrders).await? {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
    let Some(points) = points_to_order(&state, &user).await? else {
        return Ok(admin::page(&state, session, &no_point_page("New order")));
    };
    let params = form.map(|Form(params)| params).unwrap_or_default();
    let (producers, products) = db::whole_catalog(&state.db).await?;
    let Some(quantities) = crate::quantities(&params, &products) else {
        return Ok(bad_request());
    };
    let lines: Vec<_> = products
        .iter()
        .filter_map(|product| {
            let quantity = *quantities.get(&product.id)?;
            (quantity > 0).then_some((product, quantity))
        })
        .collect();
    let customer = crate::check(crate::customer_from(&params), crate::ORDER_CHECKS);
    let pickup = crate::pickup_from(points, &params);
    if !customer.errors.is_empty() || pickup.error.is_some() || lines.is_empty() {
        let shown = lines.iter().map(|(p, q)| (p.id, *q)).collect();
        let content = new_order_page(
            &state,
            &NewOrder {
                producers: &producers,
                products: &products,
                quantities: &shown,
                form: &customer,
                pickup: &pickup,
                no_products_selected: lines.is_empty(),
            },
        );
        return Ok(admin::page(&state, session, &content));
    }
    let id = db::create_order(&state.db, &customer.customer, &lines, pickup.chosen, false).await?;
    tracing::info!(user = %user.id, order = %id, "took an order in the admin");
    session.set_text(FLASH_SUCCESS, "Order created");
    Ok(admin::with_session(
        &state,
        &session,
        admin::found(&show_path(id)),
    ))
}

/// A table of products under their producers, with a column for each of
/// `headings`, and in them a product's `counts`
fn products_table<K>(
    producers: &[db::Producer],
    products: &[db::ProductCounts<K>],
    headings: &[String],
    counts: impl Fn(&db::ProductCounts<K>) -> Vec<i64>,
) -> Markup {
    html! {
        div.table-responsive {
            table.whitespace-nowrap {
                thead {
                    tr {
                        th {}
                        @for heading in headings { th { (heading) } }
                    }
                }
                tbody {
                    @for producer in producers {
                        tr { th colspan=(headings.len() + 1) { (producer.name) } }
                        @for ordered in products.iter().filter(|p| p.product.producer_id == producer.id) {
                            tr {
                                td { (ordered.product.name) " (" (ordered.product.package) ")" }
                                @for count in counts(ordered) { td { (count) } }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// How many of each product are collected at each pickup point: a column
/// for each point with orders that year, for those without one if there
/// are any, and their total
fn products_by_point_table(
    points: &[db::PickupPoint],
    producers: &[db::Producer],
    products: &[db::ProductCounts<Option<uuid::Uuid>>],
) -> Markup {
    let columns: Vec<(Option<uuid::Uuid>, &str)> = points
        .iter()
        .map(|point| (Some(point.id), point.name.as_str()))
        .chain([(None, "Not chosen")])
        .filter(|(id, _)| products.iter().any(|p| p.counts.contains_key(id)))
        .collect();
    let mut headings: Vec<String> = columns.iter().map(|(_, name)| name.to_string()).collect();
    headings.push("Total".to_string());
    products_table(producers, products, &headings, |product| {
        let mut counts: Vec<i64> = columns
            .iter()
            .map(|(id, _)| product.counts.get(id).copied().unwrap_or(0))
            .collect();
        counts.push(counts.iter().sum());
        counts
    })
}

/// How many of each product were ordered: with pickup points, for each of
/// them in the year chosen, and then each year's, newest first
pub async fn ordered_products(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Response> {
    let (_, session) =
        match admin::require_permission(&state, &headers, &uri, Permission::SeeOrderedProducts)
            .await?
        {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
    let Some(filter) = Filter::parse(&params) else {
        return Ok(bad_request());
    };
    let years = db::order_years(&state.db).await?;
    let year = filter.year.unwrap_or(*years.end());
    let points = db::pickup_points(&state.db).await?;
    let (producers, products) = db::ordered_products(&state.db).await?;
    let newest_first: Vec<i32> = years.clone().rev().collect();
    let headings: Vec<String> = newest_first.iter().map(i32::to_string).collect();
    let content = html! {
        (admin::breadcrumb(&[
            Crumb::link("Home", admin::WELCOME),
            Crumb::text("All ordered products"),
        ]))
        @if !points.is_empty() {
            @let (producers, products) = db::products_by_point(&state.db, year).await?;
            h2 { "By pickup point" }
            form method="GET" action="/admin/OrderedProducts" { (year_select(years, year)) }
            @if products.is_empty() {
                p { "No orders." }
            } @else {
                (products_by_point_table(&points, &producers, &products))
            }
            h2 { "By year" }
        }
        (products_table(&producers, &products, &headings, |product| {
            newest_first
                .iter()
                .map(|year| product.counts.get(year).copied().unwrap_or(0))
                .collect()
        }))
    };
    Ok(admin::page(&state, session, &content))
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn params(query: &str) -> Vec<(String, String)> {
        query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                (key.to_string(), value.to_string())
            })
            .collect()
    }

    #[test]
    fn reads_the_query_as_ihp() {
        let filter = Filter::parse(&params("")).unwrap();
        assert_eq!(
            filter,
            Filter {
                year: None,
                q: String::new(),
                order_by: OrderBy::Name,
                descending: false,
                exclude: (false, false, false),
                at: AtPoint::Any,
            }
        );
        let filter = Filter::parse(&params(
            "year=2025&year=2026&ordering=price&orderDir=descending&excludePaid=on&excludeInvoiced=TRUE&excludeDelivered=yes&q=aalto",
        ))
        .unwrap();
        assert_eq!(filter.year, Some(2025));
        assert_eq!(filter.order_by, OrderBy::Price);
        assert!(filter.descending);
        assert_eq!(filter.exclude, (true, true, false));
        assert_eq!(filter.q, "aalto");
        assert_eq!(Filter::parse(&params("year=")).unwrap().year, None);
        assert_eq!(
            Filter::parse(&params("ordering=nonsense"))
                .unwrap()
                .order_by,
            OrderBy::Name
        );
        let at = |query: &str| Filter::parse(&params(query)).unwrap().at;
        assert_eq!(at("pickupPoint="), AtPoint::Any);
        assert_eq!(at("pickupPoint=none"), AtPoint::NotChosen);
        assert_eq!(
            at(&format!("pickupPoint={}", Uuid::nil())),
            AtPoint::Point(Uuid::nil())
        );
        for bad in ["year=abc", "year=+2025", "year=2025.0", "pickupPoint=turku"] {
            assert_eq!(Filter::parse(&params(bad)), None, "{bad}");
        }
    }

    fn order(first: &str, last: &str, billing: &str, price: i64, day: u32) -> ListedOrder {
        ListedOrder {
            id: Uuid::nil(),
            ordered_at: format!("2026-01-{day:02}T12:00:00Z")
                .parse::<Timestamp>()
                .unwrap()
                .into(),
            invoiced_at: None,
            paid_at: None,
            delivered_at: None,
            first_name: first.into(),
            last_name: last.into(),
            reverse_name: db::words(&[last, first]).to_lowercase(),
            billing_name: billing.into(),
            city: String::new(),
            pickup_point_id: None,
            price,
        }
    }

    fn names(orders: &[ListedOrder]) -> Vec<&str> {
        orders.iter().map(|o| o.first_name.as_str()).collect()
    }

    #[test]
    fn searches_and_sorts() {
        let all = || {
            vec![
                order("Äijä", "Öhman", "", 300, 3),
                order("Bertta", "Aalto", "Oliivi Oy", 100, 1),
                order("Eeva", "Aalto", "", 100, 2),
            ]
        };
        let filter = |query: &str| Filter::parse(&params(query)).unwrap();
        assert_eq!(
            names(&arrange(all(), &filter(""))),
            ["Bertta", "Eeva", "Äijä"]
        );
        assert_eq!(
            names(&arrange(all(), &filter("orderDir=descending"))),
            ["Äijä", "Eeva", "Bertta"]
        );
        // Ties keep their order, and descending reverses it
        assert_eq!(
            names(&arrange(all(), &filter("ordering=price"))),
            ["Bertta", "Eeva", "Äijä"]
        );
        assert_eq!(
            names(&arrange(
                all(),
                &filter("ordering=price&orderDir=descending")
            )),
            ["Äijä", "Eeva", "Bertta"]
        );
        assert_eq!(
            names(&arrange(all(), &filter("ordering=ordered at"))),
            ["Bertta", "Eeva", "Äijä"]
        );
        // The full name, the reversed name or the billing name, any case
        assert_eq!(names(&arrange(all(), &filter("q=  "))).len(), 3);
        assert_eq!(names(&arrange(all(), &filter("q= ÖHMAN "))), ["Äijä"]);
        assert_eq!(names(&arrange(all(), &filter("q=aalto eeva"))), ["Eeva"]);
        assert_eq!(names(&arrange(all(), &filter("q=eeva aalto"))), ["Eeva"]);
        assert_eq!(names(&arrange(all(), &filter("q=oliivi"))), ["Bertta"]);
        // Or the city, also a part of it
        let mut cities = all();
        cities[0].city = "Hyvinkää".into();
        cities[2].city = "Espoo".into();
        assert_eq!(
            names(&arrange(cities.clone(), &filter("q= HYVINKÄÄ"))),
            ["Äijä"]
        );
        assert_eq!(names(&arrange(cities, &filter("q=espo"))), ["Eeva"]);
    }

    #[test]
    fn reads_the_order_id_and_the_page_to_go_back_to() {
        let id = "d6af84db-3cf4-4445-8003-061c3bd99dc3";
        assert_eq!(
            order_id(&params(&format!("orderId={id}"))),
            Some(id.parse().unwrap())
        );
        assert_eq!(order_id(&params("orderId=xyz")), None);
        assert_eq!(order_id(&params("")), None);
        let referer = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(axum::http::header::REFERER, value.parse().unwrap());
            referer_path(&headers)
        };
        assert_eq!(
            referer("https://tilaus.example.fi/admin/Orders?year=2025&q=aalto").as_deref(),
            Some("/admin/Orders?year=2025&q=aalto")
        );
        // Another site's address goes to that path here
        assert_eq!(
            referer("https://evil.example/admin/Orders").as_deref(),
            Some("/admin/Orders")
        );
        assert_eq!(
            referer("/admin/ShowOrder?orderId=1").as_deref(),
            Some("/admin/ShowOrder?orderId=1")
        );
        assert_eq!(referer("nonsense"), None);
    }

    #[test]
    fn times_as_ihp_writes_them() {
        let at = |text: &str| date_time(text.parse::<Timestamp>().unwrap()).into_string();
        assert_eq!(
            at("2026-03-01T07:00:00Z"),
            r#"<time class="date-time" datetime="2026-03-01T07:00:00Z">01.03.2026, 07:00</time>"#
        );
        assert_eq!(
            at("2025-12-03T09:30:00.123456Z"),
            r#"<time class="date-time" datetime="2025-12-03T09:30:00.123456Z">03.12.2025, 09:30</time>"#
        );
        assert!(at("2025-03-04T10:11:12.5Z").contains(r#"datetime="2025-03-04T10:11:12.5Z""#));
    }
}
