-- Pictures added to the welcome messages in the admin, as they are served
-- (rust-web/src/pictures.rs). unused_since: when no text was found to use
-- it; NULL while one does.
CREATE TABLE pictures (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    content_type TEXT NOT NULL,
    content BYTEA NOT NULL,
    unused_since TIMESTAMP WITH TIME ZONE DEFAULT NOW()
);
