//! The admin's pickup points, where customers collect their orders: the
//! list, and the forms to add one, edit one and delete one without orders.
//! A point with orders is closed instead: it leaves the order form but
//! stays on its orders. Admins only.
//!
//! A point's deliverers see and deliver its orders, and no others; while no
//! point has any, every deliverer sees all orders (`db::delivers`).

use std::sync::Arc;

use axum::extract::rejection::FormRejection;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};
use uuid::Uuid;

use crate::admin::{self, Crumb};
use crate::admin_forms::{Field, get, is_on, submit};
use crate::admin_producers::{check_mark, id_param};
use crate::db::{self, PickupPoint};
use crate::permission::Permission;
use crate::session::{FLASH_ERROR, FLASH_SUCCESS, Session};
use crate::{AppState, Params, Result};

const LIST: &str = "/admin/PickupPoints";

fn path(action: &str, id: Uuid) -> String {
    format!("/admin/{action}PickupPoint?pickupPointId={id}")
}

/// A new point, before anything is filled in
fn blank() -> PickupPoint {
    PickupPoint {
        id: Uuid::nil(),
        name: String::new(),
        details: String::new(),
        enabled: true,
    }
}

async fn require(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<std::result::Result<Session, Response>> {
    Ok(
        admin::require_permission(state, headers, uri, Permission::ManageShop)
            .await?
            .map(|(_, session)| session),
    )
}

/// The point the address is about, for an admin; or the response
async fn find(
    state: &Arc<AppState>,
    headers: &HeaderMap,
    uri: &Uri,
    params: &[(String, String)],
) -> Result<std::result::Result<(PickupPoint, Session), Response>> {
    let Some(id) = id_param(params, "pickupPointId") else {
        return Ok(Err(StatusCode::BAD_REQUEST.into_response()));
    };
    let session = match require(state, headers, uri).await? {
        Ok(session) => session,
        Err(response) => return Ok(Err(response)),
    };
    match db::pickup_point(&state.db, id).await? {
        Some(point) => Ok(Ok((point, session))),
        None => Ok(Err(
            crate::not_found(State(state.clone()), headers.clone()).await
        )),
    }
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response> {
    let session = match require(&state, &headers, &uri).await? {
        Ok(session) => session,
        Err(response) => return Ok(response),
    };
    let points = db::pickup_points(&state.db).await?;
    let logins = db::deliverers(&state.db).await?;
    let assigned = db::point_deliverers(&state.db).await?;
    let emails = |point: Uuid| {
        let emails: Vec<&str> = logins
            .iter()
            .filter(|(user, _)| assigned.contains(&(point, *user)))
            .map(|(_, email)| email.as_str())
            .collect();
        emails.join(", ")
    };
    let content = html! {
        (admin::breadcrumb(&[
            Crumb::link("Home", admin::WELCOME),
            Crumb::text("Pickup points"),
            Crumb::link("New", "/admin/NewPickupPoint"),
        ]))
        p {
            "Where customers collect their orders. They choose one of the open points on the "
            "order form. With one open it's only shown, and with none the form doesn't ask."
        }
        p { (WHO_SEES) }
        @if !points.is_empty() {
            div.table-responsive {
                table.table {
                    thead { tr { th { "Name" } th { "Open" } th { "Deliverers" } } }
                    tbody {
                        @for point in &points {
                            tr {
                                td { a href=(path("Edit", point.id)) { (point.name) } }
                                td { (check_mark(point.enabled)) }
                                td { (emails(point.id)) }
                            }
                        }
                    }
                }
            }
        }
    };
    Ok(admin::page(&state, session, &content))
}

/// What assigning deliverers does, on the list and the form
const WHO_SEES: &str = "A deliverer sees and delivers only the orders of their own pickup points, and without a point none. While no point has a deliverer, every deliverer sees all orders.";

/// The deliverers to tick: every login that is one, its email, and whether
/// it's ticked
type Deliverers = Vec<(Uuid, String, bool)>;

/// The deliverers, with `ticked` those ticked
async fn deliverers(state: &AppState, ticked: &[Uuid]) -> Result<Deliverers> {
    let logins = db::deliverers(&state.db).await?;
    Ok(logins
        .into_iter()
        .map(|(id, email)| (id, email, ticked.contains(&id)))
        .collect())
}

/// Those of a point now
async fn assigned(state: &AppState, point: Uuid) -> Result<Vec<Uuid>> {
    let all = db::point_deliverers(&state.db).await?;
    Ok(all
        .into_iter()
        .filter(|(id, _)| *id == point)
        .map(|(_, user)| user)
        .collect())
}

/// A box to tick for each deliverer. The hidden field tells that the boxes
/// were in the form, as unticked ones aren't sent.
fn deliverer_boxes(deliverers: &Deliverers) -> Markup {
    html! {
        div #deliverers class="my-6" {
            p class="font-medium text-gray-700 !px-0" { "Deliverers" }
            input type="hidden" name="deliverers" value="on";
            @for (id, email, ticked) in deliverers {
                div {
                    label {
                        input type="checkbox" name="deliverer" value=(id) checked[*ticked];
                        (email)
                    }
                }
            }
            @if deliverers.is_empty() {
                p { "There are no logins with the deliverer role." }
            }
            p class="text-gray-600 text-sm italic" { (WHO_SEES) }
        }
    }
}

/// The page of the form for a new point or an existing one, with what to
/// fix in the name, if anything
fn form_page(point: &PickupPoint, deliverers: &Deliverers, error: Option<&str>) -> Markup {
    let editing = !point.id.is_nil();
    let delete = path("Delete", point.id);
    let mut crumbs = vec![
        Crumb::link("Home", admin::WELCOME),
        Crumb::link("Pickup points", LIST),
    ];
    if editing {
        crumbs.push(Crumb::text("Edit"));
        crumbs.push(Crumb::text(
            html! { a href=(delete) class="js-delete back-button" { "Delete" } },
        ));
    } else {
        crumbs.push(Crumb::text("New"));
    }
    let action = if editing {
        path("Update", point.id)
    } else {
        "/admin/CreatePickupPoint".to_string()
    };
    let enabled = if point.enabled { "on" } else { "off" };
    html! {
        (admin::breadcrumb(&crumbs))
        form method="POST" action=(action) {
            (Field::new("pickupPoint", "name", "Name", &point.name)
                .required().autofocus().error(error).help("E.g. the city").text())
            (Field::new("pickupPoint", "details", "Details", &point.details)
                .help("The address and instructions, as customers see them on the order form, the invoice and its email")
                .textarea())
            (Field::new("pickupPoint", "enabled", "Open: can be chosen on the order form", enabled).checkbox())
            (deliverer_boxes(deliverers))
            (submit(if editing { "Save" } else { "Create pickup point" }))
        }
    }
}

pub async fn new(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response> {
    let session = match require(&state, &headers, &uri).await? {
        Ok(session) => session,
        Err(response) => return Ok(response),
    };
    let content = form_page(&blank(), &deliverers(&state, &[]).await?, None);
    Ok(admin::page(&state, session, &content))
}

pub async fn edit(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Response> {
    let (point, session) = match find(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let deliverers = deliverers(&state, &assigned(&state, point.id).await?).await?;
    let content = form_page(&point, &deliverers, None);
    Ok(admin::page(&state, session, &content))
}

type Fields = std::result::Result<Form<Vec<(String, String)>>, FormRejection>;

/// The deliverers ticked; None when the form didn't have them
fn ticked(fields: &[(String, String)]) -> Option<Vec<Uuid>> {
    get(fields, "deliverers")?;
    Some(
        fields
            .iter()
            .filter(|(name, _)| name == "deliverer")
            .filter_map(|(_, id)| Uuid::parse_str(id).ok())
            .collect(),
    )
}

/// The form's fields over what the point was
fn filled(mut point: PickupPoint, fields: &[(String, String)]) -> PickupPoint {
    if let Some(name) = get(fields, "name") {
        point.name = name.trim().to_string();
    }
    if let Some(details) = get(fields, "details") {
        point.details = details.trim().to_string();
    }
    if let Some(enabled) = get(fields, "enabled") {
        point.enabled = is_on(enabled);
    }
    point
}

/// Back to the list with a notice
fn to_list(state: &AppState, mut session: Session, notice: &str) -> Response {
    session.set_text(FLASH_SUCCESS, notice);
    admin::with_session(state, &session, admin::found(LIST))
}

const NAME_REQUIRED: &str = "This field cannot be empty";

pub async fn create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    form: Fields,
) -> Result<Response> {
    let session = match require(&state, &headers, &uri).await? {
        Ok(session) => session,
        Err(response) => return Ok(response),
    };
    if state.site.demo {
        return Ok(admin::refused_on_demo(
            &state,
            session,
            "/admin/PickupPoints",
        ));
    }
    let fields = form.map(|Form(fields)| fields).unwrap_or_default();
    let point = filled(blank(), &fields);
    let ticked = ticked(&fields).unwrap_or_default();
    if point.name.is_empty() {
        let deliverers = deliverers(&state, &ticked).await?;
        let content = form_page(&point, &deliverers, Some(NAME_REQUIRED));
        return Ok(admin::page(&state, session, &content));
    }
    let id = db::create_pickup_point(&state.db, &point).await?;
    db::set_point_deliverers(&state.db, id, &ticked).await?;
    tracing::info!(pickup_point = %id, "added a pickup point");
    Ok(to_list(&state, session, "Pickup point created"))
}

pub async fn update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
    form: Fields,
) -> Result<Response> {
    let (before, session) = match find(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    if state.site.demo {
        return Ok(admin::refused_on_demo(
            &state,
            session,
            "/admin/PickupPoints",
        ));
    }
    let fields = form.map(|Form(fields)| fields).unwrap_or_default();
    let point = filled(before, &fields);
    let ticked = match ticked(&fields) {
        Some(ticked) => ticked,
        None => assigned(&state, point.id).await?,
    };
    if point.name.is_empty() {
        let deliverers = deliverers(&state, &ticked).await?;
        let content = form_page(&point, &deliverers, Some(NAME_REQUIRED));
        return Ok(admin::page(&state, session, &content));
    }
    db::update_pickup_point(&state.db, &point).await?;
    db::set_point_deliverers(&state.db, point.id, &ticked).await?;
    tracing::info!(pickup_point = %point.id, "changed a pickup point");
    Ok(to_list(&state, session, "Pickup point updated"))
}

/// Deletes a point, unless it has orders, also cancelled ones, or a letter
/// is to those who ordered there: then it's closed instead
pub async fn delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Response> {
    let (point, mut session) = match find(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    if state.site.demo {
        return Ok(admin::refused_on_demo(
            &state,
            session,
            "/admin/PickupPoints",
        ));
    }
    if !db::delete_pickup_point(&state.db, point.id).await? {
        session.set_text(
            FLASH_ERROR,
            &format!(
                "Pickup point “{}” cannot be deleted because it has orders or letters. Close it instead.",
                point.name
            ),
        );
        return Ok(admin::with_session(
            &state,
            &session,
            admin::found(&path("Edit", point.id)),
        ));
    }
    tracing::info!(pickup_point = %point.id, "deleted a pickup point");
    Ok(to_list(&state, session, "Pickup point deleted"))
}

/// The edit page's js-delete link's POST with `_method=DELETE`
pub async fn delete_by_post(
    state: State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    query: Query<Vec<(String, String)>>,
    form: std::result::Result<Form<Params>, FormRejection>,
) -> Result<Response> {
    if !admin::is_delete(form) {
        return Ok(StatusCode::METHOD_NOT_ALLOWED.into_response());
    }
    delete(state, headers, uri, query).await
}
