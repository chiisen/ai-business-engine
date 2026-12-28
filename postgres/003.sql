ALTER TABLE notifications
 ADD COLUMN occurred_at timestamptz,
 ADD COLUMN outcome text,
 ADD CHECK ((occurred_at IS NULL) = (outcome IS NULL) AND (outcome IS NULL OR outcome IN ('success','failed','unknown')));
