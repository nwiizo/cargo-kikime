use std::{
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

use tempfile::TempDir;

use crate::{Error, Result, checked};

pub struct Project {
    scratch: TempDir,
    pub current: PathBuf,
    pub base: Option<PathBuf>,
    pub sources: Vec<PathBuf>,
}

fn git(args: &[&str]) -> Result<String> {
    let output = checked(Command::new("git").args(args))?;
    String::from_utf8(output).map_err(|_| Error::Invalid("expected UTF-8 Git paths".into()))
}

fn commit(revision: &str) -> Result<String> {
    let id = git(&[
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{revision}^{{commit}}"),
    ])?;
    let id = id.trim();
    let changes = git(&["diff", "--name-only", "-z", "--no-renames", id, "--"])?;
    let extra = git(&["ls-files", "-z", "--others", "--exclude-standard"])?;
    for file in [changes, extra]
        .iter()
        .flat_map(|list| list.split_terminator('\0'))
    {
        if !file.starts_with("tests/") && !file.starts_with("target/") {
            return Err(Error::Invalid(format!(
                "diff accepts only changes under tests/ (found {file})"
            )));
        }
    }
    Ok(id.to_owned())
}

fn copy_base_tests(id: &str, dest: &Path) -> Result<()> {
    let tree = git(&["ls-tree", "-rz", id, "--", "tests/"])?;
    for entry in tree.split_terminator('\0') {
        let Some((header, name)) = entry.split_once('\t') else {
            return Err(Error::Invalid("invalid git ls-tree output".into()));
        };
        let file = Path::new(name);
        if !header.starts_with("100644 blob ")
            || !file.starts_with("tests")
            || !file.components().all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(Error::Invalid(format!("unsupported test file {name}")));
        }
        let data = checked(Command::new("git").args(["show", &format!("{id}:{name}")]))?;
        write_file(dest, file, &data)?;
    }
    Ok(())
}

fn write_file(root: &Path, relative: &Path, contents: &[u8]) -> Result<()> {
    let target = root.join(relative);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(target, contents)?;
    Ok(())
}

impl Project {
    pub fn prepare(revision: Option<&str>) -> Result<Self> {
        if !git(&["rev-parse", "--show-prefix"])?.trim().is_empty()
            || !Path::new("Cargo.toml").is_file()
        {
            return Err(Error::Invalid(
                "run at the Git root of a Cargo package".into(),
            ));
        }
        let id = revision.map(commit).transpose()?;
        let scratch = tempfile::tempdir()?;
        // Cargo returns physical manifest paths, even when TMPDIR follows a symlink.
        let root = scratch.path().canonicalize()?;
        let current = root.join("current");
        let base = id.as_ref().map(|_| root.join("base"));
        let mut sources = Vec::new();
        let files = git(&[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])?;
        for name in files.split_terminator('\0') {
            let file = Path::new(name);
            if file.starts_with("target") {
                continue;
            }
            if file.ancestors().any(Path::is_symlink) {
                return Err(Error::Invalid(format!("symlinks are unsupported: {name}")));
            }
            if !file.try_exists()? {
                continue;
            }
            if !file.is_file() {
                return Err(Error::Invalid(format!("expected a regular file: {name}")));
            }
            let contents = fs::read(file)?;
            write_file(&current, file, &contents)?;
            let permissions = fs::metadata(file)?.permissions();
            fs::set_permissions(current.join(file), permissions.clone())?;
            if let Some(dest) = &base
                && !file.starts_with("tests")
            {
                write_file(dest, file, &contents)?;
                fs::set_permissions(dest.join(file), permissions)?;
            }
            if file.starts_with("src") && file.extension().is_some_and(|ext| ext == "rs") {
                sources.push(file.to_owned());
            }
        }
        if let (Some(id), Some(dest)) = (id, &base) {
            copy_base_tests(&id, dest)?;
        }
        let metadata = checked(Command::new("cargo").current_dir(&current).args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
        ]))?;
        let metadata: serde_json::Value = serde_json::from_slice(&metadata)?;
        if metadata["packages"].as_array().map(Vec::len) != Some(1)
            || !metadata["packages"][0]["manifest_path"]
                .as_str()
                .is_some_and(|p| Path::new(p).parent() == Some(current.as_path()))
        {
            return Err(Error::Invalid(
                "expected one Cargo package at the project root".into(),
            ));
        }
        if !current.join("Cargo.lock").exists() {
            checked(
                Command::new("cargo")
                    .current_dir(&current)
                    .arg("generate-lockfile"),
            )?;
        }
        if let Some(dest) = &base {
            fs::copy(current.join("Cargo.lock"), dest.join("Cargo.lock"))?;
        }
        sources.sort();
        Ok(Self {
            scratch,
            current,
            base,
            sources,
        })
    }

    pub fn scratch(&self) -> &Path {
        self.scratch.path()
    }
}
