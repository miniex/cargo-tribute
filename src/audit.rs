//! --audit: license files that do not match the crate's declared expression, and crates
//! with no copyright notice to reproduce (spdx text detection). advisory only, never gates.

use crate::harvest::{attribution_files, copyright_lines};
use crate::policy::license_name;
use cargo_metadata::{Package, PackageId};
use spdx::detection::{Store, TextData};
use spdx::expression::ExprNode;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

// below this, a file just doesn't look like any one license; no point reporting it.
const THRESHOLD: f32 = 0.9;

// one matcher over the whole bundled corpus. n-gramming every SPDX text is slow, so build
// it once and share it: the scan threads and the no-license-field hint all read this.
fn corpus() -> &'static Store {
    static CORPUS: OnceLock<Store> = OnceLock::new();
    CORPUS.get_or_init(|| {
        let mut store = Store::new();
        for (id, text) in spdx::text::LICENSE_TEXTS {
            store.add_license((*id).into(), TextData::new(text));
        }
        store
    })
}

// the SPDX id a crate's license files look like, for a crate with no `license` field --
// enough to write its [[clarify]] entry.
pub fn detect_declared(pkg: &Package) -> Option<(&'static str, f32)> {
    let store = corpus();
    attribution_files(pkg)
        .into_iter()
        .filter(|(_, _, is_notice)| !is_notice)
        .filter_map(|(_, text, _)| {
            let m = store.analyze(&TextData::new(&text));
            (m.score >= THRESHOLD).then_some((m.name, m.score))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

// what one crate's license files turned up.
struct Scan {
    findings: Vec<String>,
    scanned: usize,
    no_license_file: bool, // shipped none at all
    no_copyright: bool,    // no Copyright line in any file it ships
}

// crates with no copyright line to reproduce. `authors` is at least a fallback, so name
// the ones without even that and count the rest.
fn notice_gaps(scans: &[Scan], work: &[(&Package, Option<&str>)]) -> String {
    let gaps: Vec<(&Package, &Scan)> =
        scans.iter().zip(work).filter(|(s, _)| s.no_copyright).map(|(s, (pkg, _))| (*pkg, s)).collect();
    if gaps.is_empty() {
        return String::new();
    }
    let (with_authors, nothing): (Vec<_>, Vec<_>) = gaps.iter().partition(|(pkg, _)| !pkg.authors.is_empty());
    let mut out = String::new();
    if !nothing.is_empty() {
        // the two causes need different fixes upstream, so say which.
        let list = nothing
            .iter()
            .map(|(p, s)| {
                let why = if s.no_license_file { "ships no license file" } else { "no Copyright line in it" };
                format!("{} {} ({why})", p.name, p.version)
            })
            .collect::<Vec<_>>()
            .join("\n  ");
        out.push_str(&format!(
            "\naudit: {} crates have no copyright notice to reproduce and declare no authors:\n  {list}",
            nothing.len()
        ));
    }
    if !with_authors.is_empty() {
        // a count only: common enough that a list would drown the mismatches.
        out.push_str(&format!(
            "\naudit: another {} have none either; the attribution falls back to their `authors` \
             metadata, which is not a copyright notice.",
            with_authors.len()
        ));
    }
    out
}

// findings: license files whose best corpus match is not covered by the crate's
// declared expression (the av1-grain case: declared BSD-2-Clause, ships more).
fn scan_pkg(store: &Store, pkg: &Package, declared: Option<&str>) -> Scan {
    // every leaf of the declared expression counts as covered, not just the
    // OR-pick: the audit is about what the crate ships, not our preference.
    let leaves: BTreeSet<String> = declared
        .and_then(|e| spdx::Expression::parse_mode(e, spdx::ParseMode::LAX).ok())
        .map(|expr| {
            expr.iter()
                .filter_map(|n| match n {
                    ExprNode::Req(r) => Some(license_name(&r.req)),
                    ExprNode::Op(_) => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let mut scan = Scan { findings: Vec::new(), scanned: 0, no_license_file: true, no_copyright: true };
    let mut holders = BTreeSet::new();
    for (fname, text, is_notice) in attribution_files(pkg) {
        // a NOTICE is not a license text to match, but its copyright lines still count.
        copyright_lines(&text, &mut holders);
        if is_notice {
            continue;
        }
        scan.scanned += 1;
        scan.no_license_file = false;
        let data = TextData::new(&text);
        let m = store.analyze(&data);
        if m.score < THRESHOLD || leaves.contains(m.name) {
            continue;
        }
        // near-identical corpus texts (Apache-2.0 vs Pixar) make the best match a
        // coin toss; if a declared license scores about as well, don't report.
        let declared_close =
            leaves.iter().any(|l| store.get_original(l).is_some_and(|orig| data.match_score(orig) >= m.score - 0.05));
        if declared_close {
            continue;
        }
        scan.findings.push(format!(
            "{} {}: {fname} matches {} (score {:.2}) but the declared license is '{}'",
            pkg.name,
            pkg.version,
            m.name,
            m.score,
            declared.unwrap_or("<none>")
        ));
    }
    scan.no_copyright = holders.is_empty();
    scan
}

pub fn run_audit(
    deps: &BTreeSet<&PackageId>,
    pkg_of: &BTreeMap<&PackageId, &Package>,
    effective: &BTreeMap<&PackageId, &str>,
) -> String {
    let store = corpus();
    let work: Vec<(&Package, Option<&str>)> =
        deps.iter().filter_map(|id| pkg_of.get(id).map(|&pkg| (pkg, effective.get(id).copied()))).collect();

    // corpus matching is pure cpu and crates are independent; serial, a 600-crate tree
    // took nine seconds. chunks keep the deps order, so the report does not move.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(work.len()).max(1);
    let chunks: Vec<&[(&Package, Option<&str>)]> = work.chunks(work.len().div_ceil(threads).max(1)).collect();
    let scans: Vec<Scan> = std::thread::scope(|s| {
        let handles: Vec<_> = chunks
            .iter()
            .map(|chunk| s.spawn(move || chunk.iter().map(|(pkg, d)| scan_pkg(store, pkg, *d)).collect::<Vec<_>>()))
            .collect();
        handles
            .into_iter()
            .zip(&chunks)
            .flat_map(|(h, chunk)| {
                // a panic here is a bug, but the vec must stay aligned with `work`:
                // notice_gaps pairs scans with packages by index.
                h.join().unwrap_or_else(|_| {
                    eprintln!("cargo-tribute: warning: an audit worker panicked; its crates were not scanned");
                    (0..chunk.len())
                        .map(|_| Scan { findings: Vec::new(), scanned: 0, no_license_file: false, no_copyright: false })
                        .collect()
                })
            })
            .collect()
    });

    let scanned: usize = scans.iter().map(|s| s.scanned).sum();
    let findings: Vec<&String> = scans.iter().flat_map(|s| &s.findings).collect();
    let mut out = if findings.is_empty() {
        format!("audit: no mismatches ({scanned} license files scanned across {} crates)", deps.len())
    } else {
        let joined = findings.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n  ");
        format!("audit: {} possible mismatches (advisory only):\n  {joined}", findings.len())
    };
    // MIT/BSD ask for the notice itself and some crates ship none to find. after the
    // mismatches: a gap in what the crate ships, not wrong metadata.
    out.push_str(&notice_gaps(&scans, &work));
    out
}
