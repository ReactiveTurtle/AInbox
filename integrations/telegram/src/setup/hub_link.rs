//! Explicit hub/device provisioning. Existing sent-card profiles are not silently rebound.
use super::*;

impl<S: SecretStore> Setup<S> {
    pub async fn connect_hub(&mut self, origin: &str, key: String) -> Result<HubStatus, Error> {
        let mut state = self.load().await?;
        let (binding, bot) = crate::relay::connect(origin, &key).await?;
        if let Some(saved) = &state.hub {
            if saved.origin != binding.origin
                || saved.device_id != binding.device_id
                || self.token(&state, "hub")? != key
                || state
                    .bot
                    .as_ref()
                    .is_none_or(|saved_bot| saved_bot.id != bot.id)
            {
                return Err(Error::Conflict);
            }
            return Ok(HubStatus {
                origin: saved.origin.clone(),
                device_id: saved.device_id.clone(),
                label: saved.label.clone(),
            });
        }
        if state.bot.is_some()
            || state.recipient.is_some()
            || self.directory.join("telegram-consumer.sqlite3").exists()
        {
            return Err(Error::Conflict);
        }
        let reference = state.reference("hub");
        match self.secrets.get(&reference)? {
            Some(saved) if saved != key => return Err(Error::Conflict),
            Some(_) => {}
            None => self.secrets.set(&reference, &key)?,
        }
        state.bot = Some(bot);
        state.hub = Some(binding.clone());
        self.save(&state).await?;
        Ok(HubStatus {
            origin: binding.origin,
            device_id: binding.device_id,
            label: binding.label,
        })
    }
    /// Reuses only this profile's explicitly confirmed Bot identity/private recipient.
    /// The caller must not run a direct delivery worker alongside this hub.
    pub async fn hub(&self) -> Result<crate::hub::Hub, Error> {
        let state = self.load().await?;
        if state.hub.is_some() || self.directory.join("telegram-consumer.sqlite3").exists() {
            return Err(Error::Conflict);
        }
        let recipient = state.recipient.as_ref().ok_or(Error::SetupIncomplete)?;
        let bot = self.configured_bot(&state)?;
        crate::hub::Hub::open(&self.directory, bot, recipient.user_id).await
    }
}
