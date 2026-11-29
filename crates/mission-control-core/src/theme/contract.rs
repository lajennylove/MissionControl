//! The theme contract: what a theme's templates must do so plugins, the SEO tags and the
//! site's scripts reach the page.
//!
//! WordPress documents it for theme authors (Theme Handbook, "Required template tags"): the
//! header calls `wp_head()` and the footer calls `wp_footer()`, and `wp_body_open()` is
//! recommended right after `<body>`; the Theme Check plugin reports a theme that leaves them out.
//! The same rule holds here. A Propel template cannot call a function, so the front end runs
//! `mc_head`, `mc_footer` and `mc_body_open` and gives the results to the template as variables
//! (the helpers in [`crate::front`]):
//!
//! | Variable | Required | Print it |
//! | --- | --- | --- |
//! | `head` | yes | `{!! $head !!}` inside `<head>` |
//! | `footer` | yes | `{!! $footer !!}` just before `</body>` |
//! | `body_open` | no (recommended) | `{!! $body_open !!}` right after `<body>` |
//!
//! [`check_contract`] reads the templates a request can render (the `.propel` files at the top
//! of the theme and its parent, and in `templates/`), follows their `@extends` and `@include`
//! inside the theme, and reports each template from which `head` or `footer` is not printed raw.
//! A template that does not print the variable raw (`{{ $head }}` would show the tags as text)
//! does not count. The front end logs the report when it starts; the theme still loads.

use std::collections::HashSet;
use std::fmt;
use std::path::PathBuf;

use propel_parser::Node;

use super::Theme;

/// A required variable a theme template does not print.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContractViolation {
    /// The theme the template belongs to.
    pub theme: String,
    /// The template's name (`index`, `templates/wide`).
    pub template: String,
    /// The missing variable: `head` or `footer`.
    pub missing: &'static str,
}

impl fmt::Display for ContractViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "The theme `{}`: the template `{}` does not print `{{!! ${} !!}}`, so what plugins and \
             the SEO tags add to `mc_{}` never reaches the page. Print it {}.",
            self.theme,
            self.template,
            self.missing,
            self.missing,
            if self.missing == "head" {
                "inside `<head>`"
            } else {
                "before `</body>`"
            }
        )
    }
}

/// The variables a template prints raw, reached through `@extends` and `@include`.
#[derive(Default)]
struct Printed {
    head: bool,
    footer: bool,
}

const MAX_DEPTH: usize = 16;

/// Checks the theme contract for `theme` and its parent. Empty when every template prints
/// `head` and `footer`.
pub fn check_contract(theme: &Theme) -> Vec<ContractViolation> {
    let themes: Vec<&Theme> = std::iter::once(theme).chain(theme.parent()).collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut violations = Vec::new();
    for owner in &themes {
        for name in root_templates(owner) {
            if !seen.insert(name.clone()) {
                continue; // the child's copy is the one that renders
            }
            let mut printed = Printed::default();
            let mut visited = HashSet::new();
            walk(&themes, &name, &mut printed, &mut visited, 0);
            for (done, missing) in [(printed.head, "head"), (printed.footer, "footer")] {
                if !done {
                    violations.push(ContractViolation {
                        theme: owner.slug().to_owned(),
                        template: name.clone(),
                        missing,
                    });
                }
            }
        }
    }
    violations
}

/// The templates a request can render: top-level files and `templates/*`.
fn root_templates(theme: &Theme) -> Vec<String> {
    let mut names = Vec::new();
    let mut add = |dir: PathBuf, prefix: &str| {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            if let Some(stem) = file.strip_suffix(".propel")
                && entry.path().is_file()
                && !stem.starts_with('.')
            {
                names.push(format!("{prefix}{stem}"));
            }
        }
    };
    add(theme.dir().to_path_buf(), "");
    add(theme.dir().join("templates"), "templates/");
    names.sort();
    names
}

/// The file of a view name (`layouts.app`, `templates/wide`), child theme first.
fn find(themes: &[&Theme], view: &str) -> Option<PathBuf> {
    // A qualified name (`theme::layouts.app`) names its theme; the folder separator is `.`.
    let (only, name) = match view.split_once("::") {
        Some((slug, name)) => (Some(slug), name),
        None => (None, view),
    };
    let relative = name.replace('.', "/");
    themes
        .iter()
        .filter(|t| only.is_none_or(|slug| t.slug() == slug))
        .map(|t| t.dir().join(format!("{relative}.propel")))
        .find(|path| path.is_file())
}

fn walk(
    themes: &[&Theme],
    view: &str,
    printed: &mut Printed,
    visited: &mut HashSet<String>,
    depth: usize,
) {
    if depth > MAX_DEPTH || !visited.insert(view.to_owned()) {
        return;
    }
    let Some(path) = find(themes, view) else {
        return;
    };
    let Ok(source) = std::fs::read_to_string(path) else {
        return;
    };
    let Ok(template) = propel_parser::parse(&source) else {
        return;
    };
    visit(themes, &template.nodes, printed, visited, depth);
}

fn visit(
    themes: &[&Theme],
    nodes: &[Node],
    printed: &mut Printed,
    visited: &mut HashSet<String>,
    depth: usize,
) {
    for node in nodes {
        match node {
            Node::Echo {
                expr, raw: true, ..
            } => match expr.path.as_slice() {
                [name] if name == "head" => printed.head = true,
                [name] if name == "footer" => printed.footer = true,
                _ => {}
            },
            Node::Extends(name) | Node::Include(name) => {
                walk(themes, name, printed, visited, depth + 1);
            }
            Node::If {
                branches,
                otherwise,
            } => {
                for branch in branches {
                    visit(themes, &branch.body, printed, visited, depth);
                }
                if let Some(body) = otherwise {
                    visit(themes, body, printed, visited, depth);
                }
            }
            Node::Loop { body, empty, .. } => {
                visit(themes, body, printed, visited, depth);
                if let Some(body) = empty {
                    visit(themes, body, printed, visited, depth);
                }
            }
            Node::Section { body, .. }
            | Node::Push { body, .. }
            | Node::HasSection { body, .. } => visit(themes, body, printed, visited, depth),
            _ => {}
        }
    }
}
