//! The public site's queries, on the IHP app's tables (`db/Schema.sql`)
//! as they are: the same database, both apps at once.

use std::collections::HashMap;

use jiff::tz::TimeZone;
use jiff_sqlx::Timestamp;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

#[derive(Debug, FromRow)]
pub struct WelcomeMessage {
    pub text: String,
    pub is_ordering_enabled: bool,
}

#[derive(Debug, Clone, FromRow)]
pub struct Producer {
    pub id: Uuid,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct Product {
    pub id: Uuid,
    pub producer_id: Uuid,
    pub name: String,
    pub description: String,
    pub package: String,
    pub price: i32, // cents
    pub ordering: Option<i32>,
}

#[derive(Debug, FromRow)]
pub struct Customer {
    pub email: String,
    pub phone: String,
    pub first_name: String,
    pub last_name: String,
    pub street_address: String,
    pub postal_code: String,
    pub city: String,
    pub billing_name: String,
}

#[derive(Debug, FromRow)]
pub struct Order {
    pub ordered_at: Timestamp,
    pub invoiced_at: Option<Timestamp>,
    pub paid_at: Option<Timestamp>,
    pub delivered_at: Option<Timestamp>,
    pub cancelled_at: Option<Timestamp>,
    #[sqlx(flatten)]
    pub customer: Customer,
}

/// An order line with its product, for the invoice
#[derive(Debug, FromRow)]
pub struct OrderLine {
    pub quantity: i32,
    pub unit_price: i32,
    #[sqlx(flatten)]
    pub product: Product,
}

/// What a customer filled in, trimmed where the IHP app trims
#[derive(Debug, Default, Clone)]
pub struct NewCustomer {
    pub first_name: String,
    pub last_name: String,
    pub billing_name: String,
    pub email: String,
    pub phone: String,
    pub street_address: String,
    pub postal_code: String,
    pub city: String,
    /// Asked for the newsletter: on the newsletter form, or with the order
    /// form's box. An order without it takes the email off the newsletter.
    pub newsletter: bool,
}

impl NewCustomer {
    /// Lower-cased last name, then first name, e.g. "virtanen maija":
    /// `reverseNameOf` in the IHP app, which lists and sorts customers by it.
    pub fn reverse_name(&self) -> String {
        words(&[&self.last_name, &self.first_name]).to_lowercase()
    }
}

/// The words of the texts with single spaces, like `unwordsNonEmpty`
pub fn words(texts: &[&str]) -> String {
    texts
        .iter()
        .flat_map(|text| text.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Customer {
    /// The name for the invoice or the company's name, if given, then the
    /// customer's own name, like `nameLines`
    pub fn name_lines(&self) -> Vec<String> {
        [
            self.billing_name.trim().to_string(),
            words(&[&self.first_name, &self.last_name]),
        ]
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect()
    }

    /// The street on one line, the postal code and city on the next, like
    /// `addressLines`
    pub fn address_lines(&self) -> Vec<String> {
        [
            self.street_address.trim().to_string(),
            words(&[&self.postal_code, &self.city]),
        ]
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect()
    }
}

/// Where customers collect their orders
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct PickupPoint {
    pub id: Uuid,
    pub name: String,
    /// The address and instructions, in lines
    pub details: String,
    /// Open: can be chosen on the order form
    pub enabled: bool,
}

impl PickupPoint {
    /// The name, then the details' lines
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.name.as_str())
            .chain(self.details.lines())
            .map(str::trim)
            .filter(|line| !line.is_empty())
    }
}

/// Which orders a list is of, by where they're collected
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AtPoint {
    #[default]
    Any,
    /// Those without a pickup point
    NotChosen,
    Point(Uuid),
}

impl AtPoint {
    /// For the queries' `($n OR pickup_point_id IS NOT DISTINCT FROM $m)`
    fn binds(self) -> (bool, Option<Uuid>) {
        match self {
            Self::Any => (true, None),
            Self::NotChosen => (false, None),
            Self::Point(id) => (false, Some(id)),
        }
    }
}

/// Which pickup points' orders a user sees, or delivers
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// Every order, also those without a point
    All,
    Points(Vec<Uuid>),
}

impl Reach {
    /// Whether it has an order with this pickup point, if any
    pub fn has(&self, point: Option<Uuid>) -> bool {
        match self {
            Self::All => true,
            Self::Points(ids) => point.is_some_and(|id| ids.contains(&id)),
        }
    }

    /// Those of the points that are in it
    pub fn of(&self, mut points: Vec<PickupPoint>) -> Vec<PickupPoint> {
        points.retain(|point| self.has(Some(point.id)));
        points
    }
}

/// The orders a deliverer delivers, and may take: those of their points.
/// All while no point has a deliverer, and for an admin.
pub async fn delivers(db: &PgPool, user: &AdminUser) -> sqlx::Result<Reach> {
    if user.roles.admin {
        return Ok(Reach::All);
    }
    // In one query, so that a change between two can't show everything
    let rows: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT pickup_point_id, user_id FROM pickup_point_deliverers")
            .fetch_all(db)
            .await?;
    if rows.is_empty() {
        return Ok(Reach::All);
    }
    Ok(Reach::Points(
        rows.into_iter()
            .filter(|(_, deliverer)| *deliverer == user.id)
            .map(|(point, _)| point)
            .collect(),
    ))
}

/// The orders a user who may see orders sees: a deliverer those they
/// deliver, the others all
pub async fn sees(db: &PgPool, user: &AdminUser) -> sqlx::Result<Reach> {
    if user.roles.sees_every_order() {
        return Ok(Reach::All);
    }
    delivers(db, user).await
}

/// The logins that are deliverers, A to Z, and their emails
pub async fn deliverers(db: &PgPool) -> sqlx::Result<Vec<(Uuid, String)>> {
    sqlx::query_as("SELECT id, email FROM users WHERE is_deliverer ORDER BY lower(email), id")
        .fetch_all(db)
        .await
}

/// The points' deliverers: a point and a user
pub async fn point_deliverers(db: &PgPool) -> sqlx::Result<Vec<(Uuid, Uuid)>> {
    sqlx::query_as("SELECT pickup_point_id, user_id FROM pickup_point_deliverers")
        .fetch_all(db)
        .await
}

/// Makes these the point's deliverers, instead of those it had; a login
/// that isn't a deliverer is left out
pub async fn set_point_deliverers(db: &PgPool, point: Uuid, users: &[Uuid]) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM pickup_point_deliverers WHERE pickup_point_id = $1")
        .bind(point)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO pickup_point_deliverers (pickup_point_id, user_id)
         SELECT $1, id FROM users WHERE is_deliverer AND id = ANY($2)",
    )
    .bind(point)
    .bind(users)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// The order's pickup point, if it has one; None if there's no such order
pub async fn point_of_order(db: &PgPool, order_id: Uuid) -> sqlx::Result<Option<Option<Uuid>>> {
    sqlx::query_scalar("SELECT pickup_point_id FROM orders WHERE id = $1")
        .bind(order_id)
        .fetch_optional(db)
        .await
}

/// Every pickup point, A to Z
pub async fn pickup_points(db: &PgPool) -> sqlx::Result<Vec<PickupPoint>> {
    sqlx::query_as("SELECT id, name, details, enabled FROM pickup_points ORDER BY lower(name), id")
        .fetch_all(db)
        .await
}

/// Those that can be chosen now, A to Z
pub async fn open_pickup_points(db: &PgPool) -> sqlx::Result<Vec<PickupPoint>> {
    let mut points = pickup_points(db).await?;
    points.retain(|point| point.enabled);
    Ok(points)
}

pub async fn pickup_point(db: &PgPool, id: Uuid) -> sqlx::Result<Option<PickupPoint>> {
    sqlx::query_as("SELECT id, name, details, enabled FROM pickup_points WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await
}

pub async fn create_pickup_point(db: &PgPool, point: &PickupPoint) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO pickup_points (name, details, enabled) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(&point.name)
    .bind(&point.details)
    .bind(point.enabled)
    .fetch_one(db)
    .await
}

pub async fn update_pickup_point(db: &PgPool, point: &PickupPoint) -> sqlx::Result<()> {
    sqlx::query("UPDATE pickup_points SET name = $2, details = $3, enabled = $4 WHERE id = $1")
        .bind(point.id)
        .bind(&point.name)
        .bind(&point.details)
        .bind(point.enabled)
        .execute(db)
        .await
        .map(drop)
}

/// Two made-up points, Helsinki and Turku, for the development database and
/// the demo
pub async fn create_example_pickup_points(
    conn: &mut sqlx::PgConnection,
) -> sqlx::Result<(Uuid, Uuid)> {
    let insert = "INSERT INTO pickup_points (name, details) VALUES ($1, $2) RETURNING id";
    let helsinki = sqlx::query_scalar(insert)
        .bind("Helsinki")
        .bind("Esimerkkikatu 1, 00100 Helsinki")
        .fetch_one(&mut *conn)
        .await?;
    let turku = sqlx::query_scalar(insert)
        .bind("Turku")
        .bind("Esimerkkitie 2, 20100 Turku")
        .fetch_one(&mut *conn)
        .await?;
    Ok((helsinki, turku))
}

/// Deletes a point without orders; false (and nothing deleted) if it has any,
/// or a letter to those who ordered there
pub async fn delete_pickup_point(db: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    let deleted = sqlx::query(
        "DELETE FROM pickup_points WHERE id = $1
           AND NOT EXISTS (SELECT 1 FROM orders WHERE pickup_point_id = $1)
           AND NOT EXISTS (SELECT 1 FROM newsletters WHERE pickup_point_id = $1)",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(deleted.rows_affected() == 1)
}

/// Moves an order to another pickup point. False if there's no such order.
pub async fn set_pickup_point(db: &PgPool, order_id: Uuid, point: Uuid) -> sqlx::Result<bool> {
    let done = sqlx::query(
        "UPDATE orders SET pickup_point_id = $2 WHERE id = $1 AND cancelled_at IS NULL",
    )
    .bind(order_id)
    .bind(point)
    .execute(db)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Bosco Falconeria first, then the other producers A to Z (`sortProducers`)
pub fn sort_producers(producers: &mut [Producer]) {
    producers.sort_by_key(|p| (p.name != "Bosco Falconeria", p.name.to_lowercase()));
}

/// Products with an ordering number first, lowest first; then by name, the
/// cheaper first when two share a name (`productOrder`)
pub fn product_order(p: &Product) -> (bool, Option<i32>, String, i32) {
    (
        p.ordering.is_none(),
        p.ordering,
        p.name.to_lowercase(),
        p.price,
    )
}

pub async fn last_welcome_message(db: &PgPool) -> sqlx::Result<Option<WelcomeMessage>> {
    sqlx::query_as(
        "SELECT text, is_ordering_enabled FROM welcome_messages ORDER BY published_at DESC LIMIT 1",
    )
    .fetch_optional(db)
    .await
}

/// The enabled producers in display order, and their enabled products: what
/// can be ordered
pub async fn catalog(db: &PgPool) -> sqlx::Result<(Vec<Producer>, Vec<Product>)> {
    let mut producers: Vec<Producer> =
        sqlx::query_as("SELECT id, name, description FROM producers WHERE enabled")
            .fetch_all(db)
            .await?;
    sort_producers(&mut producers);
    let mut products: Vec<Product> = sqlx::query_as(
        "SELECT products.id, producer_id, products.name, products.description, package, price, ordering
         FROM products JOIN producers ON producers.id = products.producer_id
         WHERE products.enabled AND producers.enabled",
    )
    .fetch_all(db)
    .await?;
    products.sort_by_key(product_order);
    Ok((producers, products))
}

/// Every product, also those that can't be ordered now
pub async fn all_products(db: &PgPool) -> sqlx::Result<Vec<Product>> {
    sqlx::query_as(
        "SELECT id, producer_id, name, description, package, price, ordering FROM products",
    )
    .fetch_all(db)
    .await
}

async fn insert_customer(
    db: impl sqlx::PgExecutor<'_>,
    customer: &NewCustomer,
) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO customers (first_name, last_name, billing_name, email, phone,
                                street_address, postal_code, city, reverse_name, subscribed_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, CASE WHEN $10 THEN NOW() END)
         RETURNING id",
    )
    .bind(&customer.first_name)
    .bind(&customer.last_name)
    .bind(&customer.billing_name)
    .bind(&customer.email)
    .bind(&customer.phone)
    .bind(&customer.street_address)
    .bind(&customer.postal_code)
    .bind(&customer.city)
    .bind(customer.reverse_name())
    .bind(customer.newsletter)
    .fetch_one(db)
    .await
}

/// Saves the customer, the order, its lines at the products' prices now (so
/// later price changes don't touch it) and, with `email`, the job that
/// emails the invoice, all or nothing. The email worker (worker.rs, or the
/// IHP app's) sends the email. An order taken in the admin has none.
pub async fn create_order(
    db: &PgPool,
    customer: &NewCustomer,
    lines: &[(&Product, i64)],
    pickup_point: Option<Uuid>,
    email: bool,
) -> sqlx::Result<Uuid> {
    let mut tx = db.begin().await?;
    let customer_id = insert_customer(&mut *tx, customer).await?;
    // Unticking the box is saying no to the newsletter, also for the email's
    // earlier orders and sign-ups
    if !customer.newsletter {
        unsubscribe_in(&mut tx, &customer.email).await?;
    }
    let order_id: Uuid = sqlx::query_scalar(
        "INSERT INTO orders (customer_id, pickup_point_id) VALUES ($1, $2) RETURNING id",
    )
    .bind(customer_id)
    .bind(pickup_point)
    .fetch_one(&mut *tx)
    .await?;
    for (product, quantity) in lines {
        sqlx::query(
            "INSERT INTO ordered_products (order_id, product_id, quantity, unit_price)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(order_id)
        .bind(product.id)
        .bind(i32::try_from(*quantity).map_err(|e| sqlx::Error::Encode(Box::new(e)))?)
        .bind(product.price)
        .execute(&mut *tx)
        .await?;
    }
    if email {
        sqlx::query("INSERT INTO email_order_jobs (order_id) VALUES ($1)")
            .bind(order_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(order_id)
}

/// A newsletter subscriber: a customer without an order
pub async fn create_subscriber(db: &PgPool, customer: &NewCustomer) -> sqlx::Result<()> {
    insert_customer(db, customer).await.map(|_| ())
}

/// A newsletter sign-up waiting for its confirmation
#[derive(Debug, Clone, FromRow)]
pub struct Signup {
    pub id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub email: String,
}

/// How long a sign-up's link works; then the sign-up is deleted
pub const SIGNUP_DAYS: i32 = 7;
/// Tries of a sign-up's email, over two days, see `next_signup`
const SIGNUP_ATTEMPTS: i32 = 10;
/// Sign-ups emailed in an hour at most. Anyone can have the form send an
/// email to any address, so a script mustn't get the sending account blocked,
/// which sends the orders too. The rest wait; the confirmed ones, whose rows
/// are gone, don't count.
pub const SIGNUPS_PER_HOUR: i32 = 30;

/// A sign-up to confirm, for the worker to email, unless the same address
/// signed up in the last day (a second press, or someone sending the form
/// for another again and again). The worker is woken as for an order.
pub async fn create_signup(db: &PgPool, customer: &NewCustomer) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    let inserted = sqlx::query(
        "INSERT INTO newsletter_signups (first_name, last_name, email)
         SELECT $1, $2, $3
         WHERE NOT EXISTS (
             SELECT 1 FROM newsletter_signups
             WHERE lower(trim(email)) = lower(trim($3))
               AND created_at > NOW() - interval '1 day')",
    )
    .bind(&customer.first_name)
    .bind(&customer.last_name)
    .bind(&customer.email)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() > 0 {
        sqlx::query("SELECT pg_notify('job_available_email_order_jobs', '')")
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// The next sign-up whose email is due, if one may go this hour: not sent,
/// and tried fewer than 10 times: again after 30 seconds, then after four
/// times as long each time, at most 12 hours, so for two days in all, over a
/// longer fault too. Its try is counted.
pub async fn next_signup(db: &PgPool) -> sqlx::Result<Option<Signup>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE newsletter_signups SET attempts = attempts + 1, tried_at = NOW()
         WHERE id = (
             SELECT id FROM newsletter_signups
             WHERE sent_at IS NULL AND attempts < {SIGNUP_ATTEMPTS}
               AND created_at > NOW() - interval '{SIGNUP_DAYS} days'
               AND (tried_at IS NULL OR tried_at < NOW()
                    - LEAST(interval '30 seconds' * 4 ^ (attempts - 1), interval '12 hours'))
               AND (SELECT COUNT(*) FROM newsletter_signups
                    WHERE tried_at > NOW() - interval '1 hour') < {SIGNUPS_PER_HOUR}
             ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED)
         RETURNING id, first_name, last_name, email"
    )))
    .fetch_optional(db)
    .await
}

/// The sign-up's email went (`error` None), or failed
pub async fn signup_tried(db: &PgPool, id: Uuid, error: Option<&str>) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE newsletter_signups
         SET sent_at = CASE WHEN $2::text IS NULL THEN NOW() END, last_error = $2
         WHERE id = $1",
    )
    .bind(id)
    .bind(error)
    .execute(db)
    .await
    .map(drop)
}

/// Confirms the sign-up of the link: the customer is on the newsletter,
/// and the sign-up is gone. None if the link is unknown, used or expired.
pub async fn confirm_signup(db: &PgPool, id: Uuid) -> sqlx::Result<Option<String>> {
    let mut tx = db.begin().await?;
    let signup: Option<Signup> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "DELETE FROM newsletter_signups
         WHERE id = $1 AND created_at > NOW() - interval '{SIGNUP_DAYS} days'
         RETURNING id, first_name, last_name, email"
    )))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(signup) = signup else {
        return Ok(None);
    };
    let customer = NewCustomer {
        first_name: signup.first_name,
        last_name: signup.last_name,
        email: signup.email.clone(),
        newsletter: true,
        ..NewCustomer::default()
    };
    insert_customer(&mut *tx, &customer).await?;
    tx.commit().await?;
    Ok(Some(signup.email))
}

/// Deletes the sign-ups whose link has expired, as the privacy notice says
pub async fn purge_signups(db: &PgPool) -> sqlx::Result<u64> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM newsletter_signups WHERE created_at <= NOW() - interval '{SIGNUP_DAYS} days'"
    )))
    .execute(db)
    .await
    .map(|done| done.rows_affected())
}

/// An order with its customer, its lines grouped by producer in display
/// order, the total in cents, and where it's collected, if chosen
pub struct Invoice {
    pub order: Order,
    pub producers: Vec<(Producer, Vec<OrderLine>)>,
    pub total: i64,
    pub pickup_point: Option<PickupPoint>,
}

pub async fn invoice(db: &PgPool, order_id: Uuid) -> sqlx::Result<Option<Invoice>> {
    let Some(order): Option<Order> = sqlx::query_as(
        "SELECT ordered_at, invoiced_at, paid_at, delivered_at, cancelled_at,
                email, phone, first_name, last_name,
                street_address, postal_code, city, billing_name
         FROM orders JOIN customers ON customers.id = orders.customer_id
         WHERE orders.id = $1",
    )
    .bind(order_id)
    .fetch_optional(db)
    .await?
    else {
        return Ok(None);
    };
    let pickup_point = sqlx::query_as(
        "SELECT pickup_points.id, name, details, enabled
         FROM orders JOIN pickup_points ON pickup_points.id = pickup_point_id
         WHERE orders.id = $1",
    )
    .bind(order_id)
    .fetch_optional(db)
    .await?;
    let lines: Vec<OrderLine> = sqlx::query_as(
        "SELECT quantity, unit_price, products.id, producer_id, name, description, package,
                price, ordering
         FROM ordered_products JOIN products ON products.id = ordered_products.product_id
         WHERE order_id = $1",
    )
    .bind(order_id)
    .fetch_all(db)
    .await?;
    let total = lines
        .iter()
        .map(|line| i64::from(line.unit_price) * i64::from(line.quantity))
        .sum();
    let ids: Vec<Uuid> = lines.iter().map(|line| line.product.producer_id).collect();
    let mut producers: Vec<Producer> =
        sqlx::query_as("SELECT id, name, description FROM producers WHERE id = ANY($1)")
            .bind(&ids)
            .fetch_all(db)
            .await?;
    sort_producers(&mut producers);
    let mut by_producer: HashMap<Uuid, Vec<OrderLine>> = HashMap::new();
    for line in lines {
        by_producer
            .entry(line.product.producer_id)
            .or_default()
            .push(line);
    }
    let producers = producers
        .into_iter()
        .map(|producer| {
            let mut lines = by_producer.remove(&producer.id).unwrap_or_default();
            lines.sort_by_key(|line| product_order(&line.product));
            (producer, lines)
        })
        .collect();
    Ok(Some(Invoice {
        order,
        producers,
        total,
        pickup_point,
    }))
}

/// The newest payment instructions
pub async fn payment_instruction(db: &PgPool) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT text FROM payment_instructions ORDER BY published_at DESC LIMIT 1")
        .fetch_optional(db)
        .await
}

/// A login to the admin
#[derive(Debug, FromRow)]
pub struct User {
    pub id: Uuid,
    pub password_hash: String,
    pub locked_at: Option<Timestamp>,
    pub failed_login_attempts: i32,
}

/// After this many wrong passwords in a row a login is locked, for an
/// hour: IHP's default and its `lockDuration` (in `login_attempt`)
pub const MAX_FAILED_LOGINS: i32 = 10;

/// The login with this email, whatever its case, as IHP finds it
pub async fn user_by_email(db: &PgPool, email: &str) -> sqlx::Result<Option<User>> {
    sqlx::query_as(
        "SELECT id, password_hash, locked_at, failed_login_attempts FROM users
         WHERE LOWER(email) = LOWER($1) LIMIT 1",
    )
    .bind(email)
    .fetch_optional(db)
    .await
}

/// A new session for a login, with the user's ended ones cleared away
pub async fn start_session(db: &PgPool, user: Uuid) -> sqlx::Result<Uuid> {
    let mut tx = db.begin().await?;
    sqlx::query(
        "DELETE FROM user_sessions WHERE user_id = $1 AND created_at <= NOW() - INTERVAL '30 days'",
    )
    .bind(user)
    .execute(&mut *tx)
    .await?;
    let id = sqlx::query_scalar("INSERT INTO user_sessions (user_id) VALUES ($1) RETURNING id")
        .bind(user)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(id)
}

/// When the user's other sessions, besides `session`, began, oldest first:
/// the other browsers they are logged in on, while those last
pub async fn other_sessions(
    db: &PgPool,
    user: Uuid,
    session: Uuid,
) -> sqlx::Result<Vec<Timestamp>> {
    sqlx::query_scalar(
        "SELECT created_at FROM user_sessions WHERE user_id = $1 AND id <> $2
         AND created_at > NOW() - INTERVAL '30 days' ORDER BY created_at",
    )
    .bind(user)
    .bind(session)
    .fetch_all(db)
    .await
}

/// Ends the user's sessions but `session`, returning how many ended
pub async fn end_other_sessions(db: &PgPool, user: Uuid, session: Uuid) -> sqlx::Result<u64> {
    sqlx::query("DELETE FROM user_sessions WHERE user_id = $1 AND id <> $2")
        .bind(user)
        .bind(session)
        .execute(db)
        .await
        .map(|done| done.rows_affected())
}

/// Logging out: the session ends, whoever has its cookie
pub async fn end_session(db: &PgPool, session: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM user_sessions WHERE id = $1")
        .bind(session)
        .execute(db)
        .await
        .map(drop)
}

/// The password was right: the attempt wasn't a wrong one after all, nor
/// are those before it, and a lock it set is lifted
pub async fn login_succeeded(db: &PgPool, user: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET failed_login_attempts = 0, locked_at = NULL WHERE id = $1")
        .bind(user)
        .execute(db)
        .await
        .map(drop)
}

/// A password about to be checked, counted first as a wrong one, so that
/// guesses sent at once can't get past the lock: the login is locked when
/// it's the last one allowed, for an hour. False when it's locked already,
/// and then not counted.
pub async fn login_attempt(db: &PgPool, user: Uuid) -> sqlx::Result<bool> {
    let counted = sqlx::query(
        "UPDATE users
         SET failed_login_attempts = failed_login_attempts + 1,
             locked_at = CASE WHEN failed_login_attempts + 1 >= $2 THEN NOW() ELSE locked_at END
         WHERE id = $1 AND (locked_at IS NULL OR locked_at <= NOW() - INTERVAL '1 hour')",
    )
    .bind(user)
    .bind(MAX_FAILED_LOGINS)
    .execute(db)
    .await?;
    Ok(counted.rows_affected() == 1)
}

/// The roles a login has, see the IHP app's `Application/Permission.hs`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Roles {
    pub admin: bool,
    pub deliverer: bool,
    pub promoter: bool,
}

/// The demo login's user with these roles, unlocked, made on its first use
/// with a password nobody knows (`ensureDemoUser`)
pub async fn ensure_demo_user(
    db: &PgPool,
    email: &str,
    roles: Roles,
    password_hash: impl FnOnce() -> String,
) -> sqlx::Result<Uuid> {
    let existing: Option<Uuid> = sqlx::query_scalar(
        "UPDATE users
         SET is_admin = $2, is_deliverer = $3, is_promoter = $4,
             locked_at = NULL, failed_login_attempts = 0
         WHERE id = (SELECT id FROM users WHERE email = $1 LIMIT 1)
         RETURNING id",
    )
    .bind(email)
    .bind(roles.admin)
    .bind(roles.deliverer)
    .bind(roles.promoter)
    .fetch_optional(db)
    .await?;
    if let Some(id) = existing {
        return Ok(id);
    }
    sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_admin, is_deliverer, is_promoter)
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(email)
    .bind(password_hash())
    .bind(roles.admin)
    .bind(roles.deliverer)
    .bind(roles.promoter)
    .fetch_one(db)
    .await
}

/// A logged-in user, for the admin's pages
#[derive(Debug, Clone)]
pub struct AdminUser {
    pub id: Uuid,
    pub email: String,
    pub roles: Roles,
}

/// The logged-in user, if their login and its session still exist: the
/// session for 30 days from the login, as long as the cookie
pub async fn admin_user(db: &PgPool, id: Uuid, session: Uuid) -> sqlx::Result<Option<AdminUser>> {
    let row: Option<(String, bool, bool, bool)> = sqlx::query_as(
        "SELECT email, is_admin, is_deliverer, is_promoter FROM users
         WHERE id = $1 AND EXISTS (
             SELECT 1 FROM user_sessions
             WHERE id = $2 AND user_id = $1 AND created_at > NOW() - INTERVAL '30 days'
         )",
    )
    .bind(id)
    .bind(session)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(email, admin, deliverer, promoter)| AdminUser {
        id,
        email,
        roles: Roles {
            admin,
            deliverer,
            promoter,
        },
    }))
}

/// An order in the admin's list, with its customer's names, city and price
#[derive(Debug, Clone, FromRow)]
pub struct ListedOrder {
    pub id: Uuid,
    pub ordered_at: Timestamp,
    pub invoiced_at: Option<Timestamp>,
    pub paid_at: Option<Timestamp>,
    pub delivered_at: Option<Timestamp>,
    pub first_name: String,
    pub last_name: String,
    pub reverse_name: String,
    pub billing_name: String,
    pub city: String,
    pub pickup_point_id: Option<Uuid>,
    /// The sum of its lines, in cents
    pub price: i64,
}

/// Which orders the admin's list leaves out, besides the cancelled ones
#[derive(Debug, Default, Clone, Copy)]
pub struct Unhandled {
    pub invoiced: bool,
    pub paid: bool,
    pub delivered: bool,
}

/// The year's orders that weren't cancelled (the year in UTC), less those
/// handled in the ways `exclude` says and those collected elsewhere than
/// `at`, in no particular order
pub async fn orders_of_year(
    db: &PgPool,
    year: i32,
    exclude: Unhandled,
    at: AtPoint,
) -> sqlx::Result<Vec<ListedOrder>> {
    let (anywhere, point) = at.binds();
    sqlx::query_as(
        "SELECT orders.id, ordered_at, invoiced_at, paid_at, delivered_at,
                first_name, last_name, reverse_name, billing_name, city,
                pickup_point_id,
                COALESCE((SELECT SUM(unit_price::int8 * quantity) FROM ordered_products
                          WHERE order_id = orders.id), 0)::int8 AS price
         FROM orders JOIN customers ON customers.id = orders.customer_id
         WHERE cancelled_at IS NULL
           AND ordered_at >= make_timestamptz($1, 1, 1, 0, 0, 0, 'UTC')
           AND ordered_at < make_timestamptz($1 + 1, 1, 1, 0, 0, 0, 'UTC')
           AND (NOT $2 OR invoiced_at IS NULL)
           AND (NOT $3 OR paid_at IS NULL)
           AND (NOT $4 OR delivered_at IS NULL)
           AND ($5 OR pickup_point_id IS NOT DISTINCT FROM $6)",
    )
    .bind(year)
    .bind(exclude.invoiced)
    .bind(exclude.paid)
    .bind(exclude.delivered)
    .bind(anywhere)
    .bind(point)
    .fetch_all(db)
    .await
}

/// The years from the first order's to the last one's (in UTC), cancelled
/// ones included; this year's alone when there are none
pub async fn order_years(db: &PgPool) -> sqlx::Result<std::ops::RangeInclusive<i32>> {
    let (first, last): (Option<i32>, Option<i32>) = sqlx::query_as(
        "SELECT EXTRACT(YEAR FROM MIN(ordered_at) AT TIME ZONE 'UTC')::int4,
                EXTRACT(YEAR FROM MAX(ordered_at) AT TIME ZONE 'UTC')::int4
         FROM orders",
    )
    .fetch_one(db)
    .await?;
    let now = i32::from(TimeZone::UTC.to_datetime(jiff::Timestamp::now()).year());
    Ok(first.unwrap_or(now)..=last.unwrap_or(now))
}

/// A time the order's invoice was emailed, or is to be
#[derive(Debug, FromRow)]
pub struct EmailJob {
    /// IHP's job status, e.g. `job_status_succeeded`
    pub status: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub last_error: Option<String>,
}

/// Every time the order's invoice was emailed, or is to be, oldest first
pub async fn email_jobs(db: &PgPool, order_id: Uuid) -> sqlx::Result<Vec<EmailJob>> {
    sqlx::query_as(
        "SELECT status::text, created_at, updated_at, last_error FROM email_order_jobs
         WHERE order_id = $1 ORDER BY created_at",
    )
    .bind(order_id)
    .fetch_all(db)
    .await
}

/// A step of an order's handling, its time column
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Invoiced,
    Paid,
    Delivered,
    /// Delivered by mistake: takes the mark away
    Undelivered,
    Cancelled,
}

/// What marking an order's step did
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marked {
    Done,
    /// The step was done already, or the order is cancelled (or, to cancel,
    /// paid): a second click or an old page changes nothing
    AlreadyDone,
    NoSuchOrder,
}

/// Marks the order's step done now, as the admin's buttons do, unless it's
/// done already or the order is cancelled; a paid order isn't cancelled.
pub async fn mark(db: &PgPool, order_id: Uuid, step: Step) -> sqlx::Result<Marked> {
    let sql = match step {
        Step::Invoiced => {
            "UPDATE orders SET invoiced_at = NOW()
             WHERE id = $1 AND invoiced_at IS NULL AND cancelled_at IS NULL"
        }
        Step::Paid => {
            "UPDATE orders SET paid_at = NOW()
             WHERE id = $1 AND paid_at IS NULL AND cancelled_at IS NULL"
        }
        Step::Delivered => {
            "UPDATE orders SET delivered_at = NOW()
             WHERE id = $1 AND delivered_at IS NULL AND cancelled_at IS NULL"
        }
        Step::Undelivered => {
            "UPDATE orders SET delivered_at = NULL
             WHERE id = $1 AND delivered_at IS NOT NULL AND cancelled_at IS NULL"
        }
        Step::Cancelled => {
            "UPDATE orders SET cancelled_at = NOW()
             WHERE id = $1 AND cancelled_at IS NULL AND paid_at IS NULL"
        }
    };
    let done = sqlx::query(sql).bind(order_id).execute(db).await?;
    if done.rows_affected() == 1 {
        return Ok(Marked::Done);
    }
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM orders WHERE id = $1)")
        .bind(order_id)
        .fetch_one(db)
        .await?;
    Ok(if exists {
        Marked::AlreadyDone
    } else {
        Marked::NoSuchOrder
    })
}

/// The order's customer's email and whether it was cancelled, if there's
/// such an order
pub async fn order_email(db: &PgPool, order_id: Uuid) -> sqlx::Result<Option<(String, bool)>> {
    sqlx::query_as(
        "SELECT email, cancelled_at IS NOT NULL FROM orders
         JOIN customers ON customers.id = orders.customer_id WHERE orders.id = $1",
    )
    .bind(order_id)
    .fetch_optional(db)
    .await
}

/// Emails the invoice again: a job for the worker, as on ordering
pub async fn queue_invoice_email(db: &PgPool, order_id: Uuid) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO email_order_jobs (order_id) VALUES ($1)")
        .bind(order_id)
        .execute(db)
        .await
        .map(drop)
}

/// Every producer and product, also those that can't be ordered now, in
/// display order: what the admin can take an order of
pub async fn whole_catalog(db: &PgPool) -> sqlx::Result<(Vec<Producer>, Vec<Product>)> {
    let mut producers: Vec<Producer> =
        sqlx::query_as("SELECT id, name, description FROM producers")
            .fetch_all(db)
            .await?;
    sort_producers(&mut producers);
    let mut products = all_products(db).await?;
    products.sort_by_key(product_order);
    Ok((producers, products))
}

/// How many of a product were ordered, in orders that weren't cancelled,
/// for each `K`: a year, a pickup point (None: not chosen), or an order
#[derive(Debug)]
pub struct ProductCounts<K> {
    pub product: Product,
    pub counts: HashMap<K, i64>,
}

/// The counts by product, in display order, and the producers of these in
/// display order
async fn by_product<K: Eq + std::hash::Hash>(
    db: &PgPool,
    rows: impl Iterator<Item = (Product, K, i64)>,
) -> sqlx::Result<(Vec<Producer>, Vec<ProductCounts<K>>)> {
    let mut products: Vec<ProductCounts<K>> = Vec::new();
    for (product, key, quantity) in rows {
        match products.iter_mut().find(|p| p.product.id == product.id) {
            Some(known) => {
                known.counts.insert(key, quantity);
            }
            None => products.push(ProductCounts {
                counts: HashMap::from([(key, quantity)]),
                product,
            }),
        }
    }
    products.sort_by_key(|p| product_order(&p.product));
    let ids: Vec<Uuid> = products.iter().map(|p| p.product.producer_id).collect();
    let mut producers: Vec<Producer> =
        sqlx::query_as("SELECT id, name, description FROM producers WHERE id = ANY($1)")
            .bind(&ids)
            .fetch_all(db)
            .await?;
    sort_producers(&mut producers);
    Ok((producers, products))
}

/// The products ordered in a year (in UTC), with how many of each are
/// collected at each pickup point; and the producers of these
pub async fn products_by_point(
    db: &PgPool,
    year: i32,
) -> sqlx::Result<(Vec<Producer>, Vec<ProductCounts<Option<Uuid>>>)> {
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        product: Product,
        pickup_point_id: Option<Uuid>,
        quantity: i64,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT products.id, producer_id, name, description, package, price, ordering,
                pickup_point_id, SUM(quantity)::int8 AS quantity
         FROM ordered_products
         JOIN orders ON orders.id = ordered_products.order_id
         JOIN products ON products.id = ordered_products.product_id
         WHERE cancelled_at IS NULL
           AND ordered_at >= make_timestamptz($1, 1, 1, 0, 0, 0, 'UTC')
           AND ordered_at < make_timestamptz($1 + 1, 1, 1, 0, 0, 0, 'UTC')
         GROUP BY products.id, pickup_point_id",
    )
    .bind(year)
    .fetch_all(db)
    .await?;
    by_product(
        db,
        rows.into_iter()
            .map(|row| (row.product, row.pickup_point_id, row.quantity)),
    )
    .await
}

/// The products of these orders, in display order, with how many of each
/// every order has; and the producers of these
pub async fn products_by_order(
    db: &PgPool,
    orders: &[Uuid],
) -> sqlx::Result<(Vec<Producer>, Vec<ProductCounts<Uuid>>)> {
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        product: Product,
        order_id: Uuid,
        pieces: i64,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT products.id, producer_id, name, description, package, price, ordering,
                order_id, SUM(quantity)::int8 AS pieces
         FROM ordered_products
         JOIN products ON products.id = ordered_products.product_id
         WHERE order_id = ANY($1)
         GROUP BY products.id, order_id",
    )
    .bind(orders)
    .fetch_all(db)
    .await?;
    by_product(
        db,
        rows.into_iter()
            .map(|row| (row.product, row.order_id, row.pieces)),
    )
    .await
}

/// Every product ever ordered, in display order, with how many of it were
/// ordered each year (in UTC), and the producers of these in display order
pub async fn ordered_products(
    db: &PgPool,
) -> sqlx::Result<(Vec<Producer>, Vec<ProductCounts<i32>>)> {
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        product: Product,
        year: i32,
        quantity: i64,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT products.id, producer_id, name, description, package, price, ordering,
                EXTRACT(YEAR FROM ordered_at AT TIME ZONE 'UTC')::int4 AS year,
                SUM(quantity)::int8 AS quantity
         FROM ordered_products
         JOIN orders ON orders.id = ordered_products.order_id
         JOIN products ON products.id = ordered_products.product_id
         WHERE cancelled_at IS NULL
         GROUP BY products.id, year",
    )
    .fetch_all(db)
    .await?;
    by_product(
        db,
        rows.into_iter()
            .map(|row| (row.product, row.year, row.quantity)),
    )
    .await
}

/// The admin's published texts: the welcome message, which also opens
/// and closes ordering, the payment instructions and the privacy notice
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKind {
    Welcome,
    Payment,
    Privacy,
}

/// The privacy notice shown, the newest, and when it was published
/// Whether the admin has published a privacy notice
pub async fn privacy_notice_published(db: &PgPool) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM privacy_notices)")
        .fetch_one(db)
        .await
}

pub async fn privacy_notice(db: &PgPool) -> sqlx::Result<Option<(String, Timestamp)>> {
    sqlx::query_as(
        "SELECT text, published_at FROM privacy_notices ORDER BY published_at DESC, id LIMIT 1",
    )
    .fetch_optional(db)
    .await
}

/// A welcome message or payment instructions
#[derive(Debug, Clone, FromRow)]
pub struct Published {
    pub id: Uuid,
    pub text: String,
    pub published_at: Timestamp,
    /// Ordering is open: welcome messages only
    pub is_ordering_enabled: Option<bool>,
}

/// All of them: welcome messages newest first, payment instructions
/// oldest first (IHP listed these in no particular order)
pub async fn all_published(db: &PgPool, kind: TextKind) -> sqlx::Result<Vec<Published>> {
    let sql = match kind {
        TextKind::Welcome => {
            "SELECT id, text, published_at, is_ordering_enabled FROM welcome_messages
             ORDER BY published_at DESC"
        }
        TextKind::Payment => {
            "SELECT id, text, published_at, NULL::bool AS is_ordering_enabled
             FROM payment_instructions ORDER BY published_at, id"
        }
        TextKind::Privacy => {
            "SELECT id, text, published_at, NULL::bool AS is_ordering_enabled
             FROM privacy_notices ORDER BY published_at DESC, id"
        }
    };
    sqlx::query_as(sql).fetch_all(db).await
}

pub async fn published(db: &PgPool, kind: TextKind, id: Uuid) -> sqlx::Result<Option<Published>> {
    let sql = match kind {
        TextKind::Welcome => {
            "SELECT id, text, published_at, is_ordering_enabled FROM welcome_messages WHERE id = $1"
        }
        TextKind::Payment => {
            "SELECT id, text, published_at, NULL::bool AS is_ordering_enabled
             FROM payment_instructions WHERE id = $1"
        }
        TextKind::Privacy => {
            "SELECT id, text, published_at, NULL::bool AS is_ordering_enabled
             FROM privacy_notices WHERE id = $1"
        }
    };
    sqlx::query_as(sql).bind(id).fetch_optional(db).await
}

/// Publishes a new one now
pub async fn create_published(
    db: &PgPool,
    user: Uuid,
    kind: TextKind,
    text: &str,
    is_ordering_enabled: bool,
) -> sqlx::Result<Uuid> {
    match kind {
        TextKind::Welcome => sqlx::query_scalar(
            "INSERT INTO welcome_messages (text, is_ordering_enabled) VALUES ($1, $2) RETURNING id",
        )
        .bind(text)
        .bind(is_ordering_enabled)
        .fetch_one(db)
        .await,
        TextKind::Payment => {
            let mut tx = db.begin().await?;
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO payment_instructions (text) VALUES ($1) RETURNING id",
            )
            .bind(text)
            .fetch_one(&mut *tx)
            .await?;
            let of = Texts::PaymentInstruction(id);
            record_text_changes(&mut tx, user, of, &[("text", "", text)]).await?;
            tx.commit().await?;
            Ok(id)
        }
        TextKind::Privacy => {
            sqlx::query_scalar("INSERT INTO privacy_notices (text) VALUES ($1) RETURNING id")
                .bind(text)
                .fetch_one(db)
                .await
        }
    }
}

/// Changes one; its publishing time stays. A payment instruction's change
/// is recorded, by whom and from what: its account is on every invoice.
pub async fn update_published(
    db: &PgPool,
    user: Uuid,
    kind: TextKind,
    changed: &Published,
) -> sqlx::Result<()> {
    if kind == TextKind::Payment {
        let mut tx = db.begin().await?;
        let before: Option<String> =
            sqlx::query_scalar("SELECT text FROM payment_instructions WHERE id = $1 FOR UPDATE")
                .bind(changed.id)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(before) = before else {
            return Ok(());
        };
        sqlx::query("UPDATE payment_instructions SET text = $2 WHERE id = $1")
            .bind(changed.id)
            .bind(&changed.text)
            .execute(&mut *tx)
            .await?;
        let of = Texts::PaymentInstruction(changed.id);
        record_text_changes(&mut tx, user, of, &[("text", &before, &changed.text)]).await?;
        return tx.commit().await;
    }
    let query = match kind {
        TextKind::Welcome => sqlx::query(
            "UPDATE welcome_messages SET text = $2, is_ordering_enabled = $3 WHERE id = $1",
        )
        .bind(changed.id)
        .bind(&changed.text)
        .bind(changed.is_ordering_enabled.unwrap_or(false)),
        TextKind::Payment => sqlx::query("UPDATE payment_instructions SET text = $2 WHERE id = $1")
            .bind(changed.id)
            .bind(&changed.text),
        TextKind::Privacy => sqlx::query("UPDATE privacy_notices SET text = $2 WHERE id = $1")
            .bind(changed.id)
            .bind(&changed.text),
    };
    query.execute(db).await.map(drop)
}

/// Deletes one; a payment instruction's deletion is recorded like a change
pub async fn delete_published(
    db: &PgPool,
    user: Uuid,
    kind: TextKind,
    id: Uuid,
) -> sqlx::Result<()> {
    if kind == TextKind::Payment {
        let mut tx = db.begin().await?;
        let before: Option<String> =
            sqlx::query_scalar("DELETE FROM payment_instructions WHERE id = $1 RETURNING text")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(before) = before {
            let of = Texts::PaymentInstruction(id);
            record_text_changes(&mut tx, user, of, &[("text", &before, "")]).await?;
        }
        return tx.commit().await;
    }
    let sql = match kind {
        TextKind::Welcome => "DELETE FROM welcome_messages WHERE id = $1",
        TextKind::Payment => "DELETE FROM payment_instructions WHERE id = $1",
        TextKind::Privacy => "DELETE FROM privacy_notices WHERE id = $1",
    };
    sqlx::query(sql).bind(id).execute(db).await.map(drop)
}

/// A customer as the admin sees and edits them
#[derive(Debug, FromRow)]
pub struct AdminCustomer {
    pub id: Uuid,
    #[sqlx(flatten)]
    pub customer: Customer,
    /// The name and address as written before they were split into their
    /// parts (migration 1794227624), to check the parts against
    pub name: String,
    pub address: String,
    /// Since when they get the newsletter, or when they last left it
    pub subscribed_at: Option<Timestamp>,
    pub unsubscribed_at: Option<Timestamp>,
}

/// One customer per name and email, A to Z by the last name, each one's
/// newest: a customer who ordered every year is in once, as they wrote it
/// last, and two people of the same name are both there
pub async fn customers_by_name(db: &PgPool) -> sqlx::Result<Vec<AdminCustomer>> {
    sqlx::query_as(
        "SELECT DISTINCT ON (reverse_name, lower(trim(email)))
                id, email, phone, first_name, last_name, street_address,
                postal_code, city, billing_name, name, address, subscribed_at, unsubscribed_at
         FROM customers
         -- Not those whose names were cleared after the accounting period
         WHERE NOT (name = '' AND first_name = '' AND last_name = '')
         ORDER BY reverse_name, lower(trim(email)), created_at DESC, id",
    )
    .fetch_all(db)
    .await
}

pub async fn admin_customer(db: &PgPool, id: Uuid) -> sqlx::Result<Option<AdminCustomer>> {
    sqlx::query_as(
        "SELECT id, email, phone, first_name, last_name, street_address, postal_code, city,
                billing_name, name, address, subscribed_at, unsubscribed_at
         FROM customers WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

/// A customer the admin adds, e.g. for the newsletter
pub async fn create_customer(db: &PgPool, customer: &NewCustomer) -> sqlx::Result<Uuid> {
    insert_customer(db, customer).await
}

pub async fn update_customer(db: &PgPool, id: Uuid, customer: &NewCustomer) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE customers
         SET first_name = $2, last_name = $3, billing_name = $4, email = $5, phone = $6,
             street_address = $7, postal_code = $8, city = $9, reverse_name = $10
         WHERE id = $1",
    )
    .bind(id)
    .bind(&customer.first_name)
    .bind(&customer.last_name)
    .bind(&customer.billing_name)
    .bind(&customer.email)
    .bind(&customer.phone)
    .bind(&customer.street_address)
    .bind(&customer.postal_code)
    .bind(&customer.city)
    .bind(customer.reverse_name())
    .execute(db)
    .await
    .map(drop)
}

/// Deletes a customer without orders, and the newsletters' emails to them
/// unless another customer has the same address; false (and nothing deleted)
/// if they have any orders
pub async fn delete_customer(db: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    let mut tx = db.begin().await?;
    let deleted: Option<String> = sqlx::query_scalar(
        "DELETE FROM customers WHERE id = $1
           AND NOT EXISTS (SELECT 1 FROM orders WHERE customer_id = $1)
         RETURNING email",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(email) = deleted else {
        return Ok(false);
    };
    let left: Vec<String> = sqlx::query_scalar("SELECT email FROM customers")
        .fetch_all(&mut *tx)
        .await?;
    if !left.iter().any(|other| same_email(other, &email)) {
        crate::newsletters::erase(&mut tx, &[email]).await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// An email as the newsletter compares them: trimmed and in lower case, in
/// Rust, as PostgreSQL leaves ä and the like alone in a database without a
/// locale
pub(crate) fn same_email(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Takes the email off the newsletter: every customer with it, as each
/// order saves the customer again. The number of customers it was taken
/// off, 0 when it wasn't on it.
pub async fn unsubscribe(db: &PgPool, email: &str) -> sqlx::Result<u64> {
    let mut tx = db.begin().await?;
    let count = unsubscribe_in(&mut tx, email).await?;
    tx.commit().await?;
    Ok(count)
}

pub(crate) async fn unsubscribe_in(
    conn: &mut sqlx::PgConnection,
    email: &str,
) -> sqlx::Result<u64> {
    let subscribed: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, email FROM customers WHERE subscribed_at IS NOT NULL")
            .fetch_all(&mut *conn)
            .await?;
    let ids: Vec<Uuid> = subscribed
        .into_iter()
        .filter(|(_, other)| same_email(other, email))
        .map(|(id, _)| id)
        .collect();
    if ids.is_empty() {
        return Ok(0);
    }
    let count = sqlx::query(
        "UPDATE customers SET subscribed_at = NULL, unsubscribed_at = NOW()
         WHERE id = ANY($1)",
    )
    .bind(&ids)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    // Of those only on the newsletter, with no order to keep for the
    // accounts, only the note that they left stays: the email
    let left = format!("UPDATE customers SET {CLEARED} WHERE id = ANY($1) AND {NO_ORDERS}");
    sqlx::query(sqlx::AssertSqlSafe(left))
        .bind(&ids)
        .execute(&mut *conn)
        .await?;
    Ok(count)
}

/// All but the email cleared
const CLEARED: &str = "name = '', first_name = '', last_name = '', reverse_name = '',
     phone = '', address = '', street_address = '', postal_code = '', city = '',
     billing_name = '', last_modified_at = NOW()";

const NO_ORDERS: &str = "NOT EXISTS (SELECT 1 FROM orders WHERE orders.customer_id = customers.id)";

/// Puts the customer on the newsletter again, when they ask the admin to
pub async fn resubscribe(db: &PgPool, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE customers SET subscribed_at = COALESCE(subscribed_at, NOW()) WHERE id = $1")
        .bind(id)
        .execute(db)
        .await
        .map(drop)
}

/// A producer as the admin edits it
#[derive(Debug, Clone, FromRow)]
pub struct CatalogProducer {
    pub id: Uuid,
    pub name: String,
    pub subject: String,
    pub description: String,
    /// Shown on the order form
    pub enabled: bool,
}

/// Every producer, by name as the database sorts them
pub async fn catalog_producers(db: &PgPool) -> sqlx::Result<Vec<CatalogProducer>> {
    sqlx::query_as("SELECT id, name, subject, description, enabled FROM producers ORDER BY name")
        .fetch_all(db)
        .await
}

pub async fn catalog_producer(db: &PgPool, id: Uuid) -> sqlx::Result<Option<CatalogProducer>> {
    sqlx::query_as("SELECT id, name, subject, description, enabled FROM producers WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await
}

/// A change of a product's or producer's text, and who made it
#[derive(Debug, FromRow)]
pub struct TextChange {
    pub created_at: Timestamp,
    pub email: String,
    pub field_name: String,
    pub text_before: String,
    pub text_after: String,
}

/// What a text change is of
#[derive(Debug, Clone, Copy)]
pub enum Texts {
    Producer(Uuid),
    Product(Uuid),
    PaymentInstruction(Uuid),
}

/// The text changes of a producer or product, newest first
pub async fn text_changes(db: &PgPool, of: Texts) -> sqlx::Result<Vec<TextChange>> {
    let (sql, id) = match of {
        Texts::Producer(id) => (
            "SELECT text_changes.created_at, email, field_name, text_before, text_after
             FROM text_changes JOIN users ON users.id = text_changes.user_id
             WHERE producer_id = $1 ORDER BY text_changes.created_at DESC",
            id,
        ),
        Texts::Product(id) => (
            "SELECT text_changes.created_at, email, field_name, text_before, text_after
             FROM text_changes JOIN users ON users.id = text_changes.user_id
             WHERE product_id = $1 ORDER BY text_changes.created_at DESC",
            id,
        ),
        Texts::PaymentInstruction(id) => (
            "SELECT text_changes.created_at, email, field_name, text_before, text_after
             FROM text_changes JOIN users ON users.id = text_changes.user_id
             WHERE payment_instruction_id = $1 ORDER BY text_changes.created_at DESC",
            id,
        ),
    };
    sqlx::query_as(sql).bind(id).fetch_all(db).await
}

/// The changes of all the payment instructions, also of deleted ones,
/// newest first
pub async fn payment_instruction_changes(db: &PgPool) -> sqlx::Result<Vec<TextChange>> {
    sqlx::query_as(
        "SELECT text_changes.created_at, email, field_name, text_before, text_after
         FROM text_changes JOIN users ON users.id = text_changes.user_id
         WHERE payment_instruction_id IS NOT NULL
         ORDER BY text_changes.created_at DESC",
    )
    .fetch_all(db)
    .await
}

/// Records which of the texts changed, (field, before, after), by whom
async fn record_text_changes(
    tx: &mut sqlx::PgConnection,
    user: Uuid,
    of: Texts,
    texts: &[(&str, &str, &str)],
) -> sqlx::Result<()> {
    let (producer, product, payment) = match of {
        Texts::Producer(id) => (Some(id), None, None),
        Texts::Product(id) => (None, Some(id), None),
        Texts::PaymentInstruction(id) => (None, None, Some(id)),
    };
    for (field, before, after) in texts {
        if before != after {
            sqlx::query(
                "INSERT INTO text_changes (user_id, producer_id, product_id, payment_instruction_id,
                                           field_name, text_before, text_after)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(user)
            .bind(producer)
            .bind(product)
            .bind(payment)
            .bind(field)
            .bind(before)
            .bind(after)
            .execute(&mut *tx)
            .await?;
        }
    }
    Ok(())
}

pub async fn create_producer(db: &PgPool, producer: &CatalogProducer) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO producers (name, subject, description, enabled) VALUES ($1, $2, $3, $4)
         RETURNING id",
    )
    .bind(&producer.name)
    .bind(&producer.subject)
    .bind(&producer.description)
    .bind(producer.enabled)
    .fetch_one(db)
    .await
}

/// Saves the producer as edited, with the texts that changed in its
/// history, all or nothing
pub async fn update_producer(
    db: &PgPool,
    user: Uuid,
    before: &CatalogProducer,
    after: &CatalogProducer,
) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    record_text_changes(
        &mut tx,
        user,
        Texts::Producer(before.id),
        &[
            ("name", &before.name, &after.name),
            ("subject", &before.subject, &after.subject),
            ("description", &before.description, &after.description),
        ],
    )
    .await?;
    sqlx::query(
        "UPDATE producers SET name = $2, subject = $3, description = $4, enabled = $5
         WHERE id = $1",
    )
    .bind(before.id)
    .bind(&after.name)
    .bind(&after.subject)
    .bind(&after.description)
    .bind(after.enabled)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Deletes a producer without products, and its text history; false (and
/// nothing deleted) if it has any
pub async fn delete_producer(db: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    let deleted = sqlx::query(
        "DELETE FROM producers WHERE id = $1
           AND NOT EXISTS (SELECT 1 FROM products WHERE producer_id = $1)",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(deleted.rows_affected() == 1)
}

/// A product as the admin edits it
#[derive(Debug, Clone, FromRow)]
pub struct CatalogProduct {
    #[sqlx(flatten)]
    pub product: Product,
    /// Shown on the order form
    pub enabled: bool,
}

/// Every product, in no particular order
pub async fn catalog_products(db: &PgPool) -> sqlx::Result<Vec<CatalogProduct>> {
    sqlx::query_as(
        "SELECT id, producer_id, name, description, package, price, ordering, enabled FROM products",
    )
    .fetch_all(db)
    .await
}

pub async fn catalog_product(db: &PgPool, id: Uuid) -> sqlx::Result<Option<CatalogProduct>> {
    sqlx::query_as(
        "SELECT id, producer_id, name, description, package, price, ordering, enabled
         FROM products WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

pub async fn create_product(db: &PgPool, product: &CatalogProduct) -> sqlx::Result<Uuid> {
    let p = &product.product;
    sqlx::query_scalar(
        "INSERT INTO products (producer_id, name, description, package, price, ordering, enabled)
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
    )
    .bind(p.producer_id)
    .bind(&p.name)
    .bind(&p.description)
    .bind(&p.package)
    .bind(p.price)
    .bind(p.ordering)
    .bind(product.enabled)
    .fetch_one(db)
    .await
}

/// Saves the product as edited, with the texts that changed in its
/// history, all or nothing
pub async fn update_product(
    db: &PgPool,
    user: Uuid,
    before: &CatalogProduct,
    after: &CatalogProduct,
) -> sqlx::Result<()> {
    let (b, a) = (&before.product, &after.product);
    let mut tx = db.begin().await?;
    record_text_changes(
        &mut tx,
        user,
        Texts::Product(b.id),
        &[
            ("name", &b.name, &a.name),
            ("description", &b.description, &a.description),
            ("package", &b.package, &a.package),
        ],
    )
    .await?;
    sqlx::query(
        "UPDATE products SET producer_id = $2, name = $3, description = $4, package = $5,
                             price = $6, ordering = $7, enabled = $8
         WHERE id = $1",
    )
    .bind(b.id)
    .bind(a.producer_id)
    .bind(&a.name)
    .bind(&a.description)
    .bind(&a.package)
    .bind(a.price)
    .bind(a.ordering)
    .bind(after.enabled)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Deletes a product never ordered, and its text history; false (and
/// nothing deleted) if it was
pub async fn delete_product(db: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    let deleted = sqlx::query(
        "DELETE FROM products WHERE id = $1
           AND NOT EXISTS (SELECT 1 FROM ordered_products WHERE product_id = $1)",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(deleted.rows_affected() == 1)
}

/// The login's password hash, IHP's (`password.rs`)
pub async fn password_hash(db: &PgPool, user: Uuid) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(user)
        .fetch_optional(db)
        .await
}

/// The same password's new hash, e.g. bcrypt in place of the IHP app's:
/// the user's sessions go on
pub async fn set_password_hash(db: &PgPool, user: Uuid, hash: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(user)
        .bind(hash)
        .execute(db)
        .await
        .map(drop)
}

/// Changes the password: the user's other sessions end, this one goes on
pub async fn change_password(
    db: &PgPool,
    user: Uuid,
    hash: &str,
    session: Uuid,
) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(user)
        .bind(hash)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM user_sessions WHERE user_id = $1 AND id <> $2")
        .bind(user)
        .bind(session)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// Whether a login with this email exists, as written
pub async fn login_exists(db: &PgPool, email: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE email = $1)")
        .bind(email)
        .fetch_one(db)
        .await
}

/// A new login with these roles and password hash
pub async fn create_login(
    db: &PgPool,
    email: &str,
    password_hash: &str,
    roles: Roles,
) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_admin, is_deliverer, is_promoter)
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(email)
    .bind(password_hash)
    .bind(roles.admin)
    .bind(roles.deliverer)
    .bind(roles.promoter)
    .fetch_one(db)
    .await
}

/// A customer row is due for clearing when its newest order, or its
/// creation if it has none, is from a year that ended over 10 years ago:
/// the accounts are kept for 10 years from the end of the order's year
/// (art. 2220 of the Italian Civil Code), as the privacy notice says
const DUE: &str = "COALESCE(
        (SELECT MAX(ordered_at) FROM orders WHERE orders.customer_id = customers.id),
        customers.created_at
    ) < date_trunc('year', NOW()) - INTERVAL '10 years'";

/// Clears what the privacy notice promises to clear of customers past the
/// accounting period: the phone, address and invoice name always; the name
/// too unless they get the newsletter, which lasts until they leave it; and
/// the email too unless it's on the newsletter or the record that it left
/// it. Those who left the newsletter and never ordered keep only the email
/// whenever they left (as unsubscribing does now; this catches the earlier). Their orders' email jobs lose their errors, which may name the
/// address. Order amounts stay. The number of customers changed; again
/// it's 0, as what's left isn't due.
pub async fn anonymize_due(db: &PgPool) -> sqlx::Result<u64> {
    let mut tx = db.begin().await?;
    let keep_name = "subscribed_at IS NOT NULL";
    let keep_email = "(subscribed_at IS NOT NULL OR unsubscribed_at IS NOT NULL)";
    let sql = format!(
        "UPDATE customers SET
             phone = '', address = '', street_address = '', postal_code = '', city = '',
             billing_name = '',
             name = CASE WHEN {keep_name} THEN name ELSE '' END,
             first_name = CASE WHEN {keep_name} THEN first_name ELSE '' END,
             last_name = CASE WHEN {keep_name} THEN last_name ELSE '' END,
             reverse_name = CASE WHEN {keep_name} THEN reverse_name ELSE '' END,
             email = CASE WHEN {keep_email} THEN email ELSE '' END,
             last_modified_at = NOW()
         WHERE ({DUE} OR (subscribed_at IS NULL AND unsubscribed_at IS NOT NULL AND {NO_ORDERS}))
           AND (phone <> '' OR address <> '' OR street_address <> '' OR postal_code <> ''
                OR city <> '' OR billing_name <> ''
                OR (NOT {keep_name}
                    AND (name <> '' OR first_name <> '' OR last_name <> '' OR reverse_name <> ''))
                OR (NOT {keep_email} AND email <> ''))
         RETURNING id"
    );
    let ids: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_all(&mut *tx)
        .await?;
    clear_job_errors(&mut tx, &ids).await?;
    tx.commit().await?;
    Ok(ids.len() as u64)
}

/// The email jobs' errors of the customers' orders, which may name their
/// address
async fn clear_job_errors(conn: &mut sqlx::PgConnection, customers: &[Uuid]) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE email_order_jobs SET last_error = NULL
         WHERE last_error IS NOT NULL
           AND order_id IN (SELECT id FROM orders WHERE customer_id = ANY($1))",
    )
    .bind(customers)
    .execute(conn)
    .await
    .map(drop)
}

/// The customer rows a request to erase this customer is about: theirs and
/// every other with the same email, as each order saves the customer again
async fn same_person(conn: &mut sqlx::PgConnection, id: Uuid) -> sqlx::Result<Vec<Uuid>> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, email FROM customers")
        .fetch_all(&mut *conn)
        .await?;
    let Some(email) = rows
        .iter()
        .find(|(row, _)| *row == id)
        .map(|(_, email)| email.clone())
    else {
        return Ok(Vec::new());
    };
    Ok(rows
        .into_iter()
        .filter(|(row, other)| {
            *row == id || (!email.trim().is_empty() && same_email(other, &email))
        })
        .map(|(row, _)| row)
        .collect())
}

/// What erasing a customer would do: how many of the same person's rows
/// have orders (and are cleared) and how many have none (and go)
#[derive(Debug, PartialEq, Eq)]
pub struct Erasure {
    pub cleared: usize,
    pub deleted: usize,
}

async fn erasure_in(
    conn: &mut sqlx::PgConnection,
    ids: &[Uuid],
) -> sqlx::Result<(Vec<Uuid>, Vec<Uuid>)> {
    let with_orders: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM customers WHERE id = ANY($1)
           AND EXISTS (SELECT 1 FROM orders WHERE customer_id = customers.id)",
    )
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    let without = ids
        .iter()
        .copied()
        .filter(|id| !with_orders.contains(id))
        .collect();
    Ok((with_orders, without))
}

pub async fn erasure(db: &PgPool, id: Uuid) -> sqlx::Result<Erasure> {
    let mut conn = db.acquire().await?;
    let ids = same_person(&mut conn, id).await?;
    let (cleared, deleted) = erasure_in(&mut conn, &ids).await?;
    Ok(Erasure {
        cleared: cleared.len(),
        deleted: deleted.len(),
    })
}

/// Erases a customer who asked for it, before the accounting period is
/// over: of them and every other row with their email, those without
/// orders go; those with orders lose the email and phone and leave the
/// newsletter (when it was), keeping what the invoices need for the
/// accounts: the names and address. Their orders' email jobs lose their
/// errors.
pub async fn erase_customer(db: &PgPool, id: Uuid) -> sqlx::Result<Erasure> {
    let mut tx = db.begin().await?;
    // A sign-up of the same address waiting for its confirmation goes too
    sqlx::query(
        "DELETE FROM newsletter_signups WHERE lower(trim(email)) =
             (SELECT lower(trim(email)) FROM customers WHERE id = $1 AND trim(email) <> '')",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    let ids = same_person(&mut tx, id).await?;
    let emails: Vec<String> = sqlx::query_scalar("SELECT email FROM customers WHERE id = ANY($1)")
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await?;
    crate::newsletters::erase(&mut tx, &emails).await?;
    let (cleared, deleted) = erasure_in(&mut tx, &ids).await?;
    sqlx::query("DELETE FROM customers WHERE id = ANY($1)")
        .bind(&deleted)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE customers SET email = '', phone = '',
             unsubscribed_at = CASE WHEN subscribed_at IS NOT NULL THEN NOW() ELSE unsubscribed_at END,
             subscribed_at = NULL,
             last_modified_at = NOW()
         WHERE id = ANY($1)",
    )
    .bind(&cleared)
    .execute(&mut *tx)
    .await?;
    clear_job_errors(&mut tx, &cleared).await?;
    tx.commit().await?;
    Ok(Erasure {
        cleared: cleared.len(),
        deleted: deleted.len(),
    })
}

/// A saved copy of the customer's details, as an order or a form saved it
#[derive(Debug, FromRow)]
pub struct CustomerRecord {
    pub id: Uuid,
    #[sqlx(flatten)]
    pub customer: Customer,
    /// As written before the name and address were split into their parts
    pub name: String,
    pub address: String,
    pub created_at: Timestamp,
    pub last_modified_at: Timestamp,
    pub subscribed_at: Option<Timestamp>,
    pub unsubscribed_at: Option<Timestamp>,
}

/// An order of theirs, with what was in it and its emails
#[derive(Debug)]
pub struct PersonOrder {
    pub id: Uuid,
    pub customer_id: Uuid,
    pub ordered_at: Timestamp,
    pub invoiced_at: Option<Timestamp>,
    pub paid_at: Option<Timestamp>,
    pub delivered_at: Option<Timestamp>,
    pub cancelled_at: Option<Timestamp>,
    /// The pickup point's name
    pub pickup_point: Option<String>,
    /// Product, package, quantity and unit price in cents
    pub lines: Vec<(String, String, i32, i32)>,
    pub emails: Vec<EmailJob>,
}

impl PersonOrder {
    pub fn total(&self) -> i64 {
        self.lines
            .iter()
            .map(|(_, _, quantity, price)| i64::from(*quantity) * i64::from(*price))
            .sum()
    }
}

/// Everything the database has of a person, for a request to see it
/// (GDPR art. 15): every customer row with their email (`same_person`),
/// oldest first, and their orders, oldest first
#[derive(Debug)]
pub struct PersonData {
    pub records: Vec<CustomerRecord>,
    pub orders: Vec<PersonOrder>,
    pub newsletters: Vec<crate::newsletters::SentTo>,
    /// Sign-ups waiting for their confirmation
    pub signups: Vec<PendingSignup>,
}

/// A newsletter sign-up not confirmed yet, without its link's code
#[derive(Debug, FromRow)]
pub struct PendingSignup {
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub created_at: Timestamp,
    /// When its confirmation was emailed
    pub sent_at: Option<Timestamp>,
}

pub async fn person_data(db: &PgPool, id: Uuid) -> sqlx::Result<PersonData> {
    let mut conn = db.acquire().await?;
    let ids = same_person(&mut conn, id).await?;
    let records: Vec<CustomerRecord> = sqlx::query_as(
        "SELECT id, email, phone, first_name, last_name, street_address, postal_code, city,
                billing_name, name, address, created_at, last_modified_at, subscribed_at,
                unsubscribed_at
         FROM customers WHERE id = ANY($1) ORDER BY created_at, id",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    type OrderRow = (
        Uuid,
        Uuid,
        Timestamp,
        Option<Timestamp>,
        Option<Timestamp>,
        Option<Timestamp>,
        Option<Timestamp>,
        Option<String>,
    );
    let rows: Vec<OrderRow> = sqlx::query_as(
        "SELECT id, customer_id, ordered_at, invoiced_at, paid_at, delivered_at, cancelled_at,
                (SELECT name FROM pickup_points WHERE pickup_points.id = pickup_point_id)
         FROM orders WHERE customer_id = ANY($1) ORDER BY ordered_at, id",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    let mut orders = Vec::new();
    for (
        id,
        customer_id,
        ordered_at,
        invoiced_at,
        paid_at,
        delivered_at,
        cancelled_at,
        pickup_point,
    ) in rows
    {
        let lines = sqlx::query_as(
            "SELECT products.name, products.package, quantity, unit_price
             FROM ordered_products JOIN products ON products.id = product_id
             WHERE order_id = $1 ORDER BY products.name, ordered_products.id",
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
        let emails = sqlx::query_as(
            "SELECT status::text, created_at, updated_at, last_error FROM email_order_jobs
             WHERE order_id = $1 ORDER BY created_at",
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
        orders.push(PersonOrder {
            id,
            customer_id,
            ordered_at,
            invoiced_at,
            paid_at,
            delivered_at,
            cancelled_at,
            pickup_point,
            lines,
            emails,
        });
    }
    let emails: Vec<String> = records
        .iter()
        .map(|record| record.customer.email.clone())
        .collect();
    let newsletters = crate::newsletters::sent_to(&mut conn, &emails).await?;
    let mut signups: Vec<PendingSignup> = sqlx::query_as(
        "SELECT first_name, last_name, email, created_at, sent_at
         FROM newsletter_signups WHERE trim(email) <> '' ORDER BY created_at, id",
    )
    .fetch_all(&mut *conn)
    .await?;
    signups.retain(|signup| emails.iter().any(|email| same_email(email, &signup.email)));
    Ok(PersonData {
        records,
        orders,
        newsletters,
        signups,
    })
}

/// Saves a picture for the texts, unused until one has it
pub async fn create_picture(db: &PgPool, content_type: &str, content: &[u8]) -> sqlx::Result<Uuid> {
    sqlx::query_scalar("INSERT INTO pictures (content_type, content) VALUES ($1, $2) RETURNING id")
        .bind(content_type)
        .bind(content)
        .fetch_one(db)
        .await
}

/// A picture's content type and content
pub async fn picture(db: &PgPool, id: Uuid) -> sqlx::Result<Option<(String, Vec<u8>)>> {
    sqlx::query_as("SELECT content_type, content FROM pictures WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await
}

/// Deletes the pictures that no text has used for a day, and notes which
/// ones are unused from now on, or used again. Tells how many it deleted.
pub async fn delete_unused_pictures(db: &PgPool) -> sqlx::Result<u64> {
    let deleted = sqlx::query(
        "WITH texts AS (
             SELECT text FROM welcome_messages
             UNION ALL SELECT text FROM payment_instructions
             UNION ALL SELECT text FROM privacy_notices
             UNION ALL SELECT description FROM producers
             UNION ALL SELECT text FROM newsletters
         ), used AS (
             SELECT id FROM pictures WHERE EXISTS (
                 SELECT 1 FROM texts WHERE strpos(text, '/pictures/' || pictures.id) > 0
             )
         ), used_again AS (
             UPDATE pictures SET unused_since = NULL
             WHERE unused_since IS NOT NULL AND id IN (SELECT id FROM used)
         ), left_out AS (
             UPDATE pictures SET unused_since = NOW()
             WHERE unused_since IS NULL AND id NOT IN (SELECT id FROM used)
         )
         DELETE FROM pictures
         WHERE unused_since < NOW() - INTERVAL '1 day' AND id NOT IN (SELECT id FROM used)",
    )
    .execute(db)
    .await?;
    Ok(deleted.rows_affected())
}
