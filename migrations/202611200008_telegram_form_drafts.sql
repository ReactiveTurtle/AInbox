ALTER TABLE ainbox.interactions
    ADD COLUMN telegram_draft TEXT NOT NULL DEFAULT '{}',
    ADD COLUMN rendered_markup TEXT;
