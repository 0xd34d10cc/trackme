use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::tagger::{ConfiguredTagger, TagRule, TitleNormalizer};

#[derive(Serialize, Deserialize, Clone)]
pub struct StorageDescription {
    pub location: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Config {
    pub storage: StorageDescription,
    #[serde(default)]
    pub blacklist: HashSet<String>,

    #[serde(flatten)]
    pub tagger: ConfiguredTagger,
    #[serde(default, rename = "tagRules", alias = "historyRules")]
    pub tag_rules: Vec<TagRule>,
    #[serde(default, rename = "historyTitleNormalizers")]
    pub history_title_normalizers: Vec<TitleNormalizer>,
}
