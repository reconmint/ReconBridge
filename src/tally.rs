use crate::config::DEFAULT_TALLY_URL;
use crate::package::ImportPackage;
use crate::result::{PhaseResult, PushResult, Totals};
use anyhow::{anyhow, bail, Context, Result};
use quick_xml::events::{BytesEnd, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};
use reqwest::blocking::Client;
use reqwest::Url;
use std::io::Cursor;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const PUSH_TIMEOUT: Duration = Duration::from_secs(30);
const PING_TIMEOUT: Duration = Duration::from_secs(5);
const LOCAL_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "::1"];

/// One loaded TallyPrime company and its GSTIN when Tally reports one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompanyInfo {
    pub name: String,
    pub gstin: String,
}

/// Result of pinging the local TallyPrime HTTP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TallyStatus {
    pub reachable: bool,
    pub url: String,
    pub companies: Vec<String>,
    /// Company names + GSTINs (GSTIN empty when Tally does not report one).
    pub company_details: Vec<CompanyInfo>,
    /// Currently active (open) company: Tally lists it first.
    pub active_company: String,
    pub error: String,
}

/// Parsed result of one TallyPrime Import Data XML response.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TallyImportResult {
    pub ok: bool,
    pub created: u64,
    pub altered: u64,
    pub deleted: u64,
    pub exceptions: u64,
    pub errors: u64,
    pub last_vch_id: String,
    pub last_mid: String,
    pub line_errors: Vec<String>,
}

/// Guidance included whenever TallyPrime cannot be reached over HTTP.
pub fn tally_unreachable_message(url: &str, detail: &str) -> String {
    format!(
        "Could not reach TallyPrime at {url} ({detail}). Make sure TallyPrime is open, then open \
         F1 -> Settings -> Connectivity -> Client/Server configuration and set Server/Both on port 9000."
    )
}

/// Validate and normalize a TallyPrime HTTP server URL.
///
/// Only loopback hosts (`127.0.0.1`, `localhost`, `::1`) over `http`/`https` are
/// allowed; credentials, remote hosts and non-HTTP schemes are rejected. Any
/// custom port is accepted (defaults to 9000 for http, 443 for https).
pub fn validate_tally_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let candidate = if trimmed.is_empty() {
        DEFAULT_TALLY_URL.to_string()
    } else if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let parsed =
        Url::parse(&candidate).with_context(|| format!("Invalid TallyPrime URL: {raw}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => bail!("TallyPrime URL must use http:// or https:// (got {other}://)."),
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("TallyPrime URL must not include credentials.");
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("TallyPrime URL is missing a hostname."))?
        .to_ascii_lowercase();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if !LOCAL_HOSTS.contains(&host) {
        bail!("Only a local TallyPrime instance is allowed (127.0.0.1, localhost or ::1).");
    }
    let port = parsed.port().unwrap_or(if parsed.scheme() == "https" {
        443
    } else {
        9000
    });
    if port == 0 {
        bail!("TallyPrime port must be between 1 and 65535.");
    }
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    Ok(format!("{}://{}:{}", parsed.scheme(), host, port))
}

/// TallyPrime Export XML request listing loaded companies.
pub fn build_company_list_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<ENVELOPE>
  <HEADER>
    <VERSION>1</VERSION>
    <TALLYREQUEST>Export</TALLYREQUEST>
    <TYPE>Collection</TYPE>
    <ID>List of Companies</ID>
  </HEADER>
  <BODY>
    <DESC>
      <STATICVARIABLES>
        <SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT>
      </STATICVARIABLES>
      <TDL>
        <TDLMESSAGE>
          <COLLECTION NAME="List of Companies">
            <TYPE>Company</TYPE>
            <NATIVEMETHOD>Name</NATIVEMETHOD>
            <NATIVEMETHOD>GSTRegistrationNumber</NATIVEMETHOD>
          </COLLECTION>
        </TDLMESSAGE>
      </TDL>
    </DESC>
  </BODY>
</ENVELOPE>"#
        .to_string()
}

fn name_upper(start: &BytesStart) -> String {
    String::from_utf8_lossy(start.name().as_ref()).to_uppercase()
}

fn end_name_upper(end: &BytesEnd) -> String {
    String::from_utf8_lossy(end.name().as_ref()).to_uppercase()
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    let value = value.trim();
    if !value.is_empty() && !list.iter().any(|item| item == value) {
        list.push(value.to_string());
    }
}

fn attr_value(attr: &quick_xml::events::attributes::Attribute) -> String {
    attr.unescape_value()
        .map(|value| value.into_owned())
        .unwrap_or_else(|_| String::from_utf8_lossy(&attr.value).into_owned())
}

/// Extract loaded company names from a TallyPrime Export response.
pub fn parse_company_list_xml(xml: &str) -> Result<Vec<String>> {
    let trimmed = xml.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut reader = Reader::from_str(trimmed);
    reader.config_mut().trim_text(true);
    let mut stack: Vec<String> = Vec::new();
    let mut companies: Vec<String> = Vec::new();
    let mut saw_element = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) => {
                saw_element = true;
                let name = name_upper(&event);
                if name == "COMPANY" || name == "COMPANYONDISK" {
                    for attr in event.attributes().flatten() {
                        if attr.key.as_ref().eq_ignore_ascii_case(b"NAME") {
                            push_unique(&mut companies, &attr_value(&attr));
                        }
                    }
                }
                stack.push(name);
            }
            Ok(Event::Empty(event)) => {
                saw_element = true;
                let name = name_upper(&event);
                if name == "COMPANY" || name == "COMPANYONDISK" {
                    for attr in event.attributes().flatten() {
                        if attr.key.as_ref().eq_ignore_ascii_case(b"NAME") {
                            push_unique(&mut companies, &attr_value(&attr));
                        }
                    }
                }
            }
            Ok(Event::End(_)) => {
                stack.pop();
            }
            Ok(Event::Text(event)) => {
                let text = event.unescape().unwrap_or_default().trim().to_string();
                if text.is_empty() {
                    continue;
                }
                let top = stack.last().map(String::as_str).unwrap_or("");
                let parent = if stack.len() >= 2 {
                    stack[stack.len() - 2].as_str()
                } else {
                    ""
                };
                if top == "COMPANYNAME" || (top == "NAME" && parent == "COMPANY") {
                    push_unique(&mut companies, &text);
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => bail!("Invalid XML from TallyPrime: {err}"),
            _ => {}
        }
    }
    if !saw_element {
        bail!("Invalid XML from TallyPrime: response contains no XML elements.");
    }
    Ok(companies)
}

const GSTIN_TAGS: [&str; 4] = [
    "GSTREGISTRATIONNUMBER",
    "GSTINNUMBER",
    "TAXREGISTRATIONNUMBER",
    "GSTIN",
];

/// TallyPrime Export XML request listing every company on disk (loaded or
/// shut) with basic metadata. Shut companies expose no GSTIN.
pub fn build_companies_on_disk_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<ENVELOPE>
  <HEADER>
    <VERSION>1</VERSION>
    <TALLYREQUEST>Export</TALLYREQUEST>
    <TYPE>Collection</TYPE>
    <ID>CompaniesOnDisk</ID>
  </HEADER>
  <BODY>
    <DESC>
      <STATICVARIABLES>
        <SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT>
      </STATICVARIABLES>
      <TDL>
        <TDLMESSAGE>
          <COLLECTION NAME="CompaniesOnDisk" ISMODIFY="No">
            <TYPE>Company on Disk</TYPE>
            <NATIVEMETHOD>Name</NATIVEMETHOD>
            <NATIVEMETHOD>CompanyNumber</NATIVEMETHOD>
            <NATIVEMETHOD>StartingFrom</NATIVEMETHOD>
            <NATIVEMETHOD>EndingAt</NATIVEMETHOD>
          </COLLECTION>
        </TDLMESSAGE>
      </TDL>
    </DESC>
  </BODY>
</ENVELOPE>"#
        .to_string()
}

/// Merge on-disk company names with GSTINs from loaded companies.
pub fn merge_company_infos(
    on_disk: Vec<CompanyInfo>,
    loaded: &[CompanyInfo],
) -> Vec<CompanyInfo> {
    let mut merged = on_disk;
    for info in loaded {
        if let Some(existing) = merged.iter_mut().find(|c| c.name == info.name) {
            if existing.gstin.is_empty() && !info.gstin.is_empty() {
                existing.gstin = info.gstin.clone();
            }
        } else {
            merged.push(info.clone());
        }
    }
    merged
}

/// Extract loaded companies with GSTINs from a TallyPrime Export response.
/// GSTIN element names vary across TallyPrime versions (and are empty when
/// the company has no GST registration), so any candidate tag is accepted.
pub fn parse_company_infos_xml(xml: &str) -> Result<Vec<CompanyInfo>> {
    let trimmed = xml.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut reader = Reader::from_str(trimmed);
    reader.config_mut().trim_text(true);
    let mut stack: Vec<String> = Vec::new();
    let mut infos: Vec<CompanyInfo> = Vec::new();
    let mut saw_element = false;

    let mut upsert = |infos: &mut Vec<CompanyInfo>, info: CompanyInfo| {
        if info.name.trim().is_empty() {
            return;
        }
        if let Some(existing) = infos.iter_mut().find(|c| c.name == info.name) {
            if existing.gstin.is_empty() && !info.gstin.is_empty() {
                existing.gstin = info.gstin;
            }
        } else {
            infos.push(info);
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) => {
                saw_element = true;
                let name = name_upper(&event);
                if name == "COMPANY" || name == "COMPANYONDISK" {
                    let mut info = CompanyInfo::default();
                    for attr in event.attributes().flatten() {
                        if attr.key.as_ref().eq_ignore_ascii_case(b"NAME") {
                            info.name = attr_value(&attr).trim().to_string();
                        }
                    }
                    if info.name.is_empty() {
                        // COMPANYONDISK rows carry the name in a child
                        // element instead of an attribute; keep a placeholder
                        // for the NAME text that follows.
                        infos.push(info);
                    } else {
                        upsert(&mut infos, info);
                    }
                }
                stack.push(name);
            }
            Ok(Event::Empty(event)) => {
                saw_element = true;
                let name = name_upper(&event);
                if name == "COMPANY" || name == "COMPANYONDISK" {
                    let mut info = CompanyInfo::default();
                    for attr in event.attributes().flatten() {
                        if attr.key.as_ref().eq_ignore_ascii_case(b"NAME") {
                            info.name = attr_value(&attr).trim().to_string();
                        }
                    }
                    if info.name.is_empty() {
                        // COMPANYONDISK rows carry the name in a child
                        // element instead of an attribute; keep a placeholder
                        // for the NAME text that follows.
                        infos.push(info);
                    } else {
                        upsert(&mut infos, info);
                    }
                }
            }
            Ok(Event::End(_)) => {
                stack.pop();
            }
            Ok(Event::Text(event)) => {
                let text = event.unescape().unwrap_or_default().trim().to_string();
                if text.is_empty() {
                    continue;
                }
                let top = stack.last().map(String::as_str).unwrap_or("");
                let parent = if stack.len() >= 2 {
                    stack[stack.len() - 2].as_str()
                } else {
                    ""
                };
                if (parent == "COMPANY" || parent == "COMPANYONDISK") && top == "NAME" {
                    if let Some(last) = infos.last_mut() {
                        if last.name.is_empty() {
                            last.name = text;
                        }
                    }
                } else if (parent == "COMPANY" || parent == "COMPANYONDISK")
                    && GSTIN_TAGS.contains(&top)
                {
                    if let Some(last) = infos.last_mut() {
                        if last.gstin.is_empty() {
                            last.gstin = text.to_uppercase();
                        }
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => bail!("Invalid XML from TallyPrime: {err}"),
            _ => {}
        }
    }
    if !saw_element {
        bail!("Invalid XML from TallyPrime: response contains no XML elements.");
    }
    infos.retain(|c| !c.name.trim().is_empty());
    infos.dedup_by(|a, b| {
        if a.name == b.name {
            if a.gstin.is_empty() {
                a.gstin = b.gstin.clone();
            }
            true
        } else {
            false
        }
    });
    Ok(infos)
}

fn is_line_error_tag(tag: &str) -> bool {
    matches!(tag, "LINEERROR" | "ERROR" | "ERRORDESC")
}

fn apply_import_text(
    text: &str,
    stack: &[String],
    result: &mut TallyImportResult,
    status_flag: &mut String,
) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let top = stack.last().map(String::as_str).unwrap_or("");
    match top {
        "CREATED" => result.created = text.parse().unwrap_or(0),
        "ALTERED" => result.altered = text.parse().unwrap_or(0),
        "DELETED" => result.deleted = text.parse().unwrap_or(0),
        "EXCEPTIONS" => result.exceptions = text.parse().unwrap_or(0),
        "ERRORS" => result.errors = text.parse().unwrap_or(0),
        "LASTVCHID" => result.last_vch_id = text.to_string(),
        "LASTMID" => result.last_mid = text.to_string(),
        "STATUS" => *status_flag = text.to_string(),
        _ => {}
    }
    if stack.iter().any(|tag| is_line_error_tag(tag))
        && !result.line_errors.iter().any(|existing| existing == text)
    {
        result.line_errors.push(text.to_string());
    }
}

/// Parse TallyPrime's Import Data XML response into a structured result.
///
/// Semantics mirror `backend/app/tally/connector.py::parse_import_response`:
/// any `ERRORS`, `EXCEPTIONS`, line error or `<STATUS>0</STATUS>` marks the
/// phase as failed; line errors bump `errors` when Tally reported zero.
pub fn parse_import_response(xml: &str) -> Result<TallyImportResult> {
    let trimmed = xml.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        bail!("TallyPrime returned an empty response.");
    }
    let mut reader = Reader::from_str(trimmed);
    reader.config_mut().trim_text(true);
    let mut result = TallyImportResult::default();
    let mut status_flag = String::new();
    let mut stack: Vec<String> = Vec::new();
    let mut saw_element = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) => {
                saw_element = true;
                stack.push(name_upper(&event));
            }
            Ok(Event::Empty(_)) => saw_element = true,
            Ok(Event::End(_)) => {
                stack.pop();
            }
            Ok(Event::Text(event)) => {
                let text = event.unescape().unwrap_or_default().into_owned();
                apply_import_text(&text, &stack, &mut result, &mut status_flag);
            }
            Ok(Event::CData(event)) => {
                let bytes = event.into_inner();
                let text = String::from_utf8_lossy(&bytes).into_owned();
                apply_import_text(&text, &stack, &mut result, &mut status_flag);
            }
            Ok(Event::Eof) => break,
            Err(err) => bail!("TallyPrime returned non-XML response: {err}"),
            _ => {}
        }
    }
    if !saw_element {
        bail!("TallyPrime returned non-XML response: no XML elements found.");
    }

    let has_error = result.errors > 0
        || result.exceptions > 0
        || !result.line_errors.is_empty()
        || status_flag == "0";
    if has_error && result.errors == 0 && !result.line_errors.is_empty() {
        result.errors = result.line_errors.len() as u64;
    }
    result.ok = !has_error;
    Ok(result)
}

/// Override or insert `<SVCURRENTCOMPANY>` inside `<STATICVARIABLES>`.
pub fn override_company_in_xml(xml: &str, company: &str) -> Result<String> {
    let target = company.trim();
    if target.is_empty() {
        return Ok(xml.to_string());
    }
    let mut reader = Reader::from_str(xml);
    let mut writer = Writer::new(Cursor::new(Vec::new()));
    let mut in_static_vars = false;
    let mut skipping_company = false;
    let mut company_depth = 0usize;
    let mut wrote_company = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) => {
                let name = name_upper(&event);
                if skipping_company {
                    company_depth += 1;
                    continue;
                }
                if name == "STATICVARIABLES" {
                    in_static_vars = true;
                } else if in_static_vars && name == "SVCURRENTCOMPANY" {
                    skipping_company = true;
                    company_depth = 1;
                    continue;
                }
                writer.write_event(Event::Start(event))?;
            }
            Ok(Event::End(event)) => {
                let name = end_name_upper(&event);
                if skipping_company {
                    company_depth -= 1;
                    if company_depth == 0 {
                        skipping_company = false;
                    }
                    continue;
                }
                if in_static_vars && name == "STATICVARIABLES" {
                    if !wrote_company {
                        writer.write_event(Event::Start(BytesStart::new("SVCURRENTCOMPANY")))?;
                        writer.write_event(Event::Text(BytesText::new(target)))?;
                        writer.write_event(Event::End(BytesEnd::new("SVCURRENTCOMPANY")))?;
                        wrote_company = true;
                    }
                    in_static_vars = false;
                }
                writer.write_event(Event::End(event))?;
            }
            Ok(Event::Text(event)) => {
                if !skipping_company {
                    writer.write_event(Event::Text(event))?;
                }
            }
            Ok(Event::Empty(event)) => {
                let name = name_upper(&event);
                if skipping_company || (in_static_vars && name == "SVCURRENTCOMPANY") {
                    continue;
                }
                writer.write_event(Event::Empty(event))?;
            }
            Ok(Event::Eof) => break,
            Ok(event) => {
                if !skipping_company {
                    writer.write_event(event)?;
                }
            }
            Err(err) => bail!("XML parse error during company override: {err}"),
        }
    }

    Ok(String::from_utf8(writer.into_inner().into_inner())?)
}

/// Blocking XML-over-HTTP client for a running local TallyPrime instance.
#[derive(Clone)]
pub struct TallyClient {
    url: String,
    http: Client,
}

impl TallyClient {
    pub fn new(url: &str) -> Result<Self> {
        let url = validate_tally_url(url)?;
        let http = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(PUSH_TIMEOUT)
            .no_proxy()
            .build()
            .context("Failed to build HTTP client for TallyPrime")?;
        Ok(Self { url, http })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    fn post_xml(&self, xml: &str, timeout: Option<Duration>) -> Result<String> {
        let mut request = self
            .http
            .post(&self.url)
            .header("Content-Type", "text/xml; charset=utf-8")
            // TallyPrime's gateway truncates responses on reused keep-alive
            // connections (observed: 50 of 62 companies); fresh connections
            // per request return complete bodies.
            .header("Connection", "close")
            .body(xml.to_owned());
        if let Some(limit) = timeout {
            request = request.timeout(limit);
        }
        let response = request.send().map_err(|err| {
            let detail = if err.is_timeout() {
                format!(
                    "timed out after {}s",
                    timeout.unwrap_or(PUSH_TIMEOUT).as_secs()
                )
            } else {
                "connection failed".to_string()
            };
            anyhow!(tally_unreachable_message(&self.url, &detail))
        })?;
        let status = response.status();
        let body = response.text().unwrap_or_default();
        if !status.is_success() {
            let snippet: String = body.trim().chars().take(200).collect();
            bail!(
                "TallyPrime returned HTTP {} from {}: {}",
                status.as_u16(),
                self.url,
                snippet
            );
        }
        Ok(body)
    }

    /// Ping TallyPrime and list loaded companies. Never returns an error; check `reachable`.
    ///
    /// `company_details` merges every company on disk (names) with GSTINs
    /// from loaded companies; `companies` keeps the loaded-only names for
    /// reachability/active-company logic.
    pub fn ping(&self) -> TallyStatus {
        match self.post_xml(&build_company_list_xml(), Some(PING_TIMEOUT)) {
            Ok(body) => match parse_company_infos_xml(&body) {
                Ok(infos) => {
                    let companies: Vec<String> =
                        infos.iter().map(|c| c.name.clone()).collect();
                    let on_disk: Vec<CompanyInfo> = self
                        .post_xml(&build_companies_on_disk_xml(), Some(PING_TIMEOUT))
                        .ok()
                        .and_then(|b| parse_company_infos_xml(&b).ok())
                        .unwrap_or_default();
                    let company_details = if on_disk.is_empty() {
                        infos.clone()
                    } else {
                        merge_company_infos(on_disk, &infos)
                    };
                    TallyStatus {
                        reachable: true,
                        url: self.url.clone(),
                        active_company: companies.first().cloned().unwrap_or_default(),
                        companies,
                        company_details,
                        error: String::new(),
                    }
                }
                Err(err) => TallyStatus {
                    reachable: false,
                    url: self.url.clone(),
                    companies: Vec::new(),
                    company_details: Vec::new(),
                    active_company: String::new(),
                    error: format!("Unexpected response from TallyPrime: {err}"),
                },
            },
            Err(err) => TallyStatus {
                reachable: false,
                url: self.url.clone(),
                companies: Vec::new(),
                company_details: Vec::new(),
                active_company: String::new(),
                error: err.to_string(),
            },
        }
    }

    /// Push a single XML envelope to TallyPrime, optionally overriding the company.
    pub fn push_xml(&self, xml: &str, company: &str) -> Result<TallyImportResult> {
        let payload = override_company_in_xml(xml, company)?;
        let body = self.post_xml(&payload, None)?;
        parse_import_response(&body)
    }

    /// Push masters first, then voucher chunks sequentially.
    ///
    /// If masters fail (Tally errors or transport error) vouchers are not
    /// attempted and `aborted_after_masters` is set. A transport/parse failure
    /// on one voucher chunk records that phase as failed and stops further chunks.
    pub fn push_package(&self, package: &ImportPackage, company: &str) -> PushResult {
        let company = company.trim();
        let mut result = PushResult {
            ok: false,
            url: self.url.clone(),
            company: company.to_string(),
            ..PushResult::default()
        };

        let masters = match self.push_xml(&package.masters_xml, company) {
            Ok(parsed) => PhaseResult::from_import(parsed),
            Err(err) => {
                let message = format!("{err:#}");
                let phase = PhaseResult::failed(&message);
                result.masters = phase.clone();
                result.line_errors = phase.line_errors.clone();
                result.totals = Totals::from_phases(std::slice::from_ref(&phase));
                result.aborted_after_masters = true;
                result.error = message;
                return result;
            }
        };
        result.masters = masters.clone();
        if !masters.ok {
            result.line_errors = masters.line_errors.clone();
            result.totals = Totals::from_phases(std::slice::from_ref(&masters));
            result.aborted_after_masters = true;
            return result;
        }

        let mut phases: Vec<PhaseResult> = vec![masters];
        for (index, chunk) in package.voucher_chunks.iter().enumerate() {
            let part = (index + 1) as u32;
            match self.push_xml(chunk, company) {
                Ok(parsed) => {
                    let mut phase = PhaseResult::from_import(parsed);
                    phase.part = Some(part);
                    phases.push(phase);
                }
                Err(err) => {
                    let message = format!("{err:#}");
                    let mut phase = PhaseResult::failed(&message);
                    phase.part = Some(part);
                    phases.push(phase);
                    result.error = message;
                    break;
                }
            }
        }

        result.vouchers = phases[1..].to_vec();
        result.totals = Totals::from_phases(&phases);
        result.line_errors = phases
            .iter()
            .flat_map(|phase| phase.line_errors.iter().cloned())
            .collect();
        result.ok = result.error.is_empty()
            && phases.iter().all(|phase| phase.ok)
            && result.totals.errors == 0
            && result.totals.exceptions == 0;
        result
    }

    /// Extract a ReconMint export zip and push it to TallyPrime.
    pub fn push_zip_bytes(&self, zip_bytes: &[u8], company: &str) -> PushResult {
        match ImportPackage::from_zip_bytes(zip_bytes) {
            Ok(package) => self.push_package(&package, company),
            Err(err) => PushResult::package_error(&self.url, company, format!("{err:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_loopback_tally_urls() {
        assert_eq!(
            validate_tally_url("http://127.0.0.1:9000").unwrap(),
            "http://127.0.0.1:9000"
        );
        assert_eq!(
            validate_tally_url("http://localhost:9000").unwrap(),
            "http://localhost:9000"
        );
        assert_eq!(
            validate_tally_url("http://localhost").unwrap(),
            "http://localhost:9000"
        );
        assert_eq!(
            validate_tally_url("localhost:9999").unwrap(),
            "http://localhost:9999"
        );
        assert_eq!(
            validate_tally_url("127.0.0.1:9123").unwrap(),
            "http://127.0.0.1:9123"
        );
        assert_eq!(
            validate_tally_url("https://127.0.0.1:9443").unwrap(),
            "https://127.0.0.1:9443"
        );
        assert_eq!(
            validate_tally_url("http://[::1]:9000").unwrap(),
            "http://[::1]:9000"
        );
        assert_eq!(validate_tally_url("   ").unwrap(), "http://127.0.0.1:9000");
    }

    #[test]
    fn rejects_remote_or_credentialed_tally_urls() {
        for raw in [
            "http://example.com:9000",
            "http://192.168.1.20:9000",
            "http://127.0.0.2:9000",
            "http://user:pass@127.0.0.1:9000",
            "http://user@localhost:9000",
            "ftp://127.0.0.1:9000",
            "http://localhost:0",
            "not a url",
        ] {
            assert!(
                validate_tally_url(raw).is_err(),
                "expected rejection for {raw}"
            );
        }
    }

    #[test]
    fn parses_import_response_counts() {
        let xml = r#"<RESPONSE><CREATED>3</CREATED><ALTERED>1</ALTERED><DELETED>0</DELETED><ERRORS>0</ERRORS><EXCEPTIONS>0</EXCEPTIONS><LASTVCHID>42</LASTVCHID><LASTMID>7</LASTMID></RESPONSE>"#;
        let result = parse_import_response(xml).unwrap();
        assert!(result.ok);
        assert_eq!(result.created, 3);
        assert_eq!(result.altered, 1);
        assert_eq!(result.errors, 0);
        assert_eq!(result.exceptions, 0);
        assert_eq!(result.last_vch_id, "42");
        assert_eq!(result.last_mid, "7");
        assert!(result.line_errors.is_empty());
    }

    #[test]
    fn parses_import_response_errors_and_line_errors() {
        let xml = r#"<RESPONSE><CREATED>0</CREATED><ALTERED>0</ALTERED><DELETED>0</DELETED><EXCEPTIONS>0</EXCEPTIONS><ERRORS>1</ERRORS><LINEERROR>Ledger 'Sales' does not exist</LINEERROR><LINEERROR>Voucher date is missing</LINEERROR><STATUS>0</STATUS></RESPONSE>"#;
        let result = parse_import_response(xml).unwrap();
        assert!(!result.ok);
        assert_eq!(result.errors, 1);
        assert_eq!(result.line_errors.len(), 2);
        assert_eq!(result.line_errors[0], "Ledger 'Sales' does not exist");
    }

    #[test]
    fn line_errors_bump_error_count_when_tally_reports_zero() {
        let xml = r#"<RESPONSE><CREATED>0</CREATED><ERRORS>0</ERRORS><EXCEPTIONS>0</EXCEPTIONS><LINEERROR>Missing ledger</LINEERROR></RESPONSE>"#;
        let result = parse_import_response(xml).unwrap();
        assert!(!result.ok);
        assert_eq!(result.errors, 1);
        assert_eq!(result.line_errors, vec!["Missing ledger".to_string()]);
    }

    #[test]
    fn exceptions_and_status_zero_fail_phase() {
        let exceptions = parse_import_response(
            "<RESPONSE><CREATED>1</CREATED><ERRORS>0</ERRORS><EXCEPTIONS>2</EXCEPTIONS></RESPONSE>",
        )
        .unwrap();
        assert!(!exceptions.ok);
        assert_eq!(exceptions.exceptions, 2);

        let status_zero = parse_import_response(
            "<RESPONSE><CREATED>1</CREATED><ERRORS>0</ERRORS><EXCEPTIONS>0</EXCEPTIONS><STATUS>0</STATUS></RESPONSE>",
        )
        .unwrap();
        assert!(!status_zero.ok);
    }

    #[test]
    fn nested_line_error_message_is_captured() {
        let xml = r#"<RESPONSE><ERRORS>1</ERRORS><LINEERROR><ERRORMSG>Bad voucher</ERRORMSG></LINEERROR></RESPONSE>"#;
        let result = parse_import_response(xml).unwrap();
        assert!(!result.ok);
        assert_eq!(result.line_errors, vec!["Bad voucher".to_string()]);
    }

    #[test]
    fn empty_and_non_xml_import_responses_error() {
        assert!(parse_import_response("   ").is_err());
        assert!(parse_import_response("not xml at all").is_err());
    }

    #[test]
    fn parses_company_list_names() {
        let xml = r#"<ENVELOPE><BODY><DATA><COLLECTION NAME="List of Companies">
            <COMPANY NAME="Beta Traders"><NAME>Beta Traders</NAME></COMPANY>
            <COMPANY NAME="Alpha &amp; Co"/>
            <COMPANY><NAME>Gamma</NAME></COMPANY>
            <COMPANYNAME>Delta</COMPANYNAME>
            <COMPANY NAME="Beta Traders"/>
        </COLLECTION></DATA></BODY></ENVELOPE>"#;
        let companies = parse_company_list_xml(xml).unwrap();
        assert_eq!(
            companies,
            vec![
                "Beta Traders".to_string(),
                "Alpha & Co".to_string(),
                "Gamma".to_string(),
                "Delta".to_string()
            ]
        );
    }

    #[test]
    fn parses_company_infos_with_gstin_variants() {
        let xml = r#"<ENVELOPE><BODY><DATA><COLLECTION NAME="List of Companies">
            <COMPANY NAME="Beta Traders"><NAME>Beta Traders</NAME><GSTINNUMBER>27aabcu9603r1zm</GSTINNUMBER></COMPANY>
            <COMPANY NAME="Alpha &amp; Co"><NAME>Alpha &amp; Co</NAME><TAXREGISTRATIONNUMBER>29ABCDE1234F1Z5</TAXREGISTRATIONNUMBER></COMPANY>
            <COMPANY NAME="No GST Co"><NAME>No GST Co</NAME></COMPANY>
        </COLLECTION></DATA></BODY></ENVELOPE>"#;
        let infos = parse_company_infos_xml(xml).unwrap();
        assert_eq!(
            infos,
            vec![
                CompanyInfo {
                    name: "Beta Traders".into(),
                    gstin: "27AABCU9603R1ZM".into()
                },
                CompanyInfo {
                    name: "Alpha & Co".into(),
                    gstin: "29ABCDE1234F1Z5".into()
                },
                CompanyInfo {
                    name: "No GST Co".into(),
                    gstin: String::new()
                },
            ]
        );
        // Names-only view stays compatible with the legacy parser.
        assert_eq!(
            parse_company_list_xml(xml).unwrap(),
            vec!["Beta Traders", "Alpha & Co", "No GST Co"]
        );
    }

    #[test]
    fn merge_company_infos_overlays_gstin_on_disk_names() {
        let on_disk = vec![
            CompanyInfo { name: "Shut Co".into(), gstin: String::new() },
            CompanyInfo { name: "Open Co".into(), gstin: String::new() },
        ];
        let loaded = vec![
            CompanyInfo { name: "Open Co".into(), gstin: "27AABCU9603R1ZM".into() },
            CompanyInfo { name: "Loaded Only".into(), gstin: "29ABCDE1234F1Z5".into() },
        ];
        let merged = merge_company_infos(on_disk, &loaded);
        assert_eq!(
            merged,
            vec![
                CompanyInfo { name: "Shut Co".into(), gstin: String::new() },
                CompanyInfo { name: "Open Co".into(), gstin: "27AABCU9603R1ZM".into() },
                CompanyInfo { name: "Loaded Only".into(), gstin: "29ABCDE1234F1Z5".into() },
            ]
        );
        let disk_xml = build_companies_on_disk_xml();
        assert!(disk_xml.contains("Company on Disk"), "{disk_xml}");
        assert!(disk_xml.contains("NATIVEMETHOD"), "{disk_xml}");
        let list_xml = build_company_list_xml();
        assert!(list_xml.contains("GSTRegistrationNumber"), "{list_xml}");
    }

    #[test]
    fn parses_companies_on_disk_elements() {
        // Real CompaniesOnDisk response shape (TallyPrime 7.2): elements are
        // COMPANYONDISK with a NAME child and no NAME attribute.
        let xml = r#"<ENVELOPE><BODY><DATA><COLLECTION>
            <COMPANYONDISK><ENDINGAT TYPE="Date">20270331</ENDINGAT><NAME TYPE="String">Disk Co One</NAME><CMPNUMSTR TYPE="String">100000</CMPNUMSTR></COMPANYONDISK>
            <COMPANYONDISK><NAME TYPE="String">Disk Co Two</NAME><CMPNUMSTR TYPE="String">100001</CMPNUMSTR></COMPANYONDISK>
        </COLLECTION></DATA></BODY></ENVELOPE>"#;
        let infos = parse_company_infos_xml(xml).unwrap();
        assert_eq!(
            infos.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["Disk Co One", "Disk Co Two"]
        );
    }

    #[test]
    fn company_list_empty_is_ok() {
        assert_eq!(parse_company_list_xml("  ").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn company_override_replaces_existing_value() {
        let xml = r#"<ENVELOPE><BODY><IMPORTDATA><REQUESTDESC><REPORTNAME>Vouchers</REPORTNAME><STATICVARIABLES><SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT><SVCURRENTCOMPANY>Old Co</SVCURRENTCOMPANY></STATICVARIABLES></REQUESTDESC><REQUESTDATA><TALLYMESSAGE><VOUCHER VCHTYPE="Sales"/></TALLYMESSAGE></REQUESTDATA></IMPORTDATA></BODY></ENVELOPE>"#;
        let out = override_company_in_xml(xml, "Acme & Co").unwrap();
        assert!(
            out.contains("<SVCURRENTCOMPANY>Acme &amp; Co</SVCURRENTCOMPANY>"),
            "{out}"
        );
        assert!(!out.contains("Old Co"), "{out}");
        assert!(out.contains("VCHTYPE=\"Sales\""), "{out}");
    }

    #[test]
    fn company_override_inserts_missing_value() {
        let xml = r#"<ENVELOPE><BODY><IMPORTDATA><REQUESTDESC><REPORTNAME>Vouchers</REPORTNAME><STATICVARIABLES><SVEXPORTFORMAT>$$SysName:XML</SVEXPORTFORMAT></STATICVARIABLES></REQUESTDESC><REQUESTDATA/></IMPORTDATA></BODY></ENVELOPE>"#;
        let out = override_company_in_xml(xml, "New Co").unwrap();
        assert!(
            out.contains("<SVCURRENTCOMPANY>New Co</SVCURRENTCOMPANY>"),
            "{out}"
        );
        assert_eq!(out.matches("SVCURRENTCOMPANY").count(), 2, "{out}");
    }

    #[test]
    fn company_override_replaces_self_closing_value() {
        let xml = r#"<ENVELOPE><BODY><IMPORTDATA><REQUESTDESC><STATICVARIABLES><SVEXPORTFORMAT>X</SVEXPORTFORMAT><SVCURRENTCOMPANY/></STATICVARIABLES></REQUESTDESC></IMPORTDATA></BODY></ENVELOPE>"#;
        let out = override_company_in_xml(xml, "New Co").unwrap();
        assert!(!out.contains("<SVCURRENTCOMPANY/>"), "{out}");
        assert_eq!(out.matches("<SVCURRENTCOMPANY>").count(), 1, "{out}");
        assert!(
            out.contains("<SVCURRENTCOMPANY>New Co</SVCURRENTCOMPANY>"),
            "{out}"
        );
    }

    #[test]
    fn company_override_empty_company_is_noop() {
        let xml = "<ENVELOPE><BODY/></ENVELOPE>";
        assert_eq!(override_company_in_xml(xml, "  ").unwrap(), xml);
    }

    #[test]
    fn company_list_request_mentions_collection() {
        let xml = build_company_list_xml();
        assert!(xml.contains("<TALLYREQUEST>Export</TALLYREQUEST>"));
        assert!(xml.contains("List of Companies"));
        assert!(xml.contains("$$SysName:XML"));
    }
}
