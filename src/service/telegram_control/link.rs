//! Explicit local metadata, with the reversible control credential only in the OS store.
#[cfg(test)]
mod tests;
use super::*;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const FILE: &str = "telegram-control.json";

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Binding {
    pub protocol_version: u8,
    pub control_origin: String,
    pub instance_id: String,
}

fn path(executable: &Path) -> Result<PathBuf, ServiceError> {
    if !executable.is_absolute() || executable.file_name().is_none() {
        return Err(ServiceError::Invalid(
            "Expected an absolute application executable",
        ));
    }
    let path = executable
        .parent()
        .ok_or(ServiceError::Unavailable)?
        .join(FILE);
    for ancestor in path.ancestors() {
        if let Ok(metadata) = std::fs::symlink_metadata(ancestor) {
            if metadata.file_type().is_symlink() {
                return Err(ServiceError::Forbidden);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if metadata.file_attributes() & 0x400 != 0 {
                    return Err(ServiceError::Forbidden);
                }
            }
        }
    }
    Ok(path)
}

fn read(path: &Path) -> Result<Option<Binding>, ServiceError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ServiceError::Unavailable),
    };
    let mut bytes = Vec::new();
    file.take(4097)
        .read_to_end(&mut bytes)
        .map_err(|_| ServiceError::Unavailable)?;
    if bytes.len() > 4096 {
        return Err(ServiceError::Invalid("Invalid Telegram control metadata"));
    }
    let value: Binding = serde_json::from_slice(&bytes)
        .map_err(|_| ServiceError::Invalid("Invalid Telegram control metadata"))?;
    if value.protocol_version != 1 || !wire::profile(&value.instance_id) {
        return Err(ServiceError::Invalid("Invalid Telegram control metadata"));
    }
    super::super::admin::validate_origin(&value.control_origin)?;
    let origin = Url::parse(&value.control_origin).map_err(|_| ServiceError::Unavailable)?;
    if origin.as_str() != format!("{}/", value.control_origin) {
        return Err(ServiceError::Invalid("Invalid Telegram control endpoint"));
    }
    Ok(Some(value))
}

fn reference(binding: &Binding) -> String {
    format!(
        "telegram-control:v1:{}:{}",
        binding.control_origin, binding.instance_id
    )
}

/// No credential discovery during GET. Invalid channel configuration does not stop Inbox.
pub fn load(
    executable: &Path,
    core_origin: String,
    secrets: &impl SecretStore,
) -> Result<TelegramControl, ServiceError> {
    let mut bridge = TelegramControl::unconfigured(core_origin.clone())?;
    let configured = || -> Result<Option<(Binding, String)>, ServiceError> {
        let Some(binding) = read(&path(executable)?)? else {
            return Ok(None);
        };
        let key = secrets
            .get(&reference(&binding))?
            .ok_or(ServiceError::Unavailable)?;
        Ok(Some((binding, key)))
    };
    match configured() {
        Ok(None) => Ok(bridge),
        Ok(Some((binding, key))) => match TelegramControl::pinned(
            core_origin,
            &binding.control_origin,
            binding.instance_id,
            key,
        ) {
            Ok(bridge) => Ok(bridge),
            Err(_) => {
                bridge.configured = true;
                Ok(bridge)
            }
        },
        Err(_) => {
            bridge.configured = true;
            Ok(bridge)
        }
    }
}

/// Create-only metadata avoids overwriting another installation or silently rotating a key.
/// The application directory must already have its installation's owner-only write access.
pub fn provision(
    executable: &Path,
    control_origin: String,
    instance_id: String,
    key: String,
    secrets: &impl SecretStore,
) -> Result<Binding, ServiceError> {
    super::validated_origin(&control_origin, &instance_id, &key)?;
    let binding = Binding {
        protocol_version: 1,
        control_origin,
        instance_id,
    };
    let path = path(executable)?;
    let existing = read(&path)?;
    if existing.as_ref().is_some_and(|saved| saved != &binding) {
        return Err(ServiceError::Conflict);
    }
    let reference = reference(&binding);
    match secrets.get(&reference)? {
        Some(saved) if saved != key => return Err(ServiceError::Conflict),
        Some(_) => {}
        None => secrets.set(&reference, &key)?,
    }
    if existing.is_none() {
        // Only public metadata is written here, never a secret or a credential reference.
        let bytes = serde_json::to_vec(&binding).map_err(|_| ServiceError::Unavailable)?;
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(&bytes)
                    .and_then(|_| file.sync_all())
                    .map_err(|_| ServiceError::Unavailable)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if read(&path)?.as_ref() != Some(&binding) {
                    return Err(ServiceError::Conflict);
                }
            }
            Err(_) => return Err(ServiceError::Unavailable),
        }
    }
    Ok(binding)
}
