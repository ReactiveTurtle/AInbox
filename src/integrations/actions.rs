//! Internal callback binding metadata, not a public DTO or a secret container.
/// Reverse secret itself is held by the injected OS store. No Serialize/Debug.
pub struct ProducerActionConnection {
    pub route_key: String,
    pub credential_ref: String,
    pub key_hash: Vec<u8>,
    pub disabled: bool,
}
