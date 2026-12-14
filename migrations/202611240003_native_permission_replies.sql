-- One shared dispatch fence for explicit permission answers from API and Telegram.
ALTER TABLE ainbox.interactions
 ADD COLUMN permission_decision TEXT CHECK (permission_decision IN ('once','reject','always')),
 ADD COLUMN permission_reply_state TEXT CHECK (permission_reply_state IN ('dispatching','sent','unknown')),
 ADD COLUMN permission_reply_channel TEXT;
