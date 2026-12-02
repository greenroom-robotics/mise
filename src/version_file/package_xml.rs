use color_eyre::eyre::{Result, bail, ensure};
use quick_xml::Reader;
use quick_xml::events::Event;
use std::ops::Range;

use crate::types::RosVersion;

/// Replaces the text of `<package><version>`, leaving every other byte as is.
pub fn bump(package_xml: &str, version: &RosVersion) -> Result<String> {
    let span = version_text(package_xml)?;
    super::splice(package_xml, span, &version.to_string())
}

/// The byte range between `<version>` and `</version>` directly under the root
/// `<package>` element.
fn version_text(package_xml: &str) -> Result<Range<usize>> {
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
