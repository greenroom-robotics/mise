use color_eyre::eyre::{Result, bail, ensure};
use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

use crate::manifest::set_string_keeping_format;
use crate::types::Pep440Version;

/// The tables of a pyproject.toml that may set a static `version`.
const VERSION_TABLES: [&[&str]; 2] = [&["project"], &["tool", "poetry"]];

/// Where a pyproject.toml takes its version from.
pub enum PyProjectVersion {
    /// A string `version` in one of [`VERSION_TABLES`].
    Static,
    /// `version` listed in `[project].dynamic`, for the build backend to set.
    Dynamic,
    Absent,
}

pub fn pyproject_version(pyproject: &str) -> Result<PyProjectVersion> {
    let doc: toml::Table = pyproject.parse()?;
    Ok(if has_static_version(&doc) {
        PyProjectVersion::Static
    } else if lists_dynamic_version(&doc) {
        PyProjectVersion::Dynamic
    } else {
        PyProjectVersion::Absent
    })
}

fn has_static_version(doc: &toml::Table) -> bool {
    VERSION_TABLES
        .iter()
        .filter_map(|path| table_at(doc, path))
        .any(|table| table.get("version").is_some_and(toml::Value::is_str))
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

/// Sets every static `version` in `[project]` and `[tool.poetry]`, keeping
/// each one's quotes and comment.
pub fn bump_pyproject(pyproject: &str, version: &Pep440Version) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = pyproject.parse()?;
    let spelling = version.to_string();
    let mut bumped = false;
    for path in VERSION_TABLES {
        if let Some(slot) = static_version_mut(doc.as_item_mut(), path) {
            set_string_keeping_format(slot, &spelling)?;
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

/// One token of a setup.py that matters to finding its version: a comment, a
/// string literal, or `version=` and the string literal it is set to. Scanning
/// comments and literals whole skips any `version=` inside them. `version`
/// must start a line or follow a character that cannot end a name or begin an
/// attribute, so `self.version` and `my_version` are not it.
const SETUP_PY_TOKEN: &str = r#"(?m)#[^\n]*|"""(?s:.*?)"""|'''(?s:.*?)'''|"(?:[^"\\\n]|\\(?s:.))*"|'(?:[^'\\\n]|\\(?s:.))*'|(?:^|[^.\w])version\s*=\s*(?:(?P<triple>"""|''')|"(?P<double>[^"\\\n]*)"|'(?P<single>[^'\\\n]*)')"#;

static SETUP_PY_TOKENS: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(SETUP_PY_TOKEN));

/// Replaces the contents of the one `version=` string literal in a setup.py,
/// keeping its quotes.
pub fn bump_setup_py(setup_py: &str, version: &Pep440Version) -> Result<String> {
    let literal = only_version_literal(setup_py)?;
    super::splice(setup_py, literal, &version.to_string())
}

pub fn only_version_literal(setup_py: &str) -> Result<Range<usize>> {
    match version_literals(setup_py)?.as_slice() {
        [literal] => Ok(literal.clone()),
        [] => bail!("no version= with a string literal"),
        several => bail!(
            "{} version= string literals; expected exactly one",
            several.len()
        ),
    }
}

/// The contents of every `version=` string literal outside comments and other
/// string literals.
fn version_literals(setup_py: &str) -> Result<Vec<Range<usize>>> {
    let tokens = SETUP_PY_TOKENS.as_ref().map_err(Clone::clone)?;
    let mut literals = Vec::new();
    for token in tokens.captures_iter(setup_py) {
        ensure!(
            token.name("triple").is_none(),
            "version= is a triple-quoted string literal, which cannot be bumped"
        );
        literals.extend(
            token
                .name("double")
                .or_else(|| token.name("single"))
                .map(|literal| literal.range()),
        );
    }
    Ok(literals)
}
