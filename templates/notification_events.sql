ALTER TABLE notifications ADD COLUMN occurred_at TEXT CHECK (
 occurred_at IS NULL OR strftime('%Y-%m-%dT%H:%M:%SZ',occurred_at,'+0 days') IS occurred_at
);
ALTER TABLE notifications ADD COLUMN outcome TEXT CHECK (
 (occurred_at IS NULL) = (outcome IS NULL) AND (outcome IS NULL OR outcome IN ('success','failed','unknown'))
);
