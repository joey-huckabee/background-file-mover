//! Display-only dispatch. No writer/command capability or effect authorization.
use crate::{PageRequest, Response, SearchRequest, read_store, source_space};
use mover_store::read::{Query, Snapshot};

pub(crate) enum Request {
    Status(i64),
    Page(PageRequest),
    Search(SearchRequest),
    Retention(Option<i64>),
}
#[derive(Clone)]
pub(crate) struct Reads {
    pool: read_store::Handle,
    admission: source_space::Handle,
}
impl Reads {
    pub(crate) fn new(pool: read_store::Handle, admission: source_space::Handle) -> Self {
        Self { pool, admission }
    }
    pub(crate) async fn reply(&self, request: Request) -> Response {
        let (query, id) = match &request {
            Request::Status(id) => (Query::Status(*id), Some(*id)),
            Request::Retention(id) => (Query::Retention(*id), *id),
            Request::Page(r) => (
                Query::Page {
                    bound: r.bound.clone(),
                    cursor: r.cursor.unwrap_or(if r.descending { i64::MAX } else { 0 }),
                    limit: r.limit,
                    descending: r.descending,
                },
                None,
            ),
            Request::Search(r) => (
                Query::Search {
                    bound: r.bound.clone(),
                    needle: r.needle.clone(),
                    before: r.before,
                    until: r.until,
                },
                None,
            ),
        };
        let snapshot = match self.pool.submit(query) {
            Ok(pending) => pending.reply().await,
            Err(error) => Err(error),
        };
        let snapshot = match snapshot {
            Ok(snapshot) => snapshot,
            Err(error) => return failure(error, id),
        };
        match (request, snapshot) {
            (_, Snapshot::InvalidCursor) => crate::error(400, "invalid_cursor", false, None),
            (Request::Status(id), Snapshot::Status(snapshot)) => {
                crate::status_response(snapshot, id)
            }
            (
                Request::Page(r),
                Snapshot::Page {
                    instance,
                    rows,
                    more,
                },
            ) => crate::page_response(instance, rows, more, r.descending),
            (Request::Search(r), Snapshot::Search { instance, chunk }) => {
                crate::search_response(instance, chunk, r)
            }
            (Request::Retention(id), Snapshot::Retention(snapshot)) => {
                let mut response = crate::retention_response(snapshot, id);
                if id.is_none() && response.status == 200 {
                    response.details.as_mut().expect("retention details")["source_space_admission"] =
                        self.admission.snapshot();
                }
                response
            }
            _ => crate::error(503, "storage_unavailable", true, id),
        }
    }
}
fn failure(error: read_store::Error, id: Option<i64>) -> Response {
    match error {
        read_store::Error::Busy => crate::error(503, "service_busy", true, None),
        read_store::Error::GuardUnavailable => crate::error(409, "recording_blocked", false, None),
        read_store::Error::Stopping => crate::error(503, "service_stopping", true, None),
        read_store::Error::StorageUnavailable | read_store::Error::InvalidQuery => {
            crate::error(503, "storage_unavailable", true, id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn error_envelopes_keep_existing_codes_retryability_and_job_hints() {
        for (cause, code, name, retryable, job) in [
            (read_store::Error::Busy, 503, "service_busy", true, None),
            (
                read_store::Error::GuardUnavailable,
                409,
                "recording_blocked",
                false,
                None,
            ),
            (
                read_store::Error::Stopping,
                503,
                "service_stopping",
                true,
                None,
            ),
            (
                read_store::Error::StorageUnavailable,
                503,
                "storage_unavailable",
                true,
                Some("7"),
            ),
            (
                read_store::Error::InvalidQuery,
                503,
                "storage_unavailable",
                true,
                Some("7"),
            ),
        ] {
            let response = failure(cause, Some(7));
            assert_eq!(response.status, code);
            assert_eq!(response.error, Some(name));
            assert_eq!(response.retryable, retryable);
            assert_eq!(response.job_id.as_deref(), job);
            assert!(response.details.is_none());
        }
    }
}
