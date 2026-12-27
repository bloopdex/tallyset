//! Distribution protocol wire types (`/dist/v1`), shared by the server and the Rust SDK.
//! The TypeScript SDK mirrors them; `docs/api/openapi.yaml` is the language-neutral contract.

use crate::adoption::{AdoptionState, Outcome};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// `POST /dist/v1/register`: idempotent on `instance_id` within the token's application and environment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub instance_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    /// The schema version this build of the application was written against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<i64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegisterResponse {
    pub consumer_id: i64,
    pub application: String,
    pub environment: String,
}

/// `GET /dist/v1/desired?instance=..&have=<version_id>&wait=<seconds>`: 200 with this body when the
/// desired version differs from `have`, 204 when it does not change within `wait`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Desired {
    pub version_id: i64,
    pub seq: i64,
    pub content_hash: String,
    pub schema_version: i64,
    pub document: Value,
}

/// `POST /dist/v1/report`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub instance_id: String,
    pub version_id: i64,
    /// Must equal the version's content hash: proof the consumer holds exactly those bytes.
    pub content_hash: String,
    pub state: AdoptionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReportResponse {
    pub outcome: Outcome,
    /// The state recorded for this consumer and version after the report.
    pub state: AdoptionState,
}

/// Longest accepted `reason`, in bytes; longer reasons are truncated by the server.
pub const MAX_REASON_BYTES: usize = 2048;
/// Longest long-poll wait the server honors, in seconds.
pub const MAX_WAIT_SECONDS: u64 = 60;
