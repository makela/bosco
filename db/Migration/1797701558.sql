-- The newsletters written in the admin, and an email of each for every reader,
-- which the worker sends. The email's id is the code in its unsubscribe link.
-- The emails go a year after the sending, and their numbers stay.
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
    old_left INT DEFAULT 0 NOT NULL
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
ALTER TABLE newsletter_emails ADD CONSTRAINT newsletter_emails_ref_newsletter_id FOREIGN KEY (newsletter_id) REFERENCES newsletters (id) ON DELETE CASCADE;
ALTER TABLE newsletters ADD CONSTRAINT newsletters_ref_sent_by FOREIGN KEY (sent_by) REFERENCES users (id) ON DELETE NO ACTION;
