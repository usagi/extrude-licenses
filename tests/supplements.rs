use extrude_licenses::{
	LicenseRecord,
	supplements::{report, supplement},
};
use sha2::{Digest, Sha256};
use std::{fs, process::Command};

#[test]
fn offline_pins_and_policy() {
	let d = std::env::temp_dir().join(format!("extrude-supplements-{}", std::process::id()));
	fs::create_dir(&d).unwrap();
	let idx = d.join("index.json");
	let lock = d.join("Cargo.lock");
	let npm = d.join("package-lock.json");
	let text = d.join("oss.txt");
	let origin = "https://example.org/blob/ref/";
	let hash = format!("{:x}", Sha256::digest(b"example"));
	let manifest = serde_json::json!({(origin):{"files":{"LICENSE":{"file":"oss.txt","sha256":hash}},
 "packages":{"lib@1.0.0":{"integrity":"check","license":"MIT"},"@org/web@1.0.0":{"integrity":"sha512-check","license":"MIT"}}}});
	fs::write(&idx, manifest.to_string()).unwrap();
	fs::write(&text, b"example").unwrap();
	fs::write(&lock, "[[package]]\nname='lib'\nversion='1.0.0'\nchecksum='check'\n").unwrap();
	fs::write(
		&npm,
		r#"{"packages":{"node_modules/@org/web":{"version":"1.0.0","integrity":"sha512-check"}}}"#,
	)
	.unwrap();
	let mut data: Vec<_> = ["lib", "@org/web", "other"]
		.map(|n| LicenseRecord {
			name: n.into(),
			version: "1.0.0".into(),
			license: "MIT".into(),
			..Default::default()
		})
		.into();
	let apply = |rows: &mut [LicenseRecord]| supplement(rows, &idx, Some(&lock), Some(&npm));
	assert!(supplement(&mut data, &idx, Some(&lock), None).is_err());
	assert_eq!(data[0].license_text, "");
	data[1].license = "ISC".into();
	assert!(apply(&mut data).is_err());
	data[1].license = "MIT".into();
	let input = d.join("data.json");
	fs::write(&input, serde_json::to_vec(&data).unwrap()).unwrap();
	let audit = d.join("audit.json");
	let result = Command::new(env!("CARGO_BIN_EXE_extrude-licenses"))
		.current_dir(&d)
		.args([
			"-i",
			"data.json",
			"--check-only",
			"--supplements",
			"index.json",
			"--cargo-lock",
			"Cargo.lock",
			"--npm-lock",
			"package-lock.json",
			"--audit-json",
			"audit.json",
			"--fail-on-missing-text",
		])
		.output()
		.unwrap();
	assert!(!result.status.success());
	let parsed: serde_json::Value = serde_json::from_slice(&fs::read(audit).unwrap()).unwrap();
	assert_eq!(parsed["missing"], serde_json::json!(["other@1.0.0"]));
	assert_eq!(parsed["supplemented"]["lib@1.0.0"], origin);
	data[2].license_text = "existing".into();
	let origins = apply(&mut data).unwrap();
	assert_eq!(origins.len(), 2);
	assert_eq!(data[0].license_text, format!("{origin}LICENSE\n\nexample"));
	assert_eq!(report(&data, &origins).missing, Vec::<String>::new());
	assert!(apply(&mut data).unwrap().is_empty());
	data[0].license_text.clear();
	fs::write(&lock, "[[package]]\nname='lib'\nversion='1.0.0'\nchecksum='changed'\n").unwrap();
	assert!(apply(&mut data).is_err());
	fs::write(&text, b"changed").unwrap();
	assert!(apply(&mut []).is_err());
	fs::write(&idx, manifest.to_string().replace("oss.txt", "../oss.txt")).unwrap();
	assert!(apply(&mut []).is_err());
	fs::remove_dir_all(d).unwrap();
}
