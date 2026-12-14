//! Telegram connection state. No HTTP, SQL or OS credential dependencies.
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BotIdentity {
    pub id: i64,
    pub username: String,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pairing_requires_exact_fresh_proof_and_consumes_it_once() {
        let mut state = TelegramState {
            pairing: Some(Pairing {
                id: "challenge".into(),
                hash: Some(vec![1]),
                started: 10_000,
                expires: 20_000,
                candidate: None,
            }),
            ..Default::default()
        };
        let person = Recipient {
            user_id: 42,
            chat_id: 42,
            name: "Owner".into(),
        };
        state.observe_pairing(&[2], person.clone(), 11, 12_000);
        state.observe_pairing(&[1], person.clone(), 9, 12_000);
        state.observe_pairing(&[1], person.clone(), 13, 12_000);
        state.observe_pairing(
            &[1],
            Recipient {
                chat_id: -1,
                ..person.clone()
            },
            11,
            12_000,
        );
        assert!(state.pairing.as_ref().unwrap().candidate.is_none());
        state.observe_pairing(&[1], person.clone(), 11, 12_000);
        state.observe_pairing(
            &[1],
            Recipient {
                user_id: 43,
                chat_id: 43,
                name: "Other".into(),
            },
            11,
            12_000,
        );
        assert!(state.pairing.as_ref().unwrap().candidate.as_ref() == Some(&person));
        assert!(state.pairing.as_ref().unwrap().hash.is_none());
    }
    #[test]
    fn expired_code_never_yields_a_candidate() {
        let mut state = TelegramState {
            pairing: Some(Pairing {
                id: "expired".into(),
                hash: Some(vec![1]),
                started: 10_000,
                expires: 20_000,
                candidate: None,
            }),
            ..Default::default()
        };
        state.observe_pairing(
            &[1],
            Recipient {
                user_id: 42,
                chat_id: 42,
                name: "Owner".into(),
            },
            15,
            20_000,
        );
        assert!(state.pairing.unwrap().candidate.is_none());
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Recipient {
    pub user_id: i64,
    pub chat_id: i64,
    pub name: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Connection {
    pub revision: String,
    pub bot: BotIdentity,
    pub token_ref: String,
    pub recipient: Option<Recipient>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Pairing {
    pub id: String,
    pub hash: Option<Vec<u8>>,
    pub started: i64,
    pub expires: i64,
    pub candidate: Option<Recipient>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TelegramState {
    pub watch: Option<Watch>,
    pub enabled: bool,
    pub cutoff: i64,
    pub connection: Option<Connection>,
    pub pairing: Option<Pairing>,
    pub offset: i64,
    pub confirmed_pairing: Option<String>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Watch {
    #[serde(default)]
    pub all: bool,
    pub origin: String,
    pub sessions: Vec<String>,
}

impl TelegramState {
    pub fn observe_pairing(
        &mut self,
        code_hash: &[u8],
        recipient: Recipient,
        sent_at: i64,
        now: i64,
    ) {
        if let Some(pairing) = &mut self.pairing
            && pairing.expires > now
            && sent_at >= pairing.started / 1000
            && sent_at <= now / 1000
            && pairing.hash.as_deref() == Some(code_hash)
            && recipient.user_id > 0
            && recipient.chat_id == recipient.user_id
        {
            pairing.candidate = Some(recipient);
            pairing.hash = None; // First valid proof consumes the code, never first arbitrary writer.
        }
    }
}
