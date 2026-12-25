-- Optional immutable display snapshot. Existing history and source identifiers are unchanged.
ALTER TABLE integration_items ADD COLUMN project_context TEXT
    CHECK(project_context IS NULL OR (json_valid(project_context) AND json_type(project_context)='object'));
