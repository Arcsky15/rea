use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Ui,
    App,
    Unnamed,
    Library,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Link {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub library: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Function {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub component: String,
    pub role: Role,
    pub addresses: Vec<String>,
    pub signature: String,
    pub size: u64,
    pub calls: Vec<Link>,
    pub passes: Vec<Link>,
    pub called_by: Vec<String>,
    pub strings: Vec<String>,
    pub effects: Vec<String>,
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip)]
    pub handler: bool,
    #[serde(skip)]
    pub hidden: Vec<String>,
    #[serde(skip)]
    pub code: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Action {
    pub label: String,
    pub handler: Option<String>,
    pub does: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Section {
    pub name: String,
    pub function: Option<String>,
    pub controls: Vec<String>,
    pub texts: Vec<String>,
    pub icons: Vec<String>,
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Screen {
    pub name: String,
    pub component: String,
    pub evidence: String,
    pub sections: Vec<Section>,
    pub opened_by: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    pub depth: usize,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub effects: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Flow {
    pub id: String,
    pub kind: String,
    pub trigger: String,
    pub steps: Vec<Step>,
    pub effects: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Component {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub size: u64,
    pub sha256: String,
    pub analyzed: bool,
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Overview {
    pub name: String,
    pub identifier: String,
    pub version: String,
    pub kind: String,
    pub technology: Vec<String>,
    pub path: String,
    pub sha256: String,
    pub size: u64,
    pub facts: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Gap {
    pub area: String,
    pub detail: String,
    pub remedy: String,
}

#[derive(Debug, Default)]
pub struct Dossier {
    pub overview: Overview,
    pub components: Vec<Component>,
    pub functions: Vec<Function>,
    pub screens: Vec<Screen>,
    pub flows: Vec<Flow>,
    pub loose_strings: Vec<String>,
    pub sources: Vec<(String, String)>,
    pub gaps: Vec<Gap>,
}

impl Dossier {
    pub fn gap(&mut self, area: &str, detail: impl Into<String>, remedy: impl Into<String>) {
        self.gaps.push(Gap {
            area: area.into(),
            detail: detail.into(),
            remedy: remedy.into(),
        });
    }

    pub fn fact(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        if value.trim().is_empty() {
            return;
        }
        let entry = self.overview.facts.entry(key.into()).or_default();
        if !entry.contains(&value) {
            entry.push(value);
        }
    }
}
