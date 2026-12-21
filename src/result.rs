use crate::tally::TallyImportResult;
use serde::{Deserialize, Serialize};

/// One TallyPrime `LINEERROR`/`ERROR` entry, shaped for the ReconMint backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LineError {
    pub message: String,
    pub matched: bool,
    pub cause: String,
    pub fix: String,
}

impl LineError {
    pub fn message(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            matched: false,
            cause: String::new(),
            fix: String::new(),
        }
    }
}

/// Result of one TallyPrime import request (masters or one voucher chunk).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PhaseResult {
    pub ok: bool,
    pub created: u64,
    pub altered: u64,
    pub deleted: u64,
    pub exceptions: u64,
    pub errors: u64,
    pub last_vch_id: String,
    pub last_mid: String,
    pub line_errors: Vec<LineError>,
    /// Voucher chunk number (1-based); omitted for the masters phase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<u32>,
}

impl PhaseResult {
    pub fn from_import(parsed: TallyImportResult) -> Self {
        Self {
            ok: parsed.ok,
            created: parsed.created,
            altered: parsed.altered,
            deleted: parsed.deleted,
            exceptions: parsed.exceptions,
            errors: parsed.errors,
            last_vch_id: parsed.last_vch_id,
            last_mid: parsed.last_mid,
            line_errors: parsed
                .line_errors
                .into_iter()
                .map(LineError::message)
                .collect(),
            part: None,
        }
    }

    /// Synthetic failed phase for transport/parse failures.
    pub fn failed(message: &str) -> Self {
        Self {
            ok: false,
            errors: 1,
            line_errors: vec![LineError::message(message)],
            ..Self::default()
        }
    }
}

/// Aggregated counts reported to the backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Totals {
    pub created: u64,
    pub altered: u64,
    pub errors: u64,
    pub exceptions: u64,
}

impl Totals {
    pub fn from_phases(phases: &[PhaseResult]) -> Self {
        phases.iter().fold(Totals::default(), |mut totals, phase| {
            totals.created += phase.created;
            totals.altered += phase.altered;
            totals.errors += phase.errors;
            totals.exceptions += phase.exceptions;
            totals
        })
    }
}

/// Full job result payload posted to `/api/bridge/device/jobs/{job_id}/result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PushResult {
    pub ok: bool,
    pub url: String,
    pub company: String,
    pub masters: PhaseResult,
    pub vouchers: Vec<PhaseResult>,
    pub totals: Totals,
    pub line_errors: Vec<LineError>,
    pub aborted_after_masters: bool,
    pub error: String,
}

impl PushResult {
    /// Failure that happened before any TallyPrime request (bad base64, bad zip, ...).
    pub fn package_error(url: &str, company: &str, message: impl Into<String>) -> Self {
        let error = message.into();
        Self {
            ok: false,
            url: url.to_string(),
            company: company.trim().to_string(),
            masters: PhaseResult::default(),
            vouchers: Vec::new(),
            totals: Totals::default(),
            line_errors: vec![LineError::message(error.clone())],
            aborted_after_masters: false,
            error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn push_result_serializes_exact_backend_shape() {
        let result = PushResult {
            ok: false,
            url: "http://127.0.0.1:9000".to_string(),
            company: "Acme Co".to_string(),
            masters: PhaseResult {
                ok: true,
                created: 2,
                altered: 1,
                deleted: 0,
                exceptions: 0,
                errors: 0,
                last_vch_id: String::new(),
                last_mid: "15".to_string(),
                line_errors: Vec::new(),
                part: None,
            },
            vouchers: vec![PhaseResult {
                ok: false,
                created: 0,
                altered: 0,
                deleted: 0,
                exceptions: 0,
                errors: 1,
                last_vch_id: "42".to_string(),
                last_mid: String::new(),
                line_errors: vec![LineError::message("Ledger missing")],
                part: Some(1),
            }],
            totals: Totals {
                created: 2,
                altered: 1,
                errors: 1,
                exceptions: 0,
            },
            line_errors: vec![LineError::message("Ledger missing")],
            aborted_after_masters: false,
            error: String::new(),
        };

        let value = serde_json::to_value(&result).unwrap();
        assert_eq!(
            value,
            json!({
                "ok": false,
                "url": "http://127.0.0.1:9000",
                "company": "Acme Co",
                "masters": {
                    "ok": true,
                    "created": 2,
                    "altered": 1,
                    "deleted": 0,
                    "exceptions": 0,
                    "errors": 0,
                    "last_vch_id": "",
                    "last_mid": "15",
                    "line_errors": []
                },
                "vouchers": [{
                    "ok": false,
                    "created": 0,
                    "altered": 0,
                    "deleted": 0,
                    "exceptions": 0,
                    "errors": 1,
                    "last_vch_id": "42",
                    "last_mid": "",
                    "line_errors": [{
                        "message": "Ledger missing",
                        "matched": false,
                        "cause": "",
                        "fix": ""
                    }],
                    "part": 1
                }],
                "totals": {"created": 2, "altered": 1, "errors": 1, "exceptions": 0},
                "line_errors": [{
                    "message": "Ledger missing",
                    "matched": false,
                    "cause": "",
                    "fix": ""
                }],
                "aborted_after_masters": false,
                "error": ""
            })
        );
    }

    #[test]
    fn totals_aggregate_phases() {
        let phases = vec![
            PhaseResult {
                created: 2,
                altered: 1,
                errors: 0,
                exceptions: 0,
                ..PhaseResult::default()
            },
            PhaseResult {
                created: 4,
                altered: 3,
                errors: 2,
                exceptions: 1,
                ..PhaseResult::default()
            },
        ];
        let totals = Totals::from_phases(&phases);
        assert_eq!(
            totals,
            Totals {
                created: 6,
                altered: 4,
                errors: 2,
                exceptions: 1
            }
        );
    }

    #[test]
    fn failed_phase_has_error_count_and_message() {
        let phase = PhaseResult::failed("boom");
        assert!(!phase.ok);
        assert_eq!(phase.errors, 1);
        assert_eq!(phase.line_errors, vec![LineError::message("boom")]);
    }
}
