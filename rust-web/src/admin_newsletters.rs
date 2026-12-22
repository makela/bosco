//! The admin's letters: newsletters, for everyone on the newsletter, and
//! letters to those whose order waits for its delivery. Drafts, written like the welcome message
//! (Markdown, pictures, a preview), tried on one's own address, and sent to
//! everyone it's for; then how the sending goes. The worker sends the emails. A
//! sent newsletter stays as it was: it can only be sent to those who came
//! after it, or copied into a new draft.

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
use crate::db::{self, AdminUser, PickupPoint};
use crate::newsletters::{self, Audience, Newsletter, Progress};
use crate::permission::Permission;
use crate::session::{FLASH_ERROR, FLASH_SUCCESS, Session};
use crate::views::markdown;
use crate::{AppState, Result};

pub const LIST: &str = "/admin/Newsletters";
const NEW: &str = "/admin/NewNewsletter";
const CREATE: &str = "/admin/CreateNewsletter";

type Params = Vec<(String, String)>;
type Fields = std::result::Result<Form<Params>, FormRejection>;

const DEMO_REFUSAL: &str = "The demo sends no emails, and its letters can't be changed";
const ALREADY_SENT: &str = "The letter has been sent, so it can't be changed any more";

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
    let readers = newsletters::recipient_count(&state.db, Audience::Readers).await?;
    let waiting = newsletters::recipient_count(&state.db, Audience::Orderers(None)).await?;
    let mut crumbs = vec![Crumb::link("Home", admin::WELCOME), Crumb::text("Letters")];
    if !state.site.demo {
        crumbs.push(Crumb::link("New", NEW));
    }
    let content = html! {
        (admin::breadcrumb(&crumbs))
        p class="my-4" {
            "On the newsletter: " (people(readers)) ". Waiting for their order: " (people(waiting)) "."
        }
        div.table-responsive {
            table.table {
                thead { tr { th { "Subject" } th { "To" } th { "Sent" } } }
                tbody {
                    @for newsletter in &all {
                        tr {
                            td class="!whitespace-normal wrap-anywhere" {
                                a href=(path("Show", newsletter.id)) { (newsletter.subject) }
                            }
                            td class="!whitespace-normal" { (audience(newsletter)) }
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

/// "1 person", "143 people"
fn people(count: usize) -> String {
    format!("{count} {}", if count == 1 { "person" } else { "people" })
}

/// Whom the letter is for, in words
fn audience(newsletter: &Newsletter) -> String {
    match (newsletter.audience(), &newsletter.pickup_point) {
        (Audience::Readers, _) => "everyone on the newsletter".into(),
        (Audience::Orderers(_), None) => "those waiting for their order".into(),
        (Audience::Orderers(_), Some(point)) => {
            format!("those waiting for their order, pickup point {point}")
        }
    }
}

/// What a letter's form has: whom it's for isn't chosen at first, so that it
/// can't go to the wrong people unnoticed
#[derive(Default)]
struct Draft {
    to: Option<Audience>,
    /// Where replies go: at first the writer's login email
    reply_to: String,
    subject: String,
    text: String,
}

/// Whether replies can go to `address`
fn is_address(address: &str) -> bool {
    !address.is_empty() && address.parse::<lettre::message::Mailbox>().is_ok()
}

/// Where a letter's replies go, as its pages tell it
fn replies(newsletter: &Newsletter) -> &str {
    newsletter
        .reply_to
        .as_deref()
        .unwrap_or("the site's own reply address")
}

impl Draft {
    /// The form's, with the subject on one line, as a header's
    fn read(form: Fields, points: &[PickupPoint]) -> Self {
        let fields = form.map(|Form(fields)| fields).unwrap_or_default();
        let get = |name| value(&fields, name).unwrap_or_default();
        Self {
            to: match get("to") {
                "newsletter" => Some(Audience::Readers),
                "orders" => Some(Audience::Orderers(None)),
                point => points
                    .iter()
                    .find(|p| p.id.to_string() == point)
                    .map(|p| Audience::Orderers(Some(p.id))),
            },
            reply_to: get("reply_to").trim().to_string(),
            subject: get("subject")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            text: get("text").to_string(),
        }
    }

    /// The letter, when everything is there
    fn complete(&self) -> Option<newsletters::Letter<'_>> {
        let to = self.to.filter(|_| {
            is_address(&self.reply_to) && !self.subject.is_empty() && !self.text.trim().is_empty()
        })?;
        Some(newsletters::Letter {
            to,
            reply_to: &self.reply_to,
            subject: &self.subject,
            text: &self.text,
        })
    }
}

/// The choice of whom the letter is for
fn audience_choice(to: Option<Audience>, points: &[PickupPoint], wrong: bool) -> Markup {
    let mut choices = vec![(
        "newsletter".to_string(),
        "Everyone on the newsletter".to_string(),
        Audience::Readers,
    )];
    choices.push((
        "orders".into(),
        "Those waiting for their order".into(),
        Audience::Orderers(None),
    ));
    for point in points {
        choices.push((
            point.id.to_string(),
            format!("Those waiting for their order, pickup point {}", point.name),
            Audience::Orderers(Some(point.id)),
        ));
    }
    html! {
        div class="letter-to my-6" role="radiogroup" aria-labelledby="newsletter_to"
            aria-invalid=[wrong.then_some("true")]
            aria-describedby=(if wrong { "newsletter_to_error newsletter_to_help" } else { "newsletter_to_help" }) {
            p class="font-medium text-gray-700" #newsletter_to { "Who gets it" }
            @for (i, (value, label, audience)) in choices.iter().enumerate() {
                label {
                    input type="radio" name="to" value=(value) required
                        checked[to == Some(*audience)] autofocus[wrong && i == 0];
                    span { (label) }
                }
            }
            @if wrong {
                div.invalid-feedback #newsletter_to_error { "Choose who gets it" }
            }
            p class="text-gray-600 text-sm" #newsletter_to_help {
                "Those waiting for their order get it also when they aren't on the newsletter, and it has no unsubscribe link. So write to them only about their order, not to sell more."
            }
        }
    }
}

/// The form of a draft, with what is wrong with it
fn form(action: &str, draft: &Draft, points: &[PickupPoint], checked: bool) -> Markup {
    let Draft {
        to,
        reply_to,
        subject,
        text,
    } = draft;
    let no_audience = checked && to.is_none();
    let no_reply_to = checked && !is_address(reply_to);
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
            (audience_choice(*to, points, no_audience))
            div class="flex flex-col my-6 space-y-2" {
                label class="font-medium text-gray-700" for="newsletter_reply_to" { "Replies go to" }
                input type="email" name="reply_to" id="newsletter_reply_to" required maxlength="200"
                    value=(reply_to) class=(field(no_reply_to))
                    aria-invalid=[no_reply_to.then_some("true")]
                    aria-describedby=(if no_reply_to { "newsletter_reply_to_error newsletter_reply_to_help" } else { "newsletter_reply_to_help" })
                    autofocus[no_reply_to && !no_audience];
                @if no_reply_to {
                    div.invalid-feedback #newsletter_reply_to_error { "Write the email address replies go to" }
                }
                p class="text-gray-600 text-sm" #newsletter_reply_to_help {
                    "Your login email at first. Every reader sees it. The letter comes from the site's own address, and a reader's reply goes here."
                }
            }
            div class="flex flex-col my-6 space-y-2" {
                label class="font-medium text-gray-700" for="newsletter_subject" { "Subject" }
                input type="text" name="subject" id="newsletter_subject" required maxlength="200"
                    value=(subject) class=(field(no_subject))
                    aria-invalid=[no_subject.then_some("true")]
                    aria-describedby=[no_subject.then_some("newsletter_subject_error")]
                    autofocus[no_subject && !no_audience && !no_reply_to];
                @if no_subject {
                    div.invalid-feedback #newsletter_subject_error { "Write a subject" }
                }
            }
            div class="flex flex-col my-6 space-y-2" {
                label class="font-medium text-gray-700" for="newsletter_text" { "Text" }
                textarea name="text" id="newsletter_text" required class=(field(no_text))
                    aria-invalid=[no_text.then_some("true")]
                    aria-describedby=[no_text.then_some("newsletter_text_error")]
                    autofocus[no_text && !no_subject && !no_audience && !no_reply_to] { (text) }
                @if no_text {
                    div.invalid-feedback #newsletter_text_error { "Write the text" }
                }
                p class="text-gray-600 text-sm" { "The end of the email, with a newsletter's unsubscribe link, is added by itself: see it with “See the email” after saving." }
            }
            (crate::admin_texts::picture_tools())
            button class="bg-blue-600 hover:bg-blue-700 text-white font-bold py-2 px-4 rounded" type="submit" { "Save the draft" }
        }
    }
}

fn new_page(draft: &Draft, points: &[PickupPoint], checked: bool) -> Markup {
    html! {
        (admin::breadcrumb(&[
            Crumb::link("Home", admin::WELCOME),
            Crumb::link("Letters", LIST),
            Crumb::text("New"),
        ]))
        (form(CREATE, draft, points, checked))
    }
}

async fn new(State(state): State<Arc<AppState>>, headers: HeaderMap, uri: Uri) -> Result<Response> {
    let (user, session) = match require_change(&state, &headers, &uri).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let points = db::pickup_points(&state.db).await?;
    let draft = Draft {
        reply_to: user.email.clone(),
        ..Draft::default()
    };
    let content = new_page(&draft, &points, false);
    Ok(admin::page(&state, session, &content))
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
    let points = db::pickup_points(&state.db).await?;
    let draft = Draft::read(form, &points);
    let Some(letter) = draft.complete() else {
        let content = new_page(&draft, &points, true);
        return Ok(admin::page(&state, session, &content));
    };
    let id = newsletters::create(&state.db, &letter).await?;
    tracing::info!(newsletter = %id, user = %user.id, "wrote a newsletter");
    Ok(go(
        &state,
        session,
        FLASH_SUCCESS,
        "Draft saved",
        &path("Show", id),
    ))
}

fn edit_page(
    newsletter: &Newsletter,
    draft: &Draft,
    points: &[PickupPoint],
    checked: bool,
) -> Markup {
    let show = path("Show", newsletter.id);
    html! {
        (admin::breadcrumb(&[
            Crumb::link("Home", admin::WELCOME),
            Crumb::link("Letters", LIST),
            Crumb::link(&newsletter.subject, &show),
            Crumb::text("Edit"),
            // The js-delete link asks first, then sends the DELETE
            Crumb::text(html! {
                a href=(path("Delete", newsletter.id)) class="js-delete back-button" { "Delete" }
            }),
        ]))
        (form(&path("Update", newsletter.id), draft, points, checked))
    }
}

async fn edit(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
    Query(params): Query<Params>,
) -> Result<Response> {
    let (newsletter, user, session) = match find_to_change(&state, &headers, &uri, &params).await? {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    let n = &newsletter;
    if n.sent_at.is_some() {
        let show = path("Show", n.id);
        return Ok(go(&state, session, FLASH_ERROR, ALREADY_SENT, &show));
    }
    let points = db::pickup_points(&state.db).await?;
    let draft = Draft {
        to: Some(n.audience()),
        // One written before letters had it: the editor's, as a new one's
        reply_to: n.reply_to.clone().unwrap_or_else(|| user.email.clone()),
        subject: n.subject.clone(),
        text: n.text.clone(),
    };
    let content = edit_page(n, &draft, &points, false);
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
    let points = db::pickup_points(&state.db).await?;
    let draft = Draft::read(form, &points);
    let Some(letter) = draft.complete() else {
        let content = edit_page(&newsletter, &draft, &points, true);
        return Ok(admin::page(&state, session, &content));
    };
    let updated = newsletters::update(&state.db, id, &letter).await?;
    let (kind, message) = if updated {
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
        Crumb::link("Letters", LIST),
        Crumb::text(&newsletter.subject),
    ];
    if newsletter.sent_at.is_none() && !demo {
        crumbs.push(Crumb::link("Edit", &edit));
    }
    let content = html! {
        (admin::breadcrumb(&crumbs))
        (emails_off(&state))
        p class="my-4" { "To: " strong { (audience(&newsletter)) } }
        p class="my-4" { "Replies go to: " strong { (replies(&newsletter)) } }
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
                a class="btn-small" href=(path("Send", id)) { "Send…" }
            }
        }
        h1 class="mt-8 clear-both" { (newsletter.subject) }
        (markdown(&newsletter.text))
    };
    Ok(admin::page(&state, session, &content))
}

/// Those who'd get the letter if it was sent now, and haven't
fn later_text(newsletter: &Newsletter, count: usize) -> String {
    let have = if count == 1 { "has" } else { "have" };
    let count = people(count);
    match newsletter.audience() {
        Audience::Readers => format!("{count} {have} joined the newsletter since this was sent."),
        Audience::Orderers(_) => {
            format!(
                "{count} waiting for their order {have} not been sent this, as they came later."
            )
        }
    }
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
    let later = newsletters::later_count(&state.db, id).await?;
    let stopped = newsletter.stopped_at.is_some();
    let mut numbers = vec![
        ("Sent", sent),
        (
            if stopped {
                "Not sent, as it was stopped"
            } else {
                "Waiting"
            },
            waiting,
        ),
        ("Failed", failed),
    ];
    if newsletter.audience() == Audience::Readers {
        numbers.push(("Left the newsletter through it", left_through));
    }
    Ok(html! {
        p class="my-4" {
            @if let Some(at) = newsletter.sent_at { "Sending started " (date_time(at)) ". " }
            @if let Some(at) = newsletter.stopped_at { strong { "Stopped " (date_time(at)) "." } }
            @else if waiting > 0 { "The emails go out slowly, one at a time. Reload this page to see how it goes." }
            @else { "All done." }
        }
        table class="mb-4" {
            @for (label, count) in numbers {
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
        @if later > 0 {
            p class="mt-6" { (later_text(newsletter, later)) }
            div.order-steps {
                (button("SendLater", id, if later == 1 { "Send it to them too" } else { "Send it to all of them too" }))
            }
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
    let readers = newsletter.audience() == Audience::Readers;
    let code = readers.then_some(Uuid::nil());
    let (plain, email) = crate::mail::newsletter(site.locale, base, code, &newsletter.text);
    let document = format!(
        "<!DOCTYPE html><meta charset=\"utf-8\"><base target=\"_blank\">\
         <body style=\"margin: 16px; font-family: sans-serif\">{email}"
    );
    let show = path("Show", newsletter.id);
    let content = html! {
        (admin::breadcrumb(&[
            Crumb::link("Home", admin::WELCOME),
            Crumb::link("Letters", LIST),
            Crumb::link(&newsletter.subject, &show),
            Crumb::text("The email"),
        ]))
        p class="my-4" { "Subject: " strong { (newsletter.subject) } }
        p class="my-4" { "Replies go to: " strong { (replies(&newsletter)) } }
        iframe class="email-view" title="The email" sandbox="" srcdoc=(document) {}
        p class="my-4 text-gray-600 text-sm" {
            "Mail programs differ a little in how they show it. The links do nothing here."
            @if readers { " In the email, each reader has an unsubscribe link of their own." }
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
    let readers = newsletters::recipient_count(&state.db, newsletter.audience()).await?;
    let content = html! {
        (admin::breadcrumb(&[
            Crumb::link("Home", admin::WELCOME),
            Crumb::link("Letters", LIST),
            Crumb::link(&newsletter.subject, &show),
            Crumb::text("Send"),
        ]))
        (emails_off(&state))
        @if readers == 0 {
            p { "Now it would go to nobody: " (audience(&newsletter)) "." }
        } @else {
            p class="my-4" {
                "Send “" (newsletter.subject) "” to " strong { (people(readers)) } ", "
                (audience(&newsletter)) "? It can't be changed after that."
            }
            p class="my-4" { "Replies go to: " strong { (replies(&newsletter)) } }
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

/// Sends a sent letter to those who came after it
async fn send_later(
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
    let show = path("Show", id);
    let count = newsletters::send_to_later(&state.db, id).await?;
    if count == 0 {
        let message = "There's nobody new to send it to";
        return Ok(go(&state, session, FLASH_ERROR, message, &show));
    }
    tracing::info!(newsletter = %id, user = %user.id, count, "sending a newsletter to those who came later");
    let message = format!("On its way to {}", people(count));
    Ok(go(&state, session, FLASH_SUCCESS, &message, &show))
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
    // The copier writes it now, so replies go to them at first
    let letter = newsletters::Letter {
        to: newsletter.audience(),
        reply_to: &user.email,
        subject: &newsletter.subject,
        text: &newsletter.text,
    };
    let id = newsletters::create(&state.db, &letter).await?;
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
        .route("/admin/SendLaterNewsletter", post(send_later))
        .route("/admin/CopyNewsletter", post(copy))
}
