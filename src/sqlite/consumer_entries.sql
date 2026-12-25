-- Shared fixed read projection for a page or one exact item. Values are bound, never interpolated.
SELECT n.id, n.title, n.message, n.session_id, n.completion_message_id,
       n.created_at_millis, n.read_at_millis,
        p.id AS source_id, p.name AS source_name, i.source_ref, i.question, i.completion, i.session_title, i.project_context,
       g.can_mark_read, g.can_create_task, g.can_answer_questions,
       (p.revoked_at_millis IS NULL
        AND EXISTS(SELECT 1 FROM producer_action_connections ac WHERE ac.publisher_id=p.id AND ac.disabled_at_millis IS NULL)
        AND NOT EXISTS(SELECT 1 FROM consumer_actions ca WHERE ca.notification_id=n.id
                       AND ca.state IN('pending','dispatching','accepted','unknown'))) AS action_ready,
       (n.superseded_at_millis IS NULL
        AND (cr.status IS NULL OR cr.status NOT IN ('applied','rejected','cancelled'))
        AND (tr.status IS NULL OR tr.status NOT IN ('applied','rejected','cancelled'))) AS active
FROM notifications n
JOIN consumers p ON p.id=n.publisher_id
JOIN inbox_client_grants g ON g.inbox=p.inbox AND g.client_id=?
JOIN inbox_clients client ON client.id=g.client_id AND client.revoked_at_millis IS NULL
LEFT JOIN integration_items i ON i.notification_id=n.id
LEFT JOIN choice_requests cr ON cr.notification_id=n.id
LEFT JOIN text_requests tr ON tr.notification_id=n.id
WHERE n.id>?
  AND (? IS NULL OR n.id=?)
  AND (? OR (n.read_at_millis IS NULL AND n.superseded_at_millis IS NULL
             AND (cr.status IS NULL OR cr.status NOT IN ('applied','rejected','cancelled'))
             AND (tr.status IS NULL OR tr.status NOT IN ('applied','rejected','cancelled'))))
ORDER BY n.id
LIMIT ?;
