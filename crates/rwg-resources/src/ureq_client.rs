//! [`UreqClient`] - the built-in [`HttpClient`], backed by `ureq` (blocking,
//! rustls, no async runtime - matches the engine's own threading model:
//! plain blocking I/O run off the UI thread, not a second executor).

use crate::http_client::{BodyReader, HttpClient};
use crate::{ErrorCode, LoadError};

pub struct UreqClient {
    agent: ureq::Agent,
}

impl Default for UreqClient {
    fn default() -> Self {
        UreqClient {
            agent: ureq::Agent::new_with_defaults(),
        }
    }
}

impl HttpClient for UreqClient {
    fn request_streamed(
        &self,
        req: http::Request<Vec<u8>>,
    ) -> Result<http::Response<BodyReader>, LoadError> {
        let resp = self.agent.run(req).map_err(to_load_error)?;
        Ok(resp.map(|body| Box::new(body.into_reader()) as BodyReader))
    }
}

fn to_load_error(e: ureq::Error) -> LoadError {
    match &e {
        ureq::Error::StatusCode(code) => LoadError {
            code: ErrorCode::Http(
                http::StatusCode::from_u16(*code)
                    .unwrap_or(http::StatusCode::INTERNAL_SERVER_ERROR),
            ),
            message: e.to_string(),
        },
        _ => LoadError {
            code: ErrorCode::Network,
            message: e.to_string(),
        },
    }
}
