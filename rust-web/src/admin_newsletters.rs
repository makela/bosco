//! The admin's newsletters: drafts, written like the welcome message
//! (Markdown, pictures, a preview), tried on one's own address, and sent to
//! every reader; then how the sending goes. The worker sends the emails. A
//! sent newsletter stays as it was: it can only be copied into a new draft.

use std::sync::Arc;

use axum::extract::rejection::FormRejection;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete as delete_, get, post};
use jiff_sqlx::Timestamp;
use maud::{Markup, html};
use uuid::Uuid;

use crate::admin::{self, Crumb};
use crate::admin_orders::date_time;
use crate::db::AdminUser;
use crate::newsletters::{self, Newsletter, Progress};
use crate::permission::Permission;
use crate::session::{FLASH_ERROR, FLASH_SUCCESS, Session};
use crate::views::markdown;
use crate::{AppState, Result};

pub const LIST: &str = "/admin/Newsletters";
const NEW: &str = "/admin/NewNewsletter";
const CREATE: &str = "/admin/CreateNewsletter";

type Params = Vec<(String, String)>;
type Fields = std::result::Result<Form<Params>, FormRejection>;

const DEMO_REFUSAL: &str = "The demo sends no emails, and its newsletters can't be changed";
const ALREADY_SENT: &str = "The newsletter has been sent, so it can't be changed any more";

fn path(action: &str, id: Uuid) -> String {
    format!("/admin/{action}Newsletter?newsletterId={id}")
}

fn value<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// A user who may send newsletters, with the session
async fn require(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<std::result::Result<(AdminUser, Session), Response>> {
    admin::require_permission(state, headers, uri, Permission::SendNewsletters).await
}

/// As `require`, for what a demo refuses: everything but looking. Back to
/// the newsletter's page, or the list.
async fn require_change(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<std::result::Result<(AdminUser, Session), Response>> {
    let (user, mut session) = match require(state, headers, uri).await? {
        Ok(found) => found,
        Err(response) => return Ok(Err(response)),
    };
    if state.site.demo {
        session.set_text(FLASH_ERROR, DEMO_REFUSAL);
        let id = crate::query::items(uri.query())
            .into_iter()
            .find(|(key, _)| key == "newsletterId")
            .and_then(|(_, id)| Uuid::parse_str(&id?).ok());
        let back = id.map_or_else(|| LIST.to_string(), |id| path("Show", id));
        return Ok(Err(admin::with_session(
            state,
            &session,
            admin::found(&back),
        )));
    }
    Ok(Ok((user, session)))
}

/// The newsletter of the address, or the response when there's none
async fn find(
    state: &Arc<AppState>,
    headers: &HeaderMap,
    params: &[(String, String)],
) -> Result<std::result::Result<Newsletter, Response>> {
    let Some(id) = value(params, "newsletterId").and_then(|id| Uuid::parse_str(id).ok()) else {
        return Ok(Err(StatusCode::BAD_REQUEST.into_response()));
    };
    match newsletters::find(&state.db, id).await? {
        Some(newsletter) => Ok(Ok(newsletter)),
        None => Ok(Err(
            crate::not_found(State(state.clone()), headers.clone()).await
        )),
    }
}

/// A newsletter to change, with the user and session
async fn find_to_change(
    state: &Arc<AppState>,
    headers: &HeaderMap,
    uri: &Uri,
    params: &[(String, String)],
) -> Result<std::result::Result<(Newsletter, AdminUser, Session), Response>> {
    let (user, session) = match require_change(state, headers, uri).await? {
        Ok(found) => found,
        Err(response) => return Ok(Err(response)),
    };
    Ok(find(state, headers, params)
        .await?
        .map(|newsletter| (newsletter, user, session)))
}

/// To `address`, saying `message` there
fn go(
    state: &AppState,
    mut session: Session,
    kind: &'static [u8],
    message: &str,
    address: &str,
) -> Response {
    session.set_text(kind, message);
    admin::with_session(state, &session, admin::found(address))
}

async fn list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response> {
    let (_, session) = match require(&state, &headers, &uri).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let all = newsletters::all(&state.db).await?;
    let readers = newsletters::reader_count(&state.db).await?;
    let mut crumbs = vec![
        Crumb::link("Home", admin::WELCOME),
        Crumb::text("Newsletters"),
    ];
    if !state.site.demo {
        crumbs.push(Crumb::link("New", NEW));
    }
    let content = html! {
        (admin::breadcrumb(&crumbs))
        p class="my-4" { "The newsletter has " (people(readers)) "." }
        div.table-responsive {
            table.table {
                thead { tr { th { "Subject" } th { "Sent" } } }
                tbody {
                    @for newsletter in &all {
                        tr {
                            td class="!whitespace-normal wrap-anywhere" {
                                a href=(path("Show", newsletter.id)) { (newsletter.subject) }
                            }
                            td {
                                @match newsletter.sent_at {
                                    Some(at) => { (date_time(at)) @if newsletter.stopped_at.is_some() { " (stopped)" } }
                                    None => "draft",
                                }
                            }
                        }
                    }
                }
            }
        }
    };
    Ok(admin::page(&state, session, &content))
}

/// "1 reader", "143 readers"
fn people(count: usize) -> String {
    format!("{count} reader{}", if count == 1 { "" } else { "s" })
}

/// The form of a draft, with what is wrong with it
fn form(action: &str, subject: &str, text: &str, checked: bool, button: &str) -> Markup {
    let no_subject = checked && subject.trim().is_empty();
    let no_text = checked && text.trim().is_empty();
    let field = |wrong: bool| {
        let class =
            "focus:ring-blue-500 focus:border-blue-500 block w-full border-gray-500 rounded-md";
        if wrong {
            format!("{class} is-invalid")
        } else {
            class.to_string()
        }
    };
    html! {
        form method="POST" action=(action) class="edit-form" {
            div class="flex flex-col my-6 space-y-2" {
                label class="font-medium text-gray-700" for="newsletter_subject" { "Subject" }
                input type="text" name="subject" id="newsletter_subject" required maxlength="200"
                    value=(subject) class=(field(no_subject))
                    aria-invalid=[no_subject.then_some("true")]
                    aria-describedby=[no_subject.then_some("newsletter_subject_error")]
                    autofocus[no_subject];
                @if no_subject {
                    div.invalid-feedback #newsletter_subject_error { "Write a subject" }
                }
            }
            div class="flex flex-col my-6 space-y-2" {
                label class="font-medium text-gray-700" for="newsletter_text" { "Text" }
                textarea name="text" id="newsletter_text" required class=(field(no_text))
                    aria-invalid=[no_text.then_some("true")]
                    aria-describedby=[no_text.then_some("newsletter_text_error")]
                    autofocus[no_text && !no_subject] { (text) }
                @if no_text {
                    div.invalid-feedback #newsletter_text_error { "Write the text" }
                }
                p class="text-gray-600 text-sm" { "The unsubscribe link is added to the end of every email." }
            }
            (crate::admin_texts::picture_tools())
            button class="bg-blue-600 hover:bg-blue-700 text-white font-bold py-2 px-4 rounded" type="submit" { (button) }
        }
    }
}

fn new_page(subject: &str, text: &str, checked: bool) -> Markup {
    html! {
        (admin::breadcrumb(&[
            Crumb::link("Home", admin::WELCOME),
            Crumb::link("Newsletters", LIST),
            Crumb::text("New"),
        ]))
        (form(CREATE, subject, text, checked, "Save the draft"))
    }
}

async fn new(State(state): State<Arc<AppState>>, headers: HeaderMap, uri: Uri) -> Result<Response> {
    let (_, session) = match require_change(&state, &headers, &uri).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    Ok(admin::page(&state, session, &new_page("", "", false)))
}

/// The form's subject, on one line as a header's, and text
fn fields(form: Fields) -> (String, String) {
    let fields = form.map(|Form(fields)| fields).unwrap_or_default();
    let get = |name| value(&fields, name).unwrap_or_default();
    (
        get("subject")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        get("text").to_string(),
    )
}

fn complete(subject: &str, text: &str) -> bool {
    !subject.trim().is_empty() && !text.trim().is_empty()
}

async fn create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    form: Fields,
) -> Result<Response> {
    let (user, session) = match require_change(&state, &headers, &uri).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let (subject, text) = fields(form);
    if !complete(&subject, &text) {
        return Ok(admin::page(
            &state,
            session,
            &new_page(&subject, &text, true),
        ));
    }
    let id = newsletters::create(&state.db, &subject, &text).await?;
    tracing::info!(newsletter = %id, user = %user.id, "wrote a newsletter");
    Ok(go(
        &state,
        session,
        FLASH_SUCCESS,
        "Draft saved",
        &path("Show", id),
    ))
}

fn edit_page(newsletter: &Newsletter, subject: &str, text: &str, checked: bool) -> Markup {
    let show = path("Show", newsletter.id);
    html! {
        (admin::breadcrumb(&[
            Crumb::link("Home", admin::WELCOME),
            Crumb::link("Newsletters", LIST),
            Crumb::link(&newsletter.subject, &show),
            Crumb::text("Edit"),
            // The js-delete link asks first, then sends the DELETE
            Crumb::text(html! {
                a href=(path("Delete", newsletter.id)) class="js-delete back-button" { "Delete" }
            }),
        ]))
        (form(&path("Update", newsletter.id), subject, text, checked, "Save the draft"))
    }
}

async fn edit(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
) -> Result<Response> {
    let (newsletter, _, session) = match find_to_change(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let n = &newsletter;
    if n.sent_at.is_some() {
        let show = path("Show", n.id);
        return Ok(go(&state, session, FLASH_ERROR, ALREADY_SENT, &show));
    }
    let content = edit_page(n, &n.subject, &n.text, false);
    Ok(admin::page(&state, session, &content))
}

async fn update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
    form: Fields,
) -> Result<Response> {
    let (newsletter, user, session) = match find_to_change(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let id = newsletter.id;
    let (subject, text) = fields(form);
    if !complete(&subject, &text) {
        let content = edit_page(&newsletter, &subject, &text, true);
        return Ok(admin::page(&state, session, &content));
    }
    let (kind, message) = if newsletters::update(&state.db, id, &subject, &text).await? {
        tracing::info!(newsletter = %id, user = %user.id, "changed a newsletter");
        (FLASH_SUCCESS, "Draft saved")
    } else {
        (FLASH_ERROR, ALREADY_SENT)
    };
    Ok(go(&state, session, kind, message, &path("Show", id)))
}

async fn delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
) -> Result<Response> {
    let (newsletter, user, session) = match find_to_change(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let id = newsletter.id;
    if !newsletters::delete(&state.db, id).await? {
        let show = path("Show", id);
        return Ok(go(&state, session, FLASH_ERROR, ALREADY_SENT, &show));
    }
    tracing::info!(newsletter = %id, user = %user.id, "deleted a newsletter's draft");
    Ok(go(&state, session, FLASH_SUCCESS, "Draft deleted", LIST))
}

/// The js-delete link's POST with `_method=DELETE`
async fn delete_by_post(
    state: State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    params: Query<Params>,
    form: std::result::Result<Form<crate::Params>, FormRejection>,
) -> Result<Response> {
    if !admin::is_delete(form) {
        return Ok(StatusCode::METHOD_NOT_ALLOWED.into_response());
    }
    delete(state, headers, uri, params).await
}

/// A form with only a button
fn button(action: &str, id: Uuid, label: &str) -> Markup {
    html! {
        form method="POST" action=(path(action, id)) {
            input type="submit" class="btn-small" value=(label);
        }
    }
}

fn email_link(id: Uuid) -> Markup {
    html! { a class="btn-small" href=(path("Email", id)) { "See the email" } }
}

/// The site sends no emails (a test site)
fn emails_off(state: &AppState) -> Markup {
    html! {
        @if !state.emails_enabled {
            p class="my-4" { strong { "Emails are off on this site: nothing is really sent." } }
        }
    }
}

async fn show(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
) -> Result<Response> {
    let (user, session) = match require(&state, &headers, &uri).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let newsletter = match find(&state, &headers, &params).await? {
        Ok(newsletter) => newsletter,
        Err(response) => return Ok(response),
    };
    let id = newsletter.id;
    let demo = state.site.demo;
    let test = newsletters::latest_test(&state.db, id).await?;
    let sending = match newsletter.sent_at {
        Some(_) => Some(sending(&state, &newsletter).await?),
        None => None,
    };
    let edit = path("Edit", id);
    let mut crumbs = vec![
        Crumb::link("Home", admin::WELCOME),
        Crumb::link("Newsletters", LIST),
        Crumb::text(&newsletter.subject),
    ];
    if newsletter.sent_at.is_none() && !demo {
        crumbs.push(Crumb::link("Edit", &edit));
    }
    let content = html! {
        (admin::breadcrumb(&crumbs))
        (emails_off(&state))
        @if let Some(sending) = sending {
            (sending)
        } @else {
            @if let Some(test) = &test {
                p class="my-4" {
                    "A test to " (test.email) ", asked for " (date_time(test.created_at)) ": "
                    @match (test.sent_at, &test.last_error) {
                        (Some(_), _) => "sent",
                        (None, Some(error)) => { "failed: " (error) }
                        (None, None) => "waiting, reload this page in a moment",
                    }
                }
            }
            div.order-steps {
                (email_link(id))
                (button("Test", id, &format!("Send a test to {}", user.email)))
                a class="btn-small" href=(path("Send", id)) { "Send to the readers…" }
            }
        }
        h1 class="mt-8 clear-both" { (newsletter.subject) }
        (markdown(&newsletter.text))
    };
    Ok(admin::page(&state, session, &content))
}

/// How a sent newsletter's sending goes, and what can be done about it
async fn sending(state: &AppState, newsletter: &Newsletter) -> Result<Markup> {
    let id = newsletter.id;
    let Progress {
        sent,
        waiting,
        failed,
        left_through,
    } = newsletters::progress(&state.db, id).await?;
    let failures = newsletters::failures(&state.db, id).await?;
    let stopped = newsletter.stopped_at.is_some();
    Ok(html! {
        p class="my-4" {
            @if let Some(at) = newsletter.sent_at { "Sending started " (date_time(at)) ". " }
            @if let Some(at) = newsletter.stopped_at { strong { "Stopped " (date_time(at)) "." } }
            @else if waiting > 0 { "The emails go out slowly, one at a time. Reload this page to see how it goes." }
            @else { "All done." }
        }
        table class="mb-4" {
            @for (label, count) in [
                ("Sent", sent),
                (if stopped { "Not sent, as it was stopped" } else { "Waiting" }, waiting),
                ("Failed", failed),
                ("Left the newsletter through it", left_through),
            ] {
                tr {
                    th class="text-left font-normal text-gray-600 pr-4" { (label) }
                    td { (count) }
                }
            }
        }
        div.order-steps {
            (email_link(id))
            @if waiting > 0 && stopped { (button("Resume", id, "Go on sending")) }
            @if waiting > 0 && !stopped { (button("Stop", id, "Stop sending")) }
            @if failed > 0 && !failures.is_empty() { (button("Retry", id, "Try the failed ones again")) }
            (button("Copy", id, "Copy into a new draft"))
        }
        @if !failures.is_empty() {
            h2 class="text-lg font-semibold mt-6 mb-2" { "Not delivered" }
            p {
                "Each is tried " (newsletters::MAX_ATTEMPTS) " times, "
                (newsletters::RETRY_MINUTES) " minutes apart."
            }
            table class="mb-4" {
                @for failure in &failures {
                    tr {
                        th class="text-left font-normal pr-4 align-top wrap-anywhere" { (failure.email) }
                        td class="!whitespace-normal wrap-anywhere text-gray-600" { (failure.last_error.as_deref().unwrap_or_default()) }
                    }
                }
            }
        }
    })
}

/// The email as its reader gets it. In a frame of its own, so that the site's
/// stylesheet doesn't change it, and where its links do nothing: the
/// unsubscribe link has no one's code.
async fn email(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
) -> Result<Response> {
    let (_, session) = match require(&state, &headers, &uri).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let newsletter = match find(&state, &headers, &params).await? {
        Ok(newsletter) => newsletter,
        Err(response) => return Ok(response),
    };
    let site = &state.site;
    let base = site.base_url.as_deref().unwrap_or_default();
    let (plain, email) = crate::mail::newsletter(site.locale, base, Uuid::nil(), &newsletter.text);
    let document = format!(
        "<!DOCTYPE html><meta charset=\"utf-8\"><base target=\"_blank\">\
         <body style=\"margin: 16px; font-family: sans-serif\">{email}"
    );
    let show = path("Show", newsletter.id);
    let content = html! {
        (admin::breadcrumb(&[
            Crumb::link("Home", admin::WELCOME),
            Crumb::link("Newsletters", LIST),
            Crumb::link(&newsletter.subject, &show),
            Crumb::text("The email"),
        ]))
        p class="my-4" { "Subject: " strong { (newsletter.subject) } }
        iframe class="email-view" title="The email" sandbox="" srcdoc=(document) {}
        p class="my-4 text-gray-600 text-sm" {
            "Mail programs differ a little in how they show it. The links do nothing here; in the email, each reader has an unsubscribe link of their own."
        }
        h2 class="text-lg font-semibold mt-6 mb-2" { "As plain text" }
        p { "For mail programs that don't show formatted emails:" }
        pre class="my-4 px-4 text-sm whitespace-pre-wrap wrap-anywhere" { (plain) }
    };
    Ok(admin::page(&state, session, &content))
}

/// Emails the draft to the one who asks
async fn test(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
) -> Result<Response> {
    let (newsletter, user, session) = match find_to_change(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    newsletters::queue_test(&state.db, newsletter.id, &user.email).await?;
    tracing::info!(newsletter = %newsletter.id, user = %user.id, "queued a newsletter's test");
    let message = format!("A test is on its way to {}", user.email);
    let show = path("Show", newsletter.id);
    Ok(go(&state, session, FLASH_SUCCESS, &message, &show))
}

/// The last look before sending: to how many, and what
async fn confirm(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
) -> Result<Response> {
    // A demo shows this page too, and refuses its button
    let (_, session) = match require(&state, &headers, &uri).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let newsletter = match find(&state, &headers, &params).await? {
        Ok(newsletter) => newsletter,
        Err(response) => return Ok(response),
    };
    let show = path("Show", newsletter.id);
    if newsletter.sent_at.is_some() {
        return Ok(go(&state, session, FLASH_ERROR, ALREADY_SENT, &show));
    }
    let readers = newsletters::reader_count(&state.db).await?;
    let content = html! {
        (admin::breadcrumb(&[
            Crumb::link("Home", admin::WELCOME),
            Crumb::link("Newsletters", LIST),
            Crumb::link(&newsletter.subject, &show),
            Crumb::text("Send"),
        ]))
        (emails_off(&state))
        @if readers == 0 {
            p { "The newsletter has no readers yet." }
        } @else {
            p class="my-4" {
                "Send “" (newsletter.subject) "” to " strong { (people(readers)) } "? "
                "It can't be changed after that."
            }
            form method="POST" action=(path("Send", newsletter.id)) {
                // What is sent is what is shown here: see newsletters::start
                input type="hidden" name="seen" value=(newsletter.last_modified_at.to_jiff().as_microsecond());
                button class="bg-blue-600 hover:bg-blue-700 text-white font-bold py-2 px-4 rounded" type="submit" {
                    "Send to " (people(readers))
                }
            }
        }
        h1 class="mt-8 clear-both" { (newsletter.subject) }
        (markdown(&newsletter.text))
    };
    Ok(admin::page(&state, session, &content))
}

async fn start(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
    form: Fields,
) -> Result<Response> {
    let (newsletter, user, session) = match find_to_change(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let fields = form.map(|Form(fields)| fields).unwrap_or_default();
    let Some(seen) = value(&fields, "seen")
        .and_then(|micros| micros.parse().ok())
        .and_then(|micros| jiff::Timestamp::from_microsecond(micros).ok())
        .map(Timestamp::from)
    else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let id = newsletter.id;
    let show = path("Show", id);
    Ok(
        match newsletters::start(&state.db, id, user.id, seen).await? {
            Some(count) => {
                tracing::info!(newsletter = %id, user = %user.id, count, "started sending a newsletter");
                let message = format!("On its way to {}", people(count));
                go(&state, session, FLASH_SUCCESS, &message, &show)
            }
            None if newsletter.sent_at.is_some() => {
                go(&state, session, FLASH_ERROR, "It was sent already", &show)
            }
            None => {
                let message = "Not sent: the draft was changed meanwhile. Look at it again.";
                go(&state, session, FLASH_ERROR, message, &show)
            }
        },
    )
}

/// The buttons of a newsletter being sent
async fn stop(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
) -> Result<Response> {
    let (newsletter, user, session) = match find_to_change(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    newsletters::stop(&state.db, newsletter.id).await?;
    tracing::info!(newsletter = %newsletter.id, user = %user.id, "stopped sending a newsletter");
    let show = path("Show", newsletter.id);
    Ok(go(&state, session, FLASH_SUCCESS, "Sending stopped", &show))
}

async fn resume(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
) -> Result<Response> {
    let (newsletter, user, session) = match find_to_change(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    newsletters::resume(&state.db, newsletter.id).await?;
    tracing::info!(newsletter = %newsletter.id, user = %user.id, "went on sending a newsletter");
    let show = path("Show", newsletter.id);
    Ok(go(&state, session, FLASH_SUCCESS, "Sending goes on", &show))
}

async fn retry(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
) -> Result<Response> {
    let (newsletter, user, session) = match find_to_change(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    newsletters::retry_failed(&state.db, newsletter.id).await?;
    tracing::info!(newsletter = %newsletter.id, user = %user.id, "trying a newsletter's failed emails again");
    let show = path("Show", newsletter.id);
    Ok(go(
        &state,
        session,
        FLASH_SUCCESS,
        "The failed ones are tried again",
        &show,
    ))
}

async fn copy(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
) -> Result<Response> {
    let (newsletter, user, session) = match find_to_change(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let id = newsletters::create(&state.db, &newsletter.subject, &newsletter.text).await?;
    tracing::info!(newsletter = %id, user = %user.id, "copied a newsletter");
    Ok(go(
        &state,
        session,
        FLASH_SUCCESS,
        "Copied into this new draft",
        &path("Edit", id),
    ))
}

pub fn routes(router: axum::Router<Arc<AppState>>) -> axum::Router<Arc<AppState>> {
    router
        .route(LIST, get(list).post(list))
        .route(NEW, get(new).post(new))
        .route(CREATE, post(create))
        .route("/admin/ShowNewsletter", get(show).post(show))
        .route("/admin/EditNewsletter", get(edit).post(edit))
        .route("/admin/UpdateNewsletter", post(update).patch(update))
        .route(
            "/admin/DeleteNewsletter",
            delete_(delete).post(delete_by_post),
        )
        .route("/admin/EmailNewsletter", get(email).post(email))
        .route("/admin/TestNewsletter", post(test))
        .route("/admin/SendNewsletter", get(confirm).post(start))
        .route("/admin/StopNewsletter", post(stop))
        .route("/admin/ResumeNewsletter", post(resume))
        .route("/admin/RetryNewsletter", post(retry))
        .route("/admin/CopyNewsletter", post(copy))
}
