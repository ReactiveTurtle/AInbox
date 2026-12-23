-- Additive immutable source metadata. Existing events are not reclassified.
ALTER TABLE integration_items ADD COLUMN completion INTEGER NOT NULL DEFAULT 0 CHECK(completion IN(0,1));
ALTER TABLE integration_items ADD COLUMN session_title TEXT;
