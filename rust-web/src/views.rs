//! The pages, as the IHP app's `Web/View` renders them: the same markup and
//! classes, so `tailwind/app.css` styles both.

use std::collections::HashMap;

use maud::{DOCTYPE, Markup, PreEscaped, html};
use pulldown_cmark::{CowStr, Event, Parser, Tag, TagEnd};
use uuid::Uuid;

use crate::db::{Customer, Invoice, NewCustomer, PickupPoint, Producer, Product, WelcomeMessage};
use crate::l10n::{Locale, Text};
use crate::{Flash, Site};

/// The name of the field for bots only, see `honeypot_field`
pub const HONEYPOT: &str = "contact_me_by_fax_only";

/// The fake account a demo's invoices show, whatever the database has, like
/// `demoPaymentDetails`
pub const DEMO_PAYMENT_DETAILS: &str =
    "Bosco Falconeria (demo)\n\nIBAN FI00 0000 0000 0000 00\n\nBIC DEMOFIHH";

/// A public page. `title` is the page's own, before the site's in the
/// browser's; the front page has only the site's.
pub fn layout(site: &Site, flash: Option<Flash>, title: Option<Text>, content: &Markup) -> Markup {
    let t = |text: Text| text.text(site.locale);
    let demo = if site.demo { "[Demo] " } else { "" };
    let title = match title {
        Some(title) => format!("{demo}{} – {}", t(title), t(Text::SiteTitle)),
        None => format!("{demo}{}", t(Text::SiteTitle)),
    };
    html! {
        (DOCTYPE)
        html lang=(site.locale.code()) {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width";
                meta property="og:title" content=(t(Text::SiteTitle));
                meta property="og:type" content="website";
                @if let Some(url) = &site.base_url {
                    meta property="og:url" content={ (url.trim_end_matches('/')) "/" };
                }
                meta property="og:description" content=(t(Text::SiteDescription));
                @if site.demo {
                    meta name="robots" content="noindex, nofollow";
                }
                link rel="stylesheet" href=(site.asset("/static/app.css"));
                @if site.development() {
                    script src="/static/dev-reload.js" defer {}
                }
                title { (title) }
            }
            body {
                @if site.demo {
                    div.demo-banner role="note" {
                        (t(Text::DemoBanner)) " "
                        // The admin's login page, with its one-click logins
                        (t(Text::DemoAdminBefore))
                        a href="/admin/NewSession" { (t(Text::DemoAdminLink)) }
                        (t(Text::DemoAdminAfter))
                    }
                    div.demo-ribbon aria-hidden="true" { "DEMO" }
                }
                div.container {
                    a href="http://www.boscofalconeria.it/" {
                        img src="/img/logo.jpg" alt="Bosco Falconeria logo";
                    }
                    main {
                        @if let Some(flash) = flash {
                            (flash_message(site, flash))
                        }
                        (content)
                    }
                    footer.site-footer {
                        span { "© 2022–" (jiff::Timestamp::now().strftime("%Y")) " Bosco Falconeria" }
                        @if site.privacy_link {
                            a href="/PrivacyNotice" { (t(Text::PrivacyNotice)) }
                        }
                    }
                }
            }
        }
    }
}

/// IHP's Tailwind flash messages
fn flash_message(site: &Site, flash: Flash) -> Markup {
    let text = flash.text().text(site.locale);
    if flash.is_error() {
        html! { div role="alert" class="bg-red-100 border border-red-400 text-red-700 px-4 py-3 rounded relative" { (text) } }
    } else {
        html! { div role="status" class="bg-green-100 border border-green-500 text-green-900 px-4 py-3 rounded relative" { (text) } }
    }
}

/// Markdown, as the welcome message, the producers' descriptions and the
/// payment instructions are written. HTML in it is shown as text, as MMark
/// in the IHP app doesn't pass it through either. Links and pictures go
/// only to web and email addresses, or the site's own: one to another kind,
/// such as `javascript:`, is left as its text. A paragraph of pictures only
/// has a class, for those on successive lines to be side by side.
pub fn markdown(text: &str) -> Markup {
    markdown_at("", text)
}

/// As `markdown`, with the links and pictures that are on the site itself
/// (`/pictures/…`) at its full address `base`, for emails
pub fn markdown_at(base: &str, text: &str) -> Markup {
    // Whether each link or picture open is kept, for its end
    let mut kept = Vec::new();
    let mut events: Vec<Event> = Parser::new(text)
        .filter_map(|mut event| match event {
            Event::Html(html) | Event::InlineHtml(html) => Some(Event::Text(html)),
            Event::Start(
                Tag::Link {
                    ref mut dest_url, ..
                }
                | Tag::Image {
                    ref mut dest_url, ..
                },
            ) => {
                let safe = safe_address(dest_url);
                if !base.is_empty() && dest_url.starts_with('/') && !dest_url.starts_with("//") {
                    *dest_url = CowStr::from(format!("{base}{dest_url}"));
                }
                kept.push(safe);
                safe.then_some(event)
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                kept.pop().unwrap_or(false).then_some(event)
            }
            other => Some(other),
        })
        .collect();
    let mut start = None;
    for i in 0..events.len() {
        match events[i] {
            Event::Start(Tag::Paragraph) => start = Some(i),
            Event::End(TagEnd::Paragraph) => {
                if let Some(start) = start.take()
                    && let Some(class) = pictures_class(&events[start + 1..i])
                {
                    events[start] = Event::Html(format!("<p class=\"{class}\">").into());
                    events[i] = Event::Html("</p>\n".into());
                }
            }
            _ => {}
        }
    }
    let mut out = String::new();
    pulldown_cmark::html::push_html(&mut out, events.into_iter());
    PreEscaped(out)
}

/// Whether a link may go to `address`: a web or email address, or one on the
/// site (no scheme). Browsers skip spaces and control characters in a
/// scheme, so they don't count here either.
fn safe_address(address: &str) -> bool {
    let plain: String = address
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect::<String>()
        .to_ascii_lowercase();
    match plain.find([':', '/', '?', '#']) {
        Some(at) if plain[at..].starts_with(':') => {
            matches!(&plain[..at], "http" | "https" | "mailto")
        }
        _ => true,
    }
}

/// The class of a paragraph with nothing but pictures: one or several
fn pictures_class(paragraph: &[Event]) -> Option<&'static str> {
    let mut count = 0;
    let mut in_picture = false;
    for event in paragraph {
        match event {
            Event::Start(Tag::Image { .. }) => {
                in_picture = true;
                count += 1;
            }
            Event::End(TagEnd::Image) => in_picture = false,
            // Its description
            _ if in_picture => {}
            Event::SoftBreak | Event::HardBreak => {}
            Event::Text(text) if text.trim().is_empty() => {}
            _ => return None,
        }
    }
    match count {
        0 => None,
        1 => Some("picture"),
        _ => Some("pictures"),
    }
}

/// An amount in cents in the locale's way, like the IHP app's
/// `formatMoney'`: "10,10 €" in Finnish and French, "€10.10" in English.
/// Whole euros leave out the cents, and the space before "€" doesn't break.
pub fn money(locale: Locale, cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let cents = cents.unsigned_abs();
    let (euros, rest) = (cents / 100, cents % 100);
    let number = |separator: char| {
        if rest == 0 {
            euros.to_string()
        } else {
            format!("{euros}{separator}{rest:02}")
        }
    };
    match locale {
        Locale::En => format!("{sign}€{}", number('.')),
        Locale::Fi | Locale::Fr => format!("{sign}{}\u{a0}€", number(',')),
    }
}

pub fn index(site: &Site, message: Option<&WelcomeMessage>) -> Markup {
    let t = |text: Text| text.text(site.locale);
    html! {
        p { (markdown(message.map_or("", |m| m.text.as_str()))) }
        div.front-actions {
            @if message.is_some_and(|m| m.is_ordering_enabled) {
                a.btn-small href="/NewOrder" data-turbolinks="false" { (t(Text::FillOrder)) }
            }
            a.link href="/NewEmail" data-turbolinks="false" { (t(Text::SubscribeToNewsLetter)) }
            a.link href="/Unsubscribe" data-turbolinks="false" { (t(Text::Unsubscribe)) }
        }
    }
}

/// What a form shows of what was filled in: the values and, under the
/// fields that weren't accepted, why
#[derive(Debug, Default)]
pub struct CustomerForm {
    pub customer: NewCustomer,
    pub errors: HashMap<&'static str, Text>,
}

impl CustomerForm {
    /// An empty order form, its newsletter box ticked
    pub fn new_order() -> Self {
        Self {
            customer: NewCustomer {
                newsletter: true,
                ..NewCustomer::default()
            },
            errors: HashMap::new(),
        }
    }
}

/// Where the order is collected: the open points, the one chosen and, when
/// the choice wasn't accepted, why. A single point isn't asked about, only
/// shown, and without any the form says nothing of it.
#[derive(Debug, Default)]
pub struct Pickup {
    pub open: Vec<PickupPoint>,
    pub chosen: Option<Uuid>,
    pub error: Option<Text>,
}

impl Pickup {
    /// An empty form's: nothing is chosen for the customer, so that nobody's
    /// order goes to another city unnoticed
    pub fn new(open: Vec<PickupPoint>) -> Self {
        Self {
            open,
            ..Self::default()
        }
    }

    /// A sent form's, with `sent` in its field. The points can change while
    /// the customer fills in the form: then it's shown again with those
    /// there are now, instead of an order to a point they didn't see.
    pub fn sent(open: Vec<PickupPoint>, sent: Option<&str>) -> Self {
        let sent = sent.filter(|id| !id.is_empty());
        let chosen = sent
            .and_then(|id| Uuid::parse_str(id).ok())
            .filter(|id| open.iter().any(|point| point.id == *id));
        let error = match chosen {
            Some(_) => None,
            None if open.is_empty() => None,
            None if sent.is_none() && open.len() > 1 => Some(Text::PickupPointRequired),
            None => Some(Text::PickupPointsChanged),
        };
        Self {
            open,
            chosen,
            error,
        }
    }
}

/// The order form, empty or as it was sent when something has to be fixed
pub struct OrderForm<'a> {
    /// Where it's sent: `/CreateOrder`, or the admin's
    pub action: &'a str,
    pub producers: &'a [Producer],
    pub products: &'a [Product],
    pub quantities: &'a HashMap<Uuid, i64>,
    pub form: &'a CustomerForm,
    pub pickup: &'a Pickup,
    /// Ordered products that can no longer be ordered
    pub unavailable: &'a [Product],
    pub no_products_selected: bool,
}

/// What has to be fixed in a form sent has `autofocus`: the form is long, and
/// without it the page would open at its top, the reason out of sight. Of
/// several, browsers go to the first.
pub fn order_form(site: &Site, order: &OrderForm) -> Markup {
    let t = |text: Text| text.text(site.locale);
    html! {
        h1 { (t(Text::OrderForm)) }
        form method="POST" action=(order.action) {
            @if !order.unavailable.is_empty() {
                div.unavailable-notice role="alert" tabindex="-1" autofocus {
                    p { (t(Text::NoLongerAvailable)) }
                    ul {
                        @for product in order.unavailable {
                            li { (product.name) " (" (product.package) ")" }
                        }
                    }
                    p { (t(Text::CheckOrderAndResubmit)) }
                }
            }
            @if order.no_products_selected {
                div.unavailable-notice role="alert" tabindex="-1" autofocus {
                    p { (t(Text::NoProductsSelected)) }
                }
            }
            div class="flex flex-wrap" {
                @for producer in order.producers {
                    @let heading = format!("producer-{}", producer.id);
                    fieldset aria-labelledby=(heading) {
                        h2 id=(heading) { (producer.name) }
                        p { (markdown(&producer.description)) }
                        div.products {
                            @for product in order.products.iter().filter(|p| p.producer_id == producer.id) {
                                (product_row(site, product, order.quantities.get(&product.id)))
                            }
                        }
                    }
                }
            }
            (pickup_field(site, order.pickup))
            (customer_field(site, order.form, "firstName", Text::FirstName, "given-name"))
            (customer_field(site, order.form, "lastName", Text::LastName, "family-name"))
            (customer_field(site, order.form, "billingName", Text::BillingName, "organization"))
            (customer_field(site, order.form, "email", Text::Email, "email"))
            (customer_field(site, order.form, "phone", Text::Phone, "tel"))
            (customer_field(site, order.form, "streetAddress", Text::StreetAddress, "street-address"))
            (customer_field(site, order.form, "postalCode", Text::PostalCode, "postal-code"))
            (customer_field(site, order.form, "city", Text::City, "address-level2"))
            div.form-choice {
                input type="checkbox" name="newsletter" id="customer_newsletter" value="on"
                    checked[order.form.customer.newsletter];
                label for="customer_newsletter" { (t(Text::NewsletterOptIn)) }
            }
            (privacy_note(site))
            (honeypot_field(site))
            input type="submit" value=(t(Text::Submit));
        }
    }
}

/// The choice of the pickup point, see `Pickup`
fn pickup_field(site: &Site, pickup: &Pickup) -> Markup {
    let t = |text: Text| text.text(site.locale);
    let details = |point: &PickupPoint| {
        html! { @for line in point.lines().skip(1) { span.pickup-detail { (line) } } }
    };
    let error = html! {
        @if let Some(error) = pickup.error {
            div.invalid-feedback #pickup-error { (t(error)) }
        }
    };
    match pickup.open.as_slice() {
        [] => html! {},
        [point] => html! {
            div.pickup-points #pickup-points {
                p.pickup-title { (t(Text::PickupPoint)) }
                div.pickup-point {
                    input type="hidden" name="pickupPoint" value=(point.id);
                    div { span.pickup-name { (point.name) } (details(point)) }
                }
                (error)
            }
        },
        points => html! {
            div.pickup-points #pickup-points role="radiogroup" aria-labelledby="pickup-title"
                aria-invalid=[pickup.error.map(|_| "true")]
                aria-describedby=[pickup.error.map(|_| "pickup-error")] {
                p.pickup-title #pickup-title { (t(Text::PickupPointQuestion)) }
                @for (i, point) in points.iter().enumerate() {
                    label.pickup-point {
                        input type="radio" name="pickupPoint" value=(point.id) required
                            autofocus[i == 0 && pickup.error.is_some()]
                            checked[pickup.chosen == Some(point.id)];
                        span { span.pickup-name { (point.name) } (details(point)) }
                    }
                }
                (error)
            }
        },
    }
}

/// One product row. On phones: name and package/price on the left, the
/// quantity on the right; on wider screens in columns, see div.product in
/// tailwind/app.css.
fn product_row(site: &Site, product: &Product, quantity: Option<&i64>) -> Markup {
    // Read out with the quantity's field, after its name
    let price = format!("price-{}", product.id);
    let about = format!("about-{}", product.id);
    let described_by = if product.description.is_empty() {
        price.clone()
    } else {
        format!("{price} {about}")
    };
    html! {
        div.product {
            span.product-name { (product.name) }
            span.product-details {
                span.product-package { (product.package) }
                span.product-price id=(price) { (money(site.locale, i64::from(product.price))) }
            }
            span.product-quantity {
                input type="number" min="0" max=(crate::MAX_QUANTITY) name=(product.id)
                    value=(quantity.map(i64::to_string).unwrap_or_default()) aria-label=(format!("{}, {}", product.name, product.package))
                    aria-describedby=(described_by);
                " " (Text::Pieces.text(site.locale))
            }
            span.product-description id=(about) { (product.description) }
        }
    }
}

/// A text field of a customer form with its label and, when it wasn't
/// accepted, why. All but the last name and the name for the invoice are
/// required.
pub fn customer_field(
    site: &Site,
    form: &CustomerForm,
    name: &'static str,
    label: Text,
    autocomplete: &str,
) -> Markup {
    let c = &form.customer;
    let value = match name {
        "firstName" => &c.first_name,
        "lastName" => &c.last_name,
        "billingName" => &c.billing_name,
        "email" => &c.email,
        "phone" => &c.phone,
        "streetAddress" => &c.street_address,
        "postalCode" => &c.postal_code,
        _ => &c.city,
    };
    // A phone's keyboard for what's written in the field
    let keyboard = match name {
        "email" => Some("email"),
        "phone" => Some("tel"),
        "postalCode" => Some("numeric"),
        _ => None,
    };
    let error = form.errors.get(name);
    let id = format!("customer_{name}");
    let error_id = format!("{id}_error");
    html! {
        div class="flex flex-col my-6 space-y-2" id=(format!("form-group-{id}")) {
            label class="font-medium text-gray-700 " for=(id) { (label.text(site.locale)) }
            input type="text" name=(name) id=(id)
                required[!matches!(name, "lastName" | "billingName")]
                inputmode=[keyboard] autocomplete=(autocomplete) value=(value)
                class=(field_class(error.is_some()))
                aria-invalid=[error.map(|_| "true")] aria-describedby=[error.map(|_| &error_id)]
                autofocus[error.is_some()];
            @if let Some(error) = error {
                div.invalid-feedback id=(error_id) { (error.text(site.locale)) }
            }
        }
    }
}

fn field_class(invalid: bool) -> &'static str {
    if invalid {
        "form-control is-invalid"
    } else {
        "form-control"
    }
}

/// A field for bots only, in every public form. People don't see it or reach
/// it with the keyboard, screen readers skip it and browsers don't fill it
/// in, but a bot fills in every field, so a form with it filled in is
/// ignored. Off the page by CSS, not type="hidden", which bots leave alone.
fn honeypot_field(site: &Site) -> Markup {
    html! {
        div.honeypot aria-hidden="true" {
            label for=(HONEYPOT) { (Text::LeaveEmpty.text(site.locale)) }
            input type="text" name=(HONEYPOT) id=(HONEYPOT) value="" tabindex="-1" autocomplete="off";
        }
    }
}

pub fn subscribe_form(site: &Site, form: &CustomerForm) -> Markup {
    let t = |text: Text| text.text(site.locale);
    html! {
        h1 { (t(Text::SubscribeToNewsLetter)) }
        form method="POST" action="/CreateEmail" {
            (customer_field(site, form, "firstName", Text::FirstName, "given-name"))
            (customer_field(site, form, "lastName", Text::LastName, "family-name"))
            (customer_field(site, form, "email", Text::Email, "email"))
            (privacy_note(site))
            p.form-note { a href="/Unsubscribe" { (t(Text::Unsubscribe)) } }
            (honeypot_field(site))
            input type="submit" value=(t(Text::Subscribe));
        }
    }
}

/// Above a form's button: where to read how the details are handled, once
/// there's a notice to read
fn privacy_note(site: &Site) -> Markup {
    html! {
        @if site.privacy_link {
            p.form-note {
                (Text::PrivacyNote.text(site.locale)) " "
                a href="/PrivacyNotice" { (Text::PrivacyNotice.text(site.locale)) }
            }
        }
    }
}

/// The privacy notice, and when it was published; none for the default
pub fn privacy_notice(
    site: &Site,
    text: &str,
    published_at: Option<jiff_sqlx::Timestamp>,
) -> Markup {
    let t = |text: Text| text.text(site.locale);
    html! {
        h1 { (t(Text::PrivacyNotice)) }
        @if let Some(at) = published_at {
            p class="text-sm text-gray-600" { (t(Text::PrivacyUpdated)) " " (at.to_jiff().strftime("%d.%m.%Y")) }
        }
        div.privacy-notice { (markdown(text)) }
    }
}

/// The form to leave the newsletter: the email, and why it wasn't accepted
pub fn unsubscribe_form(site: &Site, email: &str, error: Option<Text>) -> Markup {
    let t = |text: Text| text.text(site.locale);
    html! {
        h1 { (t(Text::Unsubscribe)) }
        p { (t(Text::UnsubscribeHelp)) }
        form method="POST" action="/Unsubscribe" {
            div class="flex flex-col my-6 space-y-2" id="form-group-customer_email" {
                label class="font-medium text-gray-700 " for="customer_email" { (t(Text::Email)) }
                input type="email" name="email" id="customer_email" required autocomplete="email"
                    value=(email) class=(field_class(error.is_some()))
                    aria-invalid=[error.map(|_| "true")]
                    aria-describedby=[error.map(|_| "customer_email_error")]
                    autofocus[error.is_some()];
                @if let Some(error) = error {
                    div.invalid-feedback #customer_email_error { (error.text(site.locale)) }
                }
            }
            (honeypot_field(site))
            input type="submit" value=(t(Text::UnsubscribeButton));
        }
    }
}

/// The page of a newsletter email's unsubscribe link: one button, which takes
/// the reader of the email with `code` off the newsletter
pub fn leave_form(site: &Site, code: uuid::Uuid) -> Markup {
    let t = |text: Text| text.text(site.locale);
    html! {
        h1 { (t(Text::Unsubscribe)) }
        p { (t(Text::NewsletterLeaveHelp)) }
        form method="POST" action={ (crate::LEAVE) "?code=" (code) } {
            input type="hidden" name="page" value="1";
            input type="submit" value=(t(Text::UnsubscribeButton));
        }
    }
}

/// The confirmation email's page: one button, which confirms the sign-up
/// `id`
pub fn confirm_newsletter_form(site: &Site, id: &str) -> Markup {
    let t = |text: Text| text.text(site.locale);
    html! {
        h1 { (t(Text::NewsletterConfirm)) }
        p { (t(Text::NewsletterConfirmHelp)) }
        form method="POST" action="/ConfirmNewsletter" {
            input type="hidden" name="id" value=(id);
            input type="submit" value=(t(Text::NewsletterConfirmButton));
        }
    }
}

/// The customer's names, email, phone and address, a paragraph each
/// (`renderCustomer`)
pub fn customer_block(customer: &Customer) -> Markup {
    html! {
        div class="flex flex-wrap" {
            @for line in customer.name_lines() { p { (line) } }
            p { (customer.email) }
            p { (customer.phone) }
            @for line in customer.address_lines() { p { (line) } }
        }
    }
}

/// The order's lines under their producers, and the total, as table rows
/// (`renderProducer`, `renderTotalSum`)
pub fn invoice_rows(site: &Site, invoice: &Invoice) -> Markup {
    let t = |text: Text| text.text(site.locale);
    html! {
        @for (producer, lines) in &invoice.producers {
            tr { td colspan="4" class="font-bold" { (producer.name) } }
            @for line in lines {
                tr {
                    // For the hyphens, in the admin too, which is in English
                    td.normal lang=(site.locale.code()) { (line.product.name) " (" (line.product.package) ")" }
                    td { (line.quantity) }
                    td { "*" }
                    td { (money(site.locale, i64::from(line.unit_price))) }
                    td { "=" }
                    td.last { (money(site.locale, i64::from(line.unit_price) * i64::from(line.quantity))) }
                }
            }
        }
        tr.font-bold {
            td { (t(Text::Total)) }
            td {} td {} td {} td {}
            td.last { (money(site.locale, invoice.total)) }
        }
    }
}

pub fn invoice(site: &Site, invoice: &Invoice, payment_instruction: Option<&str>) -> Markup {
    let t = |text: Text| text.text(site.locale);
    let order = &invoice.order;
    html! {
        h1 { (t(Text::Invoice)) }
        (customer_block(&order.customer))
        div.table-responsive {
            table.whitespace-nowrap {
                tbody { (invoice_rows(site, invoice)) }
            }
        }
        @if let Some(point) = &invoice.pickup_point {
            h2 { (t(Text::PickupPoint)) }
            p #pickup-point {
                @for (i, line) in point.lines().enumerate() { @if i > 0 { br; } (line) }
            }
        }
        @match (order.paid_at, order.cancelled_at) {
            (None, None) => {
                h2 { (t(Text::PaymentInstructions)) }
                @if site.demo {
                    p.demo-do-not-pay { (t(Text::DemoDoNotPay)) }
                }
                @if let Some(text) = payment_instruction {
                    (markdown(text))
                }
            }
            (_, Some(_)) => { p.font-bold { (t(Text::InvoiceCancelled)) } }
            (Some(_), None) => { p.font-bold { (t(Text::InvoicePaid)) } }
        }
        p { (t(if site.demo { Text::DemoNoEmail } else { Text::PaymentSentToEmail })) }
    }
}

pub fn not_found(site: &Site) -> Markup {
    let t = |text: Text| text.text(site.locale);
    html! {
        h1 { (t(Text::PageNotFoundTitle)) }
        p { (t(Text::PageNotFound)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_in_finnish_and_french() {
        for locale in [Locale::Fi, Locale::Fr] {
            assert_eq!(money(locale, 5100), "51\u{a0}€");
            assert_eq!(money(locale, 1010), "10,10\u{a0}€");
            assert_eq!(money(locale, 5), "0,05\u{a0}€");
            assert_eq!(money(locale, 10_000), "100\u{a0}€");
            assert_eq!(money(locale, 100_050), "1000,50\u{a0}€");
            assert_eq!(money(locale, -1010), "-10,10\u{a0}€");
        }
    }

    #[test]
    fn money_in_english() {
        assert_eq!(money(Locale::En, 5100), "€51");
        assert_eq!(money(Locale::En, 1010), "€10.10");
        assert_eq!(money(Locale::En, 5), "€0.05");
        assert_eq!(money(Locale::En, 100_050), "€1000.50");
        assert_eq!(money(Locale::En, -1010), "-€10.10");
    }

    #[test]
    fn the_pickup_point_is_one_the_customer_saw() {
        let point = |n: u128| PickupPoint {
            id: Uuid::from_u128(n),
            name: n.to_string(),
            details: String::new(),
            enabled: true,
        };
        let sent = |open: &[u128], id: Option<&str>| {
            let pickup = Pickup::sent(open.iter().map(|n| point(*n)).collect(), id);
            (pickup.chosen.map(|id| id.as_u128()), pickup.error)
        };
        let one = Uuid::from_u128(1).to_string();
        let one = Some(one.as_str());
        assert_eq!(sent(&[1, 2], one), (Some(1), None));
        assert_eq!(sent(&[1], one), (Some(1), None));
        assert_eq!(sent(&[], None), (None, None));
        // Closed meanwhile, for another or for none
        let changed = Some(Text::PickupPointsChanged);
        assert_eq!(sent(&[2], one), (None, changed));
        assert_eq!(sent(&[2, 3], one), (None, changed));
        assert_eq!(sent(&[], one), (None, None));
        // Opened meanwhile, or nothing chosen
        assert_eq!(sent(&[1], None), (None, changed));
        let required = Some(Text::PickupPointRequired);
        assert_eq!(sent(&[1, 2], None), (None, required));
        assert_eq!(sent(&[1, 2], Some("")), (None, required));
        assert_eq!(sent(&[1, 2], Some("nonsense")), (None, changed));
    }

    #[test]
    fn markdown_links_only_to_web_and_email_addresses() {
        for safe in [
            "https://example.com/",
            "http://example.com",
            "mailto:tilaus@example.com",
            "/pictures/1.jpg",
            "#tilaus",
            "tilaus?x=y:z",
        ] {
            let html = markdown(&format!("[Katso]({safe})")).0;
            assert!(html.contains("<a href="), "{safe}: {html}");
        }
        for unsafe_address in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "<java\tscript:alert(1)>",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:x",
        ] {
            let html = markdown(&format!("[Katso]({unsafe_address}) tästä")).0;
            assert!(!html.contains("<a"), "{unsafe_address}: {html}");
            assert!(html.contains("Katso tästä"), "{unsafe_address}: {html}");
        }
        let picture = markdown("![Kuva](javascript:alert(1))").0;
        assert!(!picture.contains("<img"), "{picture}");
        assert!(picture.contains("Kuva"), "{picture}");
    }

    #[test]
    fn markdown_shows_html_as_text() {
        let html = markdown("**Tervetuloa** <script>alert(1)</script>").0;
        assert!(html.contains("<strong>Tervetuloa</strong>"));
        assert!(html.contains("&lt;script&gt;"), "{html}");
    }

    #[test]
    fn markdown_tells_pictures_from_text() {
        let one = "![Oliivi*puu*](/pictures/1.jpg)";
        assert_eq!(
            markdown(one).0,
            "<p class=\"picture\"><img src=\"/pictures/1.jpg\" alt=\"Oliivipuu\" /></p>\n"
        );
        let two = markdown(&format!("Hei\n\n{one}\n{one}\n\nMoi {one}")).0;
        assert!(two.starts_with("<p>Hei</p>\n<p class=\"pictures\"><img"));
        assert!(two.contains("<p>Moi <img"), "{two}");
        let escaped = markdown("![\"><script>](/pictures/1.jpg)").0;
        assert!(!escaped.contains("<script>"), "{escaped}");
    }
}
