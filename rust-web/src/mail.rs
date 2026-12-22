//! The order email, from the IHP app's `Web/Mail/Orders/Order.hs`: the
//! invoice and the payment instructions, sent to the customer when they
//! order. Sent by the worker, see `worker.rs`.

use lettre::Message;
use lettre::message::header::{HeaderName, HeaderValue};
use lettre::message::{Mailbox, MultiPart};
use maud::{Markup, PreEscaped, html};

use crate::db::{Invoice, words};
use crate::l10n::{Locale, Text};
use crate::newsletters::Audience;
use crate::views::{markdown, markdown_at, money};

/// Who the emails are from, and where replies go: the instance's
/// `MAIL_FROM` and `MAIL_REPLY_TO`, as the IHP app's (see nix/module.nix)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Addresses {
    pub from: Mailbox,
    pub reply_to: Option<Mailbox>,
}

impl Default for Addresses {
    /// A machine's own, for development
    fn default() -> Self {
        Self {
            from: "postmaster@localhost".parse().expect("an address"),
            reply_to: None,
        }
    }
}

impl Addresses {
    /// From `MAIL_FROM` and `MAIL_REPLY_TO`, e.g.
    /// "Olive Oil <oil@example.com>"; an error names the one that isn't an
    /// address
    pub fn parse(from: Option<&str>, reply_to: Option<&str>) -> Result<Self, String> {
        let parse = |name: &str, value: &str| {
            value
                .trim()
                .parse::<Mailbox>()
                .map_err(|e| format!("{name} isn't an address: {value} ({e})"))
        };
        Ok(Self {
            from: match from.filter(|v| !v.trim().is_empty()) {
                Some(value) => parse("MAIL_FROM", value)?,
                None => Self::default().from,
            },
            reply_to: match reply_to.filter(|v| !v.trim().is_empty()) {
                Some(value) => Some(parse("MAIL_REPLY_TO", value)?),
                None => None,
            },
        })
    }
}

/// The order email to the customer, in HTML and as plain text. An error is
/// for the job's last_error.
pub fn order_mail(
    addresses: &Addresses,
    locale: Locale,
    invoice: &Invoice,
    payment_instruction: Option<&str>,
) -> Result<Message, String> {
    let customer = &invoice.order.customer;
    let name = words(&[&customer.first_name, &customer.last_name]);
    let address = customer.email.trim();
    let to = Mailbox::new(
        (!name.is_empty()).then_some(name),
        address
            .parse()
            // Not the address itself: the error goes to the log too. The
            // order's page shows it next to the error.
            .map_err(|e| format!("the customer's email isn't an address: {e}"))?,
    );
    let mut message = Message::builder().from(addresses.from.clone());
    if let Some(reply_to) = &addresses.reply_to {
        message = message.reply_to(reply_to.clone());
    }
    message
        .to(to)
        .subject(Text::SiteTitle.text(locale))
        // One of this machine's, which spam filters look for
        .message_id(None)
        .multipart(MultiPart::alternative_plain_html(
            plain(locale, invoice, payment_instruction),
            html(locale, invoice, payment_instruction).into_string(),
        ))
        .map_err(|e| e.to_string())
}

/// The email asking to confirm a newsletter sign-up with `link`, in plain
/// text: someone may have typed another's address, so it says what to do
/// if they didn't sign up
pub fn newsletter_confirmation(
    addresses: &Addresses,
    locale: Locale,
    signup: &crate::db::Signup,
    link: &str,
) -> Result<Message, String> {
    let t = |text: Text| text.text(locale);
    let name = words(&[&signup.first_name, &signup.last_name]);
    let to = Mailbox::new(
        (!name.is_empty()).then_some(name),
        signup
            .email
            .trim()
            .parse()
            .map_err(|e| format!("the sign-up's email isn't an address: {e}"))?,
    );
    let mut message = Message::builder().from(addresses.from.clone());
    if let Some(reply_to) = &addresses.reply_to {
        message = message.reply_to(reply_to.clone());
    }
    message
        .to(to)
        .subject(t(Text::NewsletterEmailSubject))
        .message_id(None)
        .header(lettre::message::header::ContentType::TEXT_PLAIN)
        .body(format!(
            "{}\n\n{link}\n\n{}\n",
            t(Text::NewsletterEmailIntro),
            t(Text::NewsletterEmailIgnore)
        ))
        .map_err(|e| e.to_string())
}

/// A newsletter's email as its reader sees it, in plain text and HTML, with
/// the unsubscribe link of `code`; without one it's a letter about the
/// reader's order. The admin shows it too.
pub fn newsletter(
    locale: Locale,
    site_url: &str,
    code: Option<uuid::Uuid>,
    text: &str,
) -> (String, String) {
    let t = |text: Text| text.text(locale);
    let base = site_url.trim_end_matches('/');
    let link = code.map(|code| leave_link(base, code));
    let reason = t(match link {
        Some(_) => Text::NewsletterReason,
        None => Text::NewsletterOrderReason,
    });
    let html = html! {
        div style="max-width: 40em" {
            (newsletter_text(base, text))
            hr style="margin-top: 2em";
            p style="font-size: 14px; color: #595959" {
                (reason)
                @if let Some(link) = &link {
                    " " a href=(link) style="color: #595959" { (t(Text::Unsubscribe)) }
                }
            }
        }
    };
    // The text as it was written, with the pictures' full addresses
    let mut plain = format!(
        "{}\n\n-- \n{reason}\n",
        text.trim().replace("](/", &format!("]({base}/")),
    );
    if let Some(link) = link {
        plain += &format!("{}: {link}\n", t(Text::Unsubscribe));
    }
    (plain, html.into_string())
}

fn leave_link(site_url: &str, code: uuid::Uuid) -> String {
    format!(
        "{}{}?code={code}",
        site_url.trim_end_matches('/'),
        crate::LEAVE
    )
}

/// A newsletter's email to one reader, with the link only theirs to leave the
/// newsletter: at the end, and in the headers for the mail program's own
/// button (RFC 2369 and 8058); one about an order has neither. Pictures are shown from the site.
pub fn newsletter_mail(
    addresses: &Addresses,
    locale: Locale,
    site_url: &str,
    email: &crate::newsletters::DueEmail,
) -> Result<Message, String> {
    let code = match email.audience() {
        Audience::Readers => Some(email.id),
        Audience::Orderers(_) => None,
    };
    let (plain, html) = newsletter(locale, site_url, code, &email.text);
    let to = Mailbox::new(
        None,
        email
            .email
            .trim()
            .parse()
            .map_err(|e| format!("not an address: {e}"))?,
    );
    let header =
        |name, value: String| HeaderValue::new(HeaderName::new_from_ascii_str(name), value);
    // The letter's own, or the instance's for one written before it had one
    let reply_to = match &email.reply_to {
        Some(reply_to) => Some(
            reply_to
                .trim()
                .parse::<Mailbox>()
                .map_err(|e| format!("the letter's reply address isn't an address: {e}"))?,
        ),
        None => addresses.reply_to.clone(),
    };
    let mut message = Message::builder().from(addresses.from.clone());
    if let Some(reply_to) = reply_to {
        message = message.reply_to(reply_to);
    }
    if let Some(code) = code {
        let link = leave_link(site_url, code);
        message = message
            .raw_header(header("List-Unsubscribe", format!("<{link}>")))
            .raw_header(header(
                "List-Unsubscribe-Post",
                "List-Unsubscribe=One-Click".to_string(),
            ));
    }
    message
        .to(to)
        .subject(&email.subject)
        .message_id(None)
        .multipart(MultiPart::alternative_plain_html(plain, html))
        .map_err(|e| e.to_string())
}

/// The newsletter's text for email programs: without the site's stylesheet,
/// the pictures need to be told to fit. Only a picture can put `<img ` here,
/// as `markdown` shows HTML as text.
fn newsletter_text(base: &str, text: &str) -> Markup {
    let html = markdown_at(base, text).into_string();
    PreEscaped(html.replace("<img ", r#"<img style="max-width: 100%; height: auto" "#))
}

/// The IHP app's email, with inline styles as email programs want them
pub fn html(locale: Locale, invoice: &Invoice, payment_instruction: Option<&str>) -> Markup {
    let t = |text: Text| text.text(locale);
    let customer = &invoice.order.customer;
    html! {
        h1 { (t(Text::Invoice)) }
        div {
            @for line in customer.name_lines() { p { (line) } }
            p { (customer.email) }
            p { (customer.phone) }
            @for line in customer.address_lines() { p { (line) } }
        }
        table style="white-space: nowrap" {
            tbody {
                @for (producer, lines) in &invoice.producers {
                    tr { td colspan="4" style="font-weight: bold" { (producer.name) } }
                    @for line in lines {
                        tr {
                            td { (line.product.name) " (" (line.product.package) ")" }
                            td { (line.quantity) }
                            td { "*" }
                            td { (money(locale, i64::from(line.unit_price))) }
                            td { "=" }
                            td style="text-align: right" {
                                (money(locale, i64::from(line.unit_price) * i64::from(line.quantity)))
                            }
                        }
                    }
                }
                tr style="font-weight: bold" {
                    td { (t(Text::Total)) }
                    td {} td {} td {} td {}
                    td style="text-align: right" { (money(locale, invoice.total)) }
                }
            }
        }
        @if let Some(point) = &invoice.pickup_point {
            h2 { (t(Text::PickupPoint)) }
            @for line in point.lines() { p { (line) } }
        }
        h2 { (t(Text::PaymentInstructions)) }
        @if let Some(text) = payment_instruction { (markdown(text)) }
    }
}

/// The same as plain text, for email programs that don't show HTML. The IHP
/// app sent its HTML with the tags taken out, which ran the lines together.
pub fn plain(locale: Locale, invoice: &Invoice, payment_instruction: Option<&str>) -> String {
    let t = |text: Text| text.text(locale);
    let customer = &invoice.order.customer;
    let mut out = format!("{}\n\n", t(Text::Invoice));
    for line in customer.name_lines() {
        out += &format!("{line}\n");
    }
    out += &format!("{}\n{}\n", customer.email, customer.phone);
    for line in customer.address_lines() {
        out += &format!("{line}\n");
    }
    for (producer, lines) in &invoice.producers {
        out += &format!("\n{}\n", producer.name);
        for line in lines {
            out += &format!(
                "{} ({}): {} * {} = {}\n",
                line.product.name,
                line.product.package,
                line.quantity,
                money(locale, i64::from(line.unit_price)),
                money(
                    locale,
                    i64::from(line.unit_price) * i64::from(line.quantity)
                ),
            );
        }
    }
    out += &format!("\n{}: {}\n", t(Text::Total), money(locale, invoice.total));
    if let Some(point) = &invoice.pickup_point {
        out += &format!("\n{}\n\n", t(Text::PickupPoint));
        for line in point.lines() {
            out += &format!("{line}\n");
        }
    }
    out += &format!("\n{}\n", t(Text::PaymentInstructions));
    if let Some(text) = payment_instruction {
        out += &format!("\n{}\n", text.trim());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Customer, Order, OrderLine, PickupPoint, Producer, Product};
    use uuid::Uuid;

    fn invoice() -> Invoice {
        let bosco = Producer {
            id: Uuid::nil(),
            name: "Bosco Falconeria".into(),
            description: String::new(),
        };
        let line = |name: &str, package: &str, price, quantity| OrderLine {
            quantity,
            unit_price: price,
            product: Product {
                id: Uuid::nil(),
                producer_id: bosco.id,
                name: name.into(),
                description: String::new(),
                package: package.into(),
                price,
                ordering: None,
            },
        };
        Invoice {
            order: Order {
                ordered_at: jiff::Timestamp::UNIX_EPOCH.into(),
                invoiced_at: None,
                paid_at: None,
                delivered_at: None,
                cancelled_at: None,
                customer: Customer {
                    email: "anna@example.com".into(),
                    phone: "040 123 4567".into(),
                    first_name: "Anna-Liisa".into(),
                    last_name: "Virtanen".into(),
                    street_address: "Testikatu 1".into(),
                    postal_code: "00100".into(),
                    city: "Helsinki".into(),
                    billing_name: "Oliivi Oy".into(),
                },
            },
            producers: vec![(
                bosco.clone(),
                vec![
                    line("Olive oil", "3 l", 5100, 1),
                    line("Honey", "250 g", 1010, 3),
                ],
            )],
            total: 8130,
            pickup_point: None,
        }
    }

    #[test]
    fn html_is_the_ihp_apps_email() {
        let html = html(Locale::En, &invoice(), Some("Pay to **FI12 3456**")).into_string();
        assert!(
            html.starts_with("<h1>Invoice</h1><div><p>Oliivi Oy</p><p>Anna-Liisa Virtanen</p>")
        );
        assert!(html.contains(
            "<p>anna@example.com</p><p>040 123 4567</p><p>Testikatu 1</p><p>00100 Helsinki</p>"
        ));
        assert!(html.contains(
            r#"<tr><td colspan="4" style="font-weight: bold">Bosco Falconeria</td></tr>"#
        ));
        assert!(html.contains(
            r#"<tr><td>Honey (250 g)</td><td>3</td><td>*</td><td>€10.10</td><td>=</td><td style="text-align: right">€30.30</td></tr>"#
        ));
        assert!(html.contains(r#"<td style="text-align: right">€81.30</td>"#));
        assert!(
            html.contains("<h2>Payment instructions</h2><p>Pay to <strong>FI12 3456</strong></p>"),
            "{html}"
        );
    }

    #[test]
    fn plain_text_has_a_line_for_each_thing() {
        let text = plain(Locale::Fi, &invoice(), Some("Maksa tilille **FI12 3456**"));
        assert_eq!(
            text,
            "Lasku\n\
             \n\
             Oliivi Oy\n\
             Anna-Liisa Virtanen\n\
             anna@example.com\n\
             040 123 4567\n\
             Testikatu 1\n\
             00100 Helsinki\n\
             \n\
             Bosco Falconeria\n\
             Olive oil (3 l): 1 * 51\u{a0}€ = 51\u{a0}€\n\
             Honey (250 g): 3 * 10,10\u{a0}€ = 30,30\u{a0}€\n\
             \n\
             Yhteensä: 81,30\u{a0}€\n\
             \n\
             Maksuohjeet\n\
             \n\
             Maksa tilille **FI12 3456**\n"
        );
    }

    #[test]
    fn says_where_to_collect_the_order() {
        let mut invoice = invoice();
        invoice.pickup_point = Some(PickupPoint {
            id: Uuid::nil(),
            name: "Turku".into(),
            details: "Esimerkkikatu 1\r\n\r\nSoita ovikelloa".into(),
            enabled: true,
        });
        let html = html(Locale::En, &invoice, None).into_string();
        assert!(
            html.contains(
                "<h2>Pickup point</h2><p>Turku</p><p>Esimerkkikatu 1</p><p>Soita ovikelloa</p><h2>Payment"
            ),
            "{html}"
        );
        let text = plain(Locale::Fi, &invoice, None);
        assert!(
            text.contains(
                "\n\nNoutopaikka\n\nTurku\nEsimerkkikatu 1\nSoita ovikelloa\n\nMaksuohjeet\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn the_mail_goes_to_the_customer_by_name() {
        let addresses = Addresses::parse(
            Some("postmaster@example.com"),
            Some("Olive Oil Example <oil@example.com>"),
        )
        .unwrap();
        let message = order_mail(&addresses, Locale::En, &invoice(), None).unwrap();
        let headers = String::from_utf8(message.formatted()).unwrap();
        assert!(
            headers.contains("To: \"Anna-Liisa Virtanen\" <anna@example.com>"),
            "{headers}"
        );
        assert!(headers.contains("From: postmaster@example.com"));
        assert!(headers.contains("Reply-To: \"Olive Oil Example\" <oil@example.com>"));
        assert!(headers.contains("Subject: Bosco Falconeria Olive Oil Order"));
        assert!(headers.contains("multipart/alternative"));
        assert!(headers.contains("Message-ID: <"));
    }

    #[test]
    fn a_bad_address_is_an_error_for_the_job() {
        let mut invoice = invoice();
        invoice.order.customer.email = "not an address".into();
        let error = order_mail(&Addresses::default(), Locale::En, &invoice, None).unwrap_err();
        assert!(
            error.starts_with("the customer's email isn't an address"),
            "{error}"
        );
        assert!(!error.contains("not an address\""), "{error}");
    }

    #[test]
    fn addresses_from_the_settings() {
        assert_eq!(
            Addresses::parse(None, Some(" ")).unwrap(),
            Addresses::default()
        );
        let message = order_mail(&Addresses::default(), Locale::En, &invoice(), None).unwrap();
        let headers = String::from_utf8(message.formatted()).unwrap();
        assert!(headers.contains("From: postmaster@localhost"));
        assert!(!headers.contains("Reply-To"));
        assert!(
            Addresses::parse(Some("not an address"), None)
                .unwrap_err()
                .contains("MAIL_FROM")
        );
    }
}
