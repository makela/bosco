-- Newsletter sign-ups waiting for their confirmation (double opt-in): the
-- newsletter form puts one here, the worker emails its link (the row's id),
-- and confirming makes the customer on the newsletter and deletes the row.
-- Unconfirmed ones are deleted after a week.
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
