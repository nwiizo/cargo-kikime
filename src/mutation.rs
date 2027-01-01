use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use syn::{BinOp, ExprBinary, Item, spanned::Spanned, visit::Visit};

use crate::{Error, Result, project::Project};

#[derive(Debug)]
pub struct Mutation {
    pub id: String,
    pub file: PathBuf,
    pub range: Range<usize>,
    pub from: String,
    pub to: String,
}

impl Mutation {
    pub fn apply(&self, root: &Path) -> Result<String> {
        let file = root.join(&self.file);
        let original = fs::read_to_string(&file)?;
        if original.get(self.range.clone()) != Some(self.from.as_str()) {
            return Err(Error::Invalid(format!("source changed at {}", self.id)));
        }
        let mut edited = original.clone();
        edited.replace_range(self.range.clone(), &self.to);
        fs::write(file, edited)?;
        Ok(original)
    }
}

struct Boundaries<'a> {
    file: &'a Path,
    mutations: &'a mut Vec<Mutation>,
}

impl<'ast> Visit<'ast> for Boundaries<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        let attrs = match item {
            Item::Fn(f) => &f.attrs,
            Item::Mod(m) => &m.attrs,
            Item::Impl(i) => &i.attrs,
            _ => return syn::visit::visit_item(self, item),
        };
        if attrs.iter().any(|a| {
            a.path().is_ident("test")
                || (a.path().is_ident("cfg")
                    && a.parse_args::<syn::Ident>().is_ok_and(|v| v == "test"))
        }) {
            return;
        }
        syn::visit::visit_item(self, item);
    }

    fn visit_expr_binary(&mut self, expr: &'ast ExprBinary) {
        let pair = match expr.op {
            BinOp::Le(_) => Some(("<=", "<")),
            BinOp::Lt(_) => Some(("<", "<=")),
            BinOp::Ge(_) => Some((">=", ">")),
            BinOp::Gt(_) => Some((">", ">=")),
            _ => None,
        };
        if let Some((from, to)) = pair {
            let span = expr.op.span();
            let start = span.start();
            self.mutations.push(Mutation {
                id: format!(
                    "{}:{}:{}",
                    self.file.display(),
                    start.line,
                    start.column + 1
                ),
                file: self.file.to_owned(),
                range: span.byte_range(),
                from: from.into(),
                to: to.into(),
            });
        }
        syn::visit::visit_expr_binary(self, expr);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    file: PathBuf,
    from: String,
    to: String,
}

pub fn plan(project: &Project, only: Option<&str>) -> Result<Vec<Mutation>> {
    let mut mutations = Vec::new();
    for file in &project.sources {
        let src = fs::read_to_string(project.current.join(file))?;
        let parsed = syn::parse_file(&src)
            .map_err(|err| Error::Invalid(format!("{}: {err}", file.display())))?;
        Boundaries {
            file,
            mutations: &mut mutations,
        }
        .visit_file(&parsed);
    }
    mutations.sort_by(|a, b| (&a.file, a.range.start).cmp(&(&b.file, b.range.start)));
    let cases = project.current.join(".kikime");
    if cases.is_dir() {
        let mut paths = fs::read_dir(cases)?
            .map(|entry| entry.map(|e| e.path()))
            .collect::<std::io::Result<Vec<_>>>()?;
        paths.sort();
        for path in paths {
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let case: Case = serde_json::from_slice(&fs::read(&path)?)?;
            let id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_owned();
            if !project.sources.contains(&case.file)
                || case.from.is_empty()
                || case.from == case.to
                || id.is_empty()
                || id.contains(':')
            {
                return Err(Error::Invalid(format!("invalid mutation case {id}")));
            }
            let src = fs::read_to_string(project.current.join(&case.file))?;
            let (Some(start), Some(end)) = (src.find(&case.from), src.rfind(&case.from)) else {
                return Err(Error::Invalid(format!("case {id} no longer matches")));
            };
            if start != end {
                return Err(Error::Invalid(format!(
                    "case {id} matches multiple locations"
                )));
            }
            mutations.push(Mutation {
                id,
                file: case.file,
                range: start..start + case.from.len(),
                from: case.from,
                to: case.to,
            });
        }
    }
    mutations.retain(|m| only.is_none_or(|name| name == m.id));
    if mutations.is_empty() {
        return Err(Error::Invalid(
            "no matching mutations in src/ or .kikime/".into(),
        ));
    }
    Ok(mutations)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_replace_only_comparisons_and_skip_test_code() {
        let text = "fn ok(数: u8) -> bool { 数 <= 3 && 数 > 0 }\n\
            #[cfg(test)] mod tests { fn test() { let _ = 0 < 1; } }\n\
            #[test] fn more() { let _ = 1 >= 0; }";
        let mut mutations = vec![];
        Boundaries {
            file: Path::new("src/lib.rs"),
            mutations: &mut mutations,
        }
        .visit_file(&syn::parse_file(text).expect("valid Rust"));
        assert_eq!(mutations.len(), 2);
        for m in mutations {
            assert_eq!(&text[m.range], m.from);
        }
    }
}
