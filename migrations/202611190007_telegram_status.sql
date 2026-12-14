ALTER TABLE ainbox.telegram_delivery ADD COLUMN answered BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE ainbox.interactions ADD COLUMN answered BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE ainbox.interactions ADD COLUMN rendered_body TEXT;
