//! render the attribution (THIRD-PARTY.md, json, text, cyclonedx, spdx) and detect stale
//! outputs for --check.

use crate::config::Extra;
use crate::harvest::{Extras, display_author};
use crate::policy::canonical_text;
use cargo_metadata::semver::Version;
use cargo_metadata::{Package, PackageId};
use serde::Serialize;
use spdx::expression::{ExprNode, Operator};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

// wrap an io result with the path, so a failure names the file instead of a bare errno.
pub fn io<T>(path: &Path, r: std::io::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("{}: {e}", path.display()))
}

// a LICENSES/<id>.txt cargo-tribute could write that is no longer used: the stem is
// an SPDX license/exception id, or a LicenseRef-* copied from [[license-text]]. a
// .txt with any other stem is hand-added and left alone. `texts` is every text the folder
// should hold, our own licenses included.
pub fn is_stale_license(path: &Path, texts: &BTreeMap<String, String>) -> bool {
    path.extension().is_some_and(|x| x == "txt")
        && path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| (canonical_text(s).is_some() || s.starts_with("LicenseRef-")) && !texts.contains_key(s))
}

// a NOTICES/<name>-<version>.txt cargo-tribute could write that is no longer used.
// only a stem that splits into "<name>-<version>" is ours; anything else is hand-added.
pub fn is_stale_notice(path: &Path, notices: &BTreeMap<String, String>) -> bool {
    path.extension().is_some_and(|x| x == "txt")
        && path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|stem| notice_stem(stem) && !notices.contains_key(stem))
}

// the stem is "<name>-<version>"; a semver version may itself contain '-' (pre-release),
// so accept any '-' split whose suffix parses as a version, not just the last one.
// a bare-word pre-release ("1.0.0-agenda") is more likely a hand-added file, so a
// pre-release only counts with a digit ("-rc.1"); a digitless one lingers instead.
fn notice_stem(stem: &str) -> bool {
    stem.match_indices('-').any(|(i, _)| {
        Version::parse(&stem[i + 1..])
            .is_ok_and(|v| v.pre.is_empty() || v.pre.as_str().chars().any(|c| c.is_ascii_digit()))
    })
}

// everything the resolve pass produced, in one place for the renderers.
pub struct Resolution<'a> {
    pub deps: &'a BTreeSet<&'a PackageId>,
    pub pkg_of: &'a BTreeMap<&'a PackageId, &'a Package>,
    pub effective: &'a BTreeMap<&'a PackageId, &'a str>,
    pub chosen_of: &'a BTreeMap<&'a PackageId, BTreeSet<String>>,
    pub by_license: &'a BTreeMap<String, Vec<&'a Package>>,
    pub extra_by_license: &'a BTreeMap<String, Vec<&'a Extra>>,
    pub extra_chosen: &'a [(&'a Extra, BTreeSet<String>)],
    pub used_exceptions: &'a BTreeSet<String>,
    pub extras: &'a BTreeMap<&'a PackageId, Extras>,
}

// bumped when a field is removed or changes meaning, so a consumer can refuse a shape it
// does not know. a new field does not bump it.
const JSON_SCHEMA: u32 = 1;

#[derive(Serialize)]
struct Report<'a> {
    schema: u32,
    tool: Tool<'a>,
    licenses: Vec<&'a str>,   // license ids used, with a text in the LICENSES dir
    exceptions: Vec<&'a str>, // WITH-exception ids used
    crates: Vec<CrateEntry<'a>>,
    extras: Vec<ExtraEntry<'a>>, // [[extra]] entries, attributed like crates
}

#[derive(Serialize)]
struct Tool<'a> {
    name: &'a str,
    version: &'a str,
}

#[derive(Serialize)]
struct CrateEntry<'a> {
    name: &'a str,
    version: String,
    expression: &'a str,      // effective SPDX (clarified or declared)
    licenses: Vec<&'a str>,   // ids this crate is attributed under
    authors: &'a [String],    // metadata authors, as declared
    copyrights: &'a [String], // "Copyright ..." lines from license/notice files
    notice: Option<&'a str>,  // NOTICE body, when the crate ships one
}

#[derive(Serialize)]
struct ExtraEntry<'a> {
    name: &'a str,
    expression: &'a str,
    licenses: Vec<&'a str>, // ids this entry is attributed under
    url: Option<&'a str>,
    copyright: Option<&'a str>,
}

// the resolved attribution as JSON, for audit/pipeline use. read-only: no files touched.
pub fn render_json(r: &Resolution) -> Result<String, String> {
    let crates: Vec<CrateEntry> = r
        .deps
        .iter()
        .filter_map(|id| {
            let pkg = r.pkg_of.get(id).copied()?;
            let x = r.extras.get(*id);
            Some(CrateEntry {
                name: pkg.name.as_ref(),
                version: pkg.version.to_string(),
                expression: r.effective.get(*id).copied().unwrap_or(""),
                // a policy-failed crate still appears, with no resolved licenses.
                licenses: r.chosen_of.get(*id).map(|c| c.iter().map(String::as_str).collect()).unwrap_or_default(),
                authors: x.map(|x| x.authors.as_slice()).unwrap_or(&[]),
                copyrights: x.map(|x| x.copyrights.as_slice()).unwrap_or(&[]),
                notice: x.and_then(|x| x.notice.as_deref()),
            })
        })
        .collect();
    let report = Report {
        schema: JSON_SCHEMA,
        tool: Tool { name: "cargo-tribute", version: env!("CARGO_PKG_VERSION") },
        // crate licenses and [[extra]] licenses alike; BTreeSet dedups and sorts.
        licenses: r
            .by_license
            .keys()
            .chain(r.extra_by_license.keys())
            .map(String::as_str)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        exceptions: r.used_exceptions.iter().map(String::as_str).collect(),
        crates,
        extras: r
            .extra_chosen
            .iter()
            .map(|(x, chosen)| ExtraEntry {
                name: &x.name,
                expression: &x.expression,
                licenses: chosen.iter().map(String::as_str).collect(),
                url: x.url.as_deref(),
                copyright: x.copyright.as_deref(),
            })
            .collect(),
    };
    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())
}

// disk content equals `want`, ignoring line-ending style. output is always written LF,
// so `want` is LF; a CRLF checkout (git autocrlf) of it must not read as stale. strip
// CR from disk before comparing.
fn matches_output(disk: Option<String>, want: &str) -> bool {
    disk.is_some_and(|d| d.replace("\r\n", "\n") == want)
}

// paths a plain run would create, change, or delete; empty means --check passes.
// includes orphaned license/notice files the write path removes, so --check cannot
// pass while stale files still sit in the tree. --check always covers the whole
// workspace (a scoped -p run is report-only), so orphan scanning is unconditional.
pub fn stale_outputs(
    licenses_dir: &Path,
    texts: &BTreeMap<String, String>,
    notices_dir: &Path,
    notices: &BTreeMap<String, String>,
    manifest_path: &Path,
    manifest: &str,
) -> Vec<String> {
    let mut stale = Vec::new();
    for (id, want) in texts {
        let path = licenses_dir.join(format!("{id}.txt"));
        if !matches_output(fs::read_to_string(&path).ok(), want) {
            stale.push(path.display().to_string());
        }
    }
    if let Ok(entries) = fs::read_dir(licenses_dir) {
        for e in entries.flatten() {
            let p = e.path();
            if is_stale_license(&p, texts) {
                stale.push(p.display().to_string());
            }
        }
    }
    for (stem, want) in notices {
        let path = notices_dir.join(format!("{stem}.txt"));
        if !matches_output(fs::read_to_string(&path).ok(), want) {
            stale.push(path.display().to_string());
        }
    }
    if let Ok(entries) = fs::read_dir(notices_dir) {
        for e in entries.flatten() {
            let p = e.path();
            if is_stale_notice(&p, notices) {
                stale.push(p.display().to_string());
            }
        }
    }
    if let Some(entry) = stale_doc(manifest_path, manifest) {
        stale.push(entry);
    }
    stale
}

// a written document (the manifest or the flat notices file) that drifted, pointing
// at the first differing line; the files are too big to hand-diff on a failed --check.
pub fn stale_doc(path: &Path, want: &str) -> Option<String> {
    let disk = fs::read_to_string(path).ok();
    if matches_output(disk.clone(), want) {
        return None;
    }
    Some(match &disk {
        Some(d) => {
            let d = d.replace("\r\n", "\n");
            let line = d
                .lines()
                .zip(want.lines())
                .position(|(a, b)| a != b)
                .map_or_else(|| d.lines().count().min(want.lines().count()) + 1, |i| i + 1);
            format!("{} (first difference at line {line})", path.display())
        }
        None => path.display().to_string(),
    })
}

pub fn render_manifest(r: &Resolution, licenses_dir: &str, notices_dir: &str) -> String {
    let mut out = String::from(
        "# Third-party licenses\n\nDependencies linked into this crate, grouped by license; full texts are in \
         [`",
    );
    out.push_str(licenses_dir);
    out.push_str("/`](");
    out.push_str(licenses_dir);
    out.push(')');
    // mention the notices folder only when this tree ships one.
    if r.extras.values().any(|x| x.notice.is_some()) {
        out.push_str(&format!(", NOTICE files shipped by dependencies in [`{notices_dir}/`]({notices_dir})"));
    }
    out.push_str(". Generated by `cargo tribute`; do not edit.\n\n");
    // sections cover crate licenses and [[extra]] licenses alike.
    let ids: BTreeSet<&String> = r.by_license.keys().chain(r.extra_by_license.keys()).collect();
    for id in ids {
        let mut ps: Vec<&Package> = r.by_license.get(id).cloned().unwrap_or_default();
        ps.sort_by(|a, b| (&*a.name, &a.version).cmp(&(&*b.name, &b.version)));
        ps.dedup_by(|a, b| a.id == b.id);
        out.push_str(&format!("## {id}\n\nText: [`{licenses_dir}/{id}.txt`]({licenses_dir}/{id}.txt)\n\n"));
        for p in ps {
            let url = p.repository.clone().unwrap_or_else(|| format!("https://crates.io/crates/{}", p.name));
            out.push_str(&format!("- [{} {}]({url})", p.name, p.version));
            // show the effective SPDX (clarified or declared) when it differs from the
            // section license, so WITH exceptions and dual-license picks are not hidden by
            // the grouping. the exception's own text is written to the licenses dir too.
            if let Some(expr) = r.effective.get(&p.id).copied().filter(|e| *e != id.as_str()) {
                out.push_str(&format!(" -- `{expr}`"));
            }
            if let Some(x) = r.extras.get(&p.id) {
                // the crate's holders; MIT/BSD want the copyright notice itself reproduced.
                if !x.copyrights.is_empty() {
                    out.push_str(&format!(" -- {}", x.copyrights.join("; ")));
                } else {
                    let names: Vec<&str> =
                        x.authors.iter().map(|a| display_author(a)).filter(|s| !s.is_empty()).collect();
                    if !names.is_empty() {
                        out.push_str(&format!(" -- by {}", names.join(", ")));
                    }
                }
                if x.notice.is_some() {
                    out.push_str(&format!(
                        " -- [NOTICE]({notices_dir}/{name}-{ver}.txt)",
                        name = p.name,
                        ver = p.version
                    ));
                }
            }
            out.push('\n');
        }
        // [[extra]] entries attributed under this license, after the crates.
        for x in r.extra_by_license.get(id).into_iter().flatten() {
            match &x.url {
                Some(u) => out.push_str(&format!("- [{}]({u})", x.name)),
                None => out.push_str(&format!("- {}", x.name)),
            }
            if x.expression != *id {
                out.push_str(&format!(" -- `{}`", x.expression));
            }
            if let Some(c) = &x.copyright {
                out.push_str(&format!(" -- {c}"));
            }
            out.push('\n');
        }
        out.push('\n');
    }
    out
}

// one flat all-in-one THIRD-PARTY-NOTICES document: part I is a self-contained
// entry per package (source, chosen license beside the upstream expression,
// copyright, NOTICE body), part II every referenced license text once. plain
// ascii, deterministic.
pub fn render_text(r: &Resolution, texts: &BTreeMap<&str, String>) -> String {
    let heavy = "=".repeat(80);
    let light = "-".repeat(80);
    let hash = "#".repeat(80);
    let mut out = String::from("THIRD-PARTY NOTICES\n\nGenerated by cargo tribute; do not edit.\n");
    out.push_str(&format!("\n{heavy}\nPART I -- PER-PACKAGE ENTRIES\n{heavy}\n"));

    // entries sorted by name and version; the deps set orders by opaque package id.
    let mut pkgs: Vec<&Package> = r.deps.iter().filter_map(|id| r.pkg_of.get(id).copied()).collect();
    pkgs.sort_by(|a, b| (&*a.name, &a.version).cmp(&(&*b.name, &b.version)));
    for p in pkgs {
        out.push_str(&format!("\n{light}\n{} {}\n{light}\n", p.name, p.version));
        let url = p.repository.clone().unwrap_or_else(|| format!("https://crates.io/crates/{}", p.name));
        out.push_str(&format!("Source:  {url}\n"));
        let chosen = r.chosen_of.get(&p.id);
        let lic = chosen.map(|c| c.iter().cloned().collect::<Vec<_>>().join(" AND ")).unwrap_or_default();
        push_license_line(&mut out, &lic, r.effective.get(&p.id).copied().unwrap_or(""));
        let x = r.extras.get(&p.id);
        let copyrights = x.map(|x| x.copyrights.as_slice()).unwrap_or(&[]);
        let authors = x.map(|x| x.authors.as_slice()).unwrap_or(&[]);
        // harvested copyright lines, or the declared authors when a crate ships none.
        let holders = if copyrights.is_empty() { authors } else { copyrights };
        if !holders.is_empty() {
            out.push_str("\nCopyright notice:\n");
            for l in holders {
                out.push_str(&format!("  {l}\n"));
            }
        }
        push_text_pointer(&mut out, chosen);
        if let Some(n) = x.and_then(|x| x.notice.as_deref()) {
            out.push_str("\nNOTICE (reproduced as shipped):\n");
            push_indented(&mut out, n);
        }
    }

    if !r.extra_chosen.is_empty() {
        out.push_str(&format!("\n{heavy}\nPART I (continued) -- NON-CRATE CODE\n{heavy}\n"));
        for (x, chosen) in r.extra_chosen {
            out.push_str(&format!("\n{light}\n{}\n{light}\n", x.name));
            if let Some(u) = &x.url {
                out.push_str(&format!("Source:  {u}\n"));
            }
            let lic = chosen.iter().cloned().collect::<Vec<_>>().join(" AND ");
            push_license_line(&mut out, &lic, &x.expression);
            if let Some(c) = &x.copyright {
                out.push_str("\nCopyright notice:\n");
                push_indented(&mut out, c);
            }
            push_text_pointer(&mut out, Some(chosen));
            if let Some(n) = &x.notes {
                out.push_str("\nAdditional requirements / notices:\n");
                push_indented(&mut out, n);
            }
        }
    }

    out.push_str(&format!(
        "\n{heavy}\nPART II -- LICENSE TEXTS\n{heavy}\n\nOriginal license texts referenced by Part I; one copy per license.\n"
    ));
    for (id, text) in texts {
        let tag = if r.used_exceptions.contains(*id) { " (license exception)" } else { "" };
        out.push_str(&format!("\n{hash}\n# {id}{tag}\n{hash}\n\n"));
        out.push_str(text);
        if !text.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

// "License: MIT  (upstream declares: MIT OR Apache-2.0)"; the parenthetical only
// when the upstream expression differs from what we chose.
fn push_license_line(out: &mut String, chosen: &str, upstream: &str) {
    if upstream != chosen && !upstream.is_empty() {
        out.push_str(&format!("License: {chosen}  (upstream declares: {upstream})\n"));
    } else {
        out.push_str(&format!("License: {chosen}\n"));
    }
}

fn push_text_pointer(out: &mut String, chosen: Option<&BTreeSet<String>>) {
    if let Some(c) = chosen
        && !c.is_empty()
    {
        let ids = c.iter().cloned().collect::<Vec<_>>().join(", ");
        out.push_str(&format!("\nLicense text: see Part II -- {ids}\n"));
    }
}

// append text with every line indented two spaces.
fn push_indented(out: &mut String, text: &str) {
    for line in text.lines() {
        if line.is_empty() {
            out.push('\n');
        } else {
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
        }
    }
}

// the licenses array for one component: chosen ids with their full text embedded.
// a non-corpus id (LicenseRef-*) goes under "name"; the schema restricts "id" to SPDX.
fn cdx_licenses(chosen: &BTreeSet<String>, texts: &BTreeMap<&str, String>) -> serde_json::Value {
    let list: Vec<serde_json::Value> = chosen
        .iter()
        .map(|id| {
            let key = if canonical_text(id).is_some() { "id" } else { "name" };
            let mut lic = serde_json::json!({ key: id });
            if let Some(t) = texts.get(id.as_str()) {
                lic["text"] = serde_json::json!({ "contentType": "text/plain", "content": t });
            }
            serde_json::json!({ "license": lic })
        })
        .collect();
    serde_json::Value::Array(list)
}

// the crate's copyright notice for the SBOM: harvested lines, or the authors.
fn cdx_copyright(x: &Extras) -> Option<String> {
    if !x.copyrights.is_empty() {
        return Some(x.copyrights.join("; "));
    }
    let names: Vec<&str> = x.authors.iter().map(|a| display_author(a)).filter(|s| !s.is_empty()).collect();
    (!names.is_empty()).then(|| names.join(", "))
}

// CycloneDX 1.6 JSON with license texts and per-component copyright -- the fields
// id-only SBOM generators leave empty. serialNumber and timestamp are omitted on
// purpose: the output must stay deterministic (same tree -> same bytes).
pub fn render_cyclonedx(r: &Resolution, texts: &BTreeMap<&str, String>) -> Result<String, String> {
    let mut components: Vec<serde_json::Value> = Vec::new();
    for id in r.deps {
        let Some(&pkg) = r.pkg_of.get(id) else { continue };
        let mut comp = serde_json::json!({
            "type": "library",
            "name": pkg.name.as_ref() as &str,
            "version": pkg.version.to_string(),
        });
        // a policy-failed crate still appears, just without resolved licenses.
        if let Some(chosen) = r.chosen_of.get(id) {
            comp["licenses"] = cdx_licenses(chosen, texts);
        }
        // a purl names a registry package; a path or git dep has none.
        if pkg.source.as_ref().is_some_and(|s| s.is_crates_io()) {
            comp["purl"] = serde_json::json!(format!("pkg:cargo/{}@{}", pkg.name, pkg.version));
        }
        if let Some(c) = r.extras.get(id).and_then(cdx_copyright) {
            comp["copyright"] = serde_json::json!(c);
        }
        if let Some(repo) = &pkg.repository {
            comp["externalReferences"] = serde_json::json!([{ "type": "vcs", "url": repo }]);
        }
        // the effective SPDX expression; the licenses array only carries the chosen ids.
        if let Some(expr) = r.effective.get(id) {
            comp["properties"] = serde_json::json!([{ "name": "cargo-tribute:expression", "value": expr }]);
        }
        components.push(comp);
    }
    for (x, chosen) in r.extra_chosen {
        let mut comp = serde_json::json!({
            "type": "library",
            "name": x.name,
            "licenses": cdx_licenses(chosen, texts),
        });
        if let Some(c) = &x.copyright {
            comp["copyright"] = serde_json::json!(c);
        }
        if let Some(u) = &x.url {
            comp["externalReferences"] = serde_json::json!([{ "type": "website", "url": u }]);
        }
        comp["properties"] = serde_json::json!([{ "name": "cargo-tribute:expression", "value": x.expression }]);
        components.push(comp);
    }
    let bom = serde_json::json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "version": 1,
        "metadata": {
            "tools": {
                "components": [{ "type": "application", "name": "cargo-tribute", "version": env!("CARGO_PKG_VERSION") }]
            }
        },
        "components": components,
    });
    serde_json::to_string_pretty(&bom).map_err(|e| e.to_string())
}

// the expression in canonical spelling, rebuilt from the parse, so the legacy forms
// crates.io carries ("MIT/Apache-2.0") come out valid SPDX 2.3. None if it will not parse.
fn canonical_expression(expr: &str) -> Option<String> {
    let parsed = spdx::Expression::parse_mode(expr, spdx::ParseMode::LAX).ok()?;
    // the parse is postfix; fold it back to infix. AND binds tighter, so an OR under one
    // keeps its parens.
    let mut stack: Vec<(String, Option<Operator>)> = Vec::new();
    for node in parsed.iter() {
        match node {
            ExprNode::Req(r) => stack.push((r.req.to_string(), None)),
            ExprNode::Op(op) => {
                let (b, b_op) = stack.pop()?;
                let (a, a_op) = stack.pop()?;
                let wrap = |s: String, inner: Option<Operator>| match (op, inner) {
                    (Operator::And, Some(Operator::Or)) => format!("({s})"),
                    _ => s,
                };
                let joiner = match op {
                    Operator::And => " AND ",
                    Operator::Or => " OR ",
                };
                stack.push((format!("{}{joiner}{}", wrap(a, a_op), wrap(b, b_op)), Some(*op)));
            }
        }
    }
    (stack.len() == 1).then(|| stack.pop().expect("checked").0)
}

// "1970-01-01T00:00:00Z" from a unix timestamp. SPDX requires creationInfo.created and
// there is no date crate here; the civil-date math is Howard Hinnant's.
fn iso8601(secs: u64) -> String {
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let (h, min, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}Z")
}

// SOURCE_DATE_EPOCH when set, so a build that wants a byte-identical SBOM can pin the one
// field that would otherwise move.
fn created() -> String {
    let secs = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs()))
        .unwrap_or(0);
    iso8601(secs)
}

// an SPDXID takes only letters, digits, '.' and '-', which crate names ('_') and versions
// ('+' build metadata) break; anything else folds to '-'. `seen` breaks the ties that
// folding creates.
fn spdx_id(prefix: &str, name: &str, seen: &mut BTreeSet<String>) -> String {
    let cleaned: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '-' }).collect();
    let base = format!("SPDXRef-{prefix}-{cleaned}");
    let mut id = base.clone();
    let mut n = 1;
    while !seen.insert(id.clone()) {
        n += 1;
        id = format!("{base}-{n}");
    }
    id
}

// an SPDX 2.3 JSON SBOM. licenseConcluded is what the policy picked, licenseDeclared the
// crate's own expression. a LicenseRef-* carries its text in hasExtractedLicensingInfos,
// the only place SPDX takes a body -- a listed id implies its own.
pub fn render_spdx(r: &Resolution, texts: &BTreeMap<&str, String>, doc_name: &str) -> Result<String, String> {
    let mut ids = BTreeSet::new();
    let mut packages: Vec<serde_json::Value> = Vec::new();
    let mut described: Vec<String> = Vec::new();

    for id in r.deps {
        let Some(&pkg) = r.pkg_of.get(id) else { continue };
        let spdxid = spdx_id("Package", &format!("{}-{}", pkg.name, pkg.version), &mut ids);
        let registry = pkg.source.as_ref().is_some_and(|s| s.is_crates_io());
        let mut p = serde_json::json!({
            "SPDXID": spdxid,
            "name": pkg.name.as_ref() as &str,
            "versionInfo": pkg.version.to_string(),
            // no file-level analysis, so no packageVerificationCode either.
            "filesAnalyzed": false,
            "downloadLocation": if registry {
                format!("https://crates.io/api/v1/crates/{}/{}/download", pkg.name, pkg.version)
            } else {
                "NOASSERTION".into()
            },
            "licenseConcluded": r
                .chosen_of
                .get(id)
                .map(|c| c.iter().cloned().collect::<Vec<_>>().join(" AND "))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "NOASSERTION".into()),
            "licenseDeclared": r
                .effective
                .get(id)
                .and_then(|e| canonical_expression(e))
                .unwrap_or_else(|| "NOASSERTION".into()),
            "copyrightText": r.extras.get(id).and_then(cdx_copyright).unwrap_or_else(|| "NOASSERTION".into()),
        });
        if registry {
            p["externalRefs"] = serde_json::json!([{
                "referenceCategory": "PACKAGE-MANAGER",
                "referenceType": "purl",
                "referenceLocator": format!("pkg:cargo/{}@{}", pkg.name, pkg.version),
            }]);
        }
        if let Some(repo) = &pkg.repository {
            p["sourceInfo"] = serde_json::json!(format!("repository: {repo}"));
        }
        if let Some(d) = &pkg.description {
            p["description"] = serde_json::json!(d);
        }
        described.push(spdxid);
        packages.push(p);
    }
    // [[extra]] entries are packages too, just ones the crate graph cannot see.
    for (x, chosen) in r.extra_chosen {
        let spdxid = spdx_id("Extra", &x.name, &mut ids);
        let mut p = serde_json::json!({
            "SPDXID": spdxid,
            "name": x.name,
            "filesAnalyzed": false,
            "downloadLocation": x.url.clone().unwrap_or_else(|| "NOASSERTION".into()),
            "licenseConcluded": chosen.iter().cloned().collect::<Vec<_>>().join(" AND "),
            "licenseDeclared": canonical_expression(&x.expression).unwrap_or_else(|| "NOASSERTION".into()),
            "copyrightText": x.copyright.clone().unwrap_or_else(|| "NOASSERTION".into()),
        });
        if let Some(n) = &x.notes {
            p["comment"] = serde_json::json!(n);
        }
        described.push(spdxid);
        packages.push(p);
    }

    // only ids outside the corpus need a body, and SPDX wants every LicenseRef a package
    // references declared here.
    let extracted: Vec<serde_json::Value> = texts
        .iter()
        .filter(|(id, _)| canonical_text(id).is_none())
        .map(|(id, text)| serde_json::json!({ "licenseId": id, "extractedText": text, "name": id }))
        .collect();

    let relationships: Vec<serde_json::Value> = described
        .iter()
        .map(|id| {
            serde_json::json!({
                "spdxElementId": "SPDXRef-DOCUMENT",
                "relationshipType": "DESCRIBES",
                "relatedSpdxElement": id,
            })
        })
        .collect();

    let mut doc = serde_json::json!({
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": doc_name,
        // deterministic on purpose, like the omitted CycloneDX serialNumber: same tree,
        // same namespace, not a fresh uuid per run.
        "documentNamespace": format!("https://spdx.org/spdxdocs/cargo-tribute/{doc_name}"),
        "creationInfo": {
            "created": created(),
            "creators": [concat!("Tool: cargo-tribute-", env!("CARGO_PKG_VERSION"))],
        },
        "packages": packages,
        "relationships": relationships,
    });
    if !extracted.is_empty() {
        doc["hasExtractedLicensingInfos"] = serde_json::Value::Array(extracted);
    }
    serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_detects_missing_and_orphan() {
        let dir = std::env::temp_dir().join(format!("tribute-test-{}", std::process::id()));
        let lic = dir.join("LICENSES");
        let not = dir.join("NOTICES");
        fs::create_dir_all(&lic).unwrap();
        fs::create_dir_all(&not).unwrap();
        let manifest_path = dir.join("THIRD-PARTY.md");
        let mut texts: BTreeMap<String, String> = BTreeMap::new();
        texts.insert("MIT".into(), "MIT TEXT".into());
        let mut notices: BTreeMap<String, String> = BTreeMap::new();
        notices.insert("dep-1.0.0".into(), "DEP NOTICE".into());

        // nothing on disk yet: wanted license, notice, and manifest all report stale.
        let stale = stale_outputs(&lic, &texts, &not, &notices, &manifest_path, "MANIFEST");
        assert!(stale.iter().any(|s| s.contains("MIT.txt")));
        assert!(stale.iter().any(|s| s.contains("dep-1.0.0.txt")));
        assert!(stale.iter().any(|s| s.contains("THIRD-PARTY.md")));

        // write exactly what is wanted: nothing stale.
        fs::write(lic.join("MIT.txt"), "MIT TEXT").unwrap();
        fs::write(not.join("dep-1.0.0.txt"), "DEP NOTICE").unwrap();
        fs::write(&manifest_path, "MANIFEST").unwrap();
        assert!(stale_outputs(&lic, &texts, &not, &notices, &manifest_path, "MANIFEST").is_empty());

        // a leftover bundled-license text not in the wanted set is stale (we wrote it).
        fs::write(lic.join("Apache-2.0.txt"), "x").unwrap();
        let stale = stale_outputs(&lic, &texts, &not, &notices, &manifest_path, "MANIFEST");
        assert!(stale.iter().any(|s| s.contains("Apache-2.0.txt")));
        fs::remove_file(lic.join("Apache-2.0.txt")).unwrap();

        // a hand-added file whose stem is not an SPDX id is left alone.
        fs::write(lic.join("NOTICE.txt"), "x").unwrap();
        let stale = stale_outputs(&lic, &texts, &not, &notices, &manifest_path, "MANIFEST");
        assert!(!stale.iter().any(|s| s.contains("NOTICE.txt")));

        // an unused LicenseRef-* text is ours (copied from [[license-text]]) -> stale.
        fs::write(lic.join("LicenseRef-old.txt"), "x").unwrap();
        let stale = stale_outputs(&lic, &texts, &not, &notices, &manifest_path, "MANIFEST");
        assert!(stale.iter().any(|s| s.contains("LicenseRef-old.txt")));
        fs::remove_file(lic.join("LicenseRef-old.txt")).unwrap();

        // a leftover notice for a dep no longer in the tree is stale (we wrote it),
        // but a hand-added file without a "-<semver>" stem suffix is left alone.
        fs::write(not.join("gone-2.0.0.txt"), "x").unwrap();
        fs::write(not.join("README.txt"), "x").unwrap();
        let stale = stale_outputs(&lic, &texts, &not, &notices, &manifest_path, "MANIFEST");
        assert!(stale.iter().any(|s| s.contains("gone-2.0.0.txt")));
        assert!(!stale.iter().any(|s| s.contains("README.txt")));

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stale_notice_requires_a_semver_stem_suffix() {
        let notices: BTreeMap<String, String> = [("foo-bar-1.0.0".to_string(), String::new())].into();
        // ours and unused -> stale; ours and used -> not; no "-<semver>" suffix -> hand-added.
        assert!(is_stale_notice(Path::new("N/dep-2.0.0.txt"), &notices));
        assert!(!is_stale_notice(Path::new("N/foo-bar-1.0.0.txt"), &notices));
        assert!(!is_stale_notice(Path::new("N/NOTICE.txt"), &notices));
        assert!(!is_stale_notice(Path::new("N/readme-notes.txt"), &notices));
        assert!(!is_stale_notice(Path::new("N/dep-2.0.0.md"), &notices));
        // a pre-release version carries its own '-'; still recognized as ours.
        assert!(is_stale_notice(Path::new("N/dep-1.0.0-rc.1.txt"), &notices));
        // a bare-word pre-release is treated as hand-added, not deleted.
        assert!(!is_stale_notice(Path::new("N/meeting-1.0.0-agenda.txt"), &notices));
    }

    #[test]
    fn canonical_expression_normalizes_legacy_spellings() {
        let c = |s: &str| canonical_expression(s).unwrap();
        // none of these three spellings is valid SPDX 2.3; all come out canonical.
        assert_eq!(c("MIT/Apache-2.0"), "MIT OR Apache-2.0");
        assert_eq!(c("MIT or Apache-2.0"), "MIT OR Apache-2.0");
        assert_eq!(c("MIT/apache2"), "MIT OR Apache-2.0");
        assert_eq!(c("Apache-2.0 WITH LLVM-exception"), "Apache-2.0 WITH LLVM-exception");
        // AND binds tighter, so an OR operand under it keeps its parentheses.
        assert_eq!(c("(MIT OR Apache-2.0) AND Unicode-3.0"), "(MIT OR Apache-2.0) AND Unicode-3.0");
        assert_eq!(c("MIT AND Unicode-3.0"), "MIT AND Unicode-3.0");
        assert_eq!(c("LicenseRef-weird"), "LicenseRef-weird");
        assert!(canonical_expression("MIT AND").is_none());
    }

    #[test]
    fn iso8601_formats_a_unix_timestamp() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(iso8601(951_782_400), "2000-02-29T00:00:00Z"); // a leap day
    }

    #[test]
    fn spdx_ids_are_valid_and_unique() {
        let mut seen = BTreeSet::new();
        // '_' and '+' are not allowed in an SPDXID; both fold to '-'.
        assert_eq!(spdx_id("Package", "serde_json-1.0.0", &mut seen), "SPDXRef-Package-serde-json-1.0.0");
        assert_eq!(spdx_id("Package", "toml-1.1.3+spec-1.1.0", &mut seen), "SPDXRef-Package-toml-1.1.3-spec-1.1.0");
        // two names that sanitize alike stay distinct.
        assert_eq!(spdx_id("Package", "serde-json-1.0.0", &mut seen), "SPDXRef-Package-serde-json-1.0.0-2");
        let id = spdx_id("Extra", "zlib (bundled in libz-sys)", &mut seen);
        assert_eq!(id, "SPDXRef-Extra-zlib--bundled-in-libz-sys-");
        assert!(id.strip_prefix("SPDXRef-").is_some_and(|s| {
            !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        }));
    }

    #[test]
    fn matches_output_ignores_crlf() {
        // a CRLF checkout (git autocrlf) of an LF-written file is not stale.
        assert!(matches_output(Some("a\r\nb\r\n".into()), "a\nb\n"));
        assert!(matches_output(Some("a\nb\n".into()), "a\nb\n"));
        assert!(!matches_output(Some("a\nb\n".into()), "a\nDIFFERENT\n"));
        assert!(!matches_output(None, "x")); // missing file is stale
    }
}
