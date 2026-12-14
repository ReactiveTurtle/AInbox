//! VK connection/pairing state. No HTTP, SQL or OS-secret dependencies.
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: i64,
    pub name: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Recipient {
    pub user_id: i64,
    pub peer_id: i64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Connection {
    pub revision: String,
    pub group: Group,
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
pub struct VkState {
    pub connection: Option<Connection>,
    pub pairing: Option<Pairing>,
    pub cursor: Option<String>,
    pub confirmed_pairing: Option<String>,
}

impl VkState {
    pub fn observe_pairing(&mut self, hash: &[u8], person: Recipient, sent_at: i64, now: i64) {
        if let Some(pairing) = &mut self.pairing
            && pairing.expires > now
            && sent_at >= pairing.started / 1000
            && sent_at <= now / 1000
            && pairing.hash.as_deref() == Some(hash)
            && (1..2_000_000_000).contains(&person.user_id)
            && person.peer_id == person.user_id
        {
            pairing.candidate = Some(person);
            pairing.hash = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_fresh_private_proof_consumes_the_one_time_code() {
        let initial = VkState {
            pairing: Some(Pairing {
                id: "p".into(),
                hash: Some(vec![1]),
                started: 10_000,
                expires: 20_000,
                candidate: None,
            }),
            ..Default::default()
        };
        let person = Recipient {
            user_id: 42,
            peer_id: 42,
        };
        for (hash, user, peer, date, now) in [
            (2, 42, 42, 11, 12_000),
            (1, 42, -1, 11, 12_000),
            (1, 42, 43, 11, 12_000),
            (1, 42, 42, 9, 12_000),
            (1, 42, 42, 13, 12_000),
            (1, 42, 42, 11, 20_000),
            (1, 2_000_000_000, 2_000_000_000, 11, 12_000),
        ] {
            let mut state = initial.clone();
            state.observe_pairing(
                &[hash],
                Recipient {
                    user_id: user,
                    peer_id: peer,
                },
                date,
                now,
            );
            assert!(state.pairing.unwrap().candidate.is_none());
        }
        let mut state = initial;
        state.observe_pairing(&[1], person.clone(), 11, 12_000);
        state.observe_pairing(
            &[1],
            Recipient {
                user_id: 43,
                peer_id: 43,
            },
            11,
            12_000,
        );
        let saved: VkState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert!(saved.pairing.as_ref().unwrap().candidate.as_ref() == Some(&person));
        assert!(saved.pairing.unwrap().hash.is_none());
    }
}
