mod common;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use common::{build_test_zip, MockResponse, MockServer};
use reconmint_bridge::api::{BridgeApi, CompanyDetail, HeartbeatPayload, Job};
use reconmint_bridge::job::process_job_package;
use reconmint_bridge::pairing::poll_pairing;
use reconmint_bridge::result::{LineError, PhaseResult, PushResult, Totals};
use reconmint_bridge::tally::TallyClient;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const APP_VERSION: &str = "0.1.0";

const MASTERS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ENVELOPE><HEADER><TALLYREQUEST>Import Data</TALLYREQUEST></HEADER><BODY><IMPORTDATA>
<REQUESTDESC><REPORTNAME>All Masters</REPORTNAME><STATICVARIABLES><SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT></STATICVARIABLES></REQUESTDESC>
<REQUESTDATA><TALLYMESSAGE><LEDGER NAME="MastersMarker" ACTION="Create"><NAME>MastersMarker</NAME></LEDGER></TALLYMESSAGE></REQUESTDATA>
</IMPORTDATA></BODY></ENVELOPE>"#;

const VOUCHER_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ENVELOPE><HEADER><TALLYREQUEST>Import Data</TALLYREQUEST></HEADER><BODY><IMPORTDATA>
<REQUESTDESC><REPORTNAME>Vouchers</REPORTNAME><STATICVARIABLES><SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT></STATICVARIABLES></REQUESTDESC>
<REQUESTDATA><TALLYMESSAGE><VOUCHER VCHTYPE="Sales" ACTION="Create"><VOUCHERNUMBER>VCH-ONE</VOUCHERNUMBER></VOUCHER></TALLYMESSAGE></REQUESTDATA>
</IMPORTDATA></BODY></ENVELOPE>"#;

const TALLY_MASTERS_OK: &str = "<RESPONSE><CREATED>2</CREATED><ALTERED>0</ALTERED><DELETED>0</DELETED><EXCEPTIONS>0</EXCEPTIONS><ERRORS>0</ERRORS><LASTVCHID></LASTVCHID><LASTMID>12</LASTMID></RESPONSE>";
const TALLY_VOUCHER_OK: &str = "<RESPONSE><CREATED>1</CREATED><ALTERED>0</ALTERED><DELETED>0</DELETED><EXCEPTIONS>0</EXCEPTIONS><ERRORS>0</ERRORS><LASTVCHID>41</LASTVCHID><LASTMID></LASTMID></RESPONSE>";

fn sample_package_zip() -> Vec<u8> {
    build_test_zip(&[
        ("Masters_Ledgers.xml", MASTERS_XML),
        ("Vouchers_Import.xml", VOUCHER_XML),
    ])
}

#[test]
fn pairing_flow_polls_until_approved() {
    let polls = Arc::new(AtomicUsize::new(0));
    let poll_counter = Arc::clone(&polls);
    let server = MockServer::start(move |req| {
        if req.path == "/api/bridge/device/pair/start" {
            MockResponse::json(
                200,
                json!({
                    "device_code": "dev-123",
                    "user_code": "ABCD-1234",
                    "verification_url": "https://reconmint.in/connect?code=ABCD-1234",
                    "expires_in": 600,
                    "interval": 1
                }),
            )
        } else if req.path == "/api/bridge/device/pair/poll" {
            let n = poll_counter.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                MockResponse::json(200, json!({"status": "pending"}))
            } else {
                MockResponse::json(
                    200,
                    json!({"status": "approved", "device_token": "rmb_approved_token"}),
                )
            }
        } else {
            MockResponse::json(404, json!({"error": "unexpected path"}))
        }
    });

    let api = BridgeApi::new(&server.url).unwrap();
    let start = api.pair_start("CA-PC", APP_VERSION).unwrap();
    assert_eq!(start.device_code, "dev-123");
    assert_eq!(start.user_code, "ABCD-1234");
    assert_eq!(
        start.verification_url,
        "https://reconmint.in/connect?code=ABCD-1234"
    );
    assert_eq!(start.expires_in, 600);
    assert_eq!(start.interval, 1);

    let token = poll_pairing(&api, &start, |_| {}).unwrap();
    assert_eq!(token, "rmb_approved_token");

    let requests = server.requests();
    assert_eq!(requests.len(), 3, "start + 2 polls");
    let start_request = &requests[0];
    assert_eq!(start_request.method, "POST");
    assert_eq!(start_request.path, "/api/bridge/device/pair/start");
    assert!(start_request
        .header("content-type")
        .unwrap_or("")
        .starts_with("application/json"));
    assert!(start_request.header("authorization").is_none());
    assert_eq!(
        start_request.json(),
        json!({
            "device_name": "CA-PC",
            "platform": "windows",
            "app_version": APP_VERSION
        })
    );

    for poll in &requests[1..] {
        assert_eq!(poll.method, "POST");
        assert_eq!(poll.path, "/api/bridge/device/pair/poll");
        assert_eq!(poll.json(), json!({"device_code": "dev-123"}));
    }
}

#[test]
fn pairing_flow_expired_code_errors() {
    let server = MockServer::start(|req| {
        if req.path.ends_with("/pair/start") {
            MockResponse::json(
                200,
                json!({
                    "device_code": "dev-exp",
                    "user_code": "WXYZ-9999",
                    "verification_url": "https://reconmint.in/connect?code=WXYZ-9999",
                    "expires_in": 600,
                    "interval": 1
                }),
            )
        } else {
            MockResponse::json(200, json!({"status": "expired"}))
        }
    });
    let api = BridgeApi::new(&server.url).unwrap();
    let start = api.pair_start("CA-PC", APP_VERSION).unwrap();
    let err = poll_pairing(&api, &start, |_| {}).unwrap_err();
    assert!(
        format!("{err:#}").to_lowercase().contains("expired"),
        "{err:#}"
    );
    assert_eq!(server.request_count(), 2);
}

#[test]
fn pairing_flow_fatal_poll_error_is_returned() {
    let server = MockServer::start(|req| {
        if req.path.ends_with("/pair/start") {
            MockResponse::json(
                200,
                json!({
                    "device_code": "dev-bad",
                    "user_code": "BAD0-0000",
                    "verification_url": "https://reconmint.in/connect?code=BAD0-0000"
                }),
            )
        } else {
            MockResponse::json(404, json!({"error": "device code not found"}))
        }
    });
    let api = BridgeApi::new(&server.url).unwrap();
    let start = api.pair_start("CA-PC", APP_VERSION).unwrap();
    let err = poll_pairing(&api, &start, |_| {}).unwrap_err();
    assert!(format!("{err:#}").contains("404"), "{err:#}");
    assert_eq!(server.request_count(), 2, "must not retry fatal 4xx");
}

#[test]
fn claim_job_handles_204_job_and_rate_auth_errors() {
    let package_b64 = BASE64_STANDARD.encode(sample_package_zip());
    let package_b64_for_server = package_b64.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let server = MockServer::start(move |req| {
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/api/bridge/device/jobs/claim");
        match counter.fetch_add(1, Ordering::SeqCst) {
            0 => MockResponse::empty(204),
            1 => MockResponse::json(
                200,
                json!({
                    "job": {
                        "job_id": "job-1",
                        "download_id": "dl-9",
                        "company": "Acme Co",
                        "filename": "acme.zip",
                        "package_b64": package_b64_for_server.clone()
                    }
                }),
            ),
            2 => MockResponse::json(401, json!({"error": "invalid device token"})),
            3 => MockResponse::json(429, json!({"error": "slow down"})),
            _ => MockResponse::json(500, json!({"error": "unexpected"})),
        }
    });

    let api = BridgeApi::new(&server.url).unwrap();
    assert_eq!(api.claim_job("rmb_tok").unwrap(), None);

    let job = api.claim_job("rmb_tok").unwrap().expect("job expected");
    assert_eq!(job.job_id, "job-1");
    assert_eq!(job.download_id, "dl-9");
    assert_eq!(job.company, "Acme Co");
    assert_eq!(job.filename, "acme.zip");
    assert_eq!(job.package_b64, package_b64);

    let err = api.claim_job("rmb_tok").unwrap_err();
    assert_eq!(err.status, Some(401));
    assert!(err.to_string().contains("401"));

    let err = api.claim_job("rmb_tok").unwrap_err();
    assert_eq!(err.status, Some(429));

    let requests = server.requests();
    assert_eq!(requests.len(), 4);
    for request in &requests {
        assert_eq!(request.header("authorization"), Some("Bearer rmb_tok"));
        assert_eq!(request.json(), json!({}));
    }
}

#[test]
fn submit_result_posts_exact_result_shape() {
    let server = MockServer::start(|req| {
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/api/bridge/device/jobs/job-42/result");
        MockResponse::json(200, json!({"ok": true}))
    });

    let line_error = LineError {
        message: "Ledger missing".to_string(),
        matched: false,
        cause: String::new(),
        fix: String::new(),
    };
    let result = PushResult {
        ok: false,
        url: "http://127.0.0.1:9000".to_string(),
        company: "Acme Co".to_string(),
        masters: PhaseResult {
            ok: true,
            created: 1,
            altered: 0,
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
            last_vch_id: String::new(),
            last_mid: String::new(),
            line_errors: vec![line_error.clone()],
            part: Some(1),
        }],
        totals: Totals {
            created: 1,
            altered: 0,
            errors: 1,
            exceptions: 0,
        },
        line_errors: vec![line_error],
        aborted_after_masters: false,
        error: String::new(),
    };

    let api = BridgeApi::new(&server.url).unwrap();
    api.submit_result("rmb_secret", "job-42", &result).unwrap();

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.header("authorization"), Some("Bearer rmb_secret"));
    assert!(request
        .header("content-type")
        .unwrap_or("")
        .starts_with("application/json"));

    let body = request.json();
    assert_eq!(
        body,
        json!({
            "ok": false,
            "url": "http://127.0.0.1:9000",
            "company": "Acme Co",
            "masters": {
                "ok": true,
                "created": 1,
                "altered": 0,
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
                "last_vch_id": "",
                "last_mid": "",
                "line_errors": [{
                    "message": "Ledger missing",
                    "matched": false,
                    "cause": "",
                    "fix": ""
                }],
                "part": 1
            }],
            "totals": {"created": 1, "altered": 0, "errors": 1, "exceptions": 0},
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
fn heartbeat_posts_device_status_payload() {
    let server = MockServer::start(|req| {
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/api/bridge/device/heartbeat");
        MockResponse::json(200, json!({"ok": true}))
    });
    let api = BridgeApi::new(&server.url).unwrap();
    let payload = HeartbeatPayload {
        app_version: APP_VERSION.to_string(),
        tally_url: "http://127.0.0.1:9000".to_string(),
        tally_reachable: true,
        companies: vec![
            CompanyDetail {
                name: "Acme Co".into(),
                gstin: "27AABCU9603R1ZM".into(),
            },
            CompanyDetail {
                name: "Beta Traders".into(),
                gstin: String::new(),
            },
        ],
    };
    api.heartbeat("rmb_hb", &payload).unwrap();

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].header("authorization"), Some("Bearer rmb_hb"));
    assert_eq!(
        requests[0].json(),
        json!({
            "app_version": APP_VERSION,
            "tally_url": "http://127.0.0.1:9000",
            "tally_reachable": true,
            "companies": [
                {"name": "Acme Co", "gstin": "27AABCU9603R1ZM"},
                {"name": "Beta Traders", "gstin": ""}
            ]
        })
    );
}

#[test]
fn process_job_package_decodes_base64_and_pushes_to_tally() {
    let tally_server = MockServer::start(|req| {
        let body = req.body_str();
        if body.contains("MastersMarker") {
            MockResponse::xml(200, TALLY_MASTERS_OK)
        } else if body.contains("VCH-ONE") {
            MockResponse::xml(200, TALLY_VOUCHER_OK)
        } else {
            MockResponse::xml(400, "<RESPONSE><ERRORS>1</ERRORS></RESPONSE>")
        }
    });
    let tally = TallyClient::new(&tally_server.url).unwrap();
    let job = Job {
        job_id: "job-push".to_string(),
        download_id: "dl-1".to_string(),
        company: "Acme Co".to_string(),
        filename: "acme.zip".to_string(),
        package_b64: BASE64_STANDARD.encode(sample_package_zip()),
        encrypted_package: None,
    };

    let result = process_job_package(&tally, &job, None);
    assert!(result.ok, "{}", result.error);
    assert_eq!(result.url, tally_server.url);
    assert_eq!(result.company, "Acme Co");
    assert_eq!(result.masters.created, 2);
    assert_eq!(result.vouchers.len(), 1);
    assert_eq!(result.vouchers[0].part, Some(1));
    assert_eq!(result.totals.created, 3);
    assert_eq!(result.totals.errors, 0);

    let requests = tally_server.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].body_str().contains("MastersMarker"));
    assert!(requests[1].body_str().contains("VCH-ONE"));
    assert!(requests[0]
        .body_str()
        .contains("<SVCURRENTCOMPANY>Acme Co</SVCURRENTCOMPANY>"));
}

#[test]
fn process_job_package_invalid_inputs_never_call_tally() {
    let tally_server = MockServer::start(|_| MockResponse::xml(500, "must not be called"));
    let tally = TallyClient::new(&tally_server.url).unwrap();

    let bad_base64 = Job {
        job_id: "job-bad-b64".to_string(),
        download_id: String::new(),
        company: "Acme Co".to_string(),
        filename: "bad.zip".to_string(),
        package_b64: "!!!not-base64!!!".to_string(),
        encrypted_package: None,
    };
    let result = process_job_package(&tally, &bad_base64, None);
    assert!(!result.ok);
    assert!(result.error.contains("base64"), "{}", result.error);
    assert!(!result.line_errors.is_empty());
    assert!(result.vouchers.is_empty());
    assert!(!result.aborted_after_masters);

    let bad_zip = Job {
        job_id: "job-bad-zip".to_string(),
        download_id: String::new(),
        company: String::new(),
        filename: "bad.zip".to_string(),
        package_b64: BASE64_STANDARD.encode(b"not a zip at all"),
        encrypted_package: None,
    };
    let result = process_job_package(&tally, &bad_zip, None);
    assert!(!result.ok);
    assert!(
        result.error.to_lowercase().contains("zip"),
        "{}",
        result.error
    );
    assert!(!result.line_errors.is_empty());

    assert_eq!(tally_server.request_count(), 0);
}

#[test]
fn end_to_end_pair_claim_push_report_flow() {
    let package_b64 = BASE64_STANDARD.encode(sample_package_zip());
    let polls = Arc::new(AtomicUsize::new(0));
    let poll_counter = Arc::clone(&polls);

    let api_server = MockServer::start(move |req| match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/api/bridge/device/pair/start") => MockResponse::json(
            200,
            json!({
                "device_code": "dev-e2e",
                "user_code": "E2E0-1234",
                "verification_url": "https://reconmint.in/connect?code=E2E0-1234",
                "expires_in": 600,
                "interval": 1
            }),
        ),
        ("POST", "/api/bridge/device/pair/poll") => {
            if poll_counter.fetch_add(1, Ordering::SeqCst) == 0 {
                MockResponse::json(200, json!({"status": "pending"}))
            } else {
                MockResponse::json(
                    200,
                    json!({"status": "approved", "device_token": "rmb_e2e_token"}),
                )
            }
        }
        ("POST", "/api/bridge/device/jobs/claim") => MockResponse::json(
            200,
            json!({
                "job": {
                    "job_id": "job-e2e",
                    "download_id": "dl-e2e",
                    "company": "Acme Co",
                    "filename": "acme-e2e.zip",
                    "package_b64": package_b64.clone()
                }
            }),
        ),
        ("POST", "/api/bridge/device/jobs/job-e2e/result") => {
            MockResponse::json(200, json!({"ok": true}))
        }
        ("POST", "/api/bridge/device/heartbeat") => MockResponse::json(200, json!({"ok": true})),
        _ => MockResponse::json(404, json!({"error": "unexpected request"})),
    });

    let tally_server = MockServer::start(|req| {
        let body = req.body_str();
        if body.contains("MastersMarker") {
            MockResponse::xml(200, TALLY_MASTERS_OK)
        } else if body.contains("VCH-ONE") {
            MockResponse::xml(200, TALLY_VOUCHER_OK)
        } else {
            MockResponse::xml(400, "<RESPONSE><ERRORS>1</ERRORS></RESPONSE>")
        }
    });
    let tally = TallyClient::new(&tally_server.url).unwrap();
    let api = BridgeApi::new(&api_server.url).unwrap();

    // 1. Pair.
    let start = api.pair_start("CA-PC", APP_VERSION).unwrap();
    let token = poll_pairing(&api, &start, |_| {}).unwrap();
    assert_eq!(token, "rmb_e2e_token");

    // 2. Claim.
    let job = api.claim_job(&token).unwrap().expect("job expected");
    assert_eq!(job.job_id, "job-e2e");

    // 3. Push to local TallyPrime.
    let result = process_job_package(&tally, &job, None);
    assert!(result.ok, "{}", result.error);

    // 4. Report result + heartbeat.
    api.submit_result(&token, &job.job_id, &result).unwrap();
    api.heartbeat(
        &token,
        &HeartbeatPayload {
            app_version: APP_VERSION.to_string(),
            tally_url: tally.url().to_string(),
            tally_reachable: true,
            companies: vec![CompanyDetail {
                name: "Acme Co".into(),
                gstin: String::new(),
            }],
        },
    )
    .unwrap();

    let tally_requests = tally_server.requests();
    assert_eq!(tally_requests.len(), 2);
    assert!(tally_requests[0].body_str().contains("MastersMarker"));
    assert!(tally_requests[1].body_str().contains("VCH-ONE"));

    let api_requests = api_server.requests();
    let paths: Vec<&str> = api_requests
        .iter()
        .map(|request| request.path.as_str())
        .collect();
    assert_eq!(
        paths,
        vec![
            "/api/bridge/device/pair/start",
            "/api/bridge/device/pair/poll",
            "/api/bridge/device/pair/poll",
            "/api/bridge/device/jobs/claim",
            "/api/bridge/device/jobs/job-e2e/result",
            "/api/bridge/device/heartbeat",
        ]
    );
    assert!(api_requests[0].header("authorization").is_none());
    assert!(api_requests[1].header("authorization").is_none());
    assert!(api_requests[2].header("authorization").is_none());
    for request in &api_requests[3..] {
        assert_eq!(
            request.header("authorization"),
            Some("Bearer rmb_e2e_token")
        );
    }

    let reported = api_requests[4].json();
    assert_eq!(reported["ok"], true);
    assert_eq!(reported["company"], "Acme Co");
    assert_eq!(reported["masters"]["created"], 2);
    assert_eq!(reported["vouchers"][0]["part"], 1);
    assert_eq!(reported["vouchers"][0]["created"], 1);
    assert_eq!(
        reported["totals"],
        json!({"created": 3, "altered": 0, "errors": 0, "exceptions": 0})
    );
    assert_eq!(reported["aborted_after_masters"], false);
    assert_eq!(reported["error"], "");
}
