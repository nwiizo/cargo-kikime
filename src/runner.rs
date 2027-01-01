use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::{Error, Result, mutation::Mutation};

const CONFIG: &str = r#"
[profile.default]
retries = 0
slow-timeout = { period = "60s", terminate-after = 2 }
[profile.default.junit]
path = "results.xml"
"#;

#[derive(Debug, PartialEq)]
struct Observation {
    tests: BTreeSet<String>,
    failures: Vec<String>,
}

fn parse(xml: &str, status: Option<i32>) -> Result<Observation> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::Invalid(format!("invalid nextest report: {e}")))?;
    let root = doc.root_element();
    let mut tests = BTreeSet::new();
    let mut failures = Vec::new();
    for case in root.descendants().filter(|n| n.has_tag_name("testcase")) {
        let (Some(binary), Some(name)) = (case.attribute("classname"), case.attribute("name"))
        else {
            return Err(Error::Invalid("missing test identity".into()));
        };
        let test = format!("{binary} {name}");
        if !tests.insert(test.clone()) {
            return Err(Error::Invalid(format!("duplicate test: {test}")));
        }
        for item in case.children().filter(|n| n.is_element()) {
            match item.tag_name().name() {
                "failure" if item.attribute("type") == Some("test failure with exit code 101") => {
                    failures.push(test.clone());
                }
                "system-out" | "system-err" => {}
                _ => return Err(Error::Invalid(format!("inconclusive test: {test}"))),
            }
        }
    }
    let count = |key: &str| root.attribute(key).and_then(|s| s.parse::<usize>().ok());
    if tests.is_empty()
        || !root.has_tag_name("testsuites")
        || count("tests") != Some(tests.len())
        || count("failures") != Some(failures.len())
        || count("skipped") != Some(0)
        || count("errors") != Some(0)
        || status != Some(if failures.is_empty() { 0 } else { 100 })
    {
        return Err(Error::Invalid(
            "incomplete or inconsistent nextest results".into(),
        ));
    }
    failures.sort();
    Ok(Observation { tests, failures })
}

pub struct Runner<'a> {
    root: &'a Path,
    config: PathBuf,
    tests: BTreeSet<String>,
}

impl<'a> Runner<'a> {
    pub fn start(root: &'a Path, scratch: &Path) -> Result<Self> {
        let config = scratch.join("nextest.toml");
        fs::write(&config, CONFIG)?;
        let mut runner = Self {
            root,
            config,
            tests: BTreeSet::new(),
        };
        let baseline = runner
            .run()
            .map_err(|e| Error::Invalid(format!("baseline: {e}")))?;
        if !baseline.failures.is_empty() {
            return Err(Error::Invalid(format!(
                "baseline failed: {}",
                baseline.failures.join(", ")
            )));
        }
        runner.tests = baseline.tests;
        Ok(runner)
    }

    pub fn measure(&self, mutation: &Mutation) -> Result<Vec<String>> {
        let original = mutation.apply(self.root)?;
        let result = self.run();
        fs::write(self.root.join(&mutation.file), original)?;
        let observed = result.map_err(|e| Error::Invalid(format!("{}: {e}", mutation.id)))?;
        if self.tests != observed.tests {
            return Err(Error::Invalid(format!(
                "test inventory changed for {}",
                mutation.id
            )));
        }
        Ok(observed.failures)
    }

    pub fn len(&self) -> usize {
        self.tests.len()
    }

    fn run(&self) -> Result<Observation> {
        let target = self.root.join("target");
        let xml = target.join("nextest/default/results.xml");
        if xml.try_exists()? {
            fs::remove_file(&xml)?;
        }
        let output = Command::new("cargo")
            .current_dir(self.root)
            .env("CARGO_TARGET_DIR", target)
            .args([
                "nextest",
                "run",
                "--locked",
                "--profile",
                "default",
                "--no-fail-fast",
                "--no-tests",
                "fail",
                "--retries",
                "0",
                "--config-file",
            ])
            .arg(&self.config)
            .output()?;
        if !xml.is_file() {
            return Err(Error::Invalid(format!(
                "cargo nextest produced no report: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        parse(&fs::read_to_string(xml)?, output.status.code())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_missing_test_evidence_and_abnormal_exits() {
        let xml = r#"<testsuites tests="1" failures="1" skipped="0" errors="0">
            <testsuite><testcase classname="demo" name="edge">
            <failure type="test failure with exit code 101"/>
            </testcase></testsuite></testsuites>"#;
        assert_eq!(
            parse(xml, Some(100)).expect("failure").failures,
            ["demo edge"]
        );
        assert!(parse(xml, Some(0)).is_err());
        assert!(parse(&xml.replace("tests=\"1\"", "tests=\"2\""), Some(100)).is_err());
        assert!(
            parse(
                &xml.replace("test failure with exit code 101", "timeout"),
                Some(100)
            )
            .is_err()
        );
    }
}
