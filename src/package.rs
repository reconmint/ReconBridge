use anyhow::{bail, Context, Result};
use std::io::{Cursor, Read};

pub const MASTERS_FILE: &str = "Masters_Ledgers.xml";
pub const VOUCHERS_PREFIX: &str = "Vouchers_Import";
const ZIP_READ_LIMIT: u64 = 128 * 1024 * 1024;

/// Extracted ReconMint TallyPrime import package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPackage {
    pub masters_xml: String,
    pub voucher_chunks: Vec<String>,
}

impl ImportPackage {
    /// Extract `Masters_Ledgers.xml` and all `Vouchers_Import*.xml` chunks from a zip,
    /// sorted naturally (`Vouchers_Import.xml` first, then numbered parts ascending).
    pub fn from_zip_bytes(zip_bytes: &[u8]) -> Result<Self> {
        let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))
            .context("Export package is not a valid zip archive")?;
        let mut masters: Option<String> = None;
        let mut voucher_entries: Vec<(String, String)> = Vec::new();

        for index in 0..archive.len() {
            let entry = archive
                .by_index(index)
                .with_context(|| format!("Failed to read zip entry #{index}"))?;
            let raw_name = entry.name().to_string();
            if raw_name.ends_with('/') {
                continue;
            }
            let base = raw_name
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(raw_name.as_str())
                .to_string();
            let lower = base.to_ascii_lowercase();
            let is_masters = lower == MASTERS_FILE.to_ascii_lowercase();
            let is_voucher =
                lower.starts_with(&VOUCHERS_PREFIX.to_ascii_lowercase()) && lower.ends_with(".xml");
            if !is_masters && !is_voucher {
                continue;
            }
            let mut xml = String::new();
            entry
                .take(ZIP_READ_LIMIT + 1)
                .read_to_string(&mut xml)
                .with_context(|| format!("Zip entry {base} is not valid UTF-8 XML"))?;
            if xml.len() as u64 > ZIP_READ_LIMIT {
                bail!("Zip entry {base} is unexpectedly large.");
            }
            let xml = xml.trim_start_matches('\u{feff}').to_string();
            if is_masters {
                masters = Some(xml);
            } else {
                voucher_entries.push((base, xml));
            }
        }

        let masters_xml = match masters {
            Some(xml) => xml,
            None => bail!("Export zip is missing {MASTERS_FILE}."),
        };
        if voucher_entries.is_empty() {
            bail!("Export zip is missing Vouchers_Import.xml.");
        }

        voucher_entries.sort_by_key(|(name, _)| voucher_sort_key(name));
        let voucher_chunks = voucher_entries.into_iter().map(|(_, xml)| xml).collect();
        Ok(Self {
            masters_xml,
            voucher_chunks,
        })
    }
}

/// Natural sort key for voucher chunk file names:
/// `Vouchers_Import.xml` first, then numbered files (`_Part01`, `_1`, ...) ascending.
pub fn voucher_sort_key(name: &str) -> (u8, u64, String) {
    let lower = name.to_ascii_lowercase();
    let default_name = format!("{}.xml", VOUCHERS_PREFIX.to_ascii_lowercase());
    if lower == default_name {
        return (0, 0, lower);
    }
    let stem = lower
        .strip_prefix(&VOUCHERS_PREFIX.to_ascii_lowercase())
        .unwrap_or(&lower);
    let digits: String = stem
        .chars()
        .skip_while(|ch| !ch.is_ascii_digit())
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        (2, 0, lower)
    } else {
        (1, digits.parse::<u64>().unwrap_or(u64::MAX), lower)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build_zip(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, content) in entries {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file(*name, options).unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn voucher_sort_key_orders_default_then_natural() {
        let mut names = vec![
            "Vouchers_Import_Part10.xml",
            "Vouchers_Import_Part2.xml",
            "Vouchers_Import.xml",
            "Vouchers_Import_Part01.xml",
            "Vouchers_Import_1.xml",
            "Vouchers_Import_Notes.xml",
        ];
        names.sort_by_key(|name| voucher_sort_key(name));
        assert_eq!(names[0], "Vouchers_Import.xml");
        let part01 = names
            .iter()
            .position(|n| *n == "Vouchers_Import_Part01.xml")
            .unwrap();
        let one = names
            .iter()
            .position(|n| *n == "Vouchers_Import_1.xml")
            .unwrap();
        let part2 = names
            .iter()
            .position(|n| *n == "Vouchers_Import_Part2.xml")
            .unwrap();
        let part10 = names
            .iter()
            .position(|n| *n == "Vouchers_Import_Part10.xml")
            .unwrap();
        let notes = names
            .iter()
            .position(|n| *n == "Vouchers_Import_Notes.xml")
            .unwrap();
        assert!(part01 < part2 && one < part2, "{names:?}");
        assert!(part2 < part10, "{names:?}");
        assert!(part10 < notes, "{names:?}");
    }

    #[test]
    fn parses_zip_with_parts_sorted_and_ignores_other_files() {
        let zip = build_zip(&[
            ("README.txt", "ignored"),
            ("Handy/Extra.xml", "<OTHER/>"),
            ("Vouchers_Import_Part02.xml", "<V2/>"),
            ("Masters_Ledgers.xml", "<M/>"),
            ("Vouchers_Import_Part01.xml", "<V1/>"),
            ("conversion_summary.json", "{}"),
        ]);
        let package = ImportPackage::from_zip_bytes(&zip).unwrap();
        assert_eq!(package.masters_xml, "<M/>");
        assert_eq!(
            package.voucher_chunks,
            vec!["<V1/>".to_string(), "<V2/>".to_string()]
        );
    }

    #[test]
    fn parses_single_voucher_chunk() {
        let zip = build_zip(&[
            ("Masters_Ledgers.xml", "<M/>"),
            ("Vouchers_Import.xml", "<V/>"),
        ]);
        let package = ImportPackage::from_zip_bytes(&zip).unwrap();
        assert_eq!(package.voucher_chunks, vec!["<V/>".to_string()]);
    }

    #[test]
    fn missing_masters_is_an_error() {
        let zip = build_zip(&[("Vouchers_Import.xml", "<V/>")]);
        let err = ImportPackage::from_zip_bytes(&zip).unwrap_err();
        assert!(
            format!("{err:#}").contains("Masters_Ledgers.xml"),
            "{err:#}"
        );
    }

    #[test]
    fn missing_vouchers_is_an_error() {
        let zip = build_zip(&[("Masters_Ledgers.xml", "<M/>")]);
        let err = ImportPackage::from_zip_bytes(&zip).unwrap_err();
        assert!(
            format!("{err:#}").contains("Vouchers_Import.xml"),
            "{err:#}"
        );
    }

    #[test]
    fn invalid_zip_is_an_error() {
        let err = ImportPackage::from_zip_bytes(b"not a zip").unwrap_err();
        assert!(format!("{err:#}").contains("zip"), "{err:#}");
    }
}
