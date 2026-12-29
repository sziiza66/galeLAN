//! Optional advice. Neither fetching the manifest nor installing its exact
//! contents depends on catalog access or on a successful dependency check.
use std::collections::{BTreeMap, HashMap};

use eyre::{Result, ensure};
use gale_lan::{Draft, Entry, Manifest, Package, PublicMod, Repository, Selection};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State, command};

use super::LanState;
use crate::{
    state::ManagerExt,
    thunderstore::{Backend, Thunderstore, VersionIdent},
    util::cmd,
};

#[derive(Deserialize)]
#[serde(untagged)]
pub enum Input {
    Draft(Draft),
    Snapshot(Manifest),
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    dependency: String,
    required_by: Vec<String>,
    disabled: bool,
    suggestion: Option<PublicMod>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    issues: Vec<Issue>,
    unchecked: usize,
}

#[derive(Default)]
struct Check {
    packages: HashMap<String, PublicMod>,
    dependencies: BTreeMap<VersionIdent, Vec<String>>,
    unchecked: usize,
}

impl Check {
    fn require(&mut self, dependency: VersionIdent, parent: &str) {
        let names = self.dependencies.entry(dependency).or_default();
        if !names.iter().any(|name| name == parent) {
            names.push(parent.to_owned());
        }
    }

    fn local(&mut self, repo: &Repository, package: &Package) {
        let Ok(dependencies) = repo.dependency_hints(package) else {
            self.unchecked += 1;
            return;
        };
        for raw in dependencies {
            if let Ok(dep) = raw.parse() {
                self.require(dep, &package.name);
            } else {
                self.unchecked += 1;
                return;
            }
        }
    }

    fn public(&mut self, item: PublicMod) {
        match item.full_name.parse::<VersionIdent>() {
            Ok(id) => {
                self.packages.insert(id.full_name().to_owned(), item);
            }
            Err(_) => self.unchecked += 1,
        }
    }

    fn from_input(repo: &Repository, input: Input) -> Result<(String, Self)> {
        let mut check = Self::default();
        let game = match input {
            Input::Draft(draft) => {
                ensure!(draft.mods.len() <= gale_lan::MAX_MODS, "too many mods");
                for item in draft.mods {
                    match item {
                        Selection::Thunderstore(item) => check.public(item),
                        Selection::Lan {
                            version_uuid,
                            enabled: true,
                        } => {
                            let package = repo.package(version_uuid)?;
                            ensure!(package.game == draft.game, "unexpected package game");
                            check.local(repo, &package);
                        }
                        Selection::Lan { .. } => (),
                    }
                }
                draft.game
            }
            Input::Snapshot(snapshot) => {
                super::check_snapshot(repo, &snapshot)?;
                for item in snapshot.mods {
                    match item {
                        Entry::Thunderstore(item) => check.public(item),
                        Entry::Lan {
                            package,
                            enabled: true,
                        } => check.local(repo, &package),
                        Entry::Lan { .. } => (),
                    }
                }
                snapshot.game
            }
        };
        Ok((game, check))
    }

    fn inspect_catalog(mut self, catalog: &Thunderstore, suggest: bool) -> Report {
        let mut required = Vec::new();
        for public in self.packages.values().filter(|m| m.enabled) {
            match catalog.get_mod(
                public.package_uuid,
                public.version_uuid,
                Backend::Thunderstore,
            ) {
                Ok(found) if found.ident().as_str() == public.full_name => {
                    for (id, _) in found.dependencies() {
                        required.push((id.clone(), found.ident().full_name()));
                    }
                }
                _ => self.unchecked += 1,
            }
        }
        for (dep, parent) in required {
            self.require(dep, parent);
        }
        self.finish(|id| {
            if !suggest {
                return None;
            }
            let found = catalog.find_ident(id, Backend::Thunderstore).ok()?;
            Some(PublicMod {
                package_uuid: found.package.uuid,
                version_uuid: found.version.uuid,
                full_name: found.ident().to_string(),
                enabled: true,
            })
        })
    }

    fn finish(self, resolve: impl Fn(&VersionIdent) -> Option<PublicMod>) -> Report {
        let mut issues = Vec::new();
        for (dependency, mut required_by) in self.dependencies {
            let present = self.packages.get(dependency.full_name());
            if present.is_some_and(|p| p.enabled) {
                continue;
            }
            required_by.sort();
            let suggestion = match present {
                Some(p) => Some(PublicMod {
                    enabled: true,
                    ..p.clone()
                }),
                None => resolve(&dependency),
            };
            issues.push(Issue {
                dependency: dependency.to_string(),
                required_by,
                disabled: present.is_some(),
                suggestion,
            });
        }
        Report {
            issues,
            unchecked: self.unchecked,
        }
    }
}

#[command]
pub async fn lan_dependency_report(
    app: AppHandle,
    state: State<'_, LanState>,
    input: Input,
) -> cmd::Result<Report> {
    let ws = state.storage.read().await;
    super::blocking(&ws, move |repo| {
        let draft = matches!(input, Input::Draft(_));
        let (game, check) = Check::from_input(&repo, input)?;
        let manager = app.lock_manager();
        ensure!(manager.active_game.slug == game, "active game changed");
        Ok(check.inspect_catalog(&app.lock_thunderstore(), draft))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;
    const REQUIRED: &str = "BepInEx-BepInExPack-5.4.2305";
    fn public(enabled: bool) -> PublicMod {
        PublicMod {
            package_uuid: Uuid::new_v4(),
            version_uuid: Uuid::new_v4(),
            full_name: REQUIRED.into(),
            enabled,
        }
    }
    #[test]
    fn suggests_a_missing_package_once_and_never_switches_a_pinned_version() {
        let pending = || {
            let mut check = Check::default();
            check.require(REQUIRED.parse().unwrap(), "Skin");
            check.require(REQUIRED.parse().unwrap(), "Skin");
            check.require(REQUIRED.parse().unwrap(), "Other");
            check
        };
        let report = pending().finish(|_| Some(public(true)));
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].required_by, ["Other", "Skin"]);
        assert!(report.issues[0].suggestion.as_ref().unwrap().enabled);
        let mut check = pending();
        let mut pinned = public(false);
        pinned.full_name = "BepInEx-BepInExPack-5.4.9999".into();
        check.public(pinned.clone());
        let report = check.finish(|_| panic!("already present"));
        assert!(report.issues[0].disabled);
        assert_eq!(
            report.issues[0].suggestion.as_ref().unwrap().version_uuid,
            pinned.version_uuid
        );
        let mut check = pending();
        pinned.enabled = true;
        check.public(pinned);
        assert!(check.finish(|_| panic!("present")).issues.is_empty());
    }
}
