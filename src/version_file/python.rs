use color_eyre::eyre::{Result, bail, ensure};
use regex::Regex;
use std::ops::Range;

use crate::types::Pep440Version;

/// The tables of a pyproject.toml that may set a static `version`.
const VERSION_TABLES: [&[&str]; 2] = [&["project"], &["tool", "poetry"]];

/// Whether a pyproject.toml sets a static version. A version listed in
/// `[project].dynamic` is an error: the build backend computes it, so there is
/// no version in the file to bump.
pub fn has_static_version(pyproject: &str) -> Result<bool> {
    let doc: toml::Table = pyproject.parse()?;
    ensure!(
        !lists_dynamic_version(&doc),
        "[project].dynamic lists version, so there is no static version to bump"
    );
    Ok(VERSION_TABLES
        .iter()
        .filter_map(|path| table_at(&doc, path))
        .any(|table| table.get("version").is_some_and(toml::Value::is_str)))
}

fn lists_dynamic_version(doc: &toml::Table) -> bool {
    table_at(doc, &["project"])
        .and_then(|project| project.get("dynamic"))
        .and_then(toml::Value::as_array)
        .is_some_and(|dynamic| dynamic.iter().any(|key| key.as_str() == Some("version")))
}

fn table_at<'d>(doc: &'d toml::Table, path: &[&str]) -> Option<&'d toml::Table> {
    path.iter()
        .try_fold(doc, |table, key| table.get(*key)?.as_table())
}

/// Sets every static `version` in `[project]` and `[tool.poetry]`.
pub fn bump_pyproject(pyproject: &str, version: &Pep440Version) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = pyproject.parse()?;
    let mut bumped = false;
    for path in VERSION_TABLES {
        if let Some(slot) = static_version_mut(doc.as_item_mut(), path) {
            *slot = toml_edit::value(version.to_string());
            bumped = true;
        }
    }
    ensure!(bumped, "no [project].version or [tool.poetry].version");
    Ok(doc.to_string())
}

fn static_version_mut<'d>(
    doc: &'d mut toml_edit::Item,
    path: &[&str],
) -> Option<&'d mut toml_edit::Item> {
    path.iter()
        .chain(&["version"])
        .try_fold(doc, |item, key| item.as_table_like_mut()?.get_mut(key))
        .filter(|version| version.is_str())
}

/// A `version=` keyword or assignment whose value is a string literal; the
/// literal's contents are group 1 or 2.
const VERSION_LITERAL: &str = r#"\bversion\s*=\s*(?:"([^"\n]*)"|'([^'\n]*)')"#;

/// Replaces the contents of the one `version=` string literal in a setup.py,
/// keeping its quotes.
pub fn bump_setup_py(setup_py: &str, version: &Pep440Version) -> Result<String> {
    let literal = only_version_literal(setup_py)?;
    super::splice(setup_py, literal, &version.to_string())
}

pub fn only_version_literal(setup_py: &str) -> Result<Range<usize>> {
    let literals: Vec<Range<usize>> = Regex::new(VERSION_LITERAL)?
        .captures_iter(setup_py)
        .filter_map(|c| c.get(1).or_else(|| c.get(2)))
        .map(|m| m.range())
        .collect();
    match literals.as_slice() {
        [literal] => Ok(literal.clone()),
        [] => bail!("no version= with a string literal"),
        several => bail!(
            "{} version= string literals; expected exactly one",
            several.len()
        ),
    }
}
