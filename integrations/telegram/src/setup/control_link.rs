//! Explicit offline provisioning; no Consumer key, browser input or network enrollment.
use super::*;
use crate::control::Control;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlBinding {
    pub protocol_version: u8,
    pub control_origin: String,
    pub instance_id: String,
}

impl<S: SecretStore> Setup<S> {
    pub async fn configure_control(
        &mut self,
        origin: &str,
        key: String,
    ) -> Result<ControlBinding, Error> {
        let origin = crate::control::canonical_origin(origin)?;
        if !crate::control::valid_key(&key) {
            return Err(Error::Configuration);
        }
        let mut state = self.load().await?;
        if state.origin.trim_end_matches('/') == origin
            || state
                .control_origin
                .as_ref()
                .is_some_and(|saved| saved != &origin)
        {
            return Err(Error::Conflict);
        }
        let reference = state.reference("control");
        match self.secrets.get(&reference)? {
            Some(saved) if saved != key => return Err(Error::Conflict),
            Some(_) => {}
            None => self.secrets.set(&reference, &key)?,
        }
        state.control_origin = Some(origin.clone());
        self.save(&state).await?;
        Ok(ControlBinding {
            protocol_version: 1,
            control_origin: origin,
            instance_id: state.profile,
        })
    }

    /// Called only by explicitly started serve. A GET never reads the OS store.
    pub async fn control_server(&self) -> Result<(ControlBinding, Control), Error> {
        let state = self.load().await?;
        let origin = state.control_origin.ok_or(Error::SetupIncomplete)?;
        let key = self
            .secrets
            .get(&format!("v1/{}/control", state.profile))?
            .ok_or(Error::CredentialMissing)?;
        let control = Control::new(self.directory.clone(), &origin, &key)?;
        if control.instance_id() != state.profile {
            return Err(Error::ForeignState);
        }
        let binding = ControlBinding {
            protocol_version: 1,
            control_origin: origin,
            instance_id: state.profile,
        };
        Ok((binding, control))
    }
}
