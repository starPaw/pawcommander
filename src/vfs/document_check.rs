//! Persist rules only. Folder paths, matches and access errors are transient.
mod scan;
#[cfg(test)]
mod tests;

use crate::{
    i18n::text,
    name_match::{normalize, Mask},
};
pub(crate) use scan::{check, Report, Row, Status};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub(crate) const MAX_BYTES: usize = 8192;
pub(crate) const MAX_NAME: usize = 80;
const MAX_TEMPLATES: usize = 32;
const MAX_RULES: usize = 64;
const MAX_DEPTH: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Template {
    pub(crate) name: String,
    pub(crate) rules: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Library {
    templates: Vec<Template>,
    selected: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    BadName,
    Duplicate,
    Full,
    Empty,
    Limit,
    Invalid(usize),
}
impl Problem {
    pub(crate) fn message(self) -> String {
        match self {
            Self::BadName => text!("Введите название шаблона длиной до 80 символов.").into(),
            Self::Duplicate => text!("Такое название уже есть. Выберите другое.").into(),
            Self::Full => text!("Можно сохранить до 32 шаблонов комплекта.").into(),
            Self::Empty => text!("Добавьте хотя бы одно обязательное имя файла.").into(),
            Self::Limit => text!("Допускается до 64 требований и 8 КиБ на шаблон.").into(),
            Self::Invalid(line) => {
                format!("{} {line}", text!("Недопустимый путь или подпись в строке"))
            }
        }
    }
}

fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && !name.chars().any(|ch| {
            ch.is_control() || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}

struct Rule {
    line: usize,
    title: String,
    pattern: String,
    folder: PathBuf,
    mask: Mask,
}

fn parse(line: usize, rule: &str) -> Option<Rule> {
    let (label, path) = match rule.split_once('|') {
        Some((label, pattern)) => {
            let label = label.trim();
            if !plain(label) || label.chars().count() > MAX_NAME || pattern.contains('|') {
                return None;
            }
            (label, pattern.trim())
        }
        None => ("", rule),
    };
    let mut parts = path.split('/');
    let leaf = parts.next_back()?;
    let component = |name: &str| {
        plain(name)
            && name.len() <= 255
            && !matches!(name, "." | "..")
            && !name.contains(['\\', ':'])
    };
    if !component(leaf) {
        return None;
    }
    let mut folder = PathBuf::new();
    for (index, name) in parts.enumerate() {
        if index >= MAX_DEPTH || !component(name) || name.contains(['*', '?']) {
            return None;
        }
        folder.push(name);
    }
    Some(Rule {
        line,
        title: label.to_owned(),
        pattern: path.to_owned(),
        folder,
        mask: Mask::new(&normalize(leaf)),
    })
}

fn rules(body: &str) -> Result<Vec<Rule>, Problem> {
    if body.len() > MAX_BYTES {
        return Err(Problem::Limit);
    }
    let mut rows = Vec::new();
    for (index, line) in body.lines().enumerate() {
        let value = line.trim();
        if value.is_empty() {
            continue;
        }
        if rows.len() == MAX_RULES {
            return Err(Problem::Limit);
        }
        rows.push(parse(index + 1, value).ok_or(Problem::Invalid(index + 1))?);
    }
    if rows.is_empty() {
        return Err(Problem::Empty);
    }
    Ok(rows)
}

impl Template {
    pub(crate) fn validate_rules(&self) -> Result<(), Problem> {
        rules(&self.rules).map(|_| ())
    }
}

impl Library {
    /// Treat the local settings document as untrusted. A malformed entry
    /// should not discard other usable templates.
    pub(crate) fn validated(self) -> Self {
        let mut valid = Self::default();
        for (index, template) in self.templates.into_iter().enumerate() {
            if valid.templates.len() == MAX_TEMPLATES {
                break;
            }
            if valid.validate(None, &template).is_ok() {
                if index == self.selected {
                    valid.selected = valid.templates.len();
                }
                valid.templates.push(template);
            }
        }
        valid
    }
    pub(crate) fn items(&self) -> &[Template] {
        &self.templates
    }
    pub(crate) fn selected(&self) -> Option<usize> {
        self.templates.get(self.selected).map(|_| self.selected)
    }
    pub(crate) fn validate(
        &self,
        index: Option<usize>,
        template: &Template,
    ) -> Result<(), Problem> {
        if !plain(&template.name) || template.name.chars().count() > MAX_NAME {
            return Err(Problem::BadName);
        }
        if index.is_none() && self.templates.len() >= MAX_TEMPLATES
            || index.is_some_and(|id| id >= self.templates.len())
        {
            return Err(Problem::Full);
        }
        let name = normalize(&template.name);
        if self
            .templates
            .iter()
            .enumerate()
            .any(|(id, other)| Some(id) != index && normalize(&other.name) == name)
        {
            return Err(Problem::Duplicate);
        }
        template.validate_rules()
    }
    pub(crate) fn save(
        &mut self,
        index: Option<usize>,
        template: Template,
    ) -> Result<usize, Problem> {
        self.validate(index, &template)?;
        self.selected = if let Some(index) = index {
            self.templates[index] = template;
            index
        } else {
            self.templates.push(template);
            self.templates.len() - 1
        };
        Ok(self.selected)
    }
    pub(crate) fn remove(&mut self, index: usize) {
        if index < self.templates.len() {
            self.templates.remove(index);
            self.selected = index.min(self.templates.len().saturating_sub(1));
        }
    }
}
