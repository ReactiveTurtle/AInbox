use super::*;
use crate::{opencode::AnchoredCompletion, screenshots::ScreenshotTarget};

impl<S:SecretStore+'static> TelegramSettings<S> {
    /// Reads happen outside the shared gate; only the addressed durable commit
    /// enters it. One failed source does not become an empty successful result.
    pub(super) async fn reconcile_anchored_screenshots(&self, native:&crate::opencode::OpenCodeClient, publisher:&crate::inbox::Consumer, session:&str, managed:bool, snapshot:&TelegramState)->Result<(),ServiceError> {
        let Some(target)=ScreenshotTarget::from_settings(snapshot) else {return Ok(())};
        for binding in self.repository.unresolved_screenshot_bindings(native.origin(),session).await? {
            let resolution=if managed {None}else{Some(native.completion_for_anchor(session,&binding.anchor_message_id).await)};
            let _gate=self.gate.lock().await;
            if !self.config_unchanged(snapshot).await? {return Ok(())}
            match resolution {
                None=>self.repository.note_screenshot_binding(&binding,Some("Итоги сессии управляются TodoGraph; PNG не отправлен."),true,false).await?,
                Some(Ok(AnchoredCompletion::Pending))=>self.repository.note_screenshot_binding(&binding,Some("Ожидается завершение исходного выполнения."),false,true).await?,
                Some(Ok(AnchoredCompletion::Ready(completion)))=>self.repository.resolve_screenshot_binding(publisher,&binding,&completion,&target).await?,
                Some(Ok(AnchoredCompletion::Rejected{..}))=>self.repository.note_screenshot_binding(&binding,Some("Исходное выполнение прервано, привязка исчезла или история неоднозначна; PNG сохранён без отправки."),true,false).await?,
                Some(Err(_))=>{ self.repository.note_screenshot_binding(&binding,Some("OpenCode пока не подтвердил исходный итог. Проверьте подключение; проверка будет повторена без повторной отправки PNG."),false,false).await?; break; },
            }
        }
        Ok(())
    }
}
