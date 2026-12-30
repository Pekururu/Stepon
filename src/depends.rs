//! Workshop items that other items require. Only the item's Steam page lists them, so this reads
//! that page, and only when the user asks for it.

use std::{
    collections::{BTreeMap, BTreeSet},
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::{
    config::{Config, Modset},
    preset::{leading_id, unescape},
};

/// ID and title of each required item.
pub type Required = Vec<(String, String)>;

/// Reads the required items from a Workshop page. `None` when it isn't one, for example because
/// the item is hidden or Steam showed an error.
pub fn parse(html: &str) -> Option<Required> {
    if !html.contains("workshopItemTitle") {
        return None;
    }
    let mut found = Required::new();
    let Some((_, list)) = html.split_once("id=\"RequiredItems\"") else {
        return Some(found);
    };
    for link in list.split("<a ").skip(1) {
        let Some((head, rest)) = link.split_once("class=\"requiredItem\">") else {
            break;
        };
        // The next link without this class belongs to another part of the page.
        if head.contains("</a>") {
            break;
        }
        if let Some(id) = head.split("id=").skip(1).find_map(leading_id) {
            let title = unescape(rest.split('<').next().unwrap_or_default().trim());
            found.push((id, title));
        }
    }
    Some(found)
}

fn fetch(id: &str) -> Option<Required> {
    let mut command = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    command
        .args(["--silent", "--location", "--fail", "--max-time", "20"])
        .arg(format!(
            "https://steamcommunity.com/sharedfiles/filedetails/?id={id}&l=english"
        ))
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command.output().ok().filter(|out| out.status.success())?;
    parse(&String::from_utf8_lossy(&output.stdout))
}

/// Looks up several items, a few at a time. Items whose page couldn't be read are left out.
pub fn fetch_all(ids: &[String]) -> BTreeMap<String, Required> {
    let next = AtomicUsize::new(0);
    let found = Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..4.min(ids.len()) {
            scope.spawn(|| {
                while let Some(id) = ids.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Some(required) = fetch(id) {
                        found.lock().unwrap().insert(id.clone(), required);
                    }
                }
            });
        }
    });
    found.into_inner().unwrap()
}

/// The Workshop IDs of a modset's active mods.
pub fn ids(modset: &Modset) -> BTreeSet<String> {
    modset
        .outputs
        .iter()
        .flat_map(|output| output.active())
        .filter_map(|item| item.workshop_id().map(str::to_owned))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    pub id: String,
    pub title: String,
    /// Mods in the modset that need it.
    pub needed_by: Vec<String>,
    /// Other modsets that have it. Players may load those together.
    pub also_in: Vec<String>,
}

/// Required items that `modset` doesn't contain.
pub fn gaps(config: &Config, modset: &Modset, known: &BTreeMap<String, Required>) -> Vec<Gap> {
    let present = ids(modset);
    let mut found: BTreeMap<String, Gap> = BTreeMap::new();
    for item in modset.outputs.iter().flat_map(|output| output.active()) {
        let required = item.workshop_id().and_then(|id| known.get(id));
        for (id, title) in required.into_iter().flatten() {
            if present.contains(id) {
                continue;
            }
            let gap = found.entry(id.clone()).or_insert_with(|| Gap {
                id: id.clone(),
                title: title.clone(),
                needed_by: Vec::new(),
                also_in: config
                    .modsets
                    .iter()
                    .filter(|other| other.name != modset.name && ids(other).contains(id))
                    .map(|other| other.name.clone())
                    .collect(),
            });
            if !gap.needed_by.contains(&item.name) {
                gap.needed_by.push(item.name.clone());
            }
        }
    }
    found.into_values().collect()
}
