use color_eyre::eyre::{Result, bail, ensure, eyre};
use quick_xml::Reader;
use quick_xml::events::Event;
use std::ops::Range;

use crate::types::RosVersion;

const BYTE_ORDER_MARK: &str = "\u{feff}";

/// Replaces the text of `<package><version>`, leaving every other byte as is.
pub fn bump(package_xml: &str, version: &RosVersion) -> Result<String> {
    let (bom, xml) = split_byte_order_mark(package_xml);
    let spelling = version.to_string();
    let bumped = super::splice(xml, version_text(xml)?, &spelling)?;
    ensure!(
        version_of(&bumped)? == spelling,
        "rewriting <version> to {spelling} produced a different <version>"
    );
    Ok(format!("{bom}{bumped}"))
}

/// The byte order mark, if any, and the document after it. The XML reader
/// skips the mark, so its byte offsets count from after it.
fn split_byte_order_mark(package_xml: &str) -> (&str, &str) {
    package_xml
        .strip_prefix(BYTE_ORDER_MARK)
        .map_or(("", package_xml), |xml| (BYTE_ORDER_MARK, xml))
}

fn version_of(xml: &str) -> Result<&str> {
    xml.get(version_text(xml)?)
        .ok_or_else(|| eyre!("<version> does not fall on character boundaries"))
}

/// The byte range between `<version>` and `</version>` directly under the root
/// `<package>` element.
pub fn version_text(package_xml: &str) -> Result<Range<usize>> {
    let mut reader = Reader::from_str(package_xml);
    let mut in_package = false;
    loop {
        match reader.read_event()? {
            Event::Start(tag) if !in_package => {
                ensure!(tag.name().0 == "package", "root element is not <package>");
                in_package = true;
            }
            Event::Start(tag) if tag.name().0 == "version" => {
                let span = reader.read_to_end(tag.name())?;
                return Ok(usize::try_from(span.start)?..usize::try_from(span.end)?);
            }
            Event::Start(tag) => {
                reader.read_to_end(tag.name())?;
            }
            Event::Eof => bail!("no <version> in <package>"),
            _ => {}
        }
    }
}
