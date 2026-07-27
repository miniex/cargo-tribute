// End-to-end test of the whole flow (dep-closure walk, license choice, render, write,
// --check) against a real `cargo metadata`. The fixture uses only a path dependency, so
// it resolves offline and deterministically with no crates.io access.

use std::fs;
use std::path::Path;
use std::process::Command;

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

// the MIT body, close enough to the corpus text to be detected; used by the audit tests.
#[cfg(feature = "audit")]
const MIT_TEXT: &str = "MIT License\n\nCopyright (c) 2024 Dep Author\n\nPermission is hereby granted, free of \
     charge, to any person obtaining a copy of this software and associated documentation files (the \"Software\"), \
     to deal in the Software without restriction, including without limitation the rights to use, copy, modify, \
     merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the \
     Software is furnished to do so, subject to the following conditions:\n\nThe above copyright notice and this \
     permission notice shall be included in all copies or substantial portions of the Software.\n\nTHE SOFTWARE IS \
     PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE \
     WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE \
     AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF \
     CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER \
     DEALINGS IN THE SOFTWARE.\n";

fn tribute(manifest: &Path, extra: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cargo-tribute")).arg("--manifest-path").arg(manifest).args(extra).output().unwrap()
}

#[test]
fn writes_manifest_then_check_roundtrips() {
    // standalone `app` (the workspace member, excluded) with two non-member path
    // dependencies: `dep` (MIT, ships LICENSE + NOTICE) and `dep2` (MIT, authors only).
    let dir = std::env::temp_dir().join(format!("tribute-e2e-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write(
        &dir.join("dep/Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n\
         authors = [\"Dep Author <dep@example.com>\"]\n",
    );
    write(&dir.join("dep/src/lib.rs"), "");
    write(&dir.join("dep/LICENSE"), "Copyright (c) 2024 Dep Author\n\nPermission is hereby granted...\n");
    write(&dir.join("dep/NOTICE"), "dep\nCopyright 2024 Dep Author\n");
    write(
        &dir.join("dep2/Cargo.toml"),
        "[package]\nname = \"dep2\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n\
         authors = [\"Alice <alice@example.com>\"]\n",
    );
    write(&dir.join("dep2/src/lib.rs"), "");
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n\
         [dependencies]\ndep = { path = \"../dep\" }\ndep2 = { path = \"../dep2\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    let manifest_path = dir.join("app/Cargo.toml");

    // write: `dep` attributed as MIT, workspace member `app` excluded.
    let out = tribute(&manifest_path, &[]);
    assert!(out.status.success(), "write failed: {}", String::from_utf8_lossy(&out.stderr));
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(manifest.contains("## MIT"), "manifest:\n{manifest}");
    assert!(manifest.contains("dep 1.0.0"), "manifest:\n{manifest}");
    assert!(!manifest.contains("app 0.0.0"), "workspace member must be excluded:\n{manifest}");
    assert!(dir.join("app/LICENSES/MIT.txt").exists());

    // dep's copyright line comes from its LICENSE; dep2 has none, so its
    // metadata authors show instead (email stripped).
    assert!(manifest.contains("Copyright (c) 2024 Dep Author"), "manifest:\n{manifest}");
    assert!(manifest.contains("by Alice"), "manifest:\n{manifest}");
    assert!(!manifest.contains("alice@example.com"), "author email must be stripped:\n{manifest}");

    // dep's NOTICE is bundled and linked from the manifest.
    assert!(manifest.contains("NOTICES/dep-1.0.0.txt"), "manifest:\n{manifest}");
    let notice = fs::read_to_string(dir.join("app/NOTICES/dep-1.0.0.txt")).unwrap();
    assert!(notice.contains("Copyright 2024 Dep Author"), "notice:\n{notice}");

    // --check passes immediately after a write.
    assert!(tribute(&manifest_path, &["--check"]).status.success(), "check should pass after write");

    // tampering a bundled notice makes --check fail; a rewrite repairs it.
    fs::write(dir.join("app/NOTICES/dep-1.0.0.txt"), "stale\n").unwrap();
    assert!(!tribute(&manifest_path, &["--check"]).status.success(), "check should fail on stale notice");
    assert!(tribute(&manifest_path, &[]).status.success());
    assert!(tribute(&manifest_path, &["--check"]).status.success(), "rewrite should repair the notice");

    // tampering the manifest makes --check fail.
    fs::write(dir.join("app/THIRD-PARTY.md"), "stale\n").unwrap();
    assert!(!tribute(&manifest_path, &["--check"]).status.success(), "check should fail on stale output");

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn exception_allows_a_license_for_one_crate() {
    // `dep` is MPL-2.0, which is not in the default accepted set: a plain run must
    // fail, and a [[exception]] entry for that crate must let it through.
    let dir = std::env::temp_dir().join(format!("tribute-exc-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write(
        &dir.join("dep/Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MPL-2.0\"\n",
    );
    write(&dir.join("dep/src/lib.rs"), "");
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    let manifest_path = dir.join("app/Cargo.toml");

    let out = tribute(&manifest_path, &[]);
    assert!(!out.status.success(), "MPL-2.0 must fail without an exception");
    assert!(String::from_utf8_lossy(&out.stderr).contains("not in the accepted set"));

    write(&dir.join("app/tribute.toml"), "[[exception]]\nname = \"dep\"\nallow = [\"MPL-2.0\"]\n");
    let out = tribute(&manifest_path, &[]);
    assert!(out.status.success(), "exception run failed: {}", String::from_utf8_lossy(&out.stderr));
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(manifest.contains("## MPL-2.0"), "manifest:\n{manifest}");
    assert!(dir.join("app/LICENSES/MPL-2.0.txt").exists());

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn include_dev_and_build_deps_opt_in() {
    // `devdep`/`builddep` are dev- and build-dependencies: skipped by default,
    // attributed once tribute.toml opts in.
    let dir = std::env::temp_dir().join(format!("tribute-kinds-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for name in ["devdep", "builddep"] {
        write(
            &dir.join(format!("{name}/Cargo.toml")),
            &format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n"),
        );
        write(&dir.join(format!("{name}/src/lib.rs")), "");
    }
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n\
         [dev-dependencies]\ndevdep = { path = \"../devdep\" }\n\n\
         [build-dependencies]\nbuilddep = { path = \"../builddep\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    write(&dir.join("app/build.rs"), "fn main() {}\n");
    let manifest_path = dir.join("app/Cargo.toml");

    let out = tribute(&manifest_path, &[]);
    assert!(out.status.success(), "default run failed: {}", String::from_utf8_lossy(&out.stderr));
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(!manifest.contains("devdep"), "dev dep must be skipped by default:\n{manifest}");
    assert!(!manifest.contains("builddep"), "build dep must be skipped by default:\n{manifest}");

    write(&dir.join("app/tribute.toml"), "include-dev = true\ninclude-build = true\n");
    let out = tribute(&manifest_path, &[]);
    assert!(out.status.success(), "opt-in run failed: {}", String::from_utf8_lossy(&out.stderr));
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(manifest.contains("devdep 1.0.0"), "include-dev must attribute the dev dep:\n{manifest}");
    assert!(manifest.contains("builddep 1.0.0"), "include-build must attribute the build dep:\n{manifest}");

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn extra_and_licenseref_are_attributed() {
    // `dep` declares a LicenseRef license whose text comes from [[license-text]];
    // an [[extra]] entry attributes vendored non-crate code under Zlib.
    let dir = std::env::temp_dir().join(format!("tribute-extra-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write(
        &dir.join("dep/Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"LicenseRef-weird\"\n",
    );
    write(&dir.join("dep/src/lib.rs"), "");
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    write(&dir.join("app/weird-license.txt"), "the weird license text\n");
    write(
        &dir.join("app/tribute.toml"),
        "accepted = [\"MIT\", \"Zlib\", \"LicenseRef-weird\"]\n\n\
         [[extra]]\nname = \"zlib (vendored)\"\nexpression = \"Zlib\"\nurl = \"https://zlib.net\"\n\
         copyright = \"Copyright (C) 1995 Jean-loup Gailly\"\n\n\
         [[license-text]]\nid = \"LicenseRef-weird\"\nfile = \"weird-license.txt\"\n",
    );
    let manifest_path = dir.join("app/Cargo.toml");

    let out = tribute(&manifest_path, &[]);
    assert!(out.status.success(), "run failed: {}", String::from_utf8_lossy(&out.stderr));
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(manifest.contains("## LicenseRef-weird"), "manifest:\n{manifest}");
    assert!(manifest.contains("dep 1.0.0"), "manifest:\n{manifest}");
    assert!(manifest.contains("## Zlib"), "manifest:\n{manifest}");
    assert!(manifest.contains("[zlib (vendored)](https://zlib.net)"), "manifest:\n{manifest}");
    assert!(manifest.contains("Copyright (C) 1995 Jean-loup Gailly"), "manifest:\n{manifest}");
    let text = fs::read_to_string(dir.join("app/LICENSES/LicenseRef-weird.txt")).unwrap();
    assert_eq!(text, "the weird license text\n");
    assert!(dir.join("app/LICENSES/Zlib.txt").exists());

    // MIT is accepted but unreferenced -> warns; Zlib counts as used via the
    // [[extra]], and a LicenseRef never triggers the unknown-SPDX-id warning.
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("accepted license 'MIT' matched no dependency"), "stderr:\n{stderr}");
    assert!(!stderr.contains("'Zlib' matched no dependency"), "extra must count as use:\n{stderr}");
    assert!(!stderr.contains("LicenseRef-weird' matched no dependency"), "stderr:\n{stderr}");
    assert!(!stderr.contains("is not a known SPDX id"), "LicenseRef must not warn:\n{stderr}");

    // --check roundtrips; tampering the copied LicenseRef text makes it fail.
    assert!(tribute(&manifest_path, &["--check"]).status.success(), "check should pass after write");
    fs::write(dir.join("app/LICENSES/LicenseRef-weird.txt"), "stale\n").unwrap();
    assert!(!tribute(&manifest_path, &["--check"]).status.success(), "check should fail on stale text");

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn unused_accepted_entry_warns() {
    // an explicit accepted list with an entry no dependency references warns; the
    // used entry does not.
    let dir = std::env::temp_dir().join(format!("tribute-unused-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write(
        &dir.join("dep/Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n",
    );
    write(&dir.join("dep/src/lib.rs"), "");
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    write(&dir.join("app/tribute.toml"), "accepted = [\"MIT\", \"Zlib\"]\n");

    let out = tribute(&dir.join("app/Cargo.toml"), &[]);
    assert!(out.status.success(), "run failed: {}", String::from_utf8_lossy(&out.stderr));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("accepted license 'Zlib' matched no dependency"), "stderr:\n{stderr}");
    assert!(!stderr.contains("'MIT' matched"), "used entry must not warn:\n{stderr}");

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn format_text_and_cyclonedx_report_without_writing() {
    // one fixture, both stdout formats: `dep` is MIT with a LICENSE and a NOTICE.
    let dir = std::env::temp_dir().join(format!("tribute-fmt-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write(
        &dir.join("dep/Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n",
    );
    write(&dir.join("dep/src/lib.rs"), "");
    write(&dir.join("dep/LICENSE"), "Copyright (c) 2024 Dep Author\n");
    write(&dir.join("dep/NOTICE"), "dep notice body\n");
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    let manifest_path = dir.join("app/Cargo.toml");

    // --format text: a per-package entry in part I, the license text once in part II.
    let out = tribute(&manifest_path, &["--format", "text"]);
    assert!(out.status.success(), "text failed: {}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("THIRD-PARTY NOTICES"), "text:\n{text}");
    assert!(text.contains("PART I -- PER-PACKAGE ENTRIES"), "text:\n{text}");
    assert!(text.contains("\ndep 1.0.0\n"), "text:\n{text}");
    assert!(text.contains("Source:  https://crates.io/crates/dep"), "text:\n{text}");
    assert!(text.contains("License: MIT"), "text:\n{text}");
    assert!(text.contains("  Copyright (c) 2024 Dep Author"), "text:\n{text}");
    assert!(text.contains("License text: see Part II -- MIT"), "text:\n{text}");
    assert!(text.contains("NOTICE (reproduced as shipped):\n  dep notice body"), "text:\n{text}");
    assert!(text.contains("PART II -- LICENSE TEXTS"), "text:\n{text}");
    assert!(text.contains("Permission is hereby granted"), "MIT body must be included:\n{text}");

    // --format cyclonedx: valid JSON carrying the license text and copyright.
    let out = tribute(&manifest_path, &["--format", "cyclonedx"]);
    assert!(out.status.success(), "cyclonedx failed: {}", String::from_utf8_lossy(&out.stderr));
    let bom: serde_json::Value = serde_json::from_slice(&out.stdout).expect("cyclonedx output must be valid JSON");
    assert_eq!(bom["bomFormat"], "CycloneDX");
    assert_eq!(bom["specVersion"], "1.6");
    let comp = &bom["components"][0];
    assert_eq!(comp["name"], "dep");
    assert_eq!(comp["version"], "1.0.0");
    assert!(comp["purl"].is_null(), "a path dep must carry no purl");
    assert_eq!(comp["licenses"][0]["license"]["id"], "MIT");
    let body = comp["licenses"][0]["license"]["text"]["content"].as_str().unwrap();
    assert!(body.contains("Permission is hereby granted"), "license text must be embedded");
    assert_eq!(comp["copyright"], "Copyright (c) 2024 Dep Author");
    assert_eq!(comp["properties"][0]["value"], "MIT");

    // neither report mode writes anything.
    assert!(!dir.join("app/THIRD-PARTY.md").exists());
    assert!(!dir.join("app/LICENSES").exists());

    // an unknown format is rejected up front.
    assert!(!tribute(&manifest_path, &["--format", "bogus"]).status.success());

    fs::remove_dir_all(&dir).ok();
}

// a plain app fixture with one MIT path dep; several tests below share this shape.
fn write_app(dir: &Path, dep_license: &str) -> std::path::PathBuf {
    write(
        &dir.join("dep/Cargo.toml"),
        &format!("[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"{dep_license}\"\n"),
    );
    write(&dir.join("dep/src/lib.rs"), "");
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    dir.join("app/Cargo.toml")
}

#[test]
fn package_selection_limits_the_closure() {
    // a two-member workspace: -p a must attribute only a's dependency.
    let dir = std::env::temp_dir().join(format!("tribute-pkg-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    // exclude the deps, or cargo absorbs the in-tree path deps as members and the
    // members-are-excluded rule would leave nothing to attribute.
    write(
        &dir.join("Cargo.toml"),
        "[workspace]\nmembers = [\"a\", \"b\"]\nexclude = [\"depa\", \"depb\"]\nresolver = \"2\"\n",
    );
    for (member, dep) in [("a", "depa"), ("b", "depb")] {
        write(
            &dir.join(format!("{dep}/Cargo.toml")),
            &format!("[package]\nname = \"{dep}\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n"),
        );
        write(&dir.join(format!("{dep}/src/lib.rs")), "");
        write(
            &dir.join(format!("{member}/Cargo.toml")),
            &format!(
                "[package]\nname = \"{member}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n\
                 [dependencies]\n{dep} = {{ path = \"../{dep}\" }}\n"
            ),
        );
        write(&dir.join(format!("{member}/src/lib.rs")), "");
    }
    // a clarify for a crate outside the -p scope is not a typo and must not warn.
    write(&dir.join("tribute.toml"), "[[clarify]]\nname = \"depb\"\nexpression = \"MIT\"\n");
    let manifest_path = dir.join("Cargo.toml");

    // -p is report-only: the json for `-p a` carries a's dep, not b's.
    let out = tribute(&manifest_path, &["-p", "a", "--json"]);
    assert!(out.status.success(), "-p a --json failed: {}", String::from_utf8_lossy(&out.stderr));
    let report = String::from_utf8_lossy(&out.stdout);
    assert!(report.contains("depa"), "report:\n{report}");
    assert!(!report.contains("depb"), "-p a must exclude b's deps:\n{report}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("matched no dependency"), "out-of-scope clarify must not warn:\n{stderr}");

    // an unknown member is an error, not a silently empty run.
    assert!(!tribute(&manifest_path, &["-p", "nope", "--json"]).status.success());

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn from_deny_reuses_the_allowlist() {
    // dep is MPL-2.0: rejected by the defaults, allowed by deny.toml's exceptions.
    let dir = std::env::temp_dir().join(format!("tribute-deny-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let manifest_path = write_app(&dir, "MPL-2.0");
    write(
        &dir.join("app/deny.toml"),
        "[licenses]\nallow = [\"MIT\", \"Apache-2.0\"]\nexceptions = [{ allow = [\"MPL-2.0\"], crate = \"dep\" }]\n",
    );
    // relative: anchored to the workspace root (app/), like tribute.toml.
    let deny = "deny.toml";

    let out = tribute(&manifest_path, &["--from-deny", deny]);
    assert!(out.status.success(), "--from-deny failed: {}", String::from_utf8_lossy(&out.stderr));
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(manifest.contains("## MPL-2.0"), "manifest:\n{manifest}");

    // an explicit accepted list in tribute.toml conflicts with --from-deny.
    write(&dir.join("app/tribute.toml"), "accepted = [\"MIT\"]\n");
    let out = tribute(&manifest_path, &["--from-deny", deny]);
    assert!(!out.status.success(), "conflicting sources must fail");
    assert!(String::from_utf8_lossy(&out.stderr).contains("keep one source"));

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn layout_flat_writes_only_the_notices_document() {
    // layout = "flat" makes the flat document the whole committed output; "both"
    // adds the usual folders back. --check gates whatever the layout writes.
    let dir = std::env::temp_dir().join(format!("tribute-layout-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write(
        &dir.join("dep/Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT OR Apache-2.0\"\n",
    );
    write(&dir.join("dep/src/lib.rs"), "");
    write(&dir.join("dep/NOTICE"), "dep notice body\n");
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    write(
        &dir.join("app/tribute.toml"),
        "layout = \"flat\"\naccepted = [\"MIT\", \"Apache-2.0\", \"Zlib\"]\n\n\
         [[extra]]\nname = \"zlib (bundled)\"\nexpression = \"Zlib\"\nurl = \"https://zlib.net\"\n\
         notes = \"\"\"\nVendored under third_party/zlib.\nLocal patches: none.\n\"\"\"\n",
    );
    let manifest_path = dir.join("app/Cargo.toml");

    let out = tribute(&manifest_path, &[]);
    assert!(out.status.success(), "flat write failed: {}", String::from_utf8_lossy(&out.stderr));
    let doc = fs::read_to_string(dir.join("app/THIRD-PARTY-NOTICES")).unwrap();
    // the OR pick is spelled out beside the upstream expression.
    assert!(doc.contains("License: MIT  (upstream declares: MIT OR Apache-2.0)"), "doc:\n{doc}");
    assert!(doc.contains("NOTICE (reproduced as shipped):\n  dep notice body"), "doc:\n{doc}");
    // the [[extra]] entry lands in part I (continued) with its free-text notes.
    assert!(doc.contains("PART I (continued) -- NON-CRATE CODE"), "doc:\n{doc}");
    assert!(doc.contains("Additional requirements / notices:\n  Vendored under third_party/zlib."), "doc:\n{doc}");
    // flat means flat: no folders, no markdown manifest.
    assert!(!dir.join("app/THIRD-PARTY.md").exists(), "flat layout must not write the manifest");
    assert!(!dir.join("app/LICENSES").exists(), "flat layout must not write LICENSES/");
    assert!(!dir.join("app/NOTICES").exists(), "flat layout must not write NOTICES/");

    // --check gates the file like the manifest, and only the file.
    assert!(tribute(&manifest_path, &["--check"]).status.success(), "check should pass after write");
    fs::write(dir.join("app/THIRD-PARTY-NOTICES"), "stale\n").unwrap();
    assert_eq!(tribute(&manifest_path, &["--check"]).status.code(), Some(2), "check should fail on a stale file");

    // "both" brings the folders back next to the document.
    let cfg = fs::read_to_string(dir.join("app/tribute.toml")).unwrap();
    fs::write(dir.join("app/tribute.toml"), cfg.replace("\"flat\"", "\"both\"")).unwrap();
    assert!(tribute(&manifest_path, &[]).status.success());
    assert!(dir.join("app/THIRD-PARTY.md").exists());
    assert!(dir.join("app/LICENSES/MIT.txt").exists());
    assert!(tribute(&manifest_path, &["--check"]).status.success());

    // an unknown layout value is a config error.
    write(&dir.join("app/tribute.toml"), "layout = \"sideways\"\n");
    assert_eq!(tribute(&manifest_path, &[]).status.code(), Some(3));

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn json_reports_bypass_the_policy_gate() {
    // dep is GPL: the write path fails the policy, but json/cyclonedx still report
    // the tree (failures become stderr warnings); text stays gated.
    let dir = std::env::temp_dir().join(format!("tribute-gate-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let manifest_path = write_app(&dir, "GPL-3.0-only");

    assert_eq!(tribute(&manifest_path, &[]).status.code(), Some(1));

    let out = tribute(&manifest_path, &["--json"]);
    assert!(out.status.success(), "--json must report despite the policy: {}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not in the accepted set"));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    // the shape carries its own version.
    assert_eq!(report["schema"], 1);
    assert_eq!(report["tool"]["name"], "cargo-tribute");
    assert!(report["tool"]["version"].as_str().is_some_and(|v| !v.is_empty()));
    assert_eq!(report["crates"][0]["name"], "dep");
    assert_eq!(report["crates"][0]["expression"], "GPL-3.0-only");
    assert_eq!(report["crates"][0]["licenses"], serde_json::json!([]), "no resolved licenses");

    // also exercises the --format=F spelling.
    let out = tribute(&manifest_path, &["--format=cyclonedx"]);
    assert!(out.status.success());
    let bom: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(bom["components"][0]["name"], "dep");
    assert!(bom["components"][0]["licenses"].is_null(), "no licenses field for a policy-failed crate");
    assert_eq!(bom["components"][0]["properties"][0]["value"], "GPL-3.0-only");

    assert_eq!(tribute(&manifest_path, &["--format", "text"]).status.code(), Some(1), "text stays gated");

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn zero_deps_leaves_no_licenses_dir() {
    // a tree with nothing to attribute writes the manifest but no empty folders.
    let dir = std::env::temp_dir().join(format!("tribute-zero-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write(&dir.join("app/Cargo.toml"), "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n");
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    let manifest_path = dir.join("app/Cargo.toml");

    assert!(tribute(&manifest_path, &[]).status.success());
    assert!(dir.join("app/THIRD-PARTY.md").exists());
    assert!(!dir.join("app/LICENSES").exists(), "no empty LICENSES dir");
    assert!(!dir.join("app/NOTICES").exists(), "no empty NOTICES dir");
    assert!(tribute(&manifest_path, &["--check"]).status.success());

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn own_license_text_is_written_and_kept() {
    // app is Apache-2.0, its only dep is MIT: nothing in the tree reaches Apache-2.0, so
    // orphan cleanup used to delete the text covering our own sources. it must be written,
    // survive a second run, and not read as stale.
    let dir = std::env::temp_dir().join(format!("tribute-own-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write(
        &dir.join("dep/Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n",
    );
    write(&dir.join("dep/src/lib.rs"), "");
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\nlicense = \"Apache-2.0\"\n\n\
         [dependencies]\ndep = { path = \"../dep\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    let manifest_path = dir.join("app/Cargo.toml");

    assert!(tribute(&manifest_path, &[]).status.success());
    let own = dir.join("app/LICENSES/Apache-2.0.txt");
    assert!(own.exists(), "the workspace's own license text must be written");
    assert!(dir.join("app/LICENSES/MIT.txt").exists());
    // ours is not third-party, so it stays out of the manifest.
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(!manifest.contains("## Apache-2.0"), "own license must not be attributed as a dependency:\n{manifest}");

    // a second run must not sweep it up as an orphan.
    assert!(tribute(&manifest_path, &[]).status.success());
    assert!(own.exists(), "orphan cleanup deleted the project's own license text");
    assert!(tribute(&manifest_path, &["--check"]).status.success(), "own license text read as stale");

    // gated like any other text: tampering fails --check, a rewrite repairs it.
    fs::write(&own, "stale\n").unwrap();
    assert_eq!(tribute(&manifest_path, &["--check"]).status.code(), Some(2));
    assert!(tribute(&manifest_path, &[]).status.success());
    assert!(tribute(&manifest_path, &["--check"]).status.success());

    // a dual-licensed member gives both texts, not the OR pick.
    let toml = fs::read_to_string(&manifest_path).unwrap();
    fs::write(&manifest_path, toml.replace("\"Apache-2.0\"", "\"MIT OR Apache-2.0\"")).unwrap();
    assert!(tribute(&manifest_path, &[]).status.success());
    assert!(own.exists() && dir.join("app/LICENSES/MIT.txt").exists());

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn skip_drops_named_crates_but_walks_their_deps() {
    // `mycorp-core` is first-party but on crates.io, so skip-private cannot spot it. a
    // `skip` entry drops it while its own dependency stays attributed.
    let dir = std::env::temp_dir().join(format!("tribute-skip-name-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for name in ["mycorp-core", "mycorp-util", "vendor-dep"] {
        write(
            &dir.join(format!("{name}/Cargo.toml")),
            &format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n"),
        );
        write(&dir.join(format!("{name}/src/lib.rs")), "");
    }
    // mycorp-core depends on vendor-dep; skipping it must not hide vendor-dep.
    write(
        &dir.join("mycorp-core/Cargo.toml"),
        "[package]\nname = \"mycorp-core\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n\n\
         [dependencies]\nvendor-dep = { path = \"../vendor-dep\" }\n",
    );
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\n\
         mycorp-core = { path = \"../mycorp-core\" }\nmycorp-util = { path = \"../mycorp-util\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    let manifest_path = dir.join("app/Cargo.toml");

    // an exact name drops that crate only.
    write(&dir.join("app/tribute.toml"), "skip = [\"mycorp-core\"]\n");
    assert!(tribute(&manifest_path, &[]).status.success());
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(!manifest.contains("mycorp-core"), "skipped crate must not be attributed:\n{manifest}");
    assert!(manifest.contains("vendor-dep 1.0.0"), "a skipped crate's deps are still walked:\n{manifest}");
    assert!(manifest.contains("mycorp-util 1.0.0"), "manifest:\n{manifest}");

    // a trailing `*` covers the family.
    write(&dir.join("app/tribute.toml"), "skip = [\"mycorp-*\"]\n");
    assert!(tribute(&manifest_path, &[]).status.success());
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(!manifest.contains("mycorp-"), "the wildcard must cover the family:\n{manifest}");
    assert!(manifest.contains("vendor-dep 1.0.0"), "manifest:\n{manifest}");

    // matching nothing is a typo; warn like the other policy entries.
    write(&dir.join("app/tribute.toml"), "skip = [\"nosuchcrate\"]\n");
    let out = tribute(&manifest_path, &[]);
    assert!(out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("skip entry 'nosuchcrate' matched no dependency"), "stderr:\n{stderr}");

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn format_spdx_emits_a_valid_document() {
    let dir = std::env::temp_dir().join(format!("tribute-spdx-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write(
        &dir.join("dep/Cargo.toml"),
        "[package]\nname = \"dep_crate\"\nversion = \"1.0.0\"\nedition = \"2021\"\n\
         license = \"MIT/Apache-2.0\"\nrepository = \"https://example.com/dep\"\n",
    );
    write(&dir.join("dep/src/lib.rs"), "");
    write(&dir.join("dep/LICENSE"), "Copyright (c) 2024 Dep Author\n");
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n\
         [dependencies]\ndep_crate = { path = \"../dep\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    write(&dir.join("app/weird.txt"), "the weird license text\n");
    write(
        &dir.join("app/tribute.toml"),
        "accepted = [\"MIT\", \"Apache-2.0\", \"LicenseRef-weird\"]\n\n\
         [[extra]]\nname = \"zlib (bundled in libz-sys)\"\nexpression = \"LicenseRef-weird\"\n\
         url = \"https://zlib.net\"\n\n\
         [[license-text]]\nid = \"LicenseRef-weird\"\nfile = \"weird.txt\"\n",
    );
    let manifest_path = dir.join("app/Cargo.toml");

    let out = tribute(&manifest_path, &["--format", "spdx"]);
    assert!(out.status.success(), "spdx failed: {}", String::from_utf8_lossy(&out.stderr));
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).expect("spdx output must be valid JSON");
    assert_eq!(doc["spdxVersion"], "SPDX-2.3");
    assert_eq!(doc["dataLicense"], "CC0-1.0");
    assert_eq!(doc["SPDXID"], "SPDXRef-DOCUMENT");
    assert_eq!(doc["name"], "app");
    assert!(doc["creationInfo"]["created"].as_str().unwrap().ends_with('Z'));
    assert!(doc["creationInfo"]["creators"][0].as_str().unwrap().starts_with("Tool: cargo-tribute-"));

    let pkg = &doc["packages"][0];
    assert_eq!(pkg["name"], "dep_crate");
    assert_eq!(pkg["versionInfo"], "1.0.0");
    assert_eq!(pkg["filesAnalyzed"], false);
    // the OR pick is the conclusion; the declared one is normalized, since a validator
    // would reject the legacy `/`.
    assert_eq!(pkg["licenseConcluded"], "MIT");
    assert_eq!(pkg["licenseDeclared"], "MIT OR Apache-2.0");
    assert_eq!(pkg["copyrightText"], "Copyright (c) 2024 Dep Author");
    // a path dep has no registry download location and no purl.
    assert_eq!(pkg["downloadLocation"], "NOASSERTION");
    assert!(pkg["externalRefs"].is_null());
    // '_' is not legal in an SPDXID.
    let spdxid = pkg["SPDXID"].as_str().unwrap();
    assert!(!spdxid.contains('_'), "SPDXID must be sanitized: {spdxid}");

    // every package is DESCRIBES-related to the document, the [[extra]] included.
    let described: Vec<&str> =
        doc["relationships"].as_array().unwrap().iter().map(|r| r["relatedSpdxElement"].as_str().unwrap()).collect();
    assert_eq!(described.len(), doc["packages"].as_array().unwrap().len());
    assert!(described.contains(&spdxid));

    // a non-corpus id carries its full text; that is the only place SPDX takes a body.
    let extracted = &doc["hasExtractedLicensingInfos"][0];
    assert_eq!(extracted["licenseId"], "LicenseRef-weird");
    assert_eq!(extracted["extractedText"], "the weird license text\n");

    // nothing is written, and SOURCE_DATE_EPOCH pins the one field that would move.
    assert!(!dir.join("app/THIRD-PARTY.md").exists());
    let pinned = Command::new(env!("CARGO_BIN_EXE_cargo-tribute"))
        .arg("--manifest-path")
        .arg(&manifest_path)
        .args(["--format", "spdx"])
        .env("SOURCE_DATE_EPOCH", "1700000000")
        .output()
        .unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&pinned.stdout).unwrap();
    assert_eq!(doc["creationInfo"]["created"], "2023-11-14T22:13:20Z");

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn no_license_field_names_the_file_the_crate_ships() {
    // a crate using `license-file` still fails the policy, but the message must name the
    // file so the entry can be written without opening the crate source.
    let dir = std::env::temp_dir().join(format!("tribute-licfile-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write(
        &dir.join("dep/Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense-file = \"LICENSE.txt\"\n",
    );
    write(&dir.join("dep/src/lib.rs"), "");
    write(&dir.join("dep/LICENSE.txt"), "MIT License\n\nCopyright (c) 2024 X\n");
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    let manifest_path = dir.join("app/Cargo.toml");

    let out = tribute(&manifest_path, &[]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("LICENSE.txt"), "the shipped license file must be named:\n{stderr}");
    assert!(stderr.contains("[[clarify]]"), "stderr:\n{stderr}");

    // neither a license field nor a license file says so.
    write(&dir.join("dep/Cargo.toml"), "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\n");
    fs::remove_file(dir.join("dep/LICENSE.txt")).unwrap();
    let out = tribute(&manifest_path, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no license field and no license file"));

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn config_and_flags_both_set_the_resolve_options() {
    // the flags that shape the tree can live in tribute.toml, so a run and the --check
    // that gates it agree without repeating them. a flag can also turn a config bool on.
    let dir = std::env::temp_dir().join(format!("tribute-flags-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for name in ["optdep", "devdep"] {
        write(
            &dir.join(format!("{name}/Cargo.toml")),
            &format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n"),
        );
        write(&dir.join(format!("{name}/src/lib.rs")), "");
    }
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n\
         [dependencies]\noptdep = { path = \"../optdep\", optional = true }\n\n\
         [dev-dependencies]\ndevdep = { path = \"../devdep\" }\n\n[features]\nextra = [\"optdep\"]\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    let manifest_path = dir.join("app/Cargo.toml");

    // features from the config: the write and a bare --check see the same tree.
    write(&dir.join("app/tribute.toml"), "features = [\"extra\"]\n");
    assert!(tribute(&manifest_path, &[]).status.success());
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(manifest.contains("optdep 1.0.0"), "config features must be forwarded:\n{manifest}");
    assert!(tribute(&manifest_path, &["--check"]).status.success(), "--check must inherit the config features");

    // --include-dev turns the config bool on for one run.
    let out = tribute(&manifest_path, &["--include-dev", "--json"]);
    assert!(out.status.success(), "--include-dev failed: {}", String::from_utf8_lossy(&out.stderr));
    let report = String::from_utf8_lossy(&out.stdout);
    assert!(report.contains("devdep"), "--include-dev must attribute the dev dep:\n{report}");
    // without the flag it is still skipped.
    let out = tribute(&manifest_path, &["--json"]);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("devdep"));

    // --skip-private drops the path deps, like the config key.
    let out = tribute(&manifest_path, &["--skip-private", "--json"]);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("optdep"));

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn exit_codes_distinguish_failure_kinds() {
    let dir = std::env::temp_dir().join(format!("tribute-exit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let manifest_path = write_app(&dir, "GPL-3.0-only");

    // 1: the license policy failed.
    assert_eq!(tribute(&manifest_path, &[]).status.code(), Some(1));

    // 2: --check found stale output.
    write(
        &dir.join("dep/Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n",
    );
    assert_eq!(tribute(&manifest_path, &["--check"]).status.code(), Some(2));

    // 3: anything else (unreadable config, cli mistakes).
    write(&dir.join("app/tribute.toml"), "accepted = 3\n");
    assert_eq!(tribute(&manifest_path, &[]).status.code(), Some(3));
    let out = tribute(&manifest_path, &["check"]);
    assert_eq!(out.status.code(), Some(3), "a cli parse error must not read as a policy failure");
    let out = tribute(&manifest_path, &["--chek"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--check"), "a typo should suggest the flag");

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn quiet_suppresses_the_summary() {
    let dir = std::env::temp_dir().join(format!("tribute-quiet-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let manifest_path = write_app(&dir, "MIT");

    let out = tribute(&manifest_path, &["--quiet"]);
    assert!(out.status.success());
    assert!(out.stdout.is_empty(), "quiet must print nothing on success");
    // the files are still written.
    assert!(dir.join("app/THIRD-PARTY.md").exists());

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn init_scaffolds_a_config() {
    let dir = std::env::temp_dir().join(format!("tribute-init-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let manifest_path = write_app(&dir, "MIT");

    let out = tribute(&manifest_path, &["init"]);
    assert!(out.status.success(), "init failed: {}", String::from_utf8_lossy(&out.stderr));
    let cfg = fs::read_to_string(dir.join("app/tribute.toml")).unwrap();
    assert!(cfg.contains("# accepted = ["), "template must show the defaults:\n{cfg}");
    // everything is commented out: the scaffold must not change behavior.
    assert!(tribute(&manifest_path, &[]).status.success());

    // a second init must not clobber the existing config.
    assert!(!tribute(&manifest_path, &["init"]).status.success());

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn skip_private_and_proc_macros_opt_out() {
    // `pm` is a proc-macro pulling `pmdep`; `dep` is a plain path dep. the skip
    // options drop them (and the proc-macro's subtree) from the attribution.
    let dir = std::env::temp_dir().join(format!("tribute-skip-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for name in ["dep", "pmdep"] {
        write(
            &dir.join(format!("{name}/Cargo.toml")),
            &format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n"),
        );
        write(&dir.join(format!("{name}/src/lib.rs")), "");
    }
    write(
        &dir.join("pm/Cargo.toml"),
        "[package]\nname = \"pm\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n\n\
         [lib]\nproc-macro = true\n\n[dependencies]\npmdep = { path = \"../pmdep\" }\n",
    );
    write(&dir.join("pm/src/lib.rs"), "");
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n\
         [dependencies]\ndep = { path = \"../dep\" }\npm = { path = \"../pm\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    let manifest_path = dir.join("app/Cargo.toml");

    // default: everything is attributed.
    assert!(tribute(&manifest_path, &[]).status.success());
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    for name in ["dep", "pm 1.0.0", "pmdep"] {
        assert!(manifest.contains(name), "missing {name}:\n{manifest}");
    }

    // skip-proc-macros drops pm and its subtree; dep stays.
    write(&dir.join("app/tribute.toml"), "skip-proc-macros = true\n");
    assert!(tribute(&manifest_path, &[]).status.success());
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(manifest.contains("dep 1.0.0"), "manifest:\n{manifest}");
    assert!(!manifest.contains("pm 1.0.0"), "manifest:\n{manifest}");
    assert!(!manifest.contains("pmdep"), "the proc-macro subtree must go too:\n{manifest}");

    // skip-private drops the path deps entirely (none are from crates.io).
    write(&dir.join("app/tribute.toml"), "skip-private = true\n");
    assert!(tribute(&manifest_path, &[]).status.success());
    let manifest = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(!manifest.contains("dep 1.0.0"), "manifest:\n{manifest}");

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn package_flag_is_report_only() {
    // -p is a scoped, partial view: it must refuse to write or --check the shared
    // whole-workspace outputs, but still work as a stdout report.
    let dir = std::env::temp_dir().join(format!("tribute-p-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let manifest_path = write_app(&dir, "MIT");

    let out = tribute(&manifest_path, &["-p", "app"]);
    assert!(!out.status.success(), "-p write must be rejected");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("scoped view"), "stderr:\n{err}");
    assert!(!tribute(&manifest_path, &["-p", "app", "--check"]).status.success(), "-p --check must be rejected");
    assert!(tribute(&manifest_path, &["-p", "app", "--json"]).status.success(), "-p --json must work");

    fs::remove_dir_all(&dir).ok();
}

#[cfg(feature = "audit")]
#[test]
fn audit_flags_a_mismatched_license_file() {
    // dep declares Zlib but ships the MIT text: --audit must call it out, exit 0.
    let dir = std::env::temp_dir().join(format!("tribute-audit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let manifest_path = write_app(&dir, "Zlib");
    write(&dir.join("dep/LICENSE"), MIT_TEXT);

    let out = tribute(&manifest_path, &["--audit"]);
    assert!(out.status.success(), "audit is advisory and must exit 0");
    let report = String::from_utf8_lossy(&out.stdout);
    assert!(report.contains("matches MIT"), "report:\n{report}");
    assert!(report.contains("declared license is 'Zlib'"), "report:\n{report}");

    // a license file with no Copyright line leaves nothing to reproduce (the winnow case).
    write(&dir.join("dep/LICENSE"), "Permission is hereby granted, free of charge...\n");
    let out = tribute(&manifest_path, &["--audit"]);
    assert!(out.status.success());
    let report = String::from_utf8_lossy(&out.stdout);
    assert!(report.contains("no copyright notice to reproduce"), "report:\n{report}");
    assert!(report.contains("dep 1.0.0 (no Copyright line in it)"), "report:\n{report}");

    // no license file is the other cause, and says so.
    fs::remove_file(dir.join("dep/LICENSE")).unwrap();
    let out = tribute(&manifest_path, &["--audit"]);
    let report = String::from_utf8_lossy(&out.stdout);
    assert!(report.contains("dep 1.0.0 (ships no license file)"), "report:\n{report}");

    fs::remove_dir_all(&dir).ok();
}

#[cfg(feature = "audit")]
#[test]
fn no_license_field_suggests_the_detected_clarify_entry() {
    // with text detection the error names the license the file matches, so the entry can
    // be pasted straight out.
    let dir = std::env::temp_dir().join(format!("tribute-suggest-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write(
        &dir.join("dep/Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense-file = \"LICENSE.txt\"\n",
    );
    write(&dir.join("dep/src/lib.rs"), "");
    // the corpus text, so detection is unambiguous.
    write(&dir.join("dep/LICENSE.txt"), MIT_TEXT);
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");

    let out = tribute(&dir.join("app/Cargo.toml"), &[]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("which matches MIT"), "stderr:\n{stderr}");
    assert!(stderr.contains("expression = \"MIT\""), "the suggestion must be copy-pasteable:\n{stderr}");

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn features_flag_attributes_optional_deps() {
    // `dep` is pulled in only by the optional `extra` feature. a default run must not
    // attribute it; forwarding `--features extra` to cargo metadata must.
    let dir = std::env::temp_dir().join(format!("tribute-feat-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write(
        &dir.join("dep/Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n",
    );
    write(&dir.join("dep/src/lib.rs"), "");
    write(
        &dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n\
         [dependencies]\ndep = { path = \"../dep\", optional = true }\n\n[features]\nextra = [\"dep\"]\n",
    );
    write(&dir.join("app/src/main.rs"), "fn main() {}\n");
    let manifest_path = dir.join("app/Cargo.toml");

    let out = tribute(&manifest_path, &[]);
    assert!(out.status.success(), "default run failed: {}", String::from_utf8_lossy(&out.stderr));
    let default = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(!default.contains("dep 1.0.0"), "optional dep must be omitted by default:\n{default}");

    let out = tribute(&manifest_path, &["--features", "extra"]);
    assert!(out.status.success(), "--features run failed: {}", String::from_utf8_lossy(&out.stderr));
    let enabled = fs::read_to_string(dir.join("app/THIRD-PARTY.md")).unwrap();
    assert!(enabled.contains("dep 1.0.0"), "--features extra must attribute the optional dep:\n{enabled}");

    fs::remove_dir_all(&dir).ok();
}
