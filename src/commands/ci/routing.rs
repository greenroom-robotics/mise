//! `routing.yaml` of the recipes repo.
//!
//! Ordered glob rules send each built `.conda` file to its channels, first
//! match wins. `*` matches any run of characters, and `{variant}` captures text
//! that is substituted, with `_` replaced by `-`, into the rule's channels.
//! This mirrors recipes-ctl, which publishes by these rules.

use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;

use color_eyre::eyre::{Result, WrapErr, ensure, eyre};
use regex::Regex;
use serde::Deserialize;

use super::yaml_block::{self, ItemBounds, indent_of, item_bounds};
use crate::consts::{PIXI_NATIVE_PACKAGES_YAML, RECIPE_YAML, ROUTING_YAML, VENDOR_RECIPES_DIR};
use crate::types::{Channel, PackageName, Version, pixi_native_names};

const VARIANT_TOKEN: &str = "{variant}";
const RULES_KEY: &str = "rules";

/// Why a package's own rule does not route its artifact on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    /// The first rule matching the package's artifact is `pattern`, not the
    /// package's own `<name>-*` rule with exactly the requested channel.
    Shadowed { pattern: String },
    /// The package's `<name>-*` rule also matches the artifact of `package`.
    Collides { package: PackageName },
}

impl fmt::Display for RouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Shadowed { pattern } => write!(
                f,
                "{ROUTING_YAML} rule `{pattern}` claims the artifact before the package's own rule"
            ),
            Self::Collides { package } => write!(
                f,
                "the package's {ROUTING_YAML} rule would also claim the artifact of {package}"
            ),
        }
    }
}

impl std::error::Error for RouteError {}

/// Route `name`'s artifacts to `channel` only, by upserting its rule into the
/// recipes clone's `routing.yaml`. Writes the file only when it changes.
pub fn route(
    recipes_root: &Path,
    name: &PackageName,
    version: &Version,
    channel: &Channel,
) -> Result<()> {
    let path = recipes_root.join(ROUTING_YAML);
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let updated = upsert_rule(&text, name, channel)?;
    verify(
        &updated,
        name,
        version,
        channel,
        &known_packages(recipes_root)?,
    )
    .with_context(|| format!("routing {name} to the {channel} channel"))?;
    if updated != text {
        std::fs::write(&path, updated).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(())
}

/// Return `text` with the rule `<name>-*` sending to `[channel]`.
///
/// An existing rule for that pattern keeps its place and comments, and gets
/// its channels rewritten. A missing rule is appended at the end of `rules:`.
/// Text that already holds the rule comes back byte for byte.
pub fn upsert_rule(text: &str, name: &PackageName, channel: &Channel) -> Result<String> {
    let pattern = own_pattern(name);
    if holds_rule(&parse_rules(text)?, &pattern, channel) {
        return Ok(text.to_string());
    }
    let section = yaml_block::section_bounds(text, RULES_KEY)
        .ok_or_else(|| eyre!("{ROUTING_YAML} has no top-level `{RULES_KEY}:` block"))?;
    let lines: Vec<&str> = section.inner().lines().collect();
    let rewritten = item_bounds(&lines, |line| pattern_value(line) == Some(pattern.as_str()))
        .map_or_else(
            || appended_rule(&lines, &pattern, channel),
            |item| rewritten_rule(&item, channel),
        );
    Ok(spliced(text, &section, &rewritten))
}

/// Check that `name`'s artifact at `version` resolves to exactly `[channel]`
/// through its own `<name>-*` rule, and that the rule claims no other `known`
/// package. A failed check is a [`RouteError`].
pub fn verify(
    text: &str,
    name: &PackageName,
    version: &Version,
    channel: &Channel,
    known: &BTreeSet<PackageName>,
) -> Result<()> {
    let rules = parse_rules(text)?;
    let own = winning_own_rule(&rules, name, version, channel)?;
    ensure_claims_no_other(own, name, version, known)
}

fn winning_own_rule<'r>(
    rules: &'r [Rule],
    name: &PackageName,
    version: &Version,
    channel: &Channel,
) -> Result<&'r Rule> {
    let filename = artifact_filename(name, version);
    let (rule, channels) =
        first_match(rules, &filename).ok_or_else(|| eyre!("no rule routes {filename}"))?;
    if rule.pattern != own_pattern(name) || channels != [channel.as_str()] {
        return Err(RouteError::Shadowed {
            pattern: rule.pattern.clone(),
        }
        .into());
    }
    Ok(rule)
}

fn ensure_claims_no_other(
    own: &Rule,
    name: &PackageName,
    version: &Version,
    known: &BTreeSet<PackageName>,
) -> Result<()> {
    known
        .iter()
        .filter(|other| *other != name)
        .find(|other| own.regex.is_match(&artifact_filename(other, version)))
        .map_or(Ok(()), |other| {
            Err(RouteError::Collides {
                package: other.clone(),
            }
            .into())
        })
}

/// Every package the recipes repo publishes under its own name: the
/// pixi-native entries and the vendored recipe folders.
fn known_packages(recipes_root: &Path) -> Result<BTreeSet<PackageName>> {
    let pixi_native = recipes_root.join(PIXI_NATIVE_PACKAGES_YAML);
    let text = std::fs::read_to_string(&pixi_native)
        .with_context(|| format!("reading {}", pixi_native.display()))?;
    let mut known =
        pixi_native_names(&text).with_context(|| format!("parsing {}", pixi_native.display()))?;
    known.extend(vendored_names(&recipes_root.join(VENDOR_RECIPES_DIR))?);
    Ok(known)
}

fn vendored_names(vendor_dir: &Path) -> Result<Vec<PackageName>> {
    if !vendor_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    for entry in std::fs::read_dir(vendor_dir)
        .with_context(|| format!("listing {}", vendor_dir.display()))?
    {
        let entry = entry.with_context(|| format!("listing {}", vendor_dir.display()))?;
        if entry.path().join(RECIPE_YAML).is_file() {
            let dir = entry.file_name().to_string_lossy().into_owned();
            names.push(
                PackageName::new(dir)
                    .with_context(|| format!("vendored recipe in {}", entry.path().display()))?,
            );
        }
    }
    Ok(names)
}

/// One compiled rule of `routing.yaml`.
#[derive(Debug)]
struct Rule {
    pattern: String,
    regex: Regex,
    channels: Vec<String>,
}

impl Rule {
    /// The channels this rule sends `filename` to, or `None` when it does not
    /// match.
    fn channels_for(&self, filename: &str) -> Option<Vec<String>> {
        let captures = self.regex.captures(filename)?;
        let variant = captures
            .name("variant")
            .map(|v| v.as_str().replace('_', "-"));
        Some(
            self.channels
                .iter()
                .map(|c| {
                    variant
                        .as_deref()
                        .map_or_else(|| c.clone(), |v| c.replace(VARIANT_TOKEN, v))
                })
                .collect(),
        )
    }
}

#[derive(Deserialize)]
struct RoutingYaml {
    rules: Vec<RawRule>,
}

#[derive(Deserialize)]
struct RawRule {
    pattern: String,
    channels: Vec<String>,
}

fn parse_rules(text: &str) -> Result<Vec<Rule>> {
    let raw: RoutingYaml =
        serde_yaml_ng::from_str(text).with_context(|| format!("parsing {ROUTING_YAML}"))?;
    raw.rules
        .into_iter()
        .enumerate()
        .map(|(i, rule)| {
            ensure!(
                !rule.pattern.is_empty(),
                "{ROUTING_YAML} rules[{i}].pattern must be a non-empty string"
            );
            ensure!(
                !rule.channels.is_empty() && rule.channels.iter().all(|c| !c.is_empty()),
                "{ROUTING_YAML} rules[{i}].channels must be non-empty strings"
            );
            Ok(Rule {
                regex: pattern_regex(&rule.pattern)?,
                pattern: rule.pattern,
                channels: rule.channels,
            })
        })
        .collect()
}

/// Compile a rule's glob to an anchored regex: `*` becomes `.*`, `{variant}`
/// a non-greedy named capture, and everything else matches literally.
fn pattern_regex(pattern: &str) -> Result<Regex> {
    let body = pattern
        .split(VARIANT_TOKEN)
        .map(|chunk| {
            chunk
                .split('*')
                .map(regex::escape)
                .collect::<Vec<_>>()
                .join(".*")
        })
        .collect::<Vec<_>>()
        .join("(?P<variant>.+?)");
    Regex::new(&format!("^{body}$")).with_context(|| format!("compiling routing pattern {pattern}"))
}

/// The first rule matching `filename`, with the channels it resolves to.
fn first_match<'r>(rules: &'r [Rule], filename: &str) -> Option<(&'r Rule, Vec<String>)> {
    rules
        .iter()
        .find_map(|rule| rule.channels_for(filename).map(|channels| (rule, channels)))
}

/// Whether the first rule for `pattern` already sends to exactly `[channel]`.
fn holds_rule(rules: &[Rule], pattern: &str, channel: &Channel) -> bool {
    rules
        .iter()
        .find(|rule| rule.pattern == pattern)
        .is_some_and(|rule| rule.channels == [channel.as_str()])
}

/// `text` with `section` replaced by `lines`, joined by the file's line ending.
fn spliced(text: &str, section: &yaml_block::Section, lines: &[String]) -> String {
    let nl = yaml_block::line_ending(text);
    let mut out = String::with_capacity(text.len());
    out.push_str(section.before());
    out.push_str(&lines.join(nl));
    if section.inner().ends_with('\n') {
        out.push_str(nl);
    }
    out.push_str(section.after());
    out
}

fn own_pattern(name: &PackageName) -> String {
    format!("{name}-*")
}

/// The filename recipes-ctl resolves to decide where a package publishes.
fn artifact_filename(name: &PackageName, version: &Version) -> String {
    format!("{name}-{version}-0.conda")
}

/// The pattern of a `- pattern: <value>` item header, unquoted.
fn pattern_value(line: &str) -> Option<&str> {
    let value = line.strip_prefix("- pattern:")?.trim();
    Some(
        ['"', '\'']
            .iter()
            .find_map(|q| value.strip_prefix(*q).and_then(|v| v.strip_suffix(*q)))
            .unwrap_or(value),
    )
}

fn channels_line(indent: usize, channel: &Channel) -> String {
    format!("{}channels: [{channel}]", " ".repeat(indent))
}

/// The rule item with its body reduced to its comment and blank lines plus
/// one `channels:` line where its first other line was.
fn rewritten_rule(item: &ItemBounds, channel: &Channel) -> Vec<String> {
    let is_kept = |line: &&str| line.trim().is_empty() || line.trim_start().starts_with('#');
    let body = item.body();
    let first_value = body.iter().position(|line| !is_kept(line));
    let (lead, rest) = body.split_at(first_value.unwrap_or(body.len()));
    item.through_header()
        .iter()
        .chain(lead)
        .map(ToString::to_string)
        .chain(std::iter::once(channels_line(item.sub_indent(), channel)))
        .chain(
            rest.iter()
                .filter(|line| is_kept(line))
                .map(ToString::to_string),
        )
        .chain(item.trailing().iter().map(ToString::to_string))
        .collect()
}

/// The `rules:` block lines with a new rule after its last non-blank line,
/// indented like the block's existing items.
fn appended_rule(inner: &[&str], pattern: &str, channel: &Channel) -> Vec<String> {
    let indent = inner
        .iter()
        .find(|line| line.trim_start().starts_with("- "))
        .map_or(2, |line| indent_of(line));
    let insert_at = inner
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map_or(inner.len(), |i| i.saturating_add(1));
    let mut out: Vec<String> = inner.iter().map(ToString::to_string).collect();
    out.splice(
        insert_at..insert_at,
        [
            format!("{}- pattern: {pattern}", " ".repeat(indent)),
            channels_line(indent.saturating_add(2), channel),
        ],
    );
    out
}

#[cfg(test)]
#[path = "routing_tests.rs"]
mod tests;
