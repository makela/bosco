//! The admin's pickup points, where customers collect their orders: the
//! list, and the forms to add one, edit one and delete one without orders.
//! A point with orders is closed instead: it leaves the order form but
//! stays on its orders. Admins only.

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
        @if !points.is_empty() {
            div.table-responsive {
                table.table {
                    thead { tr { th { "Name" } th { "Open" } } }
                    tbody {
                        @for point in &points {
                            tr {
                                td { a href=(path("Edit", point.id)) { (point.name) } }
                                td { (check_mark(point.enabled)) }
                            }
                        }
                    }
                }
            }
        }
    };
    Ok(admin::page(&state, session, &content))
}

/// The page of the form for a new point or an existing one, with what to
/// fix in the name, if anything
fn form_page(point: &PickupPoint, error: Option<&str>) -> Markup {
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
    Ok(admin::page(&state, session, &form_page(&blank(), None)))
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
    Ok(admin::page(&state, session, &form_page(&point, None)))
}

type Fields = std::result::Result<Form<Vec<(String, String)>>, FormRejection>;

/// The form's fields over what the point was
fn filled(mut point: PickupPoint, form: Fields) -> PickupPoint {
    let fields = form.map(|Form(fields)| fields).unwrap_or_default();
    if let Some(name) = get(&fields, "name") {
        point.name = name.trim().to_string();
    }
    if let Some(details) = get(&fields, "details") {
        point.details = details.trim().to_string();
    }
    if let Some(enabled) = get(&fields, "enabled") {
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
    let point = filled(blank(), form);
    if point.name.is_empty() {
        let content = form_page(&point, Some(NAME_REQUIRED));
        return Ok(admin::page(&state, session, &content));
    }
    let id = db::create_pickup_point(&state.db, &point).await?;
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
    let point = filled(before, form);
    if point.name.is_empty() {
        let content = form_page(&point, Some(NAME_REQUIRED));
        return Ok(admin::page(&state, session, &content));
    }
    db::update_pickup_point(&state.db, &point).await?;
    tracing::info!(pickup_point = %point.id, "changed a pickup point");
    Ok(to_list(&state, session, "Pickup point updated"))
}

/// Deletes a point, unless it has orders, also cancelled ones: then it's
/// closed instead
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
    if !db::delete_pickup_point(&state.db, point.id).await? {
        session.set_text(
            FLASH_ERROR,
            &format!(
                "Pickup point “{}” cannot be deleted because it has orders. Close it instead.",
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
