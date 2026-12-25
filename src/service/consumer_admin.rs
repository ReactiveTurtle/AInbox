//! Legacy storage compatibility contract; owner HTTP lives in the API adapter.
use std::future::Future;

use super::ServiceError;
use crate::consumers::{CreatedInboxClient, GrantableInbox, InboxClientInfo, InboxGrant};

pub use crate::api::consumer_owner::routes;

pub trait ConsumerAdminRepository: Send + Sync {
    fn list_inbox_clients(
        &self,
    ) -> impl Future<Output = Result<Vec<InboxClientInfo>, ServiceError>> + Send;
    fn grantable_inboxes(
        &self,
    ) -> impl Future<Output = Result<Vec<GrantableInbox>, ServiceError>> + Send;
    fn create_inbox_client(
        &self,
        request_id: &str,
        name: &str,
        grants: &[InboxGrant],
    ) -> impl Future<Output = Result<CreatedInboxClient, ServiceError>> + Send;
    fn replace_inbox_grants(
        &self,
        id: i64,
        grants: &[InboxGrant],
    ) -> impl Future<Output = Result<(), ServiceError>> + Send;
    fn revoke_inbox_client(&self, id: i64)
    -> impl Future<Output = Result<(), ServiceError>> + Send;
}
