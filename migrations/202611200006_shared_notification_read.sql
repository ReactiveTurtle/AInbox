-- Explicit human acknowledgement is shared; delivery/cursors remain independent.
ALTER TABLE ainbox.notifications ADD COLUMN read_at_millis BIGINT;

UPDATE ainbox.notifications n
SET read_at_millis = receipts.first_read
FROM (
    SELECT notification_id, min(read_at_millis) AS first_read
    FROM ainbox.notification_receipts
    GROUP BY notification_id
) receipts
WHERE n.id = receipts.notification_id;
-- Retain the old consumer receipts as history; no existing receipt is deleted.
