//! The packing list, `/admin/PackingList`: the year's orders still to be
//! delivered, for each pickup point on a page of its own when printed: who
//! gets what. A deliverer sees only their own points' orders, as in the order
//! list, finds one by the customer's name, and marks it delivered, staying at
//! the same place. How many of each product a point needs in all is on
//! `/admin/OrderedProducts`.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use maud::{Markup, html};
use uuid::Uuid;

use crate::admin::{self, Crumb};
use crate::admin_orders::{self, Filter, OrderBy, arrange, date_time, point_select, year_select};
use crate::db::{self, AtPoint, ListedOrder, PickupPoint, Producer, Product, ProductCounts, Reach};
use crate::l10n::Locale;
use crate::permission::Permission;
use crate::views::money;
use crate::{AppState, Result};

pub const PATH: &str = "/admin/PackingList";

/// The products of the orders, in display order: their counts by order
struct Catalog {
    producers: Vec<Producer>,
    products: Vec<ProductCounts<Uuid>>,
}

impl Catalog {
    /// How many of each product the order has, those it has none of left out
    fn of<'a>(&'a self, order: &ListedOrder) -> Vec<(&'a Product, i64)> {
        self.producers
            .iter()
            .flat_map(|producer| {
                self.products
                    .iter()
                    .filter(|p| p.product.producer_id == producer.id)
            })
            .map(|p| {
                let count = p.counts.get(&order.id).copied().unwrap_or(0);
                (&p.product, count)
            })
            .filter(|(_, count)| *count > 0)
            .collect()
    }
}

/// "Oil (250 ml bottle)", what's in the brackets kept on one line
fn product(product: &Product) -> Markup {
    html! { (product.name) " " span.packing-size { "(" (product.package) ")" } }
}

/// "Aalto, Aino": the list is in this order, so a name is quick to find
fn last_name_first(order: &ListedOrder) -> String {
    [&order.last_name, &order.first_name]
        .map(|name| name.trim())
        .into_iter()
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn count(orders: usize) -> String {
    format!("{orders} {}", if orders == 1 { "order" } else { "orders" })
}

/// Marks the order delivered, or not after all, in its row: the script sends
/// the forms and shows the other one. Without it they lead to the order's
/// page, which has both too.
fn mark_buttons(order: &ListedOrder) -> Markup {
    let name = db::words(&[&order.first_name, &order.last_name]);
    let button = |action: &str, label: &str, hidden: bool| {
        html! {
            form method="POST" action={ "/admin/" (action) "?orderId=" (order.id) } hidden[hidden] {
                input type="submit" class="btn-small" value=(label) aria-label={ (label) ": " (name) };
            }
        }
    };
    html! {
        div.packing-mark.js-packing-mark {
            (button("UpdateDeliverOrder", "Mark as delivered", false))
            span role="status" {}
            (button("UpdateUndeliverOrder", "Undo", true))
        }
    }
}

/// One pickup point's orders: who gets what
fn point_section(
    name: Option<&str>,
    orders: &[&ListedOrder],
    catalog: &Catalog,
    delivers: &Reach,
    locale: Locale,
) -> Markup {
    html! {
        section.packing-list {
            h2 { @if let Some(name) = name { (name) ": " } (count(orders.len())) }
            table.packing-orders {
                thead { tr { th { "Customer" } th { "Products" } th.packing-tick { "Delivered" } } }
                tbody {
                    @for order in orders {
                        tr {
                            td.normal {
                                div.packing-name {
                                    strong { (last_name_first(order)) }
                                    @if !order.billing_name.is_empty() { div { (order.billing_name) } }
                                    @if order.paid_at.is_none() {
                                        div.packing-unpaid { "Not paid: " (money(locale, order.price)) }
                                    }
                                }
                            }
                            td.normal {
                                div.packing-products {
                                    div {
                                        @for (p, count) in catalog.of(order) {
                                            div.packing-line {
                                                div { strong { (count) } " × " }
                                                div { (product(p)) }
                                            }
                                        }
                                    }
                                    @if delivers.has(order.pickup_point_id) { (mark_buttons(order)) }
                                }
                            }
                            // To tick on paper; ticked if marked since the page was opened
                            td.packing-tick { div.packing-box {} }
                        }
                    }
                }
            }
        }
    }
}

pub async fn packing_list(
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
    let sees = db::sees(&state.db, &user).await?;
    if sees == Reach::Points(Vec::new()) {
        let content = admin_orders::no_point_page("Packing list");
        return Ok(admin::page(&state, session, &content));
    }
    let points = sees.of(db::pickup_points(&state.db).await?);
    if !filter.knows_point(&points) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let years = db::order_years(&state.db).await?;
    let year = filter.year.unwrap_or(*years.end());
    let undelivered = db::Unhandled {
        delivered: true,
        ..Default::default()
    };
    let mut orders = db::orders_of_year(&state.db, year, undelivered, filter.at).await?;
    orders.retain(|order| sees.has(order.pickup_point_id));
    // By name, whatever else the address asks for
    let by_name = Filter {
        q: String::new(),
        order_by: OrderBy::Name,
        descending: false,
        ..filter.clone()
    };
    let orders = arrange(orders, &by_name);
    let ids: Vec<Uuid> = orders.iter().map(|order| order.id).collect();
    let (producers, products) = db::products_by_order(&state.db, &ids).await?;
    let catalog = Catalog {
        producers,
        products,
    };
    // Those whose orders they may mark
    let delivers = if user.roles.can(Permission::MarkDelivered) {
        db::delivers(&state.db, &user).await?
    } else {
        Reach::Points(Vec::new())
    };
    let content = list(
        &state,
        &ListView {
            year,
            years,
            at: filter.at,
            points: &points,
            orders: &orders,
            catalog: &catalog,
            every_order: sees == Reach::All,
            delivers: &delivers,
        },
    );
    Ok(admin::page(&state, session, &content))
}

struct ListView<'a> {
    year: i32,
    years: std::ops::RangeInclusive<i32>,
    at: AtPoint,
    /// Those whose orders the user sees, also closed ones
    points: &'a [PickupPoint],
    orders: &'a [ListedOrder],
    catalog: &'a Catalog,
    /// Not only those of the user's points
    every_order: bool,
    /// Those the user may mark delivered
    delivers: &'a Reach,
}

fn list(state: &AppState, view: &ListView) -> Markup {
    let ListView {
        year,
        points,
        orders,
        ..
    } = view;
    let at = |point: Option<Uuid>| -> Vec<&ListedOrder> {
        orders
            .iter()
            .filter(|order| order.pickup_point_id == point)
            .collect()
    };
    let sections: Vec<(Option<&str>, Vec<&ListedOrder>)> = points
        .iter()
        .map(|point| (Some(point.name.as_str()), at(Some(point.id))))
        // Without pickup points the orders need no heading of where
        .chain([(
            (!points.is_empty()).then_some("Pickup point not chosen"),
            at(None),
        )])
        .filter(|(_, orders)| !orders.is_empty())
        .collect();
    html! {
        div.no-print {
            (admin::breadcrumb(&[Crumb::link("Home", admin::WELCOME), Crumb::text("Packing list")]))
            form method="GET" action=(PATH) {
                (year_select(view.years.clone(), *year))
                (point_select(points, view.at, view.every_order))
            }
        }
        p {
            "Orders of " (year) " not delivered yet, as of " (date_time(Timestamp::now())) "."
            @if orders.is_empty() { " There are none." }
        }
        @if !orders.is_empty() {
            // Shown by the script
            div.js-print.no-print hidden {
                div.order-steps { button type="button" class="btn-small" { "Print" } }
            }
            // Stays in view while scrolling. On paper everyone is there,
            // whatever is searched for.
            div.packing-search.js-packing-search.no-print hidden {
                input type="search" placeholder="Name" aria-label="Search by name"
                    autocomplete="off" autocorrect="off" spellcheck="false" enterkeyhint="search";
                span role="status" {}
            }
        }
        @for (name, orders) in &sections {
            (point_section(*name, orders, view.catalog, view.delivers, state.site.locale))
        }
    }
}
