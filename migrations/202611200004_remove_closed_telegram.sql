ALTER TABLE ainbox.interactions ADD COLUMN message_removed BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE ainbox.text_telegram_delivery DROP CONSTRAINT text_telegram_delivery_state_check;
ALTER TABLE ainbox.text_telegram_delivery ADD CONSTRAINT text_telegram_delivery_state_check
 CHECK(state IN ('pending','sending','sent','unknown','skipped','removed'));
