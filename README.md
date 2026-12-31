# Bosco Falconeria orders

Order form and admin for Bosco Falconeria's olive oil and other Sicilian
products. Customers fill in the order form and get an invoice by email; the
admin at `/admin` manages producers, products, customers, orders, welcome
messages and payment instructions.

Each deployed instance serves one language (Finnish, English or French) and
has its own database, products and orders. A NixOS module (`nix/module.nix`)
runs any number of them on one server.

The site was built with [IHP](https://ihp.digitallyinduced.com/) (Haskell)
and now runs in Rust (`rust-web/`, with axum, maud and SQLx), on the same
database: the public site, the admin, the email worker, the migrations and
the scripts. The Haskell code is gone; see "From the IHP app" below for
what that changed on a server.

## Development

In the dev shell (`nix develop`, or with direnv `use flake` after a
`direnv allow`), which also enables the pre-push hook:

```sh
just dev      # the site at http://localhost:8003 and its email worker
just seed     # orders, customers and logins to browse, in a fresh dev database
just check    # lints, the tests, the NixOS module and the migrations
just          # the other recipes, e.g. psql, db-reset, check-all
```

`just dev` starts a PostgreSQL of its own in `.dev/`, where it also keeps
the session key and the logs. A new database gets the schema, the Finnish
catalog and the migrations, as a new staging instance does. The site and the
worker are rebuilt and restarted when their code changes, and the
stylesheet when the markup does; the pages then reload themselves
(`rust-web/src/dev_reload.rs`). The worker only logs the emails it would
send (`SEND_EMAILS=0`).

The dev site is in Finnish. To try another language, set `APP_LOCALE=fr` (or
`en`) in `.env` and restart `just dev`, or run `APP_LOCALE=en just dev`. The
texts are in `rust-web/src/l10n.rs`, where the compiler refuses a text that
misses a language.

The code is in `rust-web/` (see its README), the database in `db/`: the
schema (`Schema.sql`), the migrations, the catalogs (`Fixtures*.sql`) and
IHP's base schema (`IHPSchema.sql`), which a new database starts with.

### Tests

- `rust-web/tests/` and the unit tests in `rust-web/src/`: `just test`, each
  test on a database of its own in a throwaway PostgreSQL.
- `nix/tests/module.nix`: evaluates the NixOS module below.
- `nix/tests/migrations.nix`: bootstraps a staging database and migrates a
  copy of production's schema with the deployment's own programs.

`just check` runs them all, with `cargo fmt` and clippy. `just check-all`
runs every check of the flake (`nix flake check`), which also builds the
release programs and runs the Rust tests in the Nix sandbox; the pre-push
hook in `.githooks/` runs it before every push (`git push --no-verify`
skips it). The pre-commit hook refuses images with a GPS location, as the
repository is public. New files must be `git add`ed before the flake can see them.

## Deployment

`nix/module.nix` is a NixOS module that runs the site as hardened systemd
services, one set per instance: the web server, the worker that sends the
order emails, and the migrations, which run before the other two start. Each
instance has its own PostgreSQL database, owned by a system user of the same
name, so it needs no password. With a `domain`,
nginx serves the instance there with a Let's Encrypt certificate. The options
are described in the module.

Without a domain the module leaves nginx alone: set `baseUrl`, and put a reverse
proxy with TLS in front. `nginxLocations` has the instance's locations for an
nginx virtual host of your own.

The server builds the site from a clone in `/srv`, like tccry.fi. The clone's
committed and staged files are used.

### Server configuration

The addresses below are examples; use the real ones.

```nix
{ config, ... }:
{
  imports = [ /srv/bosco/nix/module.nix ];

  services.bosco.instances = {
    fi = {
      domain = "tilaus.example.fi";
      locale = "fi";
      # The last migration the database had before this deployment, see
      # "First deploy" below
      minimumRevision = 1760540031;
      smtp = {
        host = "smtp.example.com";
        user = "tilaus@example.fi";
        passwordFile = "/var/lib/secrets/bosco/smtp-password";
      };
    };
    fr = {
      domain = "commande.example.fr";
      port = 3301;
      locale = "fr";
      # A new instance: its empty database gets the schema and the fixtures
      bootstrapSchema = true;
      smtp = {
        host = "smtp.example.com";
        user = "commande@example.fr";
        passwordFile = "/var/lib/secrets/bosco/smtp-password-fr";
      };
    };
    staging = {
      flake = builtins.getFlake "git+file:///srv/bosco-staging";
      domain = "staging.tilaus.example.fi";
      port = 3302;
      bootstrapSchema = true;
      sendEmails = false;
    };
    # A public demo in English
    demo = {
      domain = "demo.tilaus.example.fi";
      port = 3303;
      locale = "en";
      bootstrapSchema = true;
      demo = true;
      sendEmails = false;
    };
  };

  services.nginx = {
    enable = true;
    recommendedProxySettings = true;
    recommendedTlsSettings = true;
    # The module makes a virtual host of each domain; what else one needs
    # is added here
    virtualHosts."staging.tilaus.example.fi" = {
      basicAuthFile = "/var/lib/secrets/bosco/staging.htpasswd";
      extraConfig = "add_header X-Robots-Tag noindex;";
    };
  };
  security.acme.acceptTerms = true;
  security.acme.defaults.email = "...";

  nix.gc.automatic = true;

  services.postgresqlBackup = {
    enable = true;
    databases = [ "bosco_fi" "bosco_fr" ];
  };
}
```

The ports start from 3300, so the site can share a server with tccry.fi
(3200).

### Email

The worker sends each order's invoice through the instance's SMTP server:
`smtp.encryption` is `starttls` by default (usually port 587, the default), or
`tls` (usually 465). Without `sendEmails`, as on staging, it only logs which
order it would have emailed (`journalctl -u bosco-staging-worker`).

The sender is `mail.from` and replies go to `mail.replyTo`, by default
`postmaster@boscofalconeria.it` and `oliveoil@boscofalconeria.it`. Replies to
a letter written in the admin go to the address on the letter instead, which
is its writer's login email unless they change it. The SMTP
account must be allowed to send as the sender, and its domain's SPF and DKIM
records should cover the SMTP server, or the emails end up as spam. The
pages' `og:url` is the instance's `baseUrl`.

### Demo

An instance with `demo = true` (`APP_DEMO=1`) is a public demo. Every page,
the admin included, shows a banner and a "DEMO" ribbon, page titles start
with "[Demo]", the invoice says not to pay it and search engines are asked
not to index the site. A demo must have `sendEmails = false`; the module and
the server both refuse to start one that sends emails. Its invoices always
show fake payment details (IBAN `FI00 0000 0000 0000 00`, from
`rust-web/src/views.rs`) whatever the database holds, and its admin can't
create, edit or delete payment instructions, so no visitor can put a real
account on the demo's invoices. For the same reason the welcome message's
text is fixed: visitors can open and close ordering, but not create, delete
or reword messages.

The demo's admin login page has one-click logins for everyone: an admin, a
delivery person and a promoter (`rust-web/src/admin.rs`). The banner on the
public pages invites visitors there. Their users
are made on first use with a random password nobody knows, so they can't be
locked by typing wrong passwords, and their passwords can't be changed. Your
own admin login, made with `CreateUser`, works as usual.

Every night at 03:00 (`demoReset.time`), `bosco-<name>-reset-demo` resets
the demo's data in one transaction (`rust-web/src/demo_data.rs`). It reloads
the catalog in the instance's language, `Fixtures.<locale>.sql` (so far
`Fixtures.en.sql`), or else the Finnish `Fixtures.sql`. The catalogs have
the same ids and prices, so a change to one belongs in the others too. It
adds fake payment details and makes up four seasons of orders, with more
each year, returning customers and prices a few percent lower each year
back. Logins are kept. The newest orders are still waiting to be invoiced,
paid or delivered. The orders differ every day. The script refuses to run
unless `APP_DEMO` is on. A new demo has no orders until the first reset,
so run it once after the first deploy:

```sh
systemctl start bosco-demo-reset-demo
```

### From the IHP app

The module used to run the IHP app, with the Rust site and worker beside it
behind `rustWeb.enable` and `rustWorker.enable`. Now it runs only the Rust
programs, so:

- the site is `bosco-<name>` (was `bosco-<name>-rust-web`), and listens on
  `port` (was `rustWeb.port`, `port` + 100). nginx should send everything to
  it with `nginxLocations`; `rustWeb.nginxLocations` still works and is the
  same;
- `rustWeb.enable = true` and `rustWorker.enable = true` only warn, and can
  be removed;
- the IHP app's options (`rustWeb.port`, `rustWeb.package`,
  `migratePackage`, `demoReset.package`, `rtsFlags`) stop the evaluation,
  saying what to do instead.

Logins carried over: the site reads the session cookie the IHP app made,
with the same key, and checks the password hashes it made. Settings keep
their IHP names, e.g. `IHP_BASEURL` and `IHP_SESSION_SECRET_FILE`. The
database still starts from IHP's base schema (`db/IHPSchema.sql`), and the
email jobs keep its `JOB_STATUS`.
`rust-web/README.md` lists the few ways the Rust site behaves differently.

### Pickup points

Customers collect their orders from a pickup point. An admin adds them
under *Pickup points* in the admin: a name, e.g. the city, and the address
and instructions, which the order form, the invoice and its email show.

- With two or more open, the order form asks for one, with none chosen
  beforehand. With one open it's only shown, and with none the form says
  nothing of them.
- Closing a point takes it off the form; its orders keep it. A point with
  orders can't be deleted.
- An admin can move an order to another point on the order's page. The
  customer isn't told: email the invoice again.
- The order list shows the point and can be narrowed to one, or to orders
  without any. So can *Emails for delivery info*, to tell one point's
  customers when to collect their orders.
- *All ordered products* has the year's totals for each point: what to take
  where.
- *Packing list* has the orders not delivered yet, for each point: who gets
  what, with a box to tick and a note of those not paid, and a search by name.
  Printed, each point starts a new page. (How many of each product a point
  needs is on *All ordered products*.) Deliverers see it too, of their own points, and mark the orders
  delivered on it as they hand them over, with an undo beside it; the
  order's own page has an undo as well, for later.
- A point's deliverers are ticked on its page, of the logins with the
  deliverer role. They see, take and mark delivered only their own points'
  orders, and a deliverer without a point sees none. While no point has a
  deliverer, every deliverer sees all orders, also after the last one is
  unticked.
- Orders from before there were pickup points have none; only admins and
  promoters see them once points have deliverers.

Add the points before opening ordering: orders taken without any don't get
one later by themselves.

### Pictures in the welcome message

"Add pictures" in a welcome message's form puts photos in its text, where
the cursor is, and the preview under it shows the result. Pictures on
successive lines are side by side where there's room. The text between the
brackets, `![Description](/pictures/….jpg)`, is for those who can't see the
picture.

- JPEG, PNG and WebP files of at most 20 MB. Each is made at most 1600
  pixels wide and high and saved anew, without the camera's details, such as
  where it was taken (`rust-web/src/pictures.rs`).
- They are in the database (`pictures`), so its backup has them. One that no
  text has used for a day is deleted.
- nginx takes 10 MB by default on NixOS; the module (`domain`, or the
  instance's `nginxLocations`) lets a photo be 20 MB.
- A demo takes no pictures.

### Newsletter

Admins and promoters write the newsletters in the admin (*Letters*), like
the welcome message, with pictures and a preview. Each is for one of these:

- everyone on the newsletter, e.g. when ordering opens
- those waiting for their order, everywhere or at one pickup point, e.g. about
  the delivery day: whoever has an order that isn't cancelled or delivered,
  from the year of the newest order. They get it also when they aren't on the
  newsletter, as it's about their order, and it has no unsubscribe link.

 A draft can be emailed to
oneself as a test. Sending it makes an email for everyone it's for
(`newsletter_emails`), each address once, and the worker sends them:

- at most `newsletterPerHour` an hour (100 by default), an even time apart,
  after any order emails. Keep it well under the SMTP account's limit, which
  the orders share.
- A reader who left before their turn gets none, nor one whose order was
  delivered or cancelled. A failed email is tried 5
  times, 15 minutes apart, and then again if someone asks for it. If the
  worker stops in the middle of one, that reader may get it twice.
- The newsletter's page tells how many were sent, wait and failed, and why.
  The sending can be stopped and continued. A sent newsletter can't be
  changed, only copied into a new draft.
- For a month the page also tells how many have joined the newsletter, or
  ordered, since it was sent, with a button to send it to them too. Nobody
  gets it twice.

*See the email* shows it as the reader gets it. A demo has an example of a
sent newsletter and of a draft, which can be looked at but not changed or
sent.

Each newsletter email has its own link to `baseUrl`/LeaveNewsletter, whose page has a
button to leave the newsletter. Its headers give the same address to the mail
program's own button (RFC 8058). Nothing tells who opened the email.

An address that isn't there may come back later as an email to `mail.from`,
which the site doesn't see: take the address off on the customer's page.

### Customers' data

The privacy notice keeps orders for 10 years from the end of the order's
year, as the Italian Civil Code wants the accounts kept (art. 2220).
Every night at 02:30 (`anonymize.time`), `bosco-<name>-anonymize` clears
the customer rows whose newest order (or, without orders, whose making) is
older than that (`db::anonymize_due` in `rust-web/src/db.rs`): the phone,
address and invoice name always, the name too unless they still get the
newsletter, and the email too unless it's on the newsletter or the record
that it left it. It also deletes the emails of the newsletters sent over a
year ago, which tell who got which; the newsletters keep their numbers. Those who left the newsletter without ever ordering keep
only the email at once (unsubscribing does it; the run catches earlier
ones). Their orders' email jobs lose their errors. The orders and their
amounts stay. Run it by hand with:

```sh
systemctl start bosco-fi-anonymize
```

The newsletter form asks for a confirmation (double opt-in): a sign-up
waits in `newsletter_signups` until its owner opens the link the worker
emails them (to `baseUrl`/ConfirmNewsletter) and presses its button; then
the customer is on the newsletter. Unconfirmed sign-ups are deleted after a
week. As anyone can type another's address there, one address gets a
confirmation a day at most, the email doesn't have the name typed, and at most
30 go in an hour; the rest wait. One that fails is tried again for two days. A demo, which sends no emails, subscribes at once. The order form's
newsletter box needs no confirmation: the address is the customer's own,
for news of products like those they bought.

For someone who asks what we have of them, a customer's page has
*Everything we have of them*: every saved copy of the details with their
email (each order saves the customer again), with its newsletter status,
their orders with their products, totals, steps and emails, the
newsletters sent to them, and a sign-up not confirmed yet. It downloads as a text file to send them.

For someone who asks to be erased sooner, a customer's page in the admin
has *Erase their details*: it deletes their rows without orders (every row
with their email) and clears the email and phone of those with orders,
taking them off the newsletter, and the newsletters' emails to them. The names and address stay on the invoices
until the nightly clearing.

### Users and roles

A login has one or more roles, and may do whatever any of them allows
(`rust-web/src/permission.rs`):

- admin: everything, also the pickup points, which only they manage;
- deliverer: sees orders and their details, takes orders for customers in
  the admin and marks orders delivered; only those of their own pickup
  points, once points have deliverers;
- promoter: sees orders and their details and all ordered products (how
  much of each was ordered, per year), writes and sends the letters to
  the newsletter's readers and to those waiting for their order, and edits
  the shop's texts, e.g. to translate them: products' names, descriptions
  and packages, producers' subjects and descriptions. Not prices, producer
  names, or which products and producers there are and are shown. They also
  write the published texts, e.g. to check their translations: the welcome
  messages, which open and close ordering, the payment instructions on
  invoices and the privacy notice.

Every change to a product's or producer's texts, by anyone, is kept with who
made it, when, and the text before and after (`text_changes`). A product's
and a producer's page in the admin list them, newest first.

Only an admin marks orders invoiced or paid, cancels them, emails invoices
again and manages the shop. `bosco-<name>-create-user` makes logins, as
root:

```sh
read -rs ADMIN_PASSWORD && export ADMIN_PASSWORD
ADMIN_EMAIL=someone@example.com ROLES=deliverer,promoter bosco-fi-create-user
```

`ROLES` is `admin` when not given. An existing login's roles change in SQL,
e.g. `UPDATE users SET is_promoter = true WHERE email = '...'`.

### Secrets

None of these go into the Nix store, which every user of the server can read.

- `/var/lib/secrets/bosco/smtp-password` (one per instance): the SMTP
  password, readable by root only. The worker gets it as a systemd
  credential.
- `/var/lib/secrets/bosco/staging.htpasswd`: the password for the staging
  site, made with `htpasswd -c <file> <user>`. nginx reads it, so
  `root:nginx`, mode 0640.
- `/var/lib/bosco-<instance>/session.aes`: the key the session cookies are
  signed with. Made at the first start; removing it logs everyone out.

### First deploy

1. Find the last migration the current database has. If it has a
   `schema_migrations` table, that lists them:
   `SELECT max(revision) FROM schema_migrations`. Otherwise it is the newest
   file in `db/Migration/` that was applied by hand. Set it as the
   `fi` instance's `minimumRevision` (1760540031 above).
2. Clone the repository to `/srv/bosco`, add the configuration above and run
   `sudo nixos-rebuild switch`. The first build takes a while and needs
   several gigabytes of disk. The `fi` migrations fail on its new empty
   database, so that site doesn't start yet.
3. Copy the data from the old server, as the new owner:

   ```sh
   pg_dump --no-owner --no-acl <old database> > bosco.sql  # on the old server
   sudo -u bosco_fi psql bosco_fi < bosco.sql             # on the new one
   ```

4. Put the SMTP password in place. To keep the admins logged in, use the old
   `Config/client_session_key.aes` as `/var/lib/bosco-fi/session.aes`.
5. Start it: `sudo systemctl restart bosco-fi bosco-fi-worker`. The migrations
   after `minimumRevision` run first, see `journalctl -u bosco-fi-migrate`.

### A new language

An instance like `fr` above starts with an empty database. With
`bootstrapSchema = true` it gets the schema and the fixtures by itself:
Finnish producers and products to translate in its admin, and a welcome
message to replace. It has no admin logins yet; copy the existing ones, with
their passwords, from the Finnish instance:

```sh
sudo -u postgres sh -c 'pg_dump --data-only --table=users bosco_fi | psql bosco_fr'
```

### Staging

The staging instance runs a second clone, `/srv/bosco-staging`, so a branch can
be tried before it goes live:

```sh
git -C /srv/bosco-staging switch <branch>
sudo nixos-rebuild switch
```

Its empty database gets the schema and the fixtures by itself. It doesn't send
emails. For real content, load a copy of production's dump as above. It holds
the customers' names, addresses and phone numbers, so keep the password on the
staging site.

### Publishing

```sh
cd /srv/bosco
git pull
sudo nixos-rebuild switch
```

New migrations run before the sites and workers restart. If one fails, they
don't start: see `journalctl -u bosco-fi-migrate`. Logs are in
`journalctl -u bosco-fi -u bosco-fi-worker`.

`sudo nixos-rebuild switch --rollback` returns to the previous version of the
code, but not of the database. After a migration, roll back only to a version
that works with the migrated schema.

## License

The code is under the MIT license, see `LICENSE`. Bosco Falconeria's name,
logo and photos (`static/img/`) and the producers' and products' texts
(`db/Fixtures*.sql` and the migrations) belong to Bosco Falconeria and the
producers and are all rights reserved. `db/IHPSchema.sql` is IHP's, under
its MIT license.
