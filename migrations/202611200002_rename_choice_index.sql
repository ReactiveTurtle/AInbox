-- Keep the already-applied migration unchanged; preserve the intended index name.
ALTER INDEX ainbox.choice_requests_pending RENAME TO choice_requests_answered;
