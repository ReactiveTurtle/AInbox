ALTER TABLE ainbox.text_telegram_delivery
    ADD COLUMN next_attempt BIGINT NOT NULL DEFAULT 0;
