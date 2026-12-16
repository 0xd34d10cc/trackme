use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::OnceLock;

use anyhow::{ensure, Context};
use flate2::read::GzDecoder;
use serde::Deserialize;

use crate::activity::Activity;
use crate::tagger::Tagger;

pub const GAMES_TAG: &str = "games";

pub(crate) const SNAPSHOT: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/discord-games.json.gz"));

#[derive(Deserialize)]
struct Catalog {
    version: u32,
    games: Vec<Game>,
}

#[derive(Deserialize)]
struct Game {
    id: String,
    rules: Vec<String>,
}

type Owners = HashMap<String, Option<String>>;

#[derive(Default)]
pub struct GameCatalog {
    suffix_owners: Owners,
    basename_owners: Owners,
    bare_rules: HashSet<String>,
}

fn add_owner(owners: &mut Owners, rule: &str, id: &str) {
    owners
        .entry(rule.to_owned())
        .and_modify(|owner| {
            if owner.as_deref() != Some(id) {
                *owner = None;
            }
        })
        .or_insert_with(|| Some(id.to_owned()));
}

impl GameCatalog {
    fn from_gzip(bytes: &[u8]) -> anyhow::Result<Self> {
        let mut json = Vec::new();
        GzDecoder::new(bytes)
            .read_to_end(&mut json)
            .context("decompress embedded Discord game catalog")?;
        let catalog: Catalog =
            serde_json::from_slice(&json).context("parse embedded Discord game catalog")?;
        ensure!(
            catalog.version == 1 && !catalog.games.is_empty(),
            "unsupported or empty game catalog"
        );
        let mut matcher = Self::default();
        for game in catalog.games {
            for rule in game.rules {
                if let Some((_, basename)) = rule.rsplit_once('/') {
                    add_owner(&mut matcher.basename_owners, basename, &game.id);
                    add_owner(&mut matcher.suffix_owners, &rule, &game.id);
                } else {
                    add_owner(&mut matcher.basename_owners, &rule, &game.id);
                    matcher.bare_rules.insert(rule);
                }
            }
        }
        Ok(matcher)
    }

    fn recognizes(&self, exe: &str) -> bool {
        let path = exe.replace('\\', "/").to_lowercase();
        let mut start = 0;
        // Check the longest directory suffix first. An ambiguous match blocks
        // shorter rules, which have less evidence about this executable.
        for (slash, _) in path.match_indices('/') {
            if let Some(owner) = self.suffix_owners.get(&path[start..]) {
                return owner.is_some();
            }
            start = slash + 1;
        }
        let basename = &path[start..];
        self.bare_rules.contains(basename)
            && self
                .basename_owners
                .get(basename)
                .is_some_and(Option::is_some)
    }
}

impl Tagger<str> for GameCatalog {
    fn tag(&self, exe: &str) -> Option<&str> {
        self.recognizes(exe).then_some(GAMES_TAG)
    }
}

impl Tagger for GameCatalog {
    fn tag(&self, activity: &Activity) -> Option<&str> {
        <Self as Tagger<str>>::tag(self, &activity.exe)
    }
}

pub fn embedded_catalog() -> Option<&'static GameCatalog> {
    static CATALOG: OnceLock<Option<GameCatalog>> = OnceLock::new();
    CATALOG
        .get_or_init(|| {
            if SNAPSHOT.is_empty() {
                return None;
            }
            match GameCatalog::from_gzip(SNAPSHOT) {
                Ok(catalog) => Some(catalog),
                Err(error) => {
                    eprintln!("Game catalog unavailable: {error:#}");
                    None
                }
            }
        })
        .as_ref()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::{write::GzEncoder, Compression};

    use super::*;

    fn catalog() -> GameCatalog {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(br#"{
            "version": 1,
            "games": [
                {"id":"1", "rules":["alpha/bin/play.exe", "play.exe", "alpha/shared.exe", "unique.exe"]},
                {"id":"2", "rules":["beta/bin/play.exe", "bin/play.exe", "alpha/shared.exe", "shared.exe"]},
                {"id":"3", "rules":["tools/bin/work.exe", "bin/play.exe"]}
            ]
        }"#).unwrap();
        GameCatalog::from_gzip(&encoder.finish().unwrap()).unwrap()
    }

    #[test]
    fn matches_the_longest_unambiguous_suffix_at_a_directory_boundary() {
        let catalog = catalog();
        assert_eq!(
            catalog.tag(r"\Device\HdVolume1\Games\ALPHA\bin/PLAY.EXE"),
            Some(GAMES_TAG)
        );
        assert_eq!(catalog.tag("alpha/bin/play.exe"), Some(GAMES_TAG));
        assert_eq!(catalog.tag("C:/Games/notalpha/bin/play.exe"), None);
        assert_eq!(catalog.tag("C:/Games/alpha/shared.exe"), None);
        assert_eq!(catalog.tag("C:/Games/mytools/bin/work.exe"), None);
        assert_eq!(catalog.tag("C:/Games/tools/bin/work.exe"), Some(GAMES_TAG));
    }

    #[test]
    fn requires_a_bare_rule_and_one_owner_to_match_a_basename_alone() {
        let catalog = catalog();
        assert_eq!(catalog.tag("C:/Other/UNIQUE.EXE"), Some(GAMES_TAG));
        assert_eq!(catalog.tag("C:/Other/play.exe"), None);
        assert_eq!(catalog.tag("C:/Other/shared.exe"), None);
        assert_eq!(catalog.tag("work.exe"), None);
        assert_eq!(catalog.tag("idle"), None);
    }

    #[test]
    fn tags_an_activity() {
        let tagger = catalog();
        let mut activity = Activity {
            exe: "C:/Games/alpha/bin/play.exe".to_owned(),
            pid: 12,
            title: "A game".to_owned(),
        };
        assert_eq!(tagger.tag(&activity), Some(GAMES_TAG));
        activity.exe = "C:/Work/play.exe".to_owned();
        assert_eq!(tagger.tag(&activity), None);
    }

    #[test]
    fn rejects_an_invalid_snapshot() {
        assert!(GameCatalog::from_gzip(b"not a compressed catalog").is_err());
    }
}
