-- Successful owner creations only. No secret response is stored or replayed.
-- Entries have no TTL: an old request ID must not become a fresh creation later.
CREATE TABLE inbox_client_creations (
    request_id TEXT PRIMARY KEY NOT NULL CHECK (
        length(request_id) = 36
        AND substr(request_id,9,1) = '-' AND substr(request_id,14,1) = '-'
        AND substr(request_id,19,1) = '-' AND substr(request_id,24,1) = '-'
        AND length(replace(request_id,'-','')) = 32
        AND replace(request_id,'-','') NOT GLOB '*[^0-9a-f]*'
        AND substr(request_id,15,1) = '4' AND substr(request_id,20,1) IN ('8','9','a','b')
    ),
    client_id INTEGER NOT NULL UNIQUE REFERENCES inbox_clients(id) ON DELETE RESTRICT
) STRICT;
