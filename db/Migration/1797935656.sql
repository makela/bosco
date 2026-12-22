-- Where replies to a letter go: the address of whoever wrote it, or one they
-- chose. NULL for the letters written before, whose replies go to the
-- instance's MAIL_REPLY_TO as before.
ALTER TABLE newsletters ADD COLUMN reply_to TEXT DEFAULT NULL;
