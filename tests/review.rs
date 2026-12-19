use extrude_licenses::review::validate_selection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, process::Command};

#[test]
fn spdx_choices() {
	let valid = |expr: &str, terms: &[&str]| validate_selection(expr, &terms.iter().map(ToString::to_string).collect::<Vec<_>>()).is_ok();
	assert!(valid("EPL-2.0 OR Apache-2.0", &["Apache-2.0"]));
	assert!(valid("(MIT OR Apache-2.0) AND BSD-3-Clause", &["BSD-3-Clause", "MIT"]));
	assert!(!valid("(MIT OR Apache-2.0) AND BSD-3-Clause", &["Apache-2.0"]));
	assert!(valid("MIT OR Apache-2.0 AND BSD-3-Clause", &["MIT"]));
	assert!(!valid("MIT OR Apache-2.0", &["Apache-2.0", "MIT"]));
	assert!(!valid("MIT", &["Apache-2.0"]));
	assert!(!valid("MIT", &["MIT", "MIT"]));
	assert!(!valid("MIT OR", &["MIT"]));
	assert!(!valid("MIT/Apache-2.0", &["MIT"]));
	let with = "Apache-2.0 WITH LLVM-exception";
	assert!(valid(with, &[with]));
	assert!(!valid(with, &["Apache-2.0"]));
}

#[test]
fn enforce_review() {
	let d = std::env::temp_dir().join(format!("extrude-review-{}", std::process::id()));
	fs::create_dir(&d).unwrap();
	let write = |name: &str, data: &str| fs::write(d.join(name), data).unwrap();
	let doc = |name: &str| {
		write(name, name);
		json!({"file":name,"sha256":format!("{:x}",Sha256::digest(name.as_bytes()))})
	};
	let entry = json!({"package":"lib@1.0.0","declared":"MIT OR Apache-2.0","selected":["Apache-2.0"],
 "authors":"Example authors","reviewer":"Alice","reason":"Checked exact release","decision":"approved",
 "source":"https://example.org/lib","locked_source":"registry+https://example.org","integrity":"hash",
 "attribution":{"status":"provided","files":[doc("NOTICE")] }});
	let plan = json!({"scope":"product","standards":{"Apache-2.0":{"origin":"https://www.apache.org/licenses/LICENSE-2.0","document":doc("STANDARD")}},"packages":[entry]});
	write(
		"Cargo.lock",
		"[[package]]\nname='lib'\nversion='1.0.0'\nsource='registry+https://example.org'\nchecksum='hash'\n",
	);
	write("input.json", r#"[{"name":"lib","version":"1.0.0","license":"MIT OR Apache-2.0"}]"#);
	let run = |policy: &Value, flag: &str| {
		write("review.json", &policy.to_string());
		for file in ["audit.json", "appendix.md"] {
			if d.join(file).exists() {
				fs::remove_file(d.join(file)).unwrap();
			}
		}
		Command::new(env!("CARGO_BIN_EXE_extrude-licenses"))
			.current_dir(&d)
			.args([
				"-i",
				"input.json",
				"--cargo-lock",
				"Cargo.lock",
				"--review",
				"review.json",
				"--review-scope",
				"product",
				"--review-notices",
				"appendix.md",
				"--audit-json",
				"audit.json",
				"-P",
				"json",
				flag,
			])
			.output()
			.unwrap()
	};
	let success = run(&plan, "--fail-on-unreviewed");
	assert!(success.status.success(), "{}", String::from_utf8_lossy(&success.stderr));
	let body = fs::read_to_string(d.join("appendix.md")).unwrap();
	assert!(body.contains("NOTICE") && body.contains("STANDARD"));
	let audit: Value = serde_json::from_slice(&fs::read(d.join("audit.json")).unwrap()).unwrap();
	assert_eq!(audit["missing"], json!(["lib@1.0.0"]));
	assert_eq!(audit["review"]["unresolved"], json!([]));
	assert!(!run(&plan, "--fail-on-missing-text").status.success());
	for (field, val) in [
		("declared", "Apache-2.0"),
		("package", "lib@1.0.1"),
		("integrity", "new"),
		("locked_source", "registry+https://elsewhere"),
		("decision", "pending"),
		("decision", "rejected"),
	] {
		let mut policy = plan.clone();
		policy["packages"][0][field] = json!(val);
		assert!(!run(&policy, "--fail-on-unreviewed").status.success(), "{field}");
		assert!(!d.join("appendix.md").exists());
		if field == "decision" {
			assert!(d.join("audit.json").exists());
		}
	}
	let mut invalid = plan.clone();
	invalid["scope"] = json!("elsewhere");
	assert!(!run(&invalid, "--fail-on-unreviewed").status.success());
	let mut scoped = plan.clone();
	scoped["packages"][0]["decision"] = json!("not_distributed");
	scoped["packages"][0]["selected"] = json!([]);
	scoped["packages"][0]["attribution"] = json!({"status":"unchecked"});
	assert!(!run(&scoped, "--fail-on-unreviewed").status.success());
	scoped["artifacts"] = json!({"app":doc("app")["sha256"]});
	assert!(!run(&scoped, "--fail-on-unreviewed").status.success());
	assert!(run(&scoped, "--review-artifact=app").status.success());
	assert!(!fs::read_to_string(d.join("appendix.md")).unwrap().contains("lib@"));
	let checked: Value = serde_json::from_slice(&fs::read(d.join("audit.json")).unwrap()).unwrap();
	assert_eq!(checked["review"]["unresolved"], json!([]));
	write("app", "changed");
	assert!(!run(&scoped, "--review-artifact=app").status.success());
	write("NOTICE", "different");
	assert!(!run(&plan, "--fail-on-unreviewed").status.success());
	write("NOTICE", "NOTICE");
	write("STANDARD", "different");
	assert!(!run(&plan, "--fail-on-unreviewed").status.success());
	fs::remove_dir_all(d).unwrap();
}
