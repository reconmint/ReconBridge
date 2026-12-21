mod common;

use common::{build_test_zip, closed_loopback_url, MockResponse, MockServer};
use reconmint_bridge::package::ImportPackage;
use reconmint_bridge::tally::TallyClient;
use serde_json::json;

const MASTERS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ENVELOPE>
  <HEADER><TALLYREQUEST>Import Data</TALLYREQUEST></HEADER>
  <BODY>
    <IMPORTDATA>
      <REQUESTDESC>
        <REPORTNAME>All Masters</REPORTNAME>
        <STATICVARIABLES>
          <SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT>
          <SVCURRENTCOMPANY>Old Company</SVCURRENTCOMPANY>
        </STATICVARIABLES>
      </REQUESTDESC>
      <REQUESTDATA>
        <TALLYMESSAGE>
          <LEDGER NAME="MastersMarker" ACTION="Create"><NAME>MastersMarker</NAME></LEDGER>
        </TALLYMESSAGE>
      </REQUESTDATA>
    </IMPORTDATA>
  </BODY>
</ENVELOPE>"#;

const VOUCHER_ONE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ENVELOPE>
  <HEADER><TALLYREQUEST>Import Data</TALLYREQUEST></HEADER>
  <BODY>
    <IMPORTDATA>
      <REQUESTDESC>
        <REPORTNAME>Vouchers</REPORTNAME>
        <STATICVARIABLES>
          <SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT>
          <SVCURRENTCOMPANY>Old Company</SVCURRENTCOMPANY>
        </STATICVARIABLES>
      </REQUESTDESC>
      <REQUESTDATA>
        <TALLYMESSAGE>
          <VOUCHER VCHTYPE="Sales" ACTION="Create"><VOUCHERNUMBER>VCH-ONE</VOUCHERNUMBER></VOUCHER>
        </TALLYMESSAGE>
      </REQUESTDATA>
    </IMPORTDATA>
  </BODY>
</ENVELOPE>"#;

const VOUCHER_TWO_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ENVELOPE>
  <HEADER><TALLYREQUEST>Import Data</TALLYREQUEST></HEADER>
  <BODY>
    <IMPORTDATA>
      <REQUESTDESC>
        <REPORTNAME>Vouchers</REPORTNAME>
        <STATICVARIABLES>
          <SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT>
        </STATICVARIABLES>
      </REQUESTDESC>
      <REQUESTDATA>
        <TALLYMESSAGE>
          <VOUCHER VCHTYPE="Sales" ACTION="Create"><VOUCHERNUMBER>VCH-TWO</VOUCHERNUMBER></VOUCHER>
        </TALLYMESSAGE>
      </REQUESTDATA>
    </IMPORTDATA>
  </BODY>
</ENVELOPE>"#;

const MASTERS_OK: &str = "<RESPONSE><CREATED>2</CREATED><ALTERED>0</ALTERED><DELETED>0</DELETED><EXCEPTIONS>0</EXCEPTIONS><ERRORS>0</ERRORS><LASTVCHID></LASTVCHID><LASTMID>12</LASTMID></RESPONSE>";
const VOUCHER_ONE_OK: &str = "<RESPONSE><CREATED>1</CREATED><ALTERED>0</ALTERED><DELETED>0</DELETED><EXCEPTIONS>0</EXCEPTIONS><ERRORS>0</ERRORS><LASTVCHID>41</LASTVCHID><LASTMID></LASTMID></RESPONSE>";
const VOUCHER_TWO_OK: &str = "<RESPONSE><CREATED>0</CREATED><ALTERED>1</ALTERED><DELETED>0</DELETED><EXCEPTIONS>0</EXCEPTIONS><ERRORS>0</ERRORS><LASTVCHID>42</LASTVCHID><LASTMID></LASTMID></RESPONSE>";

fn sample_zip() -> Vec<u8> {
    build_test_zip(&[
        ("README.txt", "not an XML file"),
        ("Vouchers_Import_Part02.xml", VOUCHER_TWO_XML),
        ("Masters_Ledgers.xml", MASTERS_XML),
        ("Vouchers_Import_Part01.xml", VOUCHER_ONE_XML),
        ("conversion_summary.json", "{}"),
    ])
}

#[test]
fn push_package_orders_masters_then_vouchers_and_overrides_company() {
    let server = MockServer::start(|req| {
        let body = req.body_str();
        if body.contains("MastersMarker") {
            MockResponse::xml(200, MASTERS_OK)
        } else if body.contains("VCH-ONE") {
            MockResponse::xml(200, VOUCHER_ONE_OK)
        } else if body.contains("VCH-TWO") {
            MockResponse::xml(200, VOUCHER_TWO_OK)
        } else {
            MockResponse::xml(400, "<RESPONSE><ERRORS>1</ERRORS></RESPONSE>")
        }
    });

    let client = TallyClient::new(&server.url).unwrap();
    let package = ImportPackage::from_zip_bytes(&sample_zip()).unwrap();
    let result = client.push_package(&package, "Acme & Co");

    assert!(result.ok, "unexpected failure: {}", result.error);
    assert_eq!(result.url, server.url);
    assert_eq!(result.company, "Acme & Co");

    let requests = server.requests();
    assert_eq!(requests.len(), 3, "masters + 2 voucher chunks");
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/");
    assert_eq!(
        requests[0].header("content-type"),
        Some("text/xml; charset=utf-8")
    );
    assert!(requests[0].body_str().contains("MastersMarker"));
    assert!(requests[1].body_str().contains("VCH-ONE"));
    assert!(requests[2].body_str().contains("VCH-TWO"));
    for request in &requests {
        let body = request.body_str();
        assert!(
            body.contains("<SVCURRENTCOMPANY>Acme &amp; Co</SVCURRENTCOMPANY>"),
            "company override missing: {body}"
        );
        assert!(!body.contains("Old Company"), "old company leaked: {body}");
    }

    assert!(result.masters.ok);
    assert_eq!(result.masters.created, 2);
    assert_eq!(result.masters.last_mid, "12");
    assert_eq!(result.masters.part, None);

    assert_eq!(result.vouchers.len(), 2);
    assert_eq!(result.vouchers[0].part, Some(1));
    assert_eq!(result.vouchers[0].created, 1);
    assert_eq!(result.vouchers[0].last_vch_id, "41");
    assert_eq!(result.vouchers[1].part, Some(2));
    assert_eq!(result.vouchers[1].altered, 1);
    assert_eq!(result.vouchers[1].last_vch_id, "42");

    assert_eq!(result.totals.created, 3);
    assert_eq!(result.totals.altered, 1);
    assert_eq!(result.totals.errors, 0);
    assert_eq!(result.totals.exceptions, 0);
    assert!(!result.aborted_after_masters);
    assert!(result.line_errors.is_empty());
    assert_eq!(result.error, "");

    // Exact backend payload shape.
    let value = serde_json::to_value(&result).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["company"], "Acme & Co");
    assert_eq!(
        value["totals"],
        json!({"created": 3, "altered": 1, "errors": 0, "exceptions": 0})
    );
    assert_eq!(value["aborted_after_masters"], false);
    assert_eq!(value["error"], "");
    assert!(value["masters"].get("part").is_none());
    assert_eq!(value["vouchers"][0]["part"], 1);
    assert_eq!(value["vouchers"][1]["part"], 2);
    for key in [
        "ok",
        "created",
        "altered",
        "deleted",
        "exceptions",
        "errors",
        "last_vch_id",
        "last_mid",
        "line_errors",
    ] {
        assert!(value["masters"].get(key).is_some(), "masters.{key} missing");
        assert!(
            value["vouchers"][0].get(key).is_some(),
            "vouchers[0].{key} missing"
        );
    }
}

#[test]
fn push_package_aborts_vouchers_when_masters_fail() {
    let server = MockServer::start(|req| {
        if req.body_str().contains("MastersMarker") {
            MockResponse::xml(
                200,
                "<RESPONSE><CREATED>0</CREATED><ALTERED>0</ALTERED><DELETED>0</DELETED><EXCEPTIONS>0</EXCEPTIONS><ERRORS>1</ERRORS><LINEERROR>Ledger 'Sales' does not exist</LINEERROR><STATUS>0</STATUS></RESPONSE>",
            )
        } else {
            MockResponse::xml(500, "voucher push must not happen")
        }
    });

    let client = TallyClient::new(&server.url).unwrap();
    let result = client.push_zip_bytes(&sample_zip(), "Acme Co");

    assert!(!result.ok);
    assert!(result.aborted_after_masters);
    assert!(result.vouchers.is_empty());
    assert!(!result.masters.ok);
    assert_eq!(result.masters.errors, 1);
    assert_eq!(result.line_errors.len(), 1);
    assert_eq!(
        result.line_errors[0].message,
        "Ledger 'Sales' does not exist"
    );
    assert!(!result.line_errors[0].matched);
    assert_eq!(result.line_errors[0].cause, "");
    assert_eq!(result.line_errors[0].fix, "");
    assert_eq!(result.totals.errors, 1);
    assert_eq!(result.error, "");
    assert_eq!(
        server.request_count(),
        1,
        "only the masters request should be sent"
    );
}

#[test]
fn push_package_stops_after_voucher_transport_failure() {
    let server = MockServer::start(|req| {
        let body = req.body_str();
        if body.contains("MastersMarker") {
            MockResponse::xml(200, MASTERS_OK)
        } else if body.contains("VCH-ONE") {
            MockResponse::text(500, "TallyPrime crashed")
        } else {
            MockResponse::xml(200, VOUCHER_TWO_OK)
        }
    });

    let client = TallyClient::new(&server.url).unwrap();
    let result = client.push_zip_bytes(&sample_zip(), "Acme Co");

    assert!(!result.ok);
    assert!(!result.aborted_after_masters);
    assert!(result.masters.ok);
    assert_eq!(result.vouchers.len(), 1, "remaining chunks must be skipped");
    assert_eq!(result.vouchers[0].part, Some(1));
    assert!(!result.vouchers[0].ok);
    assert_eq!(result.vouchers[0].errors, 1);
    assert!(result.error.contains("HTTP 500"), "{}", result.error);
    assert!(result
        .line_errors
        .iter()
        .any(|e| e.message.contains("HTTP 500")));
    assert_eq!(result.totals.errors, 1);

    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert!(!requests.iter().any(|r| r.body_str().contains("VCH-TWO")));
}

#[test]
fn push_package_reports_unreachable_tally_with_guidance() {
    let url = closed_loopback_url();
    let client = TallyClient::new(&url).unwrap();
    let result = client.push_zip_bytes(&sample_zip(), "Acme Co");

    assert!(!result.ok);
    assert!(result.aborted_after_masters);
    assert!(result.vouchers.is_empty());
    assert!(!result.masters.ok);
    assert_eq!(result.masters.errors, 1);
    assert!(
        result.error.contains("TallyPrime is open"),
        "{}",
        result.error
    );
    assert!(
        result.error.contains("Client/Server configuration"),
        "{}",
        result.error
    );
    assert!(result.error.contains("Server/Both"), "{}", result.error);
    assert!(result.error.contains("9000"), "{}", result.error);
    assert!(result
        .line_errors
        .iter()
        .any(|e| e.message.contains("Client/Server configuration")));
    assert_eq!(result.url, url);
}

#[test]
fn push_zip_bytes_reports_invalid_zip_as_failure_result() {
    let url = closed_loopback_url();
    let client = TallyClient::new(&url).unwrap();
    let result = client.push_zip_bytes(b"plainly not a zip", "Acme Co");

    assert!(!result.ok);
    assert!(!result.aborted_after_masters);
    assert!(result.vouchers.is_empty());
    assert!(
        result.error.to_lowercase().contains("zip"),
        "{}",
        result.error
    );
    assert!(!result.line_errors.is_empty());
}

#[test]
fn ping_lists_loaded_companies() {
    let server = MockServer::start(|req| {
        assert_eq!(req.method, "POST");
        assert!(req.body_str().contains("List of Companies"));
        MockResponse::xml(
            200,
            r#"<ENVELOPE><BODY><DATA><COLLECTION NAME="List of Companies">
                <COMPANY NAME="Beta Traders"><NAME>Beta Traders</NAME></COMPANY>
                <COMPANY NAME="Alpha &amp; Co"/>
            </COLLECTION></DATA></BODY></ENVELOPE>"#,
        )
    });

    let client = TallyClient::new(&server.url).unwrap();
    let status = client.ping();
    assert!(status.reachable, "{}", status.error);
    assert_eq!(status.url, server.url);
    assert_eq!(
        status.companies,
        vec!["Beta Traders".to_string(), "Alpha & Co".to_string()]
    );
    assert_eq!(status.error, "");
    assert_eq!(server.request_count(), 1);
}

#[test]
fn ping_reports_unreachable_tally() {
    let url = closed_loopback_url();
    let client = TallyClient::new(&url).unwrap();
    let status = client.ping();
    assert!(!status.reachable);
    assert!(status.companies.is_empty());
    assert!(
        status.error.contains("TallyPrime is open"),
        "{}",
        status.error
    );
    assert!(
        status.error.contains("Client/Server configuration"),
        "{}",
        status.error
    );
}
