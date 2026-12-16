-- The deliverers of a pickup point, who see and deliver its orders only.
-- While no point has any, every deliverer sees all orders, as before.
CREATE TABLE pickup_point_deliverers (
    pickup_point_id UUID NOT NULL,
    user_id UUID NOT NULL,
    PRIMARY KEY(pickup_point_id, user_id)
);
CREATE INDEX pickup_point_deliverers_user_id_index ON pickup_point_deliverers (user_id);
ALTER TABLE pickup_point_deliverers ADD CONSTRAINT pickup_point_deliverers_ref_pickup_point_id FOREIGN KEY (pickup_point_id) REFERENCES pickup_points (id) ON DELETE CASCADE;
ALTER TABLE pickup_point_deliverers ADD CONSTRAINT pickup_point_deliverers_ref_user_id FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE;
