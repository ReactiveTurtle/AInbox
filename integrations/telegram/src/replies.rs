use crate::{Adapter, Error, stopping};

impl Adapter {
    pub(crate) async fn cleanup_question_messages(
        &self,
        stop: Option<&tokio::sync::watch::Receiver<bool>>,
    ) -> Result<(), Error> {
        for message in self
            .journal
            .due_question_messages(crate::now_millis()?)
            .await?
        {
            if stopping(stop) || self.journal.deadlines().await?.1 > crate::now_millis()? {
                return Ok(());
            }
            match self
                .bot
                .delete_question_message(self.chat_id, message)
                .await
            {
                Ok(deleted) => {
                    self.journal
                        .question_message_deleted(message, deleted)
                        .await?
                }
                Err(Error::RateLimited(seconds)) => {
                    self.journal.defer_bot(seconds, None).await?;
                    return Ok(());
                }
                Err(Error::Unavailable | Error::InvalidResponse) => {
                    self.journal.defer_question_message(message).await?;
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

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
        if let Some((id, text)) = self.journal.callback_notice().await?
            && let Err(Error::RateLimited(seconds)) = self.bot.answer_callback(&id, &text).await
        {
            self.journal.defer_bot(seconds, None).await?;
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
        if !stopping(stop) && !self.process_question_action().await? {
            return Ok(());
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
        if !stopping(stop)
            && self.journal.deadlines().await?.1 <= crate::now_millis()?
            && let Some(notice) = self.journal.next_question_notice().await?
        {
            let result = self.bot.send(self.chat_id, &notice.text).await;
            let retry = match &result {
                crate::http::SendResult::RateLimited(seconds) => Some(*seconds),
                _ => None,
            };
            self.journal.question_notice_result(notice, result).await?;
            if let Some(seconds) = retry {
                self.journal.defer_bot(seconds, None).await?;
            }
        }
        Ok(())
    }
    /// False stops this reply pass just like an inactive/unavailable-action preflight.
    async fn process_question_action(&self) -> Result<bool, Error> {
        let Some(work) = self.journal.next_question_action().await? else {
            return Ok(true);
        };
        if !work.submitted {
            // Refresh the exact selected entry. An unreachable/missing snapshot is not closure.
            let page = self.consumer.page(work.entry - 1).await?;
            let entry = page
                .items
                .first()
                .filter(|entry| entry.id == work.entry)
                .ok_or(Error::Unavailable)?;
            self.journal.observe(entry).await?;
            if entry.state == crate::ItemState::Inactive {
                self.journal.retire_question_parts(work.entry).await?;
                return Ok(false);
            }
            // History may still authorize an answer; read must stop this unsubmitted local Work.
            if entry.read_at_millis.is_some()
                || !entry
                    .available_actions
                    .iter()
                    .any(|action| action == "answerQuestion")
            {
                return Ok(false);
            }
        }
        if !self
            .journal
            .begin_question_action(work.entry, &work.operation, work.submitted)
            .await?
        {
            return Ok(false);
        }
        let result = self
            .consumer
            .answer_question(
                work.entry,
                &work.operation,
                (!work.submitted).then_some(&work.answer),
            )
            .await;
        let state = result
            .ok()
            .and_then(|value| value["state"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "unknown".to_owned());
        self.journal.question_result(work.entry, state).await?;
        Ok(true)
    }

    pub(crate) async fn sync_question_views(
        &self,
        stop: Option<&tokio::sync::watch::Receiver<bool>>,
    ) -> Result<(), Error> {
        if stopping(stop) {
            return Ok(());
        }
        if let Some(view) = self.journal.question_views().await?.into_iter().next() {
            match self
                .bot
                .edit_question(
                    self.chat_id,
                    view.message.ok_or(Error::Storage)?,
                    &view.text,
                    &view.markup,
                )
                .await
            {
                Ok(()) => self.journal.question_rendered(view.entry, view.key).await?,
                Err(Error::RateLimited(seconds)) => {
                    self.journal.defer_bot(seconds, None).await?;
                }
                Err(_) => {} // Idempotent same-view edit may be reconciled next cycle; never repeat an action.
            }
        }
        Ok(())
    }
}
