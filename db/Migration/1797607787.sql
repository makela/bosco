-- Changes of the payment instructions, who made them and from what, as of
-- the producers' and products' texts: the account number on every invoice
-- is in them. No foreign key, so a deleted one's history stays.
ALTER TABLE text_changes ADD COLUMN payment_instruction_id UUID DEFAULT NULL;
CREATE INDEX text_changes_payment_instruction_id_index ON text_changes (payment_instruction_id);
