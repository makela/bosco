-- Your database schema. Use the Schema Designer at http://localhost:8001/ to add some tables.
CREATE TABLE users (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    email TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    locked_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    failed_login_attempts INT DEFAULT 0 NOT NULL,
    is_admin BOOLEAN DEFAULT false NOT NULL,
    is_deliverer BOOLEAN DEFAULT false NOT NULL,
    is_promoter BOOLEAN DEFAULT false NOT NULL
);
CREATE TABLE producers (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    subject TEXT NOT NULL,
    description TEXT NOT NULL,
    enabled BOOLEAN DEFAULT true NOT NULL
);
CREATE TABLE products (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    producer_id UUID NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    package TEXT NOT NULL,
    price INT NOT NULL,
    ordering INT DEFAULT NULL,
    enabled BOOLEAN DEFAULT true NOT NULL
);
CREATE TABLE customers (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    name TEXT DEFAULT '' NOT NULL,
    email TEXT NOT NULL,
    phone TEXT NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    last_modified_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    address TEXT DEFAULT '' NOT NULL,
    reverse_name TEXT DEFAULT '' NOT NULL,
    first_name TEXT DEFAULT '' NOT NULL,
    last_name TEXT DEFAULT '' NOT NULL,
    street_address TEXT DEFAULT '' NOT NULL,
    postal_code TEXT DEFAULT '' NOT NULL,
    city TEXT DEFAULT '' NOT NULL,
    billing_name TEXT DEFAULT '' NOT NULL,
    subscribed_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    unsubscribed_at TIMESTAMP WITH TIME ZONE DEFAULT NULL
);
CREATE TABLE orders (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    customer_id UUID NOT NULL,
    ordered_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    paid_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    cancelled_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    delivered_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    invoiced_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    pickup_point_id UUID DEFAULT NULL
);
CREATE INDEX orders_customer_id_index ON orders (customer_id);
CREATE INDEX orders_pickup_point_id_index ON orders (pickup_point_id);
CREATE TABLE pickup_points (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    details TEXT DEFAULT '' NOT NULL,
    enabled BOOLEAN DEFAULT true NOT NULL
);
CREATE TABLE pickup_point_deliverers (
    pickup_point_id UUID NOT NULL,
    user_id UUID NOT NULL,
    PRIMARY KEY(pickup_point_id, user_id)
);
CREATE INDEX pickup_point_deliverers_user_id_index ON pickup_point_deliverers (user_id);
CREATE TABLE ordered_products (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    order_id UUID NOT NULL,
    product_id UUID NOT NULL,
    quantity INT NOT NULL,
    unit_price INT NOT NULL
);
CREATE INDEX ordered_products_order_id_index ON ordered_products (order_id);
CREATE INDEX ordered_products_product_id_index ON ordered_products (product_id);
CREATE INDEX products_producer_id_index ON products (producer_id);
CREATE TABLE welcome_messages (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    text TEXT NOT NULL,
    published_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    is_ordering_enabled BOOLEAN DEFAULT false NOT NULL
);
CREATE TABLE pictures (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    content_type TEXT NOT NULL,
    content BYTEA NOT NULL,
    unused_since TIMESTAMP WITH TIME ZONE DEFAULT NOW()
);
CREATE TABLE payment_instructions (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    published_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    text TEXT NOT NULL
);
CREATE TABLE newsletter_signups (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    first_name TEXT NOT NULL,
    last_name TEXT NOT NULL,
    email TEXT NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    sent_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    tried_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    attempts INT DEFAULT 0 NOT NULL,
    last_error TEXT DEFAULT NULL
);
CREATE INDEX newsletter_signups_created_at_index ON newsletter_signups (created_at);
CREATE TABLE newsletters (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    subject TEXT NOT NULL,
    text TEXT NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    last_modified_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    sent_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    sent_by UUID DEFAULT NULL,
    stopped_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    old_sent INT DEFAULT 0 NOT NULL,
    old_failed INT DEFAULT 0 NOT NULL,
    old_left INT DEFAULT 0 NOT NULL,
    to_orderers BOOLEAN DEFAULT false NOT NULL,
    pickup_point_id UUID DEFAULT NULL,
    reply_to TEXT DEFAULT NULL
);
CREATE TABLE newsletter_emails (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    newsletter_id UUID NOT NULL,
    email TEXT NOT NULL,
    is_test BOOLEAN DEFAULT false NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    sent_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    tried_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    attempts INT DEFAULT 0 NOT NULL,
    last_error TEXT DEFAULT NULL,
    left_at TIMESTAMP WITH TIME ZONE DEFAULT NULL
);
CREATE INDEX newsletter_emails_newsletter_id_index ON newsletter_emails (newsletter_id);
CREATE TABLE privacy_notices (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    published_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    text TEXT NOT NULL
);
CREATE TABLE user_sessions (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    user_id UUID NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL
);
CREATE INDEX user_sessions_user_id_index ON user_sessions (user_id);
CREATE TABLE email_order_jobs (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    updated_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    status JOB_STATUS DEFAULT 'job_status_not_started' NOT NULL,
    last_error TEXT DEFAULT NULL,
    attempts_count INT DEFAULT 0 NOT NULL,
    locked_at TIMESTAMP WITH TIME ZONE DEFAULT NULL,
    locked_by UUID DEFAULT NULL,
    run_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    order_id UUID NOT NULL
);
CREATE INDEX email_order_jobs_order_id_index ON email_order_jobs (order_id);
CREATE TABLE text_changes (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT NOW() NOT NULL,
    user_id UUID NOT NULL,
    product_id UUID DEFAULT NULL,
    producer_id UUID DEFAULT NULL,
    field_name TEXT NOT NULL,
    text_before TEXT NOT NULL,
    text_after TEXT NOT NULL,
    payment_instruction_id UUID DEFAULT NULL
);
CREATE INDEX text_changes_product_id_index ON text_changes (product_id);
CREATE INDEX text_changes_payment_instruction_id_index ON text_changes (payment_instruction_id);
CREATE INDEX text_changes_producer_id_index ON text_changes (producer_id);
CREATE INDEX text_changes_user_id_index ON text_changes (user_id);
ALTER TABLE email_order_jobs ADD CONSTRAINT email_order_jobs_ref_order_id FOREIGN KEY (order_id) REFERENCES orders (id) ON DELETE NO ACTION;
ALTER TABLE newsletter_emails ADD CONSTRAINT newsletter_emails_ref_newsletter_id FOREIGN KEY (newsletter_id) REFERENCES newsletters (id) ON DELETE CASCADE;
ALTER TABLE newsletters ADD CONSTRAINT newsletters_ref_pickup_point_id FOREIGN KEY (pickup_point_id) REFERENCES pickup_points (id) ON DELETE NO ACTION;
ALTER TABLE newsletters ADD CONSTRAINT newsletters_ref_sent_by FOREIGN KEY (sent_by) REFERENCES users (id) ON DELETE NO ACTION;
ALTER TABLE ordered_products ADD CONSTRAINT ordered_products_ref_order_id FOREIGN KEY (order_id) REFERENCES orders (id) ON DELETE NO ACTION;
ALTER TABLE ordered_products ADD CONSTRAINT ordered_products_ref_product_id FOREIGN KEY (product_id) REFERENCES products (id) ON DELETE NO ACTION;
ALTER TABLE orders ADD CONSTRAINT orders_ref_customer_id FOREIGN KEY (customer_id) REFERENCES customers (id) ON DELETE NO ACTION;
ALTER TABLE orders ADD CONSTRAINT orders_ref_pickup_point_id FOREIGN KEY (pickup_point_id) REFERENCES pickup_points (id) ON DELETE NO ACTION;
ALTER TABLE pickup_point_deliverers ADD CONSTRAINT pickup_point_deliverers_ref_pickup_point_id FOREIGN KEY (pickup_point_id) REFERENCES pickup_points (id) ON DELETE CASCADE;
ALTER TABLE pickup_point_deliverers ADD CONSTRAINT pickup_point_deliverers_ref_user_id FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE;
ALTER TABLE products ADD CONSTRAINT products_ref_producer_id FOREIGN KEY (producer_id) REFERENCES producers (id) ON DELETE NO ACTION;
ALTER TABLE text_changes ADD CONSTRAINT text_changes_ref_producer_id FOREIGN KEY (producer_id) REFERENCES producers (id) ON DELETE CASCADE;
ALTER TABLE text_changes ADD CONSTRAINT text_changes_ref_product_id FOREIGN KEY (product_id) REFERENCES products (id) ON DELETE CASCADE;
ALTER TABLE text_changes ADD CONSTRAINT text_changes_ref_user_id FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE NO ACTION;
ALTER TABLE user_sessions ADD CONSTRAINT user_sessions_ref_user_id FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE;
