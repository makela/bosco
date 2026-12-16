-- Where customers collect their orders. A point that's closed (not enabled)
-- can't be chosen on the order form, but stays on its orders. Orders from
-- before there were pickup points have none.
CREATE TABLE pickup_points (
    id UUID DEFAULT uuid_generate_v4() PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    details TEXT DEFAULT '' NOT NULL,
    enabled BOOLEAN DEFAULT true NOT NULL
);
ALTER TABLE orders ADD COLUMN pickup_point_id UUID DEFAULT NULL;
CREATE INDEX orders_pickup_point_id_index ON orders (pickup_point_id);
ALTER TABLE orders ADD CONSTRAINT orders_ref_pickup_point_id FOREIGN KEY (pickup_point_id) REFERENCES pickup_points (id) ON DELETE NO ACTION;
