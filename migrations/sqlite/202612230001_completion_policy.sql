CREATE TABLE completion_policy (
    id INTEGER PRIMARY KEY CHECK(id=1),
    enabled INTEGER NOT NULL CHECK(enabled IN(0,1)),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 0 AND 9007199254740991),
    enabled_since_millis INTEGER,
    CHECK((enabled=0 AND enabled_since_millis IS NULL) OR
          (enabled=1 AND enabled_since_millis IS NOT NULL AND enabled_since_millis BETWEEN 0 AND 9007199254740991))
);
-- Initial ON is an explicit owner decision. No prior history is scanned/replayed.
INSERT INTO completion_policy VALUES(1,1,0,0);
