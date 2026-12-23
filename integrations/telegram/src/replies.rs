use crate::{Adapter, Error, stopping};

impl Adapter {
    pub(crate) async fn process_replies(
        &self,
        stop: Option<&tokio::sync::watch::Receiver<bool>>,
    ) -> Result<(), Error> {
        let Some(offset) = self.journal.reply_offset().await? else {
            return Ok(());
        };
        if stopping(stop) {
            return Ok(());
        }
        let updates = match self.bot.reply_updates(offset).await {
            Err(Error::RateLimited(seconds)) => {
                self.journal.defer_bot(seconds, None).await?;
                return Ok(());
            }
            result => result?,
        };
        self.journal
            .stage_replies(updates, self.chat_id, self.bot.id())
            .await?;
        if stopping(stop) {
            return Ok(());
        }
        if let Some(work) = self.journal.next_reply().await? {
            // Fix the operation ID and started marker before HTTP. A started request
            // is only reconciled by GET; it never becomes a second native task.
            self.journal.begin_reply(work.update).await?;
            let result = self
                .consumer
                .action(
                    work.entry,
                    &work.operation,
                    (!work.submitted).then_some(work.text.as_str()),
                )
                .await;
            let state = result
                .ok()
                .and_then(|value| value["state"].as_str().map(str::to_owned))
                .unwrap_or_else(|| "unknown".to_owned());
            self.journal.reply_result(work.update, state).await?;
        }
        if !stopping(stop)
            && let Some(text) = self.journal.reply_notice().await?
        {
            // Notice has its own durable no-replay marker and never implies model completion.
            if let crate::http::SendResult::RateLimited(seconds) =
                self.bot.send(self.chat_id, &text).await
            {
                self.journal.defer_bot(seconds, None).await?;
            }
        }
        Ok(())
    }
}
