//! Mod lists exported by the Arma 3 Launcher (`Mods > More > Export list`), which are HTML files.

/// A mod from a preset. Mods that aren't from the Workshop have no ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetMod {
    pub name: String,
    pub id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preset {
    pub name: String,
    pub mods: Vec<PresetMod>,
}

pub fn parse(html: &str) -> Result<Preset, String> {
    let mut preset = Preset::default();
    if let Some(meta) = html.split("arma:PresetName\"").nth(1) {
        preset.name = between(meta, "content=\"", "\"").unwrap_or_default();
    }
    for part in html.split("data-type=\"ModContainer\"").skip(1) {
        let row = part.split("</tr>").next().unwrap_or(part);
        let Some(name) = between(row, "data-type=\"DisplayName\">", "<") else {
            continue;
        };
        let id = row.split("id=").skip(1).find_map(leading_id);
        let known = |other: &PresetMod| match &id {
            Some(_) => other.id == id,
            None => other.name == name,
        };
        if !name.is_empty() && !preset.mods.iter().any(known) {
            preset.mods.push(PresetMod { name, id });
        }
    }
    if preset.mods.is_empty() {
        return Err("No mods found. Choose an HTML file exported by the Arma 3 Launcher".into());
    }
    Ok(preset)
}

/// The Workshop ID at the start of `text`.
pub(crate) fn leading_id(text: &str) -> Option<String> {
    let id: String = text.chars().take_while(char::is_ascii_digit).collect();
    crate::config::workshop_id(&id).map(str::to_owned)
}

pub(crate) fn between(text: &str, start: &str, end: &str) -> Option<String> {
    let rest = &text[text.find(start)? + start.len()..];
    Some(unescape(rest[..rest.find(end)?].trim()))
}

pub(crate) fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest.find(';').filter(|end| *end <= 9).and_then(|end| {
            let name = &rest[1..end];
            let found = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => name.strip_prefix('#').and_then(|number| {
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)
                }),
            };
            found.map(|found| (found, end))
        });
        match entity {
            Some((found, end)) => {
                out.push(found);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}
