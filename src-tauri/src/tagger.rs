use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use anyhow::{ensure, Context};
use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

use crate::activity::{Activity, Matcher, Rule};
use crate::config::Config;
use crate::game_catalog::{self, GAMES_TAG};

pub const BLACKLISTED: &str = "blacklisted";

pub trait Tagger<Input: ?Sized = Activity> {
    fn tag(&self, activity: &Input) -> Option<&str>;
}

#[derive(Default, Serialize, Deserialize)]
pub struct ConfiguredTagger {
    #[serde(default)]
    matchers: Vec<TagRule>,
}

impl Tagger for ConfiguredTagger {
    fn tag(&self, activity: &Activity) -> Option<&str> {
        for tag in &self.matchers {
            if tag.matcher.matches(activity) {
                return Some(&tag.name);
            }
        }

        None
    }
}

#[derive(Serialize, Deserialize)]
pub struct TagRule {
    name: String,
    #[serde(
        default,
        rename = "exeBasename",
        skip_serializing_if = "Option::is_none"
    )]
    exe_basename: Option<String>,

    #[serde(
        serialize_with = "serialize_matcher",
        deserialize_with = "deserialize_matcher"
    )]
    matcher: Rule,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleNormalizer {
    exe_basename: String,
    pattern: String,
    replacement: String,
}

pub fn basename(exe: &str) -> &str {
    exe.rsplit(['/', '\\']).next().unwrap_or(exe)
}

pub fn tag_name(name: &str) -> String {
    name.trim().to_lowercase()
}

pub struct ActivityTags {
    config: Arc<Config>,
    pub revision: String,
    pub normalizers: BTreeMap<String, TitleNormalizer>,
    regexes: BTreeMap<String, Regex>,
}

impl ActivityTags {
    pub fn can_hide(&self) -> bool {
        !self.config.blacklist.is_empty()
            || self
                .config
                .tag_rules
                .iter()
                .chain(self.config.tagger.matchers.iter())
                .any(|rule| tag_name(&rule.name) == BLACKLISTED)
    }

    pub fn new(config: Arc<Config>) -> anyhow::Result<Self> {
        let mut normalizers = BTreeMap::new();
        let mut regexes = BTreeMap::new();
        for normalizer in &config.history_title_normalizers {
            let name = Self::validate_basename(&normalizer.exe_basename)?;
            let regex = Regex::new(&normalizer.pattern).with_context(|| {
                format!("Invalid title normalizer for {}", normalizer.exe_basename)
            })?;
            ensure!(
                normalizers
                    .insert(name.clone(), normalizer.clone())
                    .is_none(),
                "Duplicate title normalizer for {name}"
            );
            regexes.insert(name, regex);
        }
        for rule in &config.tag_rules {
            ensure!(
                !tag_name(&rule.name).is_empty(),
                "A tag rule must have a name"
            );
            if let Some(exe) = &rule.exe_basename {
                Self::validate_basename(exe)?;
            }
            ensure!(
                !rule.matcher.uses_title() || rule.exe_basename.is_some(),
                "Title tag rule {:?} needs exeBasename",
                rule.name
            );
        }
        let config_bytes = serde_json::to_vec(&(
            &config.tagger,
            &config.tag_rules,
            config.blacklist.iter().collect::<BTreeSet<_>>(),
            &normalizers,
        ))?;
        let mut digest = Sha256::new();
        digest.update(b"trackme/activity-tags/v1");
        digest.update(config_bytes);
        digest.update(game_catalog::SNAPSHOT);
        let revision = format!("{:x}", digest.finalize());
        Ok(Self {
            config,
            revision,
            normalizers,
            regexes,
        })
    }

    fn validate_basename(exe: &str) -> anyhow::Result<String> {
        ensure!(
            !exe.trim().is_empty() && basename(exe) == exe && !exe.contains(':'),
            "Expected executable basename, got {exe:?}"
        );
        Ok(exe.to_ascii_lowercase())
    }

    pub fn normalized_title(&self, exe: &str, title: &str) -> Option<String> {
        let name = basename(exe).to_ascii_lowercase();
        let regex = self.regexes.get(&name)?;
        let normalizer = &self.normalizers[&name];
        match regex.replace(title, normalizer.replacement.as_str()) {
            std::borrow::Cow::Owned(title) => Some(title),
            std::borrow::Cow::Borrowed(_) => None,
        }
    }

    pub fn known_tag(&self, tag: &str) -> bool {
        tag == BLACKLISTED
            || tag == GAMES_TAG
            || self
                .config
                .tag_rules
                .iter()
                .chain(self.config.tagger.matchers.iter())
                .any(|rule| tag_name(&rule.name) == tag)
    }

    pub fn scoped_exes(&self, wanted: &BTreeSet<String>) -> BTreeSet<String> {
        self.config
            .tag_rules
            .iter()
            .filter(|rule| rule.matcher.uses_title() && wanted.contains(&tag_name(&rule.name)))
            .filter_map(|rule| {
                rule.exe_basename
                    .as_ref()
                    .map(|exe| exe.to_ascii_lowercase())
            })
            .collect()
    }

    pub fn all_scoped_exes(&self) -> BTreeSet<String> {
        self.config
            .tag_rules
            .iter()
            .filter(|rule| rule.matcher.uses_title())
            .filter_map(|rule| {
                rule.exe_basename
                    .as_ref()
                    .map(|exe| exe.to_ascii_lowercase())
            })
            .collect()
    }

    pub fn has_title_rules(&self, exe: &str) -> bool {
        self.config.tag_rules.iter().any(|rule| {
            rule.matcher.uses_title()
                && rule
                    .exe_basename
                    .as_ref()
                    .is_some_and(|name| basename(exe).eq_ignore_ascii_case(name))
        })
    }

    pub fn legacy_uses_title(&self) -> bool {
        self.config
            .tagger
            .matchers
            .iter()
            .any(|rule| rule.matcher.uses_title())
    }

    pub fn legacy_needed(&self, wanted: &BTreeSet<String>) -> bool {
        (wanted.contains(BLACKLISTED) && !self.config.blacklist.is_empty())
            || self
                .config
                .tagger
                .matchers
                .iter()
                .any(|rule| wanted.contains(&tag_name(&rule.name)))
    }

    pub fn base_tags(&self, exe: &str) -> BTreeSet<String> {
        let activity = Activity {
            pid: 0,
            exe: exe.to_owned(),
            title: String::new(),
        };
        let mut tags = self.configured_tags(&activity, false);
        if let Some(tag) = game_catalog::embedded_catalog().and_then(|catalog| catalog.tag(exe)) {
            tags.insert(tag.to_owned());
        }
        if !self.legacy_uses_title() {
            tags.extend(self.legacy_tags(exe, ""));
        }
        tags
    }

    pub fn title_tags(&self, exe: &str, title: &str) -> BTreeSet<String> {
        self.configured_tags(
            &Activity {
                pid: 0,
                exe: exe.to_owned(),
                title: title.to_owned(),
            },
            true,
        )
    }

    pub fn legacy_tags(&self, exe: &str, title: &str) -> BTreeSet<String> {
        let activity = Activity {
            pid: 0,
            exe: exe.to_owned(),
            title: title.to_owned(),
        };
        let mut tags = BTreeSet::new();
        if exe != "idle" {
            if let Some(name) = self.config.tagger.tag(&activity) {
                tags.insert(tag_name(name));
                if self.config.blacklist.contains(name) {
                    tags.insert(BLACKLISTED.to_owned());
                }
            }
        }
        tags
    }

    fn configured_tags(&self, activity: &Activity, title: bool) -> BTreeSet<String> {
        if activity.exe == "idle" {
            return BTreeSet::new();
        }
        self.config
            .tag_rules
            .iter()
            .filter(|rule| {
                rule.matcher.uses_title() == title
                    && rule
                        .exe_basename
                        .as_ref()
                        .is_none_or(|exe| basename(&activity.exe).eq_ignore_ascii_case(exe))
                    && rule.matcher.matches(activity)
            })
            .map(|rule| tag_name(&rule.name))
            .collect()
    }
}

fn deserialize_matcher<'de, D>(deserializer: D) -> Result<Rule, D::Error>
where
    D: Deserializer<'de>,
{
    let buf = std::borrow::Cow::<str>::deserialize(deserializer)?;
    Rule::parse(&buf).map_err(serde::de::Error::custom)
}

fn serialize_matcher<S>(matcher: &Rule, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    let m = matcher.to_string();
    serializer.serialize_str(&m)
}
