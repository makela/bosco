-- Who gets a letter: everyone on the newsletter, or those whose order waits
-- for its delivery, all of them or those of one pickup point
ALTER TABLE newsletters ADD COLUMN to_orderers BOOLEAN DEFAULT false NOT NULL;
ALTER TABLE newsletters ADD COLUMN pickup_point_id UUID DEFAULT NULL;
ALTER TABLE newsletters ADD CONSTRAINT newsletters_ref_pickup_point_id FOREIGN KEY (pickup_point_id) REFERENCES pickup_points (id) ON DELETE NO ACTION;
